#include "worker/bridge_worker.h"

#include <ws2tcpip.h>
#include <windows.h>
#include <wincrypt.h>

#include "bridge/bridge_config.h"
#include "protocol/protocol.h"
#include "queue/event_queue.h"
#include "sdk/ts3_sdk.h"

#include <algorithm>
#include <array>
#include <cstdlib>
#include <cstring>
#include <deque>
#include <fstream>
#include <future>
#include <map>
#include <iostream>
#include <stdexcept>
#include <thread>
#include <utility>

namespace {

using namespace std::chrono_literals;
using ts_overlay::bridge::BridgeConfig;
using ts_overlay::bridge::TcpSocket;
using ts_overlay::queue::EventQueue;
using ts_overlay::state::StateEvent;
using ts_overlay::worker::BridgeWorker;
using ts_overlay::worker::EventSource;
using ts_overlay::worker::WorkerTiming;
namespace protocol = ts_overlay::protocol;
namespace fs = std::filesystem;
using Clock = std::chrono::steady_clock;

const std::vector<std::uint8_t> kFirstKey(32, 0x46);
const std::vector<std::uint8_t> kSecondKey(32, 0x37);

void check(bool condition, const char* message) {
    if (!condition) {
        throw std::runtime_error(message);
    }
}

class Winsock {
public:
    Winsock() {
        WSADATA data{};
        check(WSAStartup(MAKEWORD(2, 2), &data) == 0, "测试进程无法初始化 Winsock");
    }
    ~Winsock() { WSACleanup(); }
};

class Socket {
public:
    explicit Socket(SOCKET socket) : value_(socket) {
        check(value_ != INVALID_SOCKET, "无法创建或接受测试 Socket");
    }
    ~Socket() { closesocket(value_); }
    Socket(const Socket&) = delete;
    Socket& operator=(const Socket&) = delete;

    SOCKET get() const { return value_; }
    bool readable(std::chrono::milliseconds timeout) const {
        fd_set reads{};
        FD_SET(value_, &reads);
        timeval wait{static_cast<long>(timeout.count() / 1000),
                     static_cast<long>(timeout.count() % 1000 * 1000)};
        const auto result = select(0, &reads, nullptr, nullptr, &wait);
        check(result != SOCKET_ERROR, "回环服务 select 失败");
        return result != 0;
    }

private:
    SOCKET value_;
};

class Peer {
public:
    explicit Peer(SOCKET socket) : socket_(socket) {}

    bool readable(std::chrono::milliseconds timeout) const { return socket_.readable(timeout); }

    void write(std::string_view text) {
        check(ts_overlay::bridge::writeAll(text, [this](std::string_view remaining) {
            const auto size = static_cast<int>((std::min)(remaining.size(), std::size_t{4096}));
            const int written = send(socket_.get(), remaining.data(), size, 0);
            return written > 0 ? static_cast<std::size_t>(written) : std::size_t{0};
        }), "回环服务发送失败");
    }

    void sendV2(const protocol::V2Message& message) {
        std::string line;
        protocol::ProtocolError error{};
        check(protocol::encodeBridgeLine(message, line, error), "测试服务编码 v2 帧失败");
        write(line);
    }

    void sendFrame(const protocol::Message& message) { sendV2(message); }

    std::optional<protocol::V2Message> readFrame(std::chrono::milliseconds timeout = 2000ms) {
        const auto deadline = Clock::now() + timeout;
        while (frames_.empty()) {
            const auto remaining = std::chrono::ceil<std::chrono::milliseconds>(deadline - Clock::now());
            check(remaining > 0ms && socket_.readable(remaining), "等待插件帧超时");
            std::array<std::uint8_t, 4096> buffer;
            const int count = readBytes(buffer);
            if (count <= 0) {
                check(count == 0 || WSAGetLastError() == WSAECONNRESET, "回环服务读取失败");
                check(decoder_.pendingBytes() == 0, "收到截断的插件帧");
                return std::nullopt;
            }
            std::vector<protocol::ReceivedFrame> messages;
            protocol::ProtocolError error{};
            check(decoder_.feedReceived(buffer.data(), static_cast<std::size_t>(count),
                                        protocol::Version::V2, messages, error),
                  "插件帧未通过 NDJSON/UTF-8/长度校验");
            for (auto& message : messages) {
                check(std::holds_alternative<protocol::BridgeFrame>(message), "插件发送了无效连接数据");
                frames_.push_back(std::get<protocol::V2Message>(
                    std::move(std::get<protocol::BridgeFrame>(message))));
            }
        }
        auto result = std::move(frames_.front());
        frames_.pop_front();
        return result;
    }

    template <typename T>
    T expect() {
        auto message = readFrame();
        check(message && std::holds_alternative<protocol::Message>(*message), "应收到 v2 公共帧");
        auto common = std::get<protocol::Message>(std::move(*message));
        check(std::holds_alternative<T>(common), "收到非预期的公共帧");
        return std::get<T>(std::move(common));
    }

    template <typename T>
    T expectV2() {
        auto message = readFrame();
        check(message && std::holds_alternative<T>(*message), "收到非预期的 v2 帧");
        return std::get<T>(std::move(*message));
    }

    template <std::size_t N>
    int readBytes(std::array<std::uint8_t, N>& buffer) {
        return recv(socket_.get(), reinterpret_cast<char*>(buffer.data()),
                    static_cast<int>(buffer.size()), 0);
    }

private:
    Socket socket_;
    protocol::FrameDecoder decoder_;
    std::deque<protocol::V2Message> frames_;
};

class Listener {
public:
    explicit Listener(bool listenNow = true, bool smallReceiveBuffer = false,
                      int backlog = SOMAXCONN)
        : socket_(socket(AF_INET, SOCK_STREAM, IPPROTO_TCP)) {
        if (smallReceiveBuffer) {
            const int capacity = 1024;
            check(setsockopt(socket_.get(), SOL_SOCKET, SO_RCVBUF,
                             reinterpret_cast<const char*>(&capacity), sizeof(capacity)) == 0,
                  "无法配置回环接收窗口");
        }
        const BOOL exclusive = TRUE;
        check(setsockopt(socket_.get(), SOL_SOCKET, SO_EXCLUSIVEADDRUSE,
                         reinterpret_cast<const char*>(&exclusive), sizeof(exclusive)) == 0,
              "无法设置回环端口互斥");
        sockaddr_in address{};
        address.sin_family = AF_INET;
        address.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
        check(bind(socket_.get(), reinterpret_cast<const sockaddr*>(&address), sizeof(address)) == 0,
              "无法绑定回环端口");
        int size = sizeof(address);
        check(getsockname(socket_.get(), reinterpret_cast<sockaddr*>(&address), &size) == 0,
              "无法读取回环端口");
        port_ = ntohs(address.sin_port);
        if (listenNow) {
            check(listen(socket_.get(), backlog) == 0, "无法监听回环端口");
        }
    }

