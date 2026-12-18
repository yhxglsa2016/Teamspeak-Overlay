#pragma once

#include "bridge/bridge_config.h"
#include "bridge/tcp_socket.h"
#include "protocol/stream.h"
#include "state/state_event.h"

namespace ts_overlay::bridge {

std::uint64_t unixTimeMs();

class BridgeSession {
public:
    explicit BridgeSession(TcpSocket& socket) : socket_(socket) {}

    bool authenticate(const BridgeConfig& config, std::string_view version,
                      std::uint32_t apiVersion, Tick deadline);
    bool poll(std::vector<protocol::Message>& messages);
    bool send(const protocol::Message& message, Tick deadline);
    bool sendEvent(state::StateEvent event, Tick deadline);
    const std::string& id() const noexcept { return sessionId_; }

private:
    bool receiveOnce(std::vector<protocol::Message>& messages);
    std::optional<protocol::Message> receive(Tick deadline);
    bool sendFrame(std::string frame, Tick deadline);
    bool sendData(std::string frame, Tick deadline);
    bool sendSnapshot(protocol::SnapshotFrame snapshot, Tick deadline);

    TcpSocket& socket_;
    protocol::FrameDecoder decoder_;
    std::vector<protocol::Message> pending_;
    std::string sessionId_;
    std::uint64_t nextSeq_ = 1;
};

}  // namespace ts_overlay::bridge
