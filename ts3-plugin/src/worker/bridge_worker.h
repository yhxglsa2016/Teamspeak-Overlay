#pragma once

#include "bridge/tcp_socket.h"
#include "state/state_event.h"

#include <atomic>
#include <condition_variable>
#include <filesystem>
#include <functional>
#include <thread>

namespace ts_overlay::bridge {
class BridgeSession;
}

namespace ts_overlay::worker {

// Implementations may read or wake the value queue and its cached snapshot.
struct EventSource {
    std::function<std::optional<state::StateEvent>(std::chrono::milliseconds)> waitNext;
    std::function<std::optional<std::vector<std::uint64_t>>(std::size_t)> connectionIds;
    std::function<std::vector<state::StateEvent>()> takeRemovals;
    std::function<std::optional<state::StateEvent>(std::uint64_t)> baseline;
    std::function<void(std::uint64_t)> requestResync;
    std::function<void(std::size_t)> release;
    std::function<bool()> healthy;
    std::function<bool(const state::StateEvent&)> canSend;
    std::function<void()> stop;
    std::function<void()> drain;
};

struct WorkerTiming {
    std::chrono::milliseconds connectTimeout{5000};
    std::chrono::milliseconds handshakeTimeout{5000};
    std::chrono::milliseconds heartbeatInterval{5000};
    std::chrono::milliseconds idleTimeout{15000};
    std::chrono::milliseconds retryInitial{250};
    std::chrono::milliseconds retryMax{5000};
};

class BridgeWorker {
public:
    BridgeWorker(EventSource source, std::string version, std::uint32_t apiVersion,
                 std::filesystem::path iniPath = {}, WorkerTiming timing = {});
    ~BridgeWorker();
    BridgeWorker(const BridgeWorker&) = delete;
    BridgeWorker& operator=(const BridgeWorker&) = delete;

    // The lifecycle owner serializes start and stop; only run() consumes events.
    bool start();
    void stop();

private:
    void run() noexcept;
    bool runAttempt();
    void exchangeEvents(bridge::BridgeSession& session);

    const EventSource source_;
    const std::string version_;
    const std::uint32_t apiVersion_;
    const std::filesystem::path iniPath_;
    const WorkerTiming timing_;

    std::atomic<bool> stopping_{true};
    std::mutex retryMutex_;
    std::condition_variable retryWake_;
    bridge::TcpSocket socket_;
    std::thread thread_;
};

}  // namespace ts_overlay::worker