    std::uint16_t port() const { return port_; }
    bool ready(std::chrono::milliseconds timeout) const { return socket_.readable(timeout); }
    Peer acceptPeer() {
        check(ready(3000ms), "插件未连接回环服务");
        return Peer(accept(socket_.get(), nullptr, nullptr));
    }

private:
    Socket socket_;
    std::uint16_t port_ = 0;
};

struct ProtectedBlob {
    DATA_BLOB value{};
    ~ProtectedBlob() {
        if (value.pbData) {
            LocalFree(value.pbData);
        }
    }
};

std::string protect(const std::vector<std::uint8_t>& key) {
    DATA_BLOB plaintext{static_cast<DWORD>(key.size()), const_cast<BYTE*>(key.data())};
    ProtectedBlob ciphertext;
    check(CryptProtectData(&plaintext, nullptr, nullptr, nullptr, nullptr,
                           CRYPTPROTECT_UI_FORBIDDEN, &ciphertext.value) != FALSE,
          "无法用 CurrentUser DPAPI 保护合成测试密钥");
    std::string result(4096, '\0');
    DWORD size = static_cast<DWORD>(result.size());
    check(CryptBinaryToStringA(ciphertext.value.pbData, ciphertext.value.cbData,
                               CRYPT_STRING_BASE64 | CRYPT_STRING_NOCRLF, result.data(), &size),
          "无法编码合成 DPAPI 密文");
    result.resize(size);
    return result;
}

std::string renderIni(std::uint16_t port, std::string_view cipher) {
    return "[bridge]\r\nport=" + std::to_string(port) + "\r\ntokenDpapi=" +
           std::string(cipher) + "\r\n";
}

class TempIni {
public:
    TempIni() {
        for (int attempt = 0; attempt < 20; ++attempt) {
            const auto stamp = Clock::now().time_since_epoch().count();
            root_ = fs::temp_directory_path() / (L"ts-overlay-worker-" + std::to_wstring(stamp));
            if (fs::create_directory(root_)) {
                fs::create_directory(root_ / L"TeamSpeakOverlay");
                return;
            }
        }
        throw std::runtime_error("无法创建隔离的测试目录");
    }
    ~TempIni() {
        std::error_code ignored;
        fs::remove(root_ / L"TeamSpeakOverlay" / L"derived.tmp", ignored);
        fs::remove(path(), ignored);
        fs::remove(root_ / L"TeamSpeakOverlay", ignored);
        fs::remove(root_, ignored);
    }

    const fs::path& root() const { return root_; }
    fs::path path() const { return root_ / L"TeamSpeakOverlay" / L"ts3_bridge.ini"; }

    void replace(const std::string& text) {
        const auto temporary = root_ / L"TeamSpeakOverlay" / L"derived.tmp";
        std::ofstream stream(temporary, std::ios::binary);
        stream << text;
        stream.close();
        check(static_cast<bool>(stream), "无法写入派生 INI 夹具");
        check(MoveFileExW(temporary.c_str(), path().c_str(), MOVEFILE_REPLACE_EXISTING) != FALSE,
              "无法原子替换派生 INI 夹具");
    }

    void replace(std::uint16_t port, const std::vector<std::uint8_t>& key) {
        replace(renderIni(port, protect(key)));
    }

private:
    fs::path root_;
};

class CachedQueue {
public:
    explicit CachedQueue(std::size_t capacity = 256) : queue_(capacity) { queue_.reset(); }

    EventSource source() {
        return {
            [this](std::chrono::milliseconds timeout) -> std::optional<StateEvent> {
                queue_.waitForWork(timeout);
                std::lock_guard<std::mutex> lock(mutex_);
                auto event = queue_.tryPop();
                if (event && event->kind == StateEvent::Kind::Snapshot) {
                    return baseline(event->connectionId);
                }
                return event;
            },
            [this](std::size_t length) {
                std::lock_guard<std::mutex> lock(mutex_);
                if (length) {
                    ts_overlay::queue::RetiredEvents retired;
                    queue_.beginTransport(length, retired);
                }
                std::vector<std::uint64_t> ids;
                for (const auto& entry : snapshots_) {
                    ids.push_back(entry.first);
                }
                return std::optional<std::vector<std::uint64_t>>(std::move(ids));
            },
            [this] {
                std::lock_guard<std::mutex> lock(mutex_);
                return queue_.takeRemovals();
            },
            [this](std::uint64_t id) {
                std::lock_guard<std::mutex> lock(mutex_);
                return baseline(id);
            },
            [this](std::uint64_t id) {
                std::lock_guard<std::mutex> lock(mutex_);
                if (snapshots_.count(id)) {
                    queue_.push(marker(id));
                }
            },
            [this](std::size_t bytes) { queue_.release(bytes); },
            [this] { return queue_.healthy(); },
            [](const StateEvent&) { return true; },
            [this] { queue_.stop(); },
            [] {},
        };
    }

    void publishSnapshot(protocol::SnapshotPayload snapshot) {
        std::lock_guard<std::mutex> lock(mutex_);
        const auto id = snapshot.connectionId;
        auto& cache = snapshots_[id];
        snapshot.revision = cache.revision;
        cache = std::move(snapshot);
        queue_.push(marker(id));
    }

