#include "queue/event_queue.h"

#include <stdexcept>
#include <utility>

namespace ts_overlay::queue {

namespace {

template <typename T>
void mergeField(std::optional<T>& previous, std::optional<T>& next) {
    if (next.has_value()) {
        previous = std::move(next);
    }
}

void mergePatch(protocol::MemberPatch& previous, protocol::MemberPatch& next) {
    mergeField(previous.nickname, next.nickname);
    mergeField(previous.talkStatus, next.talkStatus);
    mergeField(previous.inputMuted, next.inputMuted);
    mergeField(previous.outputMuted, next.outputMuted);
    mergeField(previous.inputHardwareDisabled, next.inputHardwareDisabled);
    mergeField(previous.away, next.away);
    mergeField(previous.isRecording, next.isRecording);
    mergeField(previous.prioritySpeaker, next.prioritySpeaker);
    mergeField(previous.talkStartedAtMs, next.talkStartedAtMs);
    mergeField(previous.lastTalkEndedAtMs, next.lastTalkEndedAtMs);
}

bool mergeDelta(protocol::DeltaPayload& previous, protocol::DeltaPayload& next) {
    if (previous.clientId != next.clientId || previous.kind != next.kind ||
        (next.kind != protocol::DeltaKind::Talk &&
         next.kind != protocol::DeltaKind::MemberUpdate)) {
        return false;
    }
    previous.timestampMs = next.timestampMs;
    previous.talkStatus = next.talkStatus;
    if (next.properties) {
        if (previous.properties) {
            mergePatch(*previous.properties, *next.properties);
        } else {
            previous.properties = std::move(next.properties);
        }
    }
    return true;
}

}  // namespace

EventQueue::EventQueue(std::size_t capacity) : deltas_(capacity) {
    if (capacity == 0) {
        throw std::invalid_argument("Delta queue capacity must be positive");
    }
}

void EventQueue::push(state::StateEvent event) {
    // Release a displaced snapshot's member storage after unlocking.
    std::optional<state::StateEvent> retiredSnapshot;
    {
        std::lock_guard<std::mutex> lock(mutex_);
        if (stopped_) {
            return;
        }
        if (event.kind == state::StateEvent::Kind::Snapshot) {
            voiceSessionId_ = event.voiceSessionId;
            clearDeltas();
            retiredSnapshot.swap(snapshot_);
            if (!needsResync_) {
                snapshot_ = std::move(event);
            }
        } else {
            if (needsResync_ || event.voiceSessionId != voiceSessionId_) {
                return;
            }
            if (size_ != 0) {
                const std::size_t tail = (head_ + size_ - 1) % deltas_.size();
                if (mergeDelta(*deltas_[tail]->delta, *event.delta)) {
                    return;
                }
            }
            if (size_ == deltas_.size()) {
                clearDeltas();
                retiredSnapshot.swap(snapshot_);
                needsResync_ = true;
            } else {
                deltas_[(head_ + size_) % deltas_.size()] = std::move(event);
                ++size_;
            }
        }
    }
    ready_.notify_one();
}

void EventQueue::requestResync() {
    std::optional<state::StateEvent> retiredSnapshot;
    {
        std::lock_guard<std::mutex> lock(mutex_);
        if (stopped_) {
            return;
        }
        clearDeltas();
        retiredSnapshot.swap(snapshot_);
        needsResync_ = true;
    }
    ready_.notify_one();
}

QueueRead EventQueue::tryPop(std::optional<std::uint64_t> generation) {
    std::lock_guard<std::mutex> lock(mutex_);
    if (stopped_ || (generation && *generation != generation_)) {
        return std::monostate{};
    }
    if (needsResync_) {
        needsResync_ = false;
        return ResyncNeeded{};
    }
    if (snapshot_) {
        auto event = std::move(*snapshot_);
        snapshot_.reset();
        return QueueRead{std::move(event)};
    }
    if (size_ == 0) {
        return std::monostate{};
    }
    auto event = std::move(*deltas_[head_]);
    deltas_[head_].reset();
    head_ = (head_ + 1) % deltas_.size();
    --size_;
    return QueueRead{std::move(event)};
}

std::optional<std::uint64_t> EventQueue::waitForWork(std::chrono::milliseconds timeout) {
    std::unique_lock<std::mutex> lock(mutex_);
    const auto generation = generation_;
    const bool woke = ready_.wait_for(lock, timeout, [&] {
        return stopped_ || generation_ != generation || needsResync_ || snapshot_ || size_ != 0;
    });
    if (!woke || stopped_ || generation_ != generation) {
        return std::nullopt;
    }
    return generation;
}

void EventQueue::clearDeltas() {
    while (size_ != 0) {
        deltas_[head_].reset();
        head_ = (head_ + 1) % deltas_.size();
        --size_;
    }
    head_ = 0;
}

void EventQueue::reset(bool stopped) {
    std::optional<state::StateEvent> retiredSnapshot;
    {
        std::lock_guard<std::mutex> lock(mutex_);
        clearDeltas();
        retiredSnapshot.swap(snapshot_);
        voiceSessionId_ = 0;
        needsResync_ = false;
        stopped_ = stopped;
        ++generation_;
    }
    ready_.notify_all();
}

void EventQueue::stop() {
    reset(true);
}

void EventQueue::reset() {
    reset(false);
}

}  // namespace ts_overlay::queue
