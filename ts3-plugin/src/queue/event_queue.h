#pragma once

#include "state/state_event.h"

#include <chrono>
#include <condition_variable>
#include <list>
#include <map>
#include <mutex>

namespace ts_overlay::queue {

inline constexpr std::size_t kDeltaCapacity = 256;
inline constexpr std::size_t kDeltaBytes = 1024 * 1024;
inline constexpr std::size_t kConnectionCapacity = 64;
inline constexpr std::size_t kRemovalCapacity = 1024;

using RetiredEvents = std::list<state::StateEvent>;

class EventQueue {
public:
    explicit EventQueue(std::size_t capacity = kDeltaCapacity);

    void push(state::StateEvent event);
    void push(state::StateEvent event, RetiredEvents& retired);
    void rebase(std::uint64_t id, RetiredEvents& retired);
    std::vector<state::StateEvent> takeRemovals();
    std::optional<state::StateEvent> tryPop();
    void release(std::size_t deltaBytes);
    void waitForWork(std::chrono::milliseconds timeout);
    bool healthy();
    bool baselinePending(std::uint64_t id);
    void beginTransport(std::size_t sessionLength, RetiredEvents& retired);
    void stop();
    void stop(RetiredEvents& retired);
    void reset();

private:
    struct Lane {
        RetiredEvents deltas;
        std::size_t bytes = 0;
        bool baseline = false;
        bool hints = false;
        bool preferHints = false;
    };

    void discard(Lane& lane, RetiredEvents& retired);
    void clear(bool stopped, RetiredEvents& retired);

    std::mutex mutex_;
    std::condition_variable ready_;
    std::map<std::uint64_t, Lane> lanes_;
    std::vector<state::StateEvent> removals_;
    const std::size_t capacity_;
    std::size_t sessionLength_ = 0;
    std::size_t count_ = 0;
    std::size_t bytes_ = 0;
    std::uint64_t cursor_ = 0;
    std::uint64_t generation_ = 0;
    bool removalOverflow_ = false;
    bool stopped_ = true;
};

}  // namespace ts_overlay::queue