    void remove(std::uint64_t id) {
        std::lock_guard<std::mutex> lock(mutex_);
        auto event = marker(id);
        event.kind = StateEvent::Kind::Removed;
        event.revision = snapshots_.at(id).revision;
        snapshots_.erase(id);
        queue_.push(std::move(event));
    }

    void rename(std::uint64_t id, std::string nickname) {
        std::lock_guard<std::mutex> lock(mutex_);
        auto& snapshot = snapshots_.at(id);
        auto event = marker(id);
        event.kind = StateEvent::Kind::Delta;
        event.revision = snapshot.revision;
        auto& delta = event.delta.emplace();
        delta.kind = protocol::DeltaKind::MemberUpdate;
        delta.clientId = snapshot.selfClientId;
        delta.timestampMs = 40;
        snapshot.members[0].nickname = nickname;
        delta.properties.emplace().nickname = std::move(nickname);
        queue_.push(std::move(event));
    }

    std::uint64_t revision(std::uint64_t id) {
        std::lock_guard<std::mutex> lock(mutex_);
        return snapshots_.at(id).revision;
    }

private:
    static StateEvent marker(std::uint64_t id) {
        StateEvent event;
        event.connectionId = id;
        event.voiceSessionId = 11;
        return event;
    }

    std::optional<StateEvent> baseline(std::uint64_t id) {
        const auto it = snapshots_.find(id);
        if (it == snapshots_.end()) {
            return {};
        }
        ts_overlay::queue::RetiredEvents retired;
        queue_.rebase(id, retired);
        auto event = marker(id);
        event.revision = ++it->second.revision;
        event.snapshot = std::make_shared<protocol::SnapshotPayload>(it->second);
        return event;
    }

    std::mutex mutex_;
    EventQueue queue_;
    std::map<std::uint64_t, protocol::SnapshotPayload> snapshots_;
};

protocol::SnapshotPayload snapshotWith(std::size_t count = 1, std::size_t repetitions = 0) {
    protocol::SnapshotPayload snapshot;
    snapshot.syncState = protocol::SyncState::Ready;
    snapshot.connectionId = 3;
    snapshot.channelId = 4;
    snapshot.selfClientId = 1;
    std::string name = "使用者";
    for (std::size_t i = 0; i < repetitions; ++i) {
        name += "🎙语\\\"\n";
    }
    for (std::size_t i = 0; i < count; ++i) {
        protocol::SnapshotMember member;
        member.clientId = i + 1;
        member.isSelf = i == 0;
        member.nickname = name;
        snapshot.members.push_back(std::move(member));
    }
    return snapshot;
}

protocol::Hello challenge(Peer& peer, const std::vector<std::uint8_t>& key, bool valid = true) {
    const auto hello = peer.expect<protocol::Hello>();
    check(hello.ts3ApiVersion == 26 && hello.pluginVersion == "1.0.0" && hello.tsMs > 0,
          "插件 hello 元数据错误");
    const std::string nonce(32, 'a');
    auto proof = protocol::serverProof(key, hello.clientNonce, nonce);
    if (!valid) {
        proof.back() = proof.back() == '0' ? '1' : '0';
    }
    std::string line;
    protocol::ProtocolError error{};
    check(protocol::encodeBridgeLine(protocol::V2Message{protocol::Message{
              protocol::Challenge{nonce, proof}}}, line, error), "测试 challenge 编码失败");
    peer.write(std::string_view(line).substr(0, 17));
    peer.write(std::string_view(line).substr(17));
    if (valid) {
        const auto auth = peer.expect<protocol::Auth>();
        check(auth.clientProof == protocol::clientProof(key, hello.clientNonce, nonce),
              "插件 HMAC 证明或 Nonce 顺序错误");
    }
    return hello;
}

struct SnapshotSample {
    Clock::time_point firstFrame{};
    Clock::time_point complete{};
    std::size_t chunks = 0;
};

class DataReader {
public:
    DataReader(Peer& peer, std::string session) : peer_(peer), session_(std::move(session)) {}

    protocol::V2Message next() {
        for (;;) {
            auto frame = peer_.readFrame();
            check(frame.has_value(), "数据批次提前断开");
            if (const auto* control = std::get_if<protocol::Message>(&*frame)) {
                if (const auto* ping = std::get_if<protocol::Ping>(control)) {
                    peer_.sendFrame(protocol::Pong{ping->tsMs});
                }
                continue;
            }
            std::visit([&](const auto& data) {
                using T = std::decay_t<decltype(data)>;
                if constexpr (std::is_same_v<T, protocol::SyncBegin> || std::is_same_v<T, protocol::SyncEnd> ||
                              std::is_same_v<T, protocol::ConnectionFrame>) {
                    check(data.header.bridgeSessionId == session_ && data.header.seq == nextSeq_++,
                          "所有数据帧必须共享连续 seq");
                } else {
                    check(false, "收到非预期数据帧");
                }
            }, *frame);
            return std::move(*frame);
        }
    }

    template <typename T>
    T expect() { return std::get<T>(next()); }

    protocol::SnapshotPayload snapshot(std::uint64_t id, std::optional<std::uint64_t> batch,
                                       bool fragmented = false, SnapshotSample* sample = nullptr) {
        protocol::ChunkAssembler assembler;
        std::optional<protocol::SnapshotPayload> completed;
        std::size_t chunks = 0;
        do {
            auto frame = expect<protocol::ConnectionFrame>();
            if (sample && chunks == 0) {
                sample->firstFrame = Clock::now();
            }
            check(frame.header.connectionId == id && frame.header.batchId == batch,
                  "快照 Header 的连接或批次错误");
            if (auto* direct = std::get_if<protocol::SnapshotPayload>(&frame.data)) {
                check(!fragmented && chunks == 0, "快照应按预期分片");
                completed = std::move(*direct);
            } else {
                protocol::ProtocolError error{};
                check(fragmented && std::holds_alternative<protocol::ChunkData>(frame.data) &&
                          assembler.push(frame, completed, error), "分片被其他数据穿插或重组失败");
                ++chunks;
            }
        } while (!completed);
        if (sample) {
            sample->complete = Clock::now();
            sample->chunks = chunks;
        }
        check(!fragmented || chunks > 1, "大快照至少应有两片");
        for (int hint = 0; hint < 2; ++hint) {
            const auto frame = expect<protocol::ConnectionFrame>();
            check(frame.header.connectionId == id && frame.header.revision == completed->revision &&
                      frame.header.batchId == batch &&
                      (hint == 0 ? std::holds_alternative<protocol::ConnectionMic>(frame.data)
                                 : std::holds_alternative<protocol::ConnectionFocus>(frame.data)),
                  "基线后的麦克风和焦点提示必须匹配基线版本");
        }
        return std::move(*completed);
    }

