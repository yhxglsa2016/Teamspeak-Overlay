#include "queue/event_queue.h"

#include <algorithm>
#include <stdexcept>
#include <utility>

namespace ts_overlay::queue {

namespace {

template <typename T>
void mergeField(std::optional<T>& previous, std::optional<T>& next) {
    if (next.has_value()) {
        previous.swap(next);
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
    mergeField(previous.avatarCacheHint, next.avatarCacheHint);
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

EventQueue::EventQueue(std::size_t capacity) : capacity_(capacity) {
    if (capacity == 0 || capacity > kDeltaCapacity) {
        throw std::invalid_argument("Invalid delta queue capacity");
    }
}

void EventQueue::discard(Lane& lane, RetiredEvents& retired) {
    count_ -= lane.deltas.size();
    bytes_ -= lane.bytes;
    retired.splice(retired.end(), lane.deltas);
    lane.bytes = 0;
}

void EventQueue::push(state::StateEvent event) {
    RetiredEvents retired;
    push(std::move(event), retired);
}

void EventQueue::push(state::StateEvent event, RetiredEvents& retired) {
    if (event.delta && !event.textSizes) {
        event.textSizes = protocol::measureDeltaText(*event.delta);
    }
    std::lock_guard<std::mutex> lock(mutex_);
    if (stopped_) {
        return;
    }

    const auto id = event.connectionId;
    using Kind = state::StateEvent::Kind;
    if (event.kind == Kind::Removed) {
        const auto old = lanes_.find(id);
        if (old != lanes_.end()) {
            discard(old->second, retired);
            lanes_.erase(old);
        }
        if (removals_.size() == kRemovalCapacity) {
            removalOverflow_ = true;
        } else {
            removals_.push_back(std::move(event));
        }
    } else {
        auto& lane = lanes_[id];
        if (event.kind == Kind::Snapshot) {
            discard(lane, retired);
            lane.baseline = true;
            lane.hints = false;
        } else if (event.kind == Kind::Hints) {
            lane.hints = !lane.baseline;
        } else if (event.delta && !lane.baseline) {
            if (!lane.deltas.empty()) {
                auto& tail = lane.deltas.back();
                const bool replacesAvatar = event.delta->properties &&
                                            event.delta->properties->avatarCacheHint.has_value();
                if (tail.voiceSessionId == event.voiceSessionId &&
                    tail.revision == event.revision && mergeDelta(*tail.delta, *event.delta)) {
                    if (event.textSizes->patchNickname == 0) {
                        event.textSizes->patchNickname = tail.textSizes->patchNickname;
                    }
                    if (!replacesAvatar) {
                        event.textSizes->patchAvatar = tail.textSizes->patchAvatar;
                    }
                    event.textSizes->memberAvatar = tail.textSizes->memberAvatar;
                    event.textSizes->memberNickname = tail.textSizes->memberNickname;
                    event.textSizes->reason = tail.textSizes->reason;
                    event.delta.swap(tail.delta);
                    lane.bytes -= tail.deltaBytes;
                    bytes_ -= tail.deltaBytes;
                    retired.splice(retired.end(), lane.deltas, std::prev(lane.deltas.end()));
                    --count_;
                }
            }
            const auto cost = protocol::deltaJsonBytes(sessionLength_ ? sessionLength_ : 64,
                                                       id, event.voiceSessionId,
                                                       event.revision, *event.delta, event.textSizes);
            const auto isolate = [&](Lane& target) {
                discard(target, retired);
                target.baseline = true;
                target.hints = false;
            };
            // The reserved sequence is 20 digits. Borderline frames are checked
            // again with the actual next sequence by the sender.
            if (cost > protocol::kMaxFrameBytes + 19) {
                isolate(lane);
            } else {
                while (count_ == capacity_ || bytes_ + cost > kDeltaBytes) {
                    auto hottest = std::max_element(lanes_.begin(), lanes_.end(),
                        [](const auto& a, const auto& b) { return a.second.bytes < b.second.bytes; });
                    if (hottest == lanes_.end() || hottest->second.bytes == 0) {
                        isolate(lane);
                        break;
                    }
                    isolate(hottest->second);
                }
                if (!lane.baseline) {
                    event.deltaBytes = cost;
                    lane.deltas.push_back(std::move(event));
                    lane.bytes += cost;
                    bytes_ += cost;
                    ++count_;
                    ready_.notify_one();
                    return;
                }
            }
        }
    }
    if (event.delta) {
        retired.push_back(std::move(event));
    }
    ready_.notify_one();
}

// Called at the same state cut that allocates a new baseline revision.
void EventQueue::rebase(std::uint64_t id, RetiredEvents& retired) {
    std::lock_guard<std::mutex> lock(mutex_);
    const auto lane = lanes_.find(id);
    if (lane != lanes_.end()) {
        discard(lane->second, retired);
        lanes_.erase(lane);
    }
}

std::vector<state::StateEvent> EventQueue::takeRemovals() {
    std::lock_guard<std::mutex> lock(mutex_);
    std::vector<state::StateEvent> result;
    result.swap(removals_);
    return result;
}

std::optional<state::StateEvent> EventQueue::tryPop() {
    std::lock_guard<std::mutex> lock(mutex_);
    if (stopped_ || removalOverflow_) {
        return {};
    }
    if (!removals_.empty()) {
        auto event = std::move(removals_.front());
        removals_.erase(removals_.begin());
        return event;
    }
    if (lanes_.empty()) {
        return {};
    }
    auto next = lanes_.upper_bound(cursor_);
    if (next == lanes_.end()) {
        next = lanes_.begin();
    }
    cursor_ = next->first;
    auto& lane = next->second;
    state::StateEvent event;
    event.connectionId = cursor_;
    if (lane.baseline) {
        lane.baseline = false;
    } else if (!lane.deltas.empty() && (!lane.hints || !lane.preferHints)) {
        lane.preferHints = true;
        event = std::move(lane.deltas.front());
        lane.bytes -= event.deltaBytes;
        lane.deltas.pop_front();
        // Keep the popped delta charged until the sender releases its copy.
    } else {
        event.kind = state::StateEvent::Kind::Hints;
        lane.hints = false;
        lane.preferHints = false;
    }
    if (!lane.baseline && !lane.hints && lane.deltas.empty()) {
        lanes_.erase(next);
    }
    return event;
}

void EventQueue::release(std::size_t deltaBytes) {
    if (deltaBytes == 0) {
        return;
    }
    std::lock_guard<std::mutex> lock(mutex_);
    --count_;
    bytes_ -= deltaBytes;
}

void EventQueue::waitForWork(std::chrono::milliseconds timeout) {
    std::unique_lock<std::mutex> lock(mutex_);
    const auto generation = generation_;
    ready_.wait_for(lock, timeout, [&] {
        return stopped_ || generation_ != generation || removalOverflow_ ||
               !removals_.empty() || !lanes_.empty();
    });
}

bool EventQueue::healthy() {
    std::lock_guard<std::mutex> lock(mutex_);
    return !stopped_ && !removalOverflow_;
}

bool EventQueue::baselinePending(std::uint64_t id) {
    std::lock_guard<std::mutex> lock(mutex_);
    const auto it = lanes_.find(id);
    return it != lanes_.end() && it->second.baseline;
}

void EventQueue::beginTransport(std::size_t sessionLength, RetiredEvents& retired) {
    std::lock_guard<std::mutex> lock(mutex_);
    for (auto& entry : lanes_) {
        discard(entry.second, retired);
    }
    lanes_.clear();
    removals_.clear();
    removalOverflow_ = false;
    sessionLength_ = sessionLength;
}

void EventQueue::clear(bool stopped, RetiredEvents& retired) {
    {
        std::lock_guard<std::mutex> lock(mutex_);
        for (auto& entry : lanes_) {
            discard(entry.second, retired);
        }
        lanes_.clear();
        removals_.clear();
        removalOverflow_ = false;
        sessionLength_ = 0;
        stopped_ = stopped;
        ++generation_;
    }
    ready_.notify_all();
}

void EventQueue::stop() {
    RetiredEvents retired;
    stop(retired);
}

void EventQueue::stop(RetiredEvents& retired) { clear(true, retired); }

void EventQueue::reset() {
    RetiredEvents retired;
    clear(false, retired);
}

}  // namespace ts_overlay::queue
