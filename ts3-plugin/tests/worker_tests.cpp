#include "worker/bridge_worker.h"

#include <ws2tcpip.h>
#include <windows.h>
#include <wincrypt.h>

#include "bridge/bridge_config.h"
#include "protocol/protocol.h"
#include "queue/event_queue.h"

#include <algorithm>
#include <array>
#include <cstring>
#include <deque>
#include <fstream>
#include <future>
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

    void sendFrame(const protocol::Message& message) { write(protocol::encodeMessage(message) + '\n'); }

    std::optional<protocol::Message> readFrame(std::chrono::milliseconds timeout = 2000ms) {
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
            std::vector<protocol::Message> messages;
            protocol::ProtocolError error{};
            check(decoder_.feed(buffer.data(), static_cast<std::size_t>(count), messages, error),
                  "插件帧未通过 NDJSON/UTF-8/长度校验");
            for (auto& message : messages) {
                frames_.push_back(std::move(message));
            }
        }
        auto result = std::move(frames_.front());
        frames_.pop_front();
        return result;
    }

    template <typename T>
    T expect() {
        auto message = readFrame();
        check(message && std::holds_alternative<T>(*message), "收到非预期的协议帧");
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
    std::deque<protocol::Message> frames_;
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
                auto generation = queue_.waitForWork(timeout);
                if (!generation) {
                    return std::nullopt;
                }
                std::lock_guard<std::mutex> lock(mutex_);
                auto next = queue_.tryPop(generation);
                if (auto* event = std::get_if<StateEvent>(&next)) {
                    return std::move(*event);
                }
                if (std::holds_alternative<ts_overlay::queue::ResyncNeeded>(next)) {
                    return snapshotEvent();
                }
                return std::nullopt;
            },
            [this] { queue_.requestResync(); },
            [this] { queue_.stop(); },
        };
    }

    void publishSnapshot(protocol::SnapshotPayload snapshot) {
        std::lock_guard<std::mutex> lock(mutex_);
        snapshot_ = std::move(snapshot);
        queue_.push(snapshotEvent());
    }

    void talkBurst(std::initializer_list<protocol::TalkStatus> statuses, std::uint64_t timestamp) {
        std::lock_guard<std::mutex> lock(mutex_);
        for (auto status : statuses) {
            auto& member = snapshot_.members[0];
            member.talkStatus = status;
            protocol::DeltaPayload delta;
            // Alternate kinds so queue overflow cannot be prevented by tail coalescing.
            delta.kind = status == protocol::TalkStatus::Talking ? protocol::DeltaKind::Talk :
                                                                  protocol::DeltaKind::MemberUpdate;
            delta.clientId = member.clientId;
            delta.timestampMs = timestamp++;
            if (delta.kind == protocol::DeltaKind::Talk) {
                delta.talkStatus = status;
            } else {
                delta.properties.emplace().talkStatus = status;
            }
            queue_.push({StateEvent::Kind::Delta, 11, std::nullopt, std::move(delta)});
        }
    }

private:
    StateEvent snapshotEvent() {
        ++snapshot_.revision;
        return {StateEvent::Kind::Snapshot, 11, snapshot_, std::nullopt};
    }

    std::mutex mutex_;
    EventQueue queue_;
    protocol::SnapshotPayload snapshot_;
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
    const auto line = protocol::encodeMessage(protocol::Challenge{nonce, proof}) + '\n';
    peer.write(std::string_view(line).substr(0, 17));
    peer.write(std::string_view(line).substr(17));
    if (valid) {
        const auto auth = peer.expect<protocol::Auth>();
        check(auth.clientProof == protocol::clientProof(key, hello.clientNonce, nonce),
              "插件 HMAC 证明或 Nonce 顺序错误");
    }
    return hello;
}