    std::uint64_t nextSeq() const { return nextSeq_; }

private:
    Peer& peer_;
    std::string session_;
    std::uint64_t nextSeq_ = 1;
};

void expectFastStop(BridgeWorker& worker) {
    const auto before = Clock::now();
    worker.stop();
    check(Clock::now() - before < 500ms, "停止并 join 网络线程超过 500 ms");
}

void testConfig() {
    TempIni ini;
    BridgeConfig config;
    const auto cipher = protect(kFirstKey);
    const auto valid = renderIni(65535, cipher);
    ini.replace(valid);
    check(config.load(ini.path()) && config.port() == 65535 &&
              std::equal(config.key().begin(), config.key().end(), kFirstKey.begin()),
          "严格 INI 读取或 DPAPI 解密失败");
    auto lfOnly = valid;
    lfOnly.erase(std::remove(lfOnly.begin(), lfOnly.end(), '\r'), lfOnly.end());
    auto leadingZero = valid;
    leadingZero.insert(leadingZero.find("65535"), "0");
    auto outOfRange = valid;
    outOfRange.replace(outOfRange.find("65535"), 5, "65536");
    auto wrongSection = valid;
    wrongSection.replace(1, 6, "wrong!");
    const std::vector<std::string> invalid = {
        {}, "\xEF\xBB\xBF" + valid, valid + "\r\n", lfOnly, valid.substr(0, valid.size() - 2),
        leadingZero, outOfRange, wrongSection, renderIni(1023, cipher), valid + "x=y\r\n",
        renderIni(23579, "AA=A"), renderIni(23579, "AA== "), renderIni(23579, "AB=="),
        renderIni(23579, "AAAA"), renderIni(23579, protect(std::vector<std::uint8_t>(31, 0x32))),
        renderIni(23579, std::string(4200, 'A'))
    };
    for (const auto& text : invalid) {
        ini.replace(text);
        check(!config.load(ini.path()) && config.port() == 0 &&
                  std::all_of(config.key().begin(), config.key().end(), [](auto byte) { return byte == 0; }),
              "非法 INI 或 DPAPI 明文长度未被拒绝，或旧密钥仍被保留");
    }
}

void testLifecycle() {
    TempIni ini;
    Listener listener;
    ini.replace(listener.port(), kFirstKey);
    CachedQueue queue;
    auto large = snapshotWith(100, 160);
    large.revision = 1;
    const auto originalBytes = protocol::encodeSnapshotPayload(large).size();
    check(originalBytes < protocol::kMaxSnapshotBytes, "测试快照底稿超限");
    large.members.front().nickname.append(protocol::kMaxSnapshotBytes - originalBytes, 'x');
    queue.publishSnapshot(large);
    auto second = snapshotWith(95, 160);
    second.connectionId = 4;
    queue.publishSnapshot(second);
    BridgeWorker worker(queue.source(), "1.0.0", 26, ini.path());
    check(worker.start(), "工作线程启动失败");
    auto peer = listener.acceptPeer();
    challenge(peer, kFirstKey);
    check(!peer.readable(75ms), "auth_ok 前发送了语音数据");
    peer.sendFrame(protocol::AuthOk{"first"});
    peer.sendFrame(protocol::Ping{100});
    DataReader reader(peer, "first");

    const auto begin = reader.expect<protocol::SyncBegin>();
    check(begin.header.batchId == 1 && begin.connectionIds == std::vector<std::uint64_t>({3, 4}),
          "首批必须声明两服且排序");
    SnapshotSample firstSample;
    SnapshotSample secondSample;
    auto received = reader.snapshot(3, 1, true, &firstSample);
    large.revision = received.revision;
    const auto receivedJson = protocol::encodeSnapshotPayload(received);
    check(receivedJson == protocol::encodeSnapshotPayload(large) &&
              receivedJson.size() == protocol::kMaxSnapshotBytes,
          "应完整接收最大合法快照并保留 UTF-8 和转义");
    reader.snapshot(4, 1, true, &secondSample);
    const auto occupied = firstSample.complete - firstSample.firstFrame;
    const auto otherService = secondSample.firstFrame - firstSample.firstFrame;
    check(occupied < 5s && otherService < 5s, "大快照或后续 Handler 服务延迟超出测试期限");
    std::cout << "Max snapshot: " << receivedJson.size() << " bytes / " << firstSample.chunks
              << " chunks, reassembly window "
              << std::chrono::duration<double, std::milli>(occupied).count()
              << " ms, other Handler first-frame delay "
              << std::chrono::duration<double, std::milli>(otherService).count() << " ms" << std::endl;
    check(reader.expect<protocol::SyncEnd>().header.batchId == 1, "首批未结束");

    peer.sendV2(protocol::ScopedResync{"first", protocol::ResyncConnection{3}});
    const auto local = reader.snapshot(3, {}, true);
    check(local.revision > received.revision && queue.revision(4) == 1,
          "局部恢复不应更新其他服基线");

    protocol::DeltaPayload probe;
    probe.kind = protocol::DeltaKind::MemberUpdate;
    probe.clientId = 1;
    probe.timestampMs = 40;
    probe.properties.emplace().nickname = "";
    const auto overhead = [&](std::uint64_t id, std::uint64_t revision) {
        return protocol::deltaJsonBytes(5, id, 11, revision, probe) -
               (20 - std::to_string(reader.nextSeq()).size());
    };
    queue.rename(4, std::string(protocol::kMaxFrameBytes - overhead(4, 1), 'x'));
    const auto exact = reader.expect<protocol::ConnectionFrame>();
    std::string exactJson;
    protocol::ProtocolError error{};
    check(exact.header.connectionId == 4 && std::holds_alternative<protocol::DeltaPayload>(exact.data) &&
              protocol::encodeBridgeFrame(protocol::V2Message{exact}, exactJson, error) &&
              exactJson.size() == protocol::kMaxFrameBytes,
          "JSON 恰好 65536 字节的增量必须正常发送");

    queue.rename(3, std::string(protocol::kMaxFrameBytes + 1 - overhead(3, local.revision), 'x'));
    const auto recovered = reader.snapshot(3, {}, true);
    check(recovered.revision > local.revision && recovered.members[0].nickname.size() > 60000,
          "超限增量须不占 seq 并从最新缓存重拍");
    queue.rename(4, "working");
    auto delta = reader.expect<protocol::ConnectionFrame>();
    check(delta.header.connectionId == 4 &&
              std::get<protocol::DeltaPayload>(delta.data).properties->nickname == "working",
          "超限增量不得阻止另一连接发送");

    large.members[0].nickname.assign(protocol::kMaxSnapshotBytes, 'x');
    queue.publishSnapshot(std::move(large));
    auto invalidated = reader.expect<protocol::ConnectionFrame>();
    check(invalidated.header.connectionId == 3 &&
              std::get<protocol::ConnectionInvalidated>(invalidated.data).reason ==
                  protocol::InvalidationReason::ResourceLimit,
          "超出 512 KiB 的重拍应显式失效该连接");

    peer.sendV2(protocol::ScopedResync{"first", protocol::ResyncAll{}});
    const auto all = reader.expect<protocol::SyncBegin>();
    check(all.header.batchId == 2 && all.connectionIds == begin.connectionIds,
          "全量请求应重建权威清单");
    invalidated = reader.expect<protocol::ConnectionFrame>();
    check(invalidated.header.batchId == 2 && invalidated.header.connectionId == 3 &&
              std::holds_alternative<protocol::ConnectionInvalidated>(invalidated.data),
          "批次应显式终结超限连接");
    reader.snapshot(4, 2, true);
    check(reader.expect<protocol::SyncEnd>().header.batchId == 2, "全量重同步未完成");

    queue.remove(3);
    const auto removed = reader.expect<protocol::ConnectionFrame>();
    check(removed.header.connectionId == 3 && std::holds_alternative<protocol::ConnectionRemoved>(removed.data),
          "断线应发送移除屏障");
    expectFastStop(worker);
}

void testBatchLifecycleCut() {
    TempIni ini;
    Listener listener;
    ini.replace(listener.port(), kFirstKey);
    CachedQueue queue;
    queue.publishSnapshot(snapshotWith());
    auto second = snapshotWith();
    second.connectionId = 4;
    queue.publishSnapshot(second);
    auto source = queue.source();
    const auto capture = source.baseline;
    source.baseline = [&](std::uint64_t id) {
        if (id == 4) {
            queue.remove(3);
            queue.remove(4);
            auto added = snapshotWith();
            added.connectionId = 5;
            queue.publishSnapshot(std::move(added));
        }
        return capture(id);
    };
    BridgeWorker worker(std::move(source), "1.0.0", 26, ini.path());
    check(worker.start(), "工作线程启动失败");
    auto peer = listener.acceptPeer();
    challenge(peer, kFirstKey);
    peer.sendFrame(protocol::AuthOk{"cut"});
    DataReader reader(peer, "cut");
    check(reader.expect<protocol::SyncBegin>().connectionIds == std::vector<std::uint64_t>({3, 4}),
          "起始清单取批次开始截点");
    reader.snapshot(3, 1);
    for (auto id : {3U, 4U}) {
        const auto frame = reader.expect<protocol::ConnectionFrame>();
        check(frame.header.connectionId == id && frame.header.batchId == 1 &&
                  std::holds_alternative<protocol::ConnectionRemoved>(frame.data),
              "批次内移除应覆盖已发送或尚未抓取的快照");
    }
    reader.expect<protocol::SyncEnd>();
    reader.snapshot(5, {});
    expectFastStop(worker);
}

void testEmptyBatchAndLegacyRejection() {
    TempIni ini;
    Listener listener;
    ini.replace(listener.port(), kFirstKey);
    CachedQueue queue;
    BridgeWorker worker(queue.source(), "1.0.0", 26, ini.path());
    check(worker.start(), "工作线程启动失败");
    {
        auto legacy = listener.acceptPeer();
        legacy.expect<protocol::Hello>();
        legacy.write(protocol::encodeMessage(protocol::AuthErr{
                         protocol::AuthErrorCode::UnsupportedVersion, std::nullopt}) + '\n');
        check(!legacy.readFrame(), "v2 插件应断开旧端点");
    }
    auto peer = listener.acceptPeer();
    challenge(peer, kFirstKey);
    peer.sendFrame(protocol::AuthOk{"empty"});
    DataReader reader(peer, "empty");
    const auto begin = reader.expect<protocol::SyncBegin>();
    check(begin.connectionIds.empty() && begin.header.batchId == 1 &&
              reader.expect<protocol::SyncEnd>().header.batchId == 1,
          "空集合仍必须完整发送 begin/end");
    expectFastStop(worker);
}

void testBadProofAndBackoff() {
    TempIni ini;
    Listener listener;
    ini.replace(listener.port(), kFirstKey);
    CachedQueue queue;
    queue.publishSnapshot(snapshotWith());
    WorkerTiming timing;
    timing.retryInitial = 10s;
    timing.retryMax = 10s;
    BridgeWorker worker(queue.source(), "1.0.0", 26, ini.path(), timing);
    check(worker.start(), "B02 工作线程启动失败");
    auto peer = listener.acceptPeer();
    challenge(peer, kFirstKey, false);
    check(peer.readable(500ms) && !peer.readFrame(),
          "B02 伪造 serverProof 未立即断连，或客户端发送了认证/语音数据");
    check(!listener.ready(100ms), "鉴权失败后未进入重连退避");
    expectFastStop(worker);
}

void testReconnect() {
    TempIni ini;
    Listener first;
    Listener unavailable(false);
    Listener replacement;
    ini.replace(first.port(), kFirstKey);
    CachedQueue queue;
    queue.publishSnapshot(snapshotWith());
    WorkerTiming timing;
    timing.retryInitial = 150ms;
    timing.retryMax = 400ms;
    BridgeWorker worker(queue.source(), "1.0.0", 26, ini.path(), timing);
    check(worker.start(), "C02 工作线程启动失败");

    std::string firstNonce;
    {
        auto peer = first.acceptPeer();
        firstNonce = challenge(peer, kFirstKey).clientNonce;
        peer.sendFrame(protocol::AuthOk{"old"});
        DataReader reader(peer, "old");
        reader.expect<protocol::SyncBegin>();
        reader.snapshot(3, 1);
        reader.expect<protocol::SyncEnd>();
        ini.replace(unavailable.port(), kFirstKey);
    }

    // First retry reaches a bound but unlistened port. The listener on the original
    // port remains live to catch a stale-port retry, and the replacement gets a new key.
    check(!first.ready(220ms), "C02 断线后仍尝试连接旧端口");
    ini.replace(replacement.port(), kSecondKey);
    check(!replacement.ready(60ms), "连接失败后未退避");
    {
        auto peer = replacement.acceptPeer();
        check(challenge(peer, kSecondKey).clientNonce != firstNonce,
              "C02 新连接未刷新 Nonce");
        peer.sendFrame(protocol::AuthOk{"replacement"});
        DataReader reader(peer, "replacement");
        reader.expect<protocol::SyncBegin>();
        reader.snapshot(3, 1);
        reader.expect<protocol::SyncEnd>();
        peer.sendV2(protocol::ScopedResync{"old", protocol::ResyncAll{}});
        check(!peer.readFrame(), "旧认证世代的请求应被拒绝");
    }
    auto peer = replacement.acceptPeer();
    challenge(peer, kSecondKey);
    peer.sendFrame(protocol::AuthOk{"recovered"});
    DataReader reader(peer, "recovered");
    reader.expect<protocol::SyncBegin>();
    reader.snapshot(3, 1);
    reader.expect<protocol::SyncEnd>();
    expectFastStop(worker);
}

void testHeartbeat() {
    TempIni ini;
    Listener listener;
    ini.replace(listener.port(), kFirstKey);
    CachedQueue queue;
    queue.publishSnapshot(snapshotWith());
    WorkerTiming timing;
    timing.heartbeatInterval = 60ms;
    timing.idleTimeout = 350ms;
    timing.retryInitial = 5s;
    timing.retryMax = 5s;
    BridgeWorker worker(queue.source(), "1.0.0", 26, ini.path(), timing);
    check(worker.start(), "心跳工作线程启动失败");
    auto peer = listener.acceptPeer();
    challenge(peer, kFirstKey);
    peer.sendFrame(protocol::AuthOk{"heartbeat"});
    DataReader reader(peer, "heartbeat");
    reader.expect<protocol::SyncBegin>();
    reader.snapshot(3, 1);
    reader.expect<protocol::SyncEnd>();

    const auto started = Clock::now();
    while (Clock::now() - started <= timing.idleTimeout) {
        const auto ping = peer.expect<protocol::Ping>();
        check(ping.tsMs > 0, "插件 Ping 缺少时间戳");
        peer.sendFrame(protocol::Pong{ping.tsMs});
    }
    const auto lastPong = Clock::now();
    // A partial inbound line must not count as a complete heartbeat frame.
    peer.write("{\"v\":2,");
    while (const auto message = peer.readFrame()) {
        check(std::holds_alternative<protocol::Ping>(std::get<protocol::Message>(*message)), "空闲期间收到额外数据帧");
    }
    const auto idle = Clock::now() - lastPong;
    check(idle >= 280ms && idle < 1000ms, "无完整帧超时不符合配置");
    expectFastStop(worker);
}

void testPartialWrites() {
    std::string payload(10000, 'x');
    payload.replace(500, 8, "中\\\nEND");
    std::string output;
    const std::array<std::size_t, 4> lengths{1, 13, 4096, 23};
    std::size_t calls = 0;
    check(ts_overlay::bridge::writeAll(payload, [&](std::string_view rest) {
        const auto accepted = (std::min)(rest.size(), lengths[calls++ % lengths.size()]);
        output.append(rest.substr(0, accepted));
        return accepted;
    }) && calls > 4 && output == payload, "部分发送后未从正确偏移继续");

    calls = 0;
    check(!ts_overlay::bridge::writeAll(payload, [&](std::string_view) {
        return calls++ == 0 ? std::size_t{400} : std::size_t{0};
    }) && calls == 2, "部分发送后断开未立即停止写循环");

    Listener listener(true, true);
    TcpSocket socket;
    check(socket.startWinsock() && socket.connectLoopback(listener.port(), Clock::now() + 2s),
          "阻塞写入测试无法建立回环连接");
    auto peer = listener.acceptPeer();
    const std::string block(65536, 'x');
    std::atomic<unsigned int> completed{0};
    auto sending = std::async(std::launch::async, [&] {
        const auto deadline = Clock::now() + 4s;
        for (unsigned int i = 0; i < 1024; ++i) {
            if (!socket.sendAll(block, deadline)) {
                return false;
            }
            ++completed;
        }
        return true;
    });
    const auto hadData = peer.readable(1s);
    bool stalled = false;
    for (int attempt = 0; attempt < 10; ++attempt) {
        const auto beforeWait = completed.load();
        if (sending.wait_for(100ms) != std::future_status::timeout) {
            break;
        }
        if (completed.load() == beforeWait) {
            stalled = true;
            break;
        }
    }
    const auto before = Clock::now();
    socket.cancel();
    const auto sentEverything = sending.get();
    const auto cancelDuration = Clock::now() - before;
    check(hadData, "背压测试的回环连接未收到数据");
    check(stalled, "背压测试未堵满发送窗口");
    check(!sentEverything && cancelDuration < 500ms, "T302 未快速取消等待可写的 Winsock 操作");
}

void testStopDuringTraffic() {
    TempIni ini;
    Listener listener(true, true);
    ini.replace(listener.port(), kFirstKey);
    CachedQueue queue;
    auto large = snapshotWith(150, 210);
    queue.publishSnapshot(large);
    auto second = large;
    second.connectionId = 4;
    queue.publishSnapshot(second);
    BridgeWorker worker(queue.source(), "1.0.0", 26, ini.path());
    check(worker.start(), "高频发送工作线程启动失败");
    auto peer = listener.acceptPeer();
    challenge(peer, kFirstKey);
    peer.sendFrame(protocol::AuthOk{"traffic"});
    check(peer.readable(500ms), "测试未进入数据发送阶段");
    std::atomic<bool> producing{true};
    std::thread producer([&] {
        while (producing) {
            queue.publishSnapshot(large);
            queue.publishSnapshot(second);
            std::this_thread::yield();
        }
    });
    // Do not read from the peer, so pending sends get backpressured.
    std::this_thread::sleep_for(100ms);
    const auto before = Clock::now();
    worker.stop();
    const auto elapsed = Clock::now() - before;
    producing = false;
    producer.join();
    check(elapsed < 500ms, "T302 高频事件和回环背压下停机超时");
}

void testCancelPendingConnect() {
    Listener listener(true, false, 1);
    const Socket filler(socket(AF_INET, SOCK_STREAM, IPPROTO_TCP));
    sockaddr_in address{};
    address.sin_family = AF_INET;
    address.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    address.sin_port = htons(listener.port());
    check(connect(filler.get(), reinterpret_cast<const sockaddr*>(&address), sizeof(address)) == 0 &&
              listener.ready(500ms),
          "无法占用唯一的回环 accept 槽位");

    TcpSocket connecting;
    check(connecting.startWinsock(), "连接取消测试无法初始化 Winsock");
    auto result = std::async(std::launch::async, [&] {
        return connecting.connectLoopback(listener.port(), Clock::now() + 4s);
    });
    const auto pending = result.wait_for(100ms) == std::future_status::timeout;
    const auto before = Clock::now();
    connecting.cancel();
    const auto connected = result.get();
    check(pending && !connected && Clock::now() - before < 500ms,
          "T302 正在等待 FD_CONNECT 的连接未快速取消");
}

class LoadedPlugin {
public:
    explicit LoadedPlugin(const wchar_t* path) : module_(LoadLibraryW(path)) {
        check(module_ != nullptr, "无法加载实际发布 DLL");
    }
    ~LoadedPlugin() {
        if (module_) {
            FreeLibrary(module_);
        }
    }
    template <typename Signature>
    Signature function(const char* name) const {
        const auto address = GetProcAddress(module_, name);
        check(address != nullptr, "发布 DLL 缺少插件导出");
        Signature result = nullptr;
        static_assert(sizeof(result) == sizeof(address));
        std::memcpy(&result, &address, sizeof(result));
        return result;
    }
    void unload() {
        check(FreeLibrary(module_) != FALSE, "无法卸载 DLL");
        module_ = nullptr;
    }

private:
    HMODULE module_;
};

void verifyDllMetadata(const wchar_t* dll, std::wstring_view version) {
    const LoadedPlugin plugin(dll);
    const auto readText = [&](const char* name) {
        return std::string_view(plugin.function<const char* (*)()>(name)());
    };
    check(readText("ts3plugin_name") == "TeamSpeak Overlay Bridge", "DLL 插件名不匹配");
    check(readText("ts3plugin_author") == "yhxglsa2016", "DLL 作者不匹配");
    check(readText("ts3plugin_description") ==
          "TeamSpeak Overlay 语音悬浮窗桥接插件，通过本地可信 TCP 实时同步语音频道与发言状态。",
          "DLL 简体中文简介不匹配");
    const auto actual = readText("ts3plugin_version");
    check(std::wstring(actual.begin(), actual.end()) == version, "DLL 与清单版本不一致");
    check(plugin.function<int (*)()>("ts3plugin_apiVersion")() == 26, "DLL SDK API 版本不匹配");
}

std::size_t largeChannelHandlerCount = 2;

TS3Functions largeChannelSdk() {
    TS3Functions sdk{};
    sdk.freeMemory = [](void* pointer) -> unsigned int {
        std::free(pointer);
        return ERROR_ok;
    };
    sdk.getServerConnectionHandlerList = [](uint64** result) -> unsigned int {
        const auto count = largeChannelHandlerCount;
        *result = static_cast<uint64*>(std::malloc((count + 1) * sizeof(uint64)));
        if (!*result) {
            return ERROR_parameter_invalid;
        }
        for (std::size_t i = 0; i < count; ++i) {
            (*result)[i] = static_cast<uint64>(7 + i);
        }
        (*result)[count] = 0;
        return ERROR_ok;
    };
    sdk.getCurrentServerConnectionHandlerID = []() -> uint64 { return 7; };
    sdk.getConnectionStatus = [](uint64, int* result) -> unsigned int {
        *result = STATUS_CONNECTION_ESTABLISHED;
        return ERROR_ok;
    };
    sdk.getClientID = [](uint64, anyID* result) -> unsigned int {
        *result = 1;
        return ERROR_ok;
    };
    sdk.getChannelOfClient = [](uint64, anyID, uint64* result) -> unsigned int {
        *result = 9;
        return ERROR_ok;
    };
    sdk.getChannelClientList = [](uint64, uint64, anyID** result) -> unsigned int {
        constexpr anyID members = 350;
        *result = static_cast<anyID*>(std::malloc((members + 1) * sizeof(anyID)));
        if (!*result) {
            return ERROR_parameter_invalid;
        }
        for (anyID i = 0; i < members; ++i) {
            (*result)[i] = static_cast<anyID>(i + 1);
        }
        (*result)[members] = 0;
        return ERROR_ok;
    };
    sdk.getClientVariableAsString = [](uint64, anyID, std::size_t, char** result) -> unsigned int {
        constexpr std::size_t nameLength = 540;
        *result = static_cast<char*>(std::malloc(nameLength + 1));
        if (!*result) {
            return ERROR_parameter_invalid;
        }
        std::memset(*result, '\\', nameLength);
        (*result)[nameLength] = '\0';
        return ERROR_ok;
    };
    return sdk;
}

// Rust owns the real loopback listener in this cross-language gate.
void runRustInterop(const wchar_t* dll, std::uint16_t port) {
    TempIni ini;
    ini.replace(port, kFirstKey);
    check(SetEnvironmentVariableW(L"APPDATA", ini.root().c_str()) != FALSE, "无法隔离 APPDATA");
    LoadedPlugin plugin(dll);
    plugin.function<void (*)(TS3Functions)>("ts3plugin_setFunctionPointers")(largeChannelSdk());
    check(plugin.function<int (*)()>("ts3plugin_init")() == 0, "互操作测试 DLL 初始化失败");
    // EOF also shuts down the worker if the Rust assertion fails.
    std::string command;
    std::getline(std::cin, command);
    const auto before = Clock::now();
    plugin.function<void (*)()>("ts3plugin_shutdown")();
    plugin.unload();
    const auto elapsed = Clock::now() - before;
    check(elapsed < 500ms, "互操作测试 DLL 未能有界退出");
    std::cout << "DLL unload: " << std::chrono::duration<double, std::milli>(elapsed).count()
              << " ms" << std::endl;
    check(command == "stop", "互操作测试未收到正常退出信号");
}

void testDllShutdownDuringMultiHandlerSend(const wchar_t* dll) {
    TempIni ini;
    Listener listener(true, true);
    ini.replace(listener.port(), kFirstKey);
    check(SetEnvironmentVariableW(L"APPDATA", ini.root().c_str()) != FALSE, "无法隔离 APPDATA");
    LoadedPlugin plugin(dll);
    plugin.function<void (*)(TS3Functions)>("ts3plugin_setFunctionPointers")(largeChannelSdk());
    check(plugin.function<int (*)()>("ts3plugin_init")() == 0, "双 Handler DLL 初始化失败");
    auto peer = listener.acceptPeer();
    challenge(peer, kFirstKey);
    peer.sendFrame(protocol::AuthOk{"dll-traffic"});
    const auto begin = peer.expectV2<protocol::SyncBegin>();
    check(begin.connectionIds == std::vector<std::uint64_t>({1, 2}), "真实 DLL 两服清单错误");
    const auto first = peer.expectV2<protocol::ConnectionFrame>();
    check(std::holds_alternative<protocol::ChunkData>(first.data), "测试必须进入大快照分片");
    const auto before = Clock::now();
    plugin.function<void (*)()>("ts3plugin_shutdown")();
    plugin.unload();
    check(Clock::now() - before < 500ms, "真实 DLL 在多服发送期间未能有界 join/卸载");
}

void testDllShutdown(const wchar_t* dll) {
    TempIni ini;
    Listener listener;
    ini.replace(listener.port(), kFirstKey);
    check(SetEnvironmentVariableW(L"APPDATA", ini.root().c_str()) != FALSE, "无法隔离 APPDATA");
    for (int attempt = 0; attempt < 3; ++attempt) {
        LoadedPlugin plugin(dll);
        const auto init = plugin.function<int (*)()>("ts3plugin_init");
        const auto shutdown = plugin.function<void (*)()>("ts3plugin_shutdown");
        check(init() == 0, "真实 DLL 初始化失败");
        auto peer = listener.acceptPeer();
        peer.expect<protocol::Hello>();  // Leave the worker waiting for the challenge.
        check(!peer.readable(40ms), "测试未进入等待握手的阶段");

        const auto before = Clock::now();
        shutdown();
        plugin.unload();
        check(Clock::now() - before < 500ms && !peer.readFrame(),
              "T302 等待读取期间未快速关闭并允许真实 DLL 卸载");
    }
}

}  // namespace

