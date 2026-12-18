#pragma once

#include "state/state_event.h"

#include <chrono>
#include <condition_variable>
#include <cstddef>
#include <cstdint>
#include <mutex>
#include <optional>
#include <variant>
#include <vector>

namespace ts_overlay::queue {

inline constexpr std::size_t kDeltaCapacity = 256;

struct ResyncNeeded {};
using QueueRead = std::variant<std::monostate, state::StateEvent, ResyncNeeded>;

class EventQueue {
public:
    explicit EventQueue(std::size_t capacity = kDeltaCapacity);

    void push(state::StateEvent event);
    void requestResync();
    QueueRead tryPop(std::optional<std::uint64_t> generation = {});
    // A reset or stop interrupts existing waits even if new work arrives immediately.
    std::optional<std::uint64_t> waitForWork(std::chrono::milliseconds timeout);
    void stop();
    void reset();

private:
    void clearDeltas();
    void reset(bool stopped);

    std::mutex mutex_;
    std::condition_variable ready_;
    std::vector<std::optional<state::StateEvent>> deltas_;
    std::optional<state::StateEvent> snapshot_;
    std::size_t head_ = 0;
    std::size_t size_ = 0;
    std::uint64_t voiceSessionId_ = 0;
    std::uint64_t generation_ = 0;
    bool needsResync_ = false;
    bool stopped_ = true;
};

}  // namespace ts_overlay::queue
