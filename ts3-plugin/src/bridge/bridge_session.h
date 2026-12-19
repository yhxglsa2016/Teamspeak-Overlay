#pragma once

#include "bridge/bridge_config.h"
#include "bridge/tcp_socket.h"
#include "protocol/stream.h"
#include "state/state_event.h"

#include <functional>

namespace ts_overlay::bridge {

std::uint64_t unixTimeMs();

enum class SendResult { Sent, Invalidated, Oversized, InvalidData, Failed };

class BridgeSession {
public:
    explicit BridgeSession(TcpSocket& socket) : socket_(socket) {}

    bool authenticate(const BridgeConfig& config, std::string_view version,
                      std::uint32_t apiVersion, Tick deadline);
    bool poll(std::vector<protocol::V2Message>& messages);
    bool send(const protocol::Message& message, Tick deadline);
    bool beginBatch(std::uint64_t batch, const std::vector<std::uint64_t>& ids, Tick deadline);
    bool endBatch(std::uint64_t batch, Tick deadline);

    // Called between parts of the same snapshot. Only control traffic may run here.
    using BetweenChunks = std::function<bool(Tick)>;
    SendResult sendEvent(state::StateEvent event, std::optional<std::uint64_t> batch,
                         Tick deadline, const BetweenChunks& betweenChunks);
    const std::string& id() const noexcept { return sessionId_; }

private:
    bool receiveOnce(std::vector<protocol::V2Message>& messages);
    std::optional<protocol::V2Message> receive(Tick deadline);
    bool sendFrame(const protocol::V2Message& message, Tick deadline);
    SendResult writeDataLine(std::string_view line, Tick deadline);
    SendResult sendData(protocol::BridgeFrame message, Tick deadline);
    SendResult sendSnapshot(protocol::ConnectionHeader& header, const state::StateEvent& event,
                      Tick deadline, const BetweenChunks& betweenChunks);
    bool sendHints(protocol::ConnectionHeader& header, const state::StateEvent& event, Tick deadline);

    TcpSocket& socket_;
    protocol::FrameDecoder decoder_;
    std::vector<protocol::V2Message> pending_;
    std::string sessionId_;
    std::uint64_t nextSeq_ = 1;
};

}  // namespace ts_overlay::bridge
