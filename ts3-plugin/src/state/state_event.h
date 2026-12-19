#pragma once

#include "protocol/messages.h"

#include <memory>

namespace ts_overlay::state {

struct StateEvent {
    enum class Kind { Snapshot, Delta, Removed, Hints };

    Kind kind = Kind::Snapshot;
    std::uint64_t voiceSessionId = 0;
    std::shared_ptr<const protocol::SnapshotPayload> snapshot;
    std::optional<protocol::DeltaPayload> delta;
    std::uint64_t connectionId = 0;
    std::uint64_t revision = 0;
    protocol::InvalidationReason reason = protocol::InvalidationReason::CaptureFailed;
    protocol::MicEvidence mic = protocol::MicEvidence::None;
    bool current = false;
    std::optional<protocol::DeltaTextSizes> textSizes;
    std::size_t deltaBytes = 0;
};

}  // namespace ts_overlay::state
