#include "worker/bridge_worker.h"

#include "bridge/bridge_session.h"

#include <algorithm>
#include <limits>
#include <map>
#include <set>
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
    source_.drain();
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
        exchangeEvents(session);
    }
    return source_.healthy();
}

void BridgeWorker::exchangeEvents(bridge::BridgeSession& session) {
    using Kind = state::StateEvent::Kind;
    using bridge::SendResult;
    auto idleDeadline = Clock::now() + timing_.idleTimeout;
    auto nextPing = Clock::now() + timing_.heartbeatInterval;
    std::map<std::uint64_t, bool> announced;
    std::set<std::uint64_t> localRequests;
    bool fullRequested = true;
    bool first = true;
    std::uint64_t nextBatchId = 1;

    const auto control = [&](bridge::Tick deadline) {
        if (stopping_ || !source_.healthy() || Clock::now() >= (std::min)(deadline, idleDeadline)) {
            return false;
        }
        std::vector<protocol::V2Message> messages;
        if (!session.poll(messages)) {
            return false;
        }
        if (!messages.empty()) {
            idleDeadline = Clock::now() + timing_.idleTimeout;
        }
        for (const auto& frame : messages) {
            if (const auto* message = std::get_if<protocol::Message>(&frame)) {
                if (const auto* ping = std::get_if<protocol::Ping>(message)) {
                    if (!session.send(protocol::Pong{ping->tsMs}, (std::min)(deadline, idleDeadline))) {
                        return false;
                    }
                } else if (!std::holds_alternative<protocol::Pong>(*message)) {
                    return false;
                }
            } else {
                const auto* resync = std::get_if<protocol::ScopedResync>(&frame);
                if (!resync || resync->bridgeSessionId != session.id()) {
                    return false;
                }
                if (const auto* local = std::get_if<protocol::ResyncConnection>(&resync->scope)) {
                    if (announced.count(local->connectionId)) {
                        localRequests.insert(local->connectionId);
                    }
                } else {
                    fullRequested = true;
                    localRequests.clear();
                }
            }
        }
        const auto now = Clock::now();
        if (now >= nextPing) {
            if (!session.send(protocol::Ping{bridge::unixTimeMs()}, (std::min)(deadline, idleDeadline))) {
                return false;
            }
            nextPing = now + timing_.heartbeatInterval;
        }
        return true;
    };

    const auto send = [&](state::StateEvent event, std::optional<std::uint64_t> batch,
                          bridge::Tick deadline) {
        const auto id = event.connectionId;
        const auto kind = event.kind;
        const auto bytes = event.deltaBytes;
        SendResult result;
        try {
            result = stopping_ ? SendResult::Failed
                : session.sendEvent(std::move(event), batch, (std::min)(deadline, idleDeadline), control);
        } catch (...) {
            source_.release(bytes);
            throw;
        }
        source_.release(bytes);
        if (result == SendResult::Failed) {
            return false;
        }
        if (kind == Kind::Delta &&
            (result == SendResult::Oversized || result == SendResult::InvalidData)) {
            source_.requestResync(id);
            return true;
        }
        if (kind == Kind::Removed) {
            announced.erase(id);
            localRequests.erase(id);
        } else if (kind == Kind::Snapshot) {
            announced[id] = result == SendResult::Sent;
        }
        return result == SendResult::Sent || result == SendResult::Invalidated;
    };

    while (!stopping_) {
        if (fullRequested) {
            fullRequested = false;
            localRequests.clear();
            const auto ids = source_.connectionIds(first ? session.id().size() : 0);
            first = false;
            if (!ids || nextBatchId == 0) {
                return;
            }
            const auto batch = nextBatchId;
            nextBatchId = batch == (std::numeric_limits<std::uint64_t>::max)() ? 0 : batch + 1;
            const auto deadline = Clock::now() + std::chrono::seconds(30);
            announced.clear();
            for (const auto id : *ids) {
                announced.emplace(id, false);
            }
            if (!control(deadline) || !session.beginBatch(batch, *ids, (std::min)(deadline, idleDeadline))) {
                return;
            }
            std::set<std::uint64_t> completed;
            for (const auto id : *ids) {
                if (auto event = source_.baseline(id)) {
                    if (!control(deadline) || !send(std::move(*event), batch, deadline)) {
                        return;
                    }
                    completed.insert(id);
                }
            }

            // All removals known at this cut precede sync_end. Connections that
            // appeared after sync_begin still have their baseline markers queued.
            for (auto& event : source_.takeRemovals()) {
                if (announced.count(event.connectionId)) {
                    completed.insert(event.connectionId);
                    if (!control(deadline) || !send(std::move(event), batch, deadline)) {
                        return;
                    }
                }
            }
            if (completed.size() != ids->size() || !control(deadline) ||
                !session.endBatch(batch, (std::min)(deadline, idleDeadline))) {
                return;
            }
            continue;
        }

        if (!control((bridge::Tick::max)())) {
            return;
        }
        if (fullRequested) {
            continue;
        }
        for (const auto id : localRequests) {
            source_.requestResync(id);
        }
        localRequests.clear();

        const auto untilTimer = std::chrono::ceil<std::chrono::milliseconds>(
            (std::min)(idleDeadline, nextPing) - Clock::now());
        auto event = source_.waitNext((std::max)(std::chrono::milliseconds::zero(),
                                                (std::min)(kQueueWait, untilTimer)));
        if (!event) {
            continue;
        }
        const auto known = announced.find(event->connectionId);
        if ((event->kind == Kind::Removed && known == announced.end()) ||
            ((event->kind == Kind::Delta || event->kind == Kind::Hints) &&
             (known == announced.end() || !known->second))) {
            source_.release(event->deltaBytes);
            if (event->kind == Kind::Delta && known != announced.end()) {
                // A later cache change can bring a resource-limited baseline
                // back below the limit. Keep recovery on this connection's turn.
                source_.requestResync(event->connectionId);
            }
            continue;
        }
        if (event->kind != Kind::Removed && !source_.canSend(*event)) {
            source_.release(event->deltaBytes);
            continue;
        }
        if (!send(std::move(*event), {}, idleDeadline)) {
            return;
        }
    }
}

}  // namespace ts_overlay::worker
