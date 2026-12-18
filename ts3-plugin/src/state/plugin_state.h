#pragma once

#include "protocol/messages.h"
#include "sdk/ts3_sdk.h"

#include <cstdint>
#include <functional>
#include <optional>
#include <vector>

namespace ts_overlay::state {

using ClockFn = std::function<std::uint64_t()>;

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

using EventHandler = std::function<void(const StateEvent&)>;

class PluginState {
public:
    explicit PluginState(sdk::SdkClient& sdk, ClockFn clock = {}, EventHandler eventHandler = {});

    void setClock(ClockFn clock);
    void setEventHandler(EventHandler eventHandler);

    void initialize();
    void shutdown();

    void onCurrentServerConnectionChanged(std::uint64_t handler);
    void onConnectStatusChange(std::uint64_t handler, int newStatus, unsigned int errorNumber);
    void onServerStop(std::uint64_t handler, const char* shutdownMessage);
    void onTalkStatusChange(std::uint64_t handler, int status, int isReceivedWhisper,
                            std::uint32_t clientId);

    void onClientMove(std::uint64_t handler, std::uint32_t clientId, std::uint64_t oldChannelId,
                      std::uint64_t newChannelId, int visibility, const char* moveMessage);
    void onClientMoveMoved(std::uint64_t handler, std::uint32_t clientId, std::uint64_t oldChannelId,
                           std::uint64_t newChannelId, int visibility, const char* moveMessage);
    void onClientMoveTimeout(std::uint64_t handler, std::uint32_t clientId,
                             std::uint64_t oldChannelId, std::uint64_t newChannelId, int visibility,
                             const char* timeoutMessage);
    void onClientMoveSubscription(std::uint64_t handler, std::uint32_t clientId,
                                  std::uint64_t oldChannelId, std::uint64_t newChannelId,
                                  int visibility);
    void onClientKickFromChannel(std::uint64_t handler, std::uint32_t clientId,
                                 std::uint64_t oldChannelId, std::uint64_t newChannelId,
                                 int visibility, const char* kickMessage);
    void onClientKickFromServer(std::uint64_t handler, std::uint32_t clientId,
                                std::uint64_t oldChannelId, std::uint64_t newChannelId,
                                int visibility, const char* kickMessage);
    void onClientBanFromServer(std::uint64_t handler, std::uint32_t clientId,
                               std::uint64_t oldChannelId, std::uint64_t newChannelId,
                               int visibility);

    void onChannelSubscribe(std::uint64_t handler, std::uint64_t channelId);
    void onChannelSubscribeFinished(std::uint64_t handler);
    void onChannelUnsubscribe(std::uint64_t handler, std::uint64_t channelId);
    void onUpdateChannel(std::uint64_t handler, std::uint64_t channelId);
    void onUpdateChannelEdited(std::uint64_t handler, std::uint64_t channelId);
    void onUpdateClient(std::uint64_t handler, std::uint32_t clientId);
    void onClientSelfVariableUpdate(std::uint64_t handler, int flag, const char* oldValue,
                                    const char* newValue);

    const protocol::SnapshotPayload& snapshot() const noexcept { return snapshot_; }
    bool isReady() const noexcept { return snapshot_.syncState == protocol::SyncState::Ready; }
    std::uint64_t currentHandler() const noexcept { return currentHandler_; }
    std::uint64_t voiceSessionId() const noexcept { return voiceSessionId_; }
    std::uint64_t revision() const noexcept { return revision_; }

private:
    std::uint64_t nowMs() const;
    bool isCurrent(std::uint64_t handler) const noexcept;
    void bumpVoiceSession() noexcept;
    void publishSnapshot(protocol::SnapshotPayload snapshot);
    void publishInvalidated(std::uint64_t connectionId, std::uint64_t now);
    void publishDelta(protocol::DeltaPayload delta);
    void rebuildSnapshot(bool preserveExisting);

    void handleClientMove(std::uint64_t handler, std::uint32_t clientId, std::uint64_t oldChannelId,
                          std::uint64_t newChannelId, const char* reason);
    void addMember(std::uint32_t clientId);
    void removeMember(std::uint32_t clientId, const char* reason);
    protocol::SnapshotMember* findMember(std::uint32_t clientId);
    const protocol::SnapshotMember* findMember(std::uint32_t clientId) const;
    static protocol::SnapshotMember makeMember(std::uint32_t clientId,
                                               const sdk::ClientAttributes& attributes,
                                               std::uint64_t now);
    static protocol::TalkStatus talkStatusFromAttributes(const sdk::ClientAttributes& attributes,
                                                         protocol::TalkStatus fallback);
    static protocol::TalkStatus mapTalkStatus(int status, int isReceivedWhisper);
    static bool applyTalkTransition(protocol::SnapshotMember& member, protocol::TalkStatus newStatus,
                                    std::uint64_t now, protocol::MemberPatch& patch);

    sdk::SdkClient& sdk_;
    ClockFn clock_;
    EventHandler eventHandler_;

    std::uint64_t revision_ = 0;
    std::uint64_t voiceSessionId_ = 1;
    std::uint64_t currentHandler_ = 0;
    bool initialized_ = false;
    protocol::SnapshotPayload snapshot_;
};

}  // namespace ts_overlay::state
