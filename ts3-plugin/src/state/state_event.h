#pragma once

#include "protocol/messages.h"

#include <cstdint>
#include <optional>

namespace ts_overlay::state {

struct StateEvent {
    enum class Kind {
        Snapshot,
        Delta,
    };

    Kind kind = Kind::Snapshot;
    std::uint64_t voiceSessionId = 0;
    std::optional<protocol::SnapshotPayload> snapshot;
    std::optional<protocol::DeltaPayload> delta;
};

}  // namespace ts_overlay::state