void expectHeader(const protocol::DataFrameHeader& header, const char* session,
                  std::uint64_t seq) {
    check(header.bridgeSessionId == session && header.voiceSessionId == 11 && header.seq == seq,
          "数据帧会话或 seq 不连续");
}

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
    CachedQueue queue(2);
    queue.publishSnapshot(snapshotWith());
    BridgeWorker worker(queue.source(), "1.0.0", 26, ini.path());
    check(worker.start(), "工作线程启动失败");
    auto peer = listener.acceptPeer();
    challenge(peer, kFirstKey);
    check(!peer.readable(75ms), "auth_ok 前发送了语音数据");

    peer.write(protocol::encodeMessage(protocol::AuthOk{"first"}) + '\n' +
               protocol::encodeMessage(protocol::Ping{100}) + '\n');
    const auto first = peer.readFrame();
    const auto second = peer.readFrame();
    check(first && second, "鉴权后未收到快照与 Pong");
    const bool receivedPongFirst = std::holds_alternative<protocol::Pong>(*first);
    const auto* pong = std::get_if<protocol::Pong>(&*(receivedPongFirst ? first : second));
    const auto* receivedSnapshot =
        std::get_if<protocol::SnapshotFrame>(&*(receivedPongFirst ? second : first));
    check(pong && pong->tsMs == 100 && receivedSnapshot, "鉴权后未收到快照或未回显 Ping 时间戳");
    const auto& initial = *receivedSnapshot;
    expectHeader(initial.header, "first", 1);
    check(initial.payload.members.size() == 1, "鉴权后首帧应是最新完整快照");

    queue.talkBurst({protocol::TalkStatus::Talking}, 40);
    const auto delta = peer.expect<protocol::DeltaFrame>();
    expectHeader(delta.header, "first", 2);
    check(delta.payload.talkStatus == protocol::TalkStatus::Talking, "未发送发言增量");

    peer.sendFrame(protocol::ResyncReq{"first", protocol::ResyncReason::ServerRequest});
    const auto resync = peer.expect<protocol::SnapshotFrame>();
    expectHeader(resync.header, "first", 3);
    check(resync.payload.revision > initial.payload.revision &&
              resync.payload.members[0].talkStatus == protocol::TalkStatus::Talking,
          "服务端重同步未得到最新缓存");

    queue.talkBurst({protocol::TalkStatus::Silent, protocol::TalkStatus::Talking,
                     protocol::TalkStatus::Silent}, 41);
    const auto recovered = peer.expect<protocol::SnapshotFrame>();
    expectHeader(recovered.header, "first", 4);
    check(recovered.payload.members[0].talkStatus == protocol::TalkStatus::Silent,
          "T303 溢出后未恢复为最新静默状态");

    auto large = snapshotWith(100, 160);
    queue.publishSnapshot(large);
    protocol::SnapshotReassembler reassembler;
    std::optional<protocol::ReassembledSnapshot> reassembled;
    std::uint64_t seq = 5;
    std::uint32_t chunks = 0;
    do {
        const auto chunk = peer.expect<protocol::SnapshotChunk>();
        expectHeader(chunk.header, "first", seq++);
        protocol::ProtocolError error{};
        check(protocol::isValidUtf8(chunk.data) && chunk.chunkIndex == chunks++ &&
                  reassembler.push(chunk, reassembled, error),
              "快照分片 UTF-8、解码或顺序错误");
    } while (!reassembled);
    large.revision = reassembled->payload.revision;
    check(chunks > 1 && protocol::encodeSnapshotPayload(reassembled->payload) ==
                        protocol::encodeSnapshotPayload(large),
          "含 UTF-8 文本与转义字符的大快照重组后内容不一致");

    queue.talkBurst({protocol::TalkStatus::Talking}, 44);
    expectHeader(peer.expect<protocol::DeltaFrame>().header, "first", seq++);

    auto exact = snapshotWith();
    exact.revision = large.revision + 1;
    exact.channelName = "";
    const auto baseSize = protocol::encodeMessage(
        protocol::SnapshotFrame{{"first", 11, seq}, exact}).size();
    exact.channelName->assign(protocol::kMaxFrameBytes - baseSize, 'x');
    queue.publishSnapshot(exact);
    const auto limit = peer.expect<protocol::SnapshotFrame>();
    expectHeader(limit.header, "first", seq++);
    check(protocol::encodeMessage(limit).size() == protocol::kMaxFrameBytes,
          "恰好 65536 字节的快照被错误分片");

    exact.members[0].nickname.assign(protocol::kMaxSnapshotBytes, 'x');
    queue.publishSnapshot(std::move(exact));
    check(!peer.readFrame(), "超出 512 KiB 的快照发送了分片");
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
        expectHeader(peer.expect<protocol::SnapshotFrame>().header, "old", 1);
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
        expectHeader(peer.expect<protocol::SnapshotFrame>().header, "replacement", 1);

        peer.sendFrame(protocol::ResyncReq{"replacement", protocol::ResyncReason::SeqGap});
        expectHeader(peer.expect<protocol::SnapshotFrame>().header, "replacement", 2);
        peer.sendFrame(protocol::ResyncReq{"replacement", protocol::ResyncReason::SeqGap});
        check(!peer.readFrame(), "重复序列断层未触发重新鉴权");
    }
    auto peer = replacement.acceptPeer();
    challenge(peer, kSecondKey);
    peer.sendFrame(protocol::AuthOk{"recovered"});
    expectHeader(peer.expect<protocol::SnapshotFrame>().header, "recovered", 1);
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
    expectHeader(peer.expect<protocol::SnapshotFrame>().header, "heartbeat", 1);

    const auto started = Clock::now();
    while (Clock::now() - started <= timing.idleTimeout) {
        const auto ping = peer.expect<protocol::Ping>();
        check(ping.tsMs > 0, "插件 Ping 缺少时间戳");
        peer.sendFrame(protocol::Pong{ping.tsMs});
    }
    const auto lastPong = Clock::now();
    // A partial inbound line must not count as a complete heartbeat frame.
    peer.write("{\"v\":1,");
    while (const auto message = peer.readFrame()) {
        check(std::holds_alternative<protocol::Ping>(*message), "空闲期间收到额外数据帧");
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
    auto large = snapshotWith(110, 200);
    queue.publishSnapshot(large);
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
        check(argc == 2, "CTest 须提供实际发布 DLL 路径");
        const Winsock winsock;
        const std::pair<const char*, void (*)()> cases[] = {
            {"DPAPI / INI", testConfig},
            {"握手 / 快照 / 分片 / 增量 / T303", testLifecycle},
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
        std::cout << "Bridge worker lifecycle tests passed." << std::endl;
        return 0;
    } catch (const std::exception& error) {
        std::cerr << "Bridge worker lifecycle tests failed: " << error.what() << std::endl;
        return 1;
    }
}
