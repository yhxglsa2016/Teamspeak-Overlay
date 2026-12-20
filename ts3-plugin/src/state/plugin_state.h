#pragma once

#include "queue/event_queue.h"
#include "sdk/ts3_sdk.h"

#include <chrono>
#include <cstddef>
#include <cstdint>
#include <functional>
#include <mutex>
#include <optional>
#include <map>

namespace ts_overlay::state {

using ClockFn = std::function<std::uint64_t()>;

// An optional synchronous observer. It must not call back into PluginState.
using EventHandler = std::function<void(const StateEvent&)>;

class PluginState {
public:
    explicit PluginState(sdk::SdkClient& sdk, ClockFn clock = {}, EventHandler eventHandler = {},
                         std::size_t deltaCapacity = queue::kDeltaCapacity);

    void setClock(ClockFn clock);
    void setEventHandler(EventHandler eventHandler);

    template <typename Callback>
    void runHostCallback(Callback&& callback) {
        HostCall lease(*this);
        if (lease) {
            callback(*this);
        }
    }

    void initialize();
    void shutdown();
    void drainHostCalls();
    std::optional<std::vector<std::uint64_t>> connectionIds(std::size_t newSessionLength = 0);
    std::vector<StateEvent> takeRemovals();
    std::optional<StateEvent> baseline(std::uint64_t id);
    bool healthy();
    bool canSend(const StateEvent& event);
    void requestResync(std::uint64_t id = 0);
    void release(std::size_t bytes) { queue_.release(bytes); }
    std::optional<StateEvent> tryNextEvent();
    std::optional<StateEvent> waitNextEvent(std::chrono::milliseconds timeout);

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
    void onAvatarUpdated(std::uint64_t handler, std::uint32_t clientId, const char* path);
    void onUpdateClient(std::uint64_t handler, std::uint32_t clientId);
    void onClientSelfVariableUpdate(std::uint64_t handler, int flag, const char* oldValue,
                                    const char* newValue);

    protocol::SnapshotPayload snapshot() const;
    bool isReady() const;
    std::uint64_t currentHandler() const;
    std::uint64_t voiceSessionId() const;
    std::uint64_t revision() const;

private:
    struct Cache {
        protocol::SnapshotPayload snapshot;
        // Local change detector only. Flags never enter the Bridge payload.
        std::map<std::uint32_t, std::string> avatarFlags;
        protocol::MicEvidence mic = protocol::MicEvidence::None;
        bool outgoingWhisper = false;
        protocol::InvalidationReason reason = protocol::InvalidationReason::CaptureFailed;
    };

    struct Connection {
        std::uint64_t id = 0;
        std::uint64_t voice = 1;
        std::uint64_t revision = 0;
        std::uint64_t captureVersion = 0;
        bool dirty = true;
        bool capturing = false;
        std::uint64_t expectedChannel = 0;
        std::uint64_t selfClient = 0;
        std::shared_ptr<const Cache> cache;

        bool matches(const Connection* expected) const {
            return !expected || (id == expected->id && voice == expected->voice);
        }
    };

    class HostCall {
    public:
        explicit HostCall(PluginState& state);
        ~HostCall();
        explicit operator bool() const noexcept { return acquired_; }

    private:
        PluginState& state_;
        bool acquired_ = false;
    };

    using Edit = std::function<std::optional<protocol::DeltaPayload>(Cache&, std::uint64_t)>;

    std::uint64_t nowMs() const;
    void enumerate();
    bool addConnection(std::uint64_t handler, std::shared_ptr<const Cache> initial,
                       queue::RetiredEvents& dropped);
    void notify(const StateEvent& event);
    void mark(std::uint64_t id, StateEvent::Kind kind, queue::RetiredEvents& dropped);
    StateEvent makeEvent(std::uint64_t handler, const Connection& connection,
                         StateEvent::Kind kind) const;
    StateEvent prepareBaseline(std::uint64_t handler, Connection& connection,
                               queue::RetiredEvents& dropped);
    void rebuildSnapshot(std::uint64_t handler, std::uint64_t newChannel = 0,
                         std::uint64_t channelFilter = 0, const Connection* expected = nullptr);
    void removeConnection(std::uint64_t handler, const Connection* expected);
    Cache captureSnapshot(std::uint64_t handler, const Cache* previous);
    void edit(std::uint64_t handler, const Edit& change, const Connection* expected = nullptr);
    void editReady(std::uint64_t handler, const Connection& before, const Edit& change);
    void handleClientMove(std::uint64_t handler, std::uint32_t clientId,
                          std::uint64_t oldChannelId, std::uint64_t newChannelId,
                          const char* reason);
    static protocol::SnapshotMember* findMember(Cache& cache, std::uint32_t clientId);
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
    // State changes and queue publication have the same order. The queue never acquires this lock.
    mutable std::mutex stateMutex_;
    queue::EventQueue queue_;

    std::map<std::uint64_t, Connection> connections_;
    std::condition_variable hostDrained_;
    std::uint64_t lastConnectionId_ = 0;
    std::uint64_t topologyVersion_ = 0;
    std::uint64_t currentHandler_ = 0;
    std::size_t hostCalls_ = 0;
    bool enumerated_ = false;
    bool active_ = false;
};

}  // namespace ts_overlay::state
