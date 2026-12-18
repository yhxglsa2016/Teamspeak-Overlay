#include "worker/bridge_worker.h"

#include "bridge/bridge_session.h"

#include <algorithm>
#include <utility>

namespace ts_overlay::worker {
namespace {

using Clock = std::chrono::steady_clock;
constexpr std::chrono::milliseconds kQueueWait{20};

}  // namespace

BridgeWorker::BridgeWorker(EventSource source, std::string version, std::uint32_t apiVersion,
                           std::filesystem::path iniPath, WorkerTiming timing)
    : source_(std::move(source)), version_(std::move(version)), apiVersion_(apiVersion),
      iniPath_(std::move(iniPath)), timing_(timing) {}

BridgeWorker::~BridgeWorker() {
    stop();
}

bool BridgeWorker::start() {
    if (thread_.joinable()) {
        return true;
    }
    if (!socket_.startWinsock()) {
        return false;
    }
    stopping_ = false;
    try {
        thread_ = std::thread(&BridgeWorker::run, this);
    } catch (...) {
        stopping_ = true;
        socket_.releaseWinsock();
        return false;
    }
    return true;
}

void BridgeWorker::stop() {
    if (!thread_.joinable()) {
        return;
    }
    {
        std::lock_guard<std::mutex> lock(retryMutex_);
        stopping_ = true;
    }
    retryWake_.notify_all();
    try {
        source_.stop();
    } catch (...) {
        // Even a failing queue shutdown must not leave a thread running in the DLL.
    }
    socket_.cancel();
    thread_.join();
    socket_.releaseWinsock();
}

void BridgeWorker::run() noexcept {
    auto delay = timing_.retryInitial;
    while (!stopping_) {
        bool authenticated = false;
        try {
            authenticated = runAttempt();
        } catch (...) {
            // Fail the connection without logging INI contents, proofs or voice data.
        }
        socket_.close();
        if (authenticated) {
            delay = timing_.retryInitial;
        }
        std::unique_lock<std::mutex> lock(retryMutex_);
        if (retryWake_.wait_for(lock, delay, [this] { return stopping_.load(); })) {
            return;
        }
        delay += (std::min)(delay, timing_.retryMax - delay);
    }
}

bool BridgeWorker::runAttempt() {
    bridge::BridgeSession session(socket_);
    {
        bridge::BridgeConfig config;
        const auto path = iniPath_.empty() ? bridge::defaultConfigPath() : iniPath_;
        if (path.empty() || !config.load(path) || stopping_ ||
            !socket_.connectLoopback(config.port(), Clock::now() + timing_.connectTimeout) ||
            !session.authenticate(config, version_, apiVersion_,
                                  Clock::now() + timing_.handshakeTimeout)) {
            return false;
        }
    }  // No plaintext key is retained by the authenticated session.
    if (!stopping_) {
        source_.requestResync();
        exchangeEvents(session);
    }
    return true;
}

void BridgeWorker::exchangeEvents(bridge::BridgeSession& session) {
    auto idleDeadline = Clock::now() + timing_.idleTimeout;
    auto nextPing = Clock::now() + timing_.heartbeatInterval;
    bool triedSeqGapResync = false;
    std::vector<protocol::Message> messages;
    while (!stopping_ && Clock::now() < idleDeadline && session.poll(messages)) {
        if (!messages.empty()) {
            idleDeadline = Clock::now() + timing_.idleTimeout;
        }
        for (const auto& message : messages) {
            if (const auto* ping = std::get_if<protocol::Ping>(&message)) {
                if (!session.send(protocol::Pong{ping->tsMs}, idleDeadline)) {
                    return;
                }
            } else if (const auto* resync = std::get_if<protocol::ResyncReq>(&message)) {
                if (resync->bridgeSessionId != session.id()) {
                    return;
                }
                if (resync->reason == protocol::ResyncReason::SeqGap) {
                    // v1 has no peer sequence cursor. Try the local next sequence once;
                    // a second rejection requires a new authenticated sequence space.
                    if (triedSeqGapResync) {
                        return;
                    }
                    triedSeqGapResync = true;
                }
                source_.requestResync();
            } else if (!std::holds_alternative<protocol::Pong>(message)) {
                return;
            }
        }
        messages.clear();

        const auto now = Clock::now();
        if (now >= nextPing) {
            if (!session.send(protocol::Ping{bridge::unixTimeMs()}, idleDeadline)) {
                return;
            }
            nextPing = now + timing_.heartbeatInterval;
        }

        const auto untilTimer = std::chrono::ceil<std::chrono::milliseconds>(
            (std::min)(idleDeadline, nextPing) - Clock::now());
        auto event = source_.waitNext((std::max)(std::chrono::milliseconds::zero(),
                                                (std::min)(kQueueWait, untilTimer)));
        if (event && !stopping_ && !session.sendEvent(std::move(*event), idleDeadline)) {
            return;
        }
    }
}

}  // namespace ts_overlay::worker