int wmain(int argc, wchar_t** argv) {
    try {
        if (argc == 4 && std::wstring_view(argv[1]) == L"--verify-metadata") {
            verifyDllMetadata(argv[2], argv[3]);
            return 0;
        }
        if (argc == 5 && std::wstring_view(argv[1]) == L"--rust-interop") {
            const auto port = std::stoul(argv[3]);
            check(port >= 1024 && port <= 65535, "互操作测试端口超出范围");
            const auto count = std::stoul(argv[4]);
            check(count >= 1 && count <= 5, "互操作测试 Handler 数超出范围");
            largeChannelHandlerCount = count;
            const Winsock winsock;
            runRustInterop(argv[2], static_cast<std::uint16_t>(port));
            return 0;
        }
        check(argc == 2, "CTest 须提供实际发布 DLL 路径");
        const Winsock winsock;
        const std::pair<const char*, void (*)()> cases[] = {
            {"DPAPI / INI", testConfig},
            {"握手 / 快照 / 分片 / 增量 / T303", testLifecycle},
            {"批次期间新增与移除", testBatchLifecycleCut},
            {"空清单与旧桌面端拒绝", testEmptyBatchAndLegacyRejection},
            {"B02 / 退避取消", testBadProofAndBackoff},
            {"C02 / 序列恢复", testReconnect},
            {"心跳 / 读超时", testHeartbeat},
            {"T302 连接等待", testCancelPendingConnect},
            {"部分发送 / T302 背压", testPartialWrites},
            {"T302 高频发送", testStopDuringTraffic},
        };
        for (const auto& test : cases) {
            std::cout << "[RUN] " << test.first << std::endl;
            test.second();
        }
        std::cout << "[RUN] T302 DLL LoadLibrary/FreeLibrary" << std::endl;
        testDllShutdown(argv[1]);
        testDllShutdownDuringMultiHandlerSend(argv[1]);
        std::cout << "Bridge worker lifecycle tests passed." << std::endl;
        return 0;
    } catch (const std::exception& error) {
        std::cerr << "Bridge worker lifecycle tests failed: " << error.what() << std::endl;
        return 1;
    }
}
