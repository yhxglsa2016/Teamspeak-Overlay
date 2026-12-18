#include "state/plugin_state.h"

#include <algorithm>
#include <charconv>
#include <chrono>
#include <string>
#include <string_view>
#include <utility>

namespace ts_overlay::state {

namespace {

std::uint64_t systemNowMs() {
    const auto now = std::chrono::system_clock::now().time_since_epoch();
    const auto ms = std::chrono::duration_cast<std::chrono::milliseconds>(now).count();
    if (ms <= 0) {
        return 0;
    }
    return static_cast<std::uint64_t>(ms);
}

bool parseInteger(const char* text, long long& value) {
    if (text == nullptr) {
        return false;
    }
    const std::string_view view(text);
    if (view.empty()) {
        return false;
    }
    long long parsed = 0;
    const auto result = std::from_chars(view.data(), view.data() + view.size(), parsed);
    if (result.ec != std::errc() || result.ptr != view.data() + view.size()) {
        return false;
    }
    value = parsed;
    return true;
}

}  // namespace

PluginState::PluginState(sdk::SdkClient& sdk, ClockFn clock, EventHandler eventHandler,
                         std::size_t deltaCapacity)
    : sdk_(sdk), clock_(std::move(clock)), eventHandler_(std::move(eventHandler)),
      queue_(deltaCapacity) {
    snapshot_.syncState = protocol::SyncState::Invalidated;
    if (!clock_) {
        clock_ = systemNowMs;
    }
}

void PluginState::setClock(ClockFn clock) {
    std::lock_guard<std::mutex> lock(stateMutex_);
    clock_ = clock ? std::move(clock) : ClockFn(systemNowMs);
}

void PluginState::setEventHandler(EventHandler eventHandler) {
    std::lock_guard<std::mutex> lock(stateMutex_);
    eventHandler_ = std::move(eventHandler);
}

protocol::SnapshotPayload PluginState::snapshot() const {
    std::lock_guard<std::mutex> lock(stateMutex_);
    return snapshot_;
}

bool PluginState::isReady() const {
    std::lock_guard<std::mutex> lock(stateMutex_);
    return ready();
}

std::uint64_t PluginState::currentHandler() const {
    std::lock_guard<std::mutex> lock(stateMutex_);
    return currentHandler_;
}

std::uint64_t PluginState::voiceSessionId() const {
    std::lock_guard<std::mutex> lock(stateMutex_);
    return voiceSessionId_;
}

std::uint64_t PluginState::revision() const {
    std::lock_guard<std::mutex> lock(stateMutex_);
    return revision_;
}

void PluginState::requestResync() {
    std::lock_guard<std::mutex> lock(stateMutex_);
    queue_.requestResync();
}

std::optional<StateEvent> PluginState::tryNextEvent() {
    return takeNextEvent(std::nullopt);
}

std::optional<StateEvent> PluginState::waitNextEvent(std::chrono::milliseconds timeout) {
    if (const auto generation = queue_.waitForWork(timeout)) {
        return takeNextEvent(generation);
    }
    return std::nullopt;
}

std::optional<StateEvent> PluginState::takeNextEvent(std::optional<std::uint64_t> generation) {
    std::lock_guard<std::mutex> lock(stateMutex_);
    auto next = queue_.tryPop(generation);
    if (auto* event = std::get_if<StateEvent>(&next)) {
        return std::move(*event);
    }
    if (std::holds_alternative<queue::ResyncNeeded>(next)) {
        try {
            auto event = snapshotEvent();
            snapshot_.revision = ++revision_;
            event.snapshot->revision = revision_;
            return event;
        } catch (...) {
            queue_.requestResync();
            throw;
        }
    }
    return std::nullopt;
}

std::uint64_t PluginState::nowMs() const {
    return clock_ ? clock_() : 0;
}

bool PluginState::ready() const noexcept {
    return snapshot_.syncState == protocol::SyncState::Ready;
}

bool PluginState::isCurrent(std::uint64_t handler) const noexcept {
    return handler != 0 && handler == currentHandler_;
}

void PluginState::bumpVoiceSession() noexcept {
    ++voiceSessionId_;
    if (voiceSessionId_ == 0) {
        voiceSessionId_ = 1;
    }
}

StateEvent PluginState::snapshotEvent() const {
    StateEvent event;
    event.kind = StateEvent::Kind::Snapshot;
    event.voiceSessionId = voiceSessionId_;
    event.snapshot = snapshot_;
    return event;
}

void PluginState::publishSnapshot(protocol::SnapshotPayload snapshot) {
    snapshot.revision = ++revision_;
    snapshot_ = std::move(snapshot);
    publishEvent(snapshotEvent());
}

void PluginState::publishEvent(StateEvent event) {
    if (eventHandler_) {
        queue_.push(event);
        eventHandler_(event);
    } else {
        queue_.push(std::move(event));
    }
}

void PluginState::publishInvalidated(std::uint64_t connectionId, std::uint64_t now) {
    protocol::SnapshotPayload snapshot;
    snapshot.connectionId = connectionId;
    snapshot.selfClientId = 0;
    snapshot.syncState = protocol::SyncState::Invalidated;
    snapshot.serverName = std::nullopt;
    snapshot.channelId = 0;
    snapshot.channelName = std::nullopt;
    snapshot.updatedAtMs = now;
    snapshot.members.clear();
    publishSnapshot(std::move(snapshot));
}

void PluginState::publishDelta(protocol::DeltaPayload delta) {
    StateEvent event;
    event.kind = StateEvent::Kind::Delta;
    event.voiceSessionId = voiceSessionId_;
    event.delta = std::move(delta);
    publishEvent(std::move(event));
}

void PluginState::initialize() {
    std::lock_guard<std::mutex> lock(stateMutex_);
    queue_.reset();
    active_ = true;
    if (initialized_) {
        bumpVoiceSession();
    }
    initialized_ = true;
    currentHandler_ = 0;
    snapshot_ = protocol::SnapshotPayload{};
    snapshot_.syncState = protocol::SyncState::Invalidated;

    const auto current = sdk_.currentServerConnectionHandler();
    if (!current || *current == 0) {
        publishInvalidated(0, nowMs());
        return;
    }
    currentHandler_ = *current;
    rebuildSnapshot(false);
}

void PluginState::shutdown() {
    std::lock_guard<std::mutex> lock(stateMutex_);
    queue_.stop();
    active_ = false;
    currentHandler_ = 0;
    snapshot_ = protocol::SnapshotPayload{};
    snapshot_.syncState = protocol::SyncState::Invalidated;
}

protocol::TalkStatus PluginState::mapTalkStatus(int status, int isReceivedWhisper) {
    if (status == STATUS_TALKING) {
        return isReceivedWhisper != 0 ? protocol::TalkStatus::Whispering
                                      : protocol::TalkStatus::Talking;
    }
    return protocol::TalkStatus::Silent;
}

protocol::TalkStatus PluginState::talkStatusFromAttributes(const sdk::ClientAttributes& attributes,
                                                           protocol::TalkStatus fallback) {
    if (attributes.talking) {
        if (!*attributes.talking) {
            return protocol::TalkStatus::Silent;
        }
        if (attributes.whispering.value_or(false)) {
            return protocol::TalkStatus::Whispering;
        }
        return protocol::TalkStatus::Talking;
    }
    if (attributes.whispering && *attributes.whispering) {
        return protocol::TalkStatus::Whispering;
    }
    return fallback;
}

bool PluginState::applyTalkTransition(protocol::SnapshotMember& member,
                                      protocol::TalkStatus newStatus, std::uint64_t now,
                                      protocol::MemberPatch& patch) {
    if (member.talkStatus == newStatus) {
        return false;
    }
    const bool wasActive = member.talkStatus != protocol::TalkStatus::Silent;
    const bool isActive = newStatus != protocol::TalkStatus::Silent;
    if (isActive) {
        if (!wasActive || !member.talkStartedAtMs) {
            member.talkStartedAtMs = now;
        }
    } else {
        if (wasActive) {
            member.lastTalkEndedAtMs = now;
        }
        member.talkStartedAtMs.reset();
    }
    member.talkStatus = newStatus;
    patch.talkStatus = newStatus;
    patch.talkStartedAtMs.emplace(member.talkStartedAtMs);
    patch.lastTalkEndedAtMs.emplace(member.lastTalkEndedAtMs);
    return true;
}

protocol::SnapshotMember PluginState::makeMember(std::uint32_t clientId,
                                                 const sdk::ClientAttributes& attributes,
                                                 std::uint64_t now) {
    protocol::SnapshotMember member;
    member.clientId = static_cast<std::uint64_t>(clientId);
    member.nickname = attributes.nickname.value_or("");
    member.talkStatus = talkStatusFromAttributes(attributes, protocol::TalkStatus::Silent);
    member.inputMuted = attributes.inputMuted.value_or(false);
    member.outputMuted = attributes.outputMuted.value_or(false);
    member.inputHardwareDisabled = attributes.inputHardwareDisabled.value_or(false);
    member.away = attributes.away.value_or(false);
    member.isRecording = attributes.isRecording.value_or(false);
    member.prioritySpeaker = attributes.prioritySpeaker.value_or(false);
    if (member.talkStatus != protocol::TalkStatus::Silent) {
        member.talkStartedAtMs = now;
    }
    return member;
}

protocol::SnapshotMember* PluginState::findMember(std::uint32_t clientId) {
    const auto target = static_cast<std::uint64_t>(clientId);
    for (auto& member : snapshot_.members) {
        if (member.clientId == target) {
            return &member;
        }
    }
    return nullptr;
}

const protocol::SnapshotMember* PluginState::findMember(std::uint32_t clientId) const {
    const auto target = static_cast<std::uint64_t>(clientId);
    for (const auto& member : snapshot_.members) {
        if (member.clientId == target) {
            return &member;
        }
    }
    return nullptr;
}

void PluginState::rebuildSnapshot(bool preserveExisting) {
    protocol::SnapshotPayload payload;
    try {
        payload = captureSnapshot(preserveExisting);
    } catch (...) {
        publishInvalidated(currentHandler_, snapshot_.updatedAtMs);
        throw;
    }
    if (preserveExisting && !ready() && payload.syncState != protocol::SyncState::Ready) {
        return;
    }
    publishSnapshot(std::move(payload));
}

protocol::SnapshotPayload PluginState::captureSnapshot(bool preserveExisting) {
    const std::uint64_t now = nowMs();
    protocol::SnapshotPayload payload;
    payload.connectionId = currentHandler_;
    payload.updatedAtMs = now;
    if (currentHandler_ == 0) {
        return payload;
    }
    const auto status = sdk_.connectionStatus(currentHandler_);
    if (!status || *status != STATUS_CONNECTION_ESTABLISHED) {
        return payload;
    }
    const auto selfId = sdk_.selfClientId(currentHandler_);
    if (!selfId) {
        return payload;
    }
    const auto channelId = sdk_.clientChannelId(currentHandler_, *selfId);
    if (!channelId || *channelId == 0) {
        return payload;
    }
    const auto clientIds = sdk_.channelClientIds(currentHandler_, *channelId);
    if (!clientIds) {
        return payload;
    }

    if (preserveExisting && ready() && snapshot_.channelId != 0 &&
        snapshot_.channelId != *channelId) {
        bumpVoiceSession();
        preserveExisting = false;
    }

    std::vector<protocol::SnapshotMember> previousMembers;
    if (preserveExisting) {
        previousMembers = snapshot_.members;
    }

    std::vector<std::uint32_t> ids = *clientIds;
    std::sort(ids.begin(), ids.end());
    ids.erase(std::unique(ids.begin(), ids.end()), ids.end());

    payload.selfClientId = static_cast<std::uint64_t>(*selfId);
    payload.syncState = protocol::SyncState::Ready;
    payload.serverName = sdk_.serverName(currentHandler_);
    payload.channelId = *channelId;
    payload.channelName = sdk_.channelName(currentHandler_, *channelId);
    payload.members.reserve(ids.size());

    for (const std::uint32_t id : ids) {
        const sdk::ClientAttributes attributes = sdk_.clientAttributes(currentHandler_, id);
        protocol::SnapshotMember member = makeMember(id, attributes, now);
        member.isSelf = member.clientId == payload.selfClientId;
        if (preserveExisting) {
            const auto old = std::find_if(
                previousMembers.begin(), previousMembers.end(),
                [&member](const protocol::SnapshotMember& candidate) {
                    return candidate.clientId == member.clientId;
                });
            if (old != previousMembers.end()) {
                if (member.isSelf && old->isSelf && attributes.talking.value_or(true) &&
                    old->talkStatus == protocol::TalkStatus::Whispering) {
                    member.talkStatus = protocol::TalkStatus::Whispering;
                }
                const bool newActive = member.talkStatus != protocol::TalkStatus::Silent;
                const bool oldActive = old->talkStatus != protocol::TalkStatus::Silent;
                if (newActive) {
                    if (!(oldActive && old->talkStartedAtMs)) {
                        member.talkStartedAtMs = now;
                    } else {
                        member.talkStartedAtMs = old->talkStartedAtMs;
                    }
                    member.lastTalkEndedAtMs = old->lastTalkEndedAtMs;
                } else {
                    member.talkStartedAtMs = std::nullopt;
                    member.lastTalkEndedAtMs =
                        oldActive ? std::optional<std::uint64_t>(now) : old->lastTalkEndedAtMs;
                }
            }
        }
        payload.members.push_back(std::move(member));
    }

    return payload;
}

void PluginState::onCurrentServerConnectionChanged(std::uint64_t handler) {
    std::lock_guard<std::mutex> lock(stateMutex_);
    if (!active_) {
        return;
    }
    currentHandler_ = handler;
    bumpVoiceSession();
    if (currentHandler_ == 0) {
        publishInvalidated(0, nowMs());
        return;
    }
    rebuildSnapshot(false);
}

void PluginState::onConnectStatusChange(std::uint64_t handler, int newStatus,
                                        unsigned int errorNumber) {
    std::lock_guard<std::mutex> lock(stateMutex_);
    (void)errorNumber;
    if (!isCurrent(handler)) {
        return;
    }
    if (newStatus == STATUS_CONNECTION_ESTABLISHED) {
        bumpVoiceSession();
        rebuildSnapshot(false);
        return;
    }
    if (ready()) {
        bumpVoiceSession();
        publishInvalidated(handler, nowMs());
    }
}

void PluginState::onServerStop(std::uint64_t handler, const char* shutdownMessage) {
    std::lock_guard<std::mutex> lock(stateMutex_);
    (void)shutdownMessage;
    if (!isCurrent(handler)) {
        return;
    }
    if (ready()) {
        bumpVoiceSession();
    }
    publishInvalidated(handler, nowMs());
}

void PluginState::onTalkStatusChange(std::uint64_t handler, int status, int isReceivedWhisper,
                                     std::uint32_t clientId) {
    std::lock_guard<std::mutex> lock(stateMutex_);
    if (!isCurrent(handler) || !ready()) {
        return;
    }
    protocol::SnapshotMember* member = findMember(clientId);
    if (member == nullptr) {
        return;
    }
    const bool whispering = isReceivedWhisper != 0 ||
                            (member->isSelf && status == STATUS_TALKING &&
                             (member->talkStatus == protocol::TalkStatus::Whispering ||
                              sdk_.clientWhispering(handler, clientId).value_or(false)));
    const protocol::TalkStatus newStatus = mapTalkStatus(status, whispering);
    if (newStatus == member->talkStatus) {
        return;
    }
    const std::uint64_t now = nowMs();
    protocol::MemberPatch patch;
    applyTalkTransition(*member, newStatus, now, patch);

    protocol::DeltaPayload delta;
    delta.kind = protocol::DeltaKind::Talk;
    delta.clientId = static_cast<std::uint64_t>(clientId);
    delta.timestampMs = now;
    delta.talkStatus = newStatus;
    delta.properties = patch;
    snapshot_.updatedAtMs = now;
    publishDelta(std::move(delta));
}

void PluginState::handleClientMove(std::uint64_t handler, std::uint32_t clientId,
                                   std::uint64_t oldChannelId, std::uint64_t newChannelId,
                                   const char* reason) {
    std::lock_guard<std::mutex> lock(stateMutex_);
    if (!isCurrent(handler) || oldChannelId == newChannelId) {
        return;
    }
    if (!ready()) {
        if (sdk_.connectionStatus(handler) == STATUS_CONNECTION_ESTABLISHED &&
            sdk_.selfClientId(handler) == clientId) {
            bumpVoiceSession();
            rebuildSnapshot(false);
        }
        return;
    }
    if (static_cast<std::uint64_t>(clientId) == snapshot_.selfClientId) {
        bumpVoiceSession();
        rebuildSnapshot(false);
        return;
    }
    const std::uint64_t channelId = snapshot_.channelId;
    if (oldChannelId == channelId && newChannelId != channelId) {
        removeMember(clientId, reason);
    } else if (newChannelId == channelId && oldChannelId != channelId) {
        addMember(clientId);
    }
}

void PluginState::addMember(std::uint32_t clientId) {
    if (findMember(clientId) != nullptr) {
        return;
    }
    const std::uint64_t now = nowMs();
    const sdk::ClientAttributes attributes = sdk_.clientAttributes(currentHandler_, clientId);
    protocol::SnapshotMember member = makeMember(clientId, attributes, now);
    member.isSelf = false;
    snapshot_.members.push_back(member);
    std::sort(snapshot_.members.begin(), snapshot_.members.end(),
              [](const protocol::SnapshotMember& left, const protocol::SnapshotMember& right) {
                  return left.clientId < right.clientId;
              });
    snapshot_.updatedAtMs = now;

    protocol::DeltaPayload delta;
    delta.kind = protocol::DeltaKind::MemberJoined;
    delta.clientId = static_cast<std::uint64_t>(clientId);
    delta.timestampMs = now;
    delta.member = std::move(member);
    publishDelta(std::move(delta));
}

void PluginState::removeMember(std::uint32_t clientId, const char* reason) {
    const auto target = static_cast<std::uint64_t>(clientId);
    const auto it = std::find_if(snapshot_.members.begin(), snapshot_.members.end(),
                                 [target](const protocol::SnapshotMember& member) {
                                     return member.clientId == target;
                                 });
    if (it == snapshot_.members.end()) {
        return;
    }
    snapshot_.members.erase(it);
    const std::uint64_t now = nowMs();
    snapshot_.updatedAtMs = now;

    protocol::DeltaPayload delta;
    delta.kind = protocol::DeltaKind::MemberLeft;
    delta.clientId = target;
    delta.timestampMs = now;
    if (reason != nullptr && reason[0] != '\0') {
        delta.reason = std::string(reason);
    }
    publishDelta(std::move(delta));
}

void PluginState::onClientMove(std::uint64_t handler, std::uint32_t clientId,
                               std::uint64_t oldChannelId, std::uint64_t newChannelId, int visibility,
                               const char* moveMessage) {
    (void)visibility;
    (void)moveMessage;
    handleClientMove(handler, clientId, oldChannelId, newChannelId, "moved");
}

void PluginState::onClientMoveMoved(std::uint64_t handler, std::uint32_t clientId,
                                    std::uint64_t oldChannelId, std::uint64_t newChannelId,
                                    int visibility, const char* moveMessage) {
    (void)visibility;
    (void)moveMessage;
    handleClientMove(handler, clientId, oldChannelId, newChannelId, "moved");
}

void PluginState::onClientMoveTimeout(std::uint64_t handler, std::uint32_t clientId,
                                      std::uint64_t oldChannelId, std::uint64_t newChannelId,
                                      int visibility, const char* timeoutMessage) {
    (void)visibility;
    (void)timeoutMessage;
    handleClientMove(handler, clientId, oldChannelId, newChannelId, "timeout");
}

void PluginState::onClientMoveSubscription(std::uint64_t handler, std::uint32_t clientId,
                                           std::uint64_t oldChannelId, std::uint64_t newChannelId,
                                           int visibility) {
    std::lock_guard<std::mutex> lock(stateMutex_);
    (void)visibility;
    if (!isCurrent(handler) || !ready()) {
        return;
    }
    if (static_cast<std::uint64_t>(clientId) == snapshot_.selfClientId) {
        if (oldChannelId != newChannelId) {
            bumpVoiceSession();
            rebuildSnapshot(false);
        }
        return;
    }
    const std::uint64_t channelId = snapshot_.channelId;
    const bool wasVisible = oldChannelId == channelId;
    const bool isVisible = newChannelId == channelId;
    if (wasVisible != isVisible) {
        rebuildSnapshot(true);
    }
}

void PluginState::onClientKickFromChannel(std::uint64_t handler, std::uint32_t clientId,
                                          std::uint64_t oldChannelId, std::uint64_t newChannelId,
                                          int visibility, const char* kickMessage) {
    (void)visibility;
    (void)kickMessage;
    handleClientMove(handler, clientId, oldChannelId, newChannelId, "kick_channel");
}

void PluginState::onClientKickFromServer(std::uint64_t handler, std::uint32_t clientId,
                                         std::uint64_t oldChannelId, std::uint64_t newChannelId,
                                         int visibility, const char* kickMessage) {
    (void)visibility;
    (void)kickMessage;
    handleClientMove(handler, clientId, oldChannelId, newChannelId, "kick_server");
}

void PluginState::onClientBanFromServer(std::uint64_t handler, std::uint32_t clientId,
                                        std::uint64_t oldChannelId, std::uint64_t newChannelId,
                                        int visibility) {
    (void)visibility;
    handleClientMove(handler, clientId, oldChannelId, newChannelId, "ban");
}

void PluginState::onChannelSubscribe(std::uint64_t handler, std::uint64_t channelId) {
    std::lock_guard<std::mutex> lock(stateMutex_);
    (void)channelId;
    if (!isCurrent(handler) || !ready()) {
        return;
    }
    rebuildSnapshot(true);
}

void PluginState::onChannelSubscribeFinished(std::uint64_t handler) {
    std::lock_guard<std::mutex> lock(stateMutex_);
    if (!isCurrent(handler)) {
        return;
    }
    rebuildSnapshot(true);
}

void PluginState::onChannelUnsubscribe(std::uint64_t handler, std::uint64_t channelId) {
    std::lock_guard<std::mutex> lock(stateMutex_);
    (void)channelId;
    if (!isCurrent(handler) || !ready()) {
        return;
    }
    rebuildSnapshot(true);
}

void PluginState::onUpdateChannel(std::uint64_t handler, std::uint64_t channelId) {
    std::lock_guard<std::mutex> lock(stateMutex_);
    if (!isCurrent(handler) || (ready() && channelId != 0 && snapshot_.channelId != channelId)) {
        return;
    }
    rebuildSnapshot(true);
}

void PluginState::onUpdateChannelEdited(std::uint64_t handler, std::uint64_t channelId) {
    onUpdateChannel(handler, channelId);
}

void PluginState::onUpdateClient(std::uint64_t handler, std::uint32_t clientId) {
    std::lock_guard<std::mutex> lock(stateMutex_);
    if (!isCurrent(handler) || !ready()) {
        return;
    }
    protocol::SnapshotMember* member = findMember(clientId);
    if (member == nullptr) {
        return;
    }
    const std::uint64_t now = nowMs();
    const sdk::ClientAttributes attributes = sdk_.clientAttributes(handler, clientId);
    protocol::MemberPatch patch;
    bool changed = false;

    if (attributes.nickname && *attributes.nickname != member->nickname) {
        member->nickname = *attributes.nickname;
        patch.nickname = member->nickname;
        changed = true;
    }
    auto applyBool = [&changed](const std::optional<bool>& incoming, bool& field,
                                std::optional<bool>& patchField) {
        if (incoming && *incoming != field) {
            field = *incoming;
            patchField = field;
            changed = true;
        }
    };
    applyBool(attributes.inputMuted, member->inputMuted, patch.inputMuted);
    applyBool(attributes.outputMuted, member->outputMuted, patch.outputMuted);
    applyBool(attributes.inputHardwareDisabled, member->inputHardwareDisabled,
              patch.inputHardwareDisabled);
    applyBool(attributes.away, member->away, patch.away);
    applyBool(attributes.isRecording, member->isRecording, patch.isRecording);
    applyBool(attributes.prioritySpeaker, member->prioritySpeaker, patch.prioritySpeaker);

    if (attributes.talking) {
        protocol::TalkStatus desired = protocol::TalkStatus::Silent;
        if (*attributes.talking) {
            const bool wasWhispering = member->talkStatus == protocol::TalkStatus::Whispering;
            const bool whisper = (member->isSelf && wasWhispering) ||
                                 attributes.whispering.value_or(wasWhispering);
            desired = whisper ? protocol::TalkStatus::Whispering : protocol::TalkStatus::Talking;
        }
        if (applyTalkTransition(*member, desired, now, patch)) {
            changed = true;
        }
    }

    if (!changed) {
        return;
    }
    snapshot_.updatedAtMs = now;
    protocol::DeltaPayload delta;
    delta.kind = protocol::DeltaKind::MemberUpdate;
    delta.clientId = static_cast<std::uint64_t>(clientId);
    delta.timestampMs = now;
    delta.properties = std::move(patch);
    publishDelta(std::move(delta));
}

void PluginState::onClientSelfVariableUpdate(std::uint64_t handler, int flag, const char* oldValue,
                                             const char* newValue) {
    std::lock_guard<std::mutex> lock(stateMutex_);
    (void)oldValue;
    if (!isCurrent(handler) || !ready() || newValue == nullptr) {
        return;
    }
    protocol::SnapshotMember* member = findMember(static_cast<std::uint32_t>(snapshot_.selfClientId));
    if (member == nullptr) {
        return;
    }
    const std::uint64_t now = nowMs();
    protocol::MemberPatch patch;
    bool changed = false;

    auto applyNumericBool = [&](bool newValueBool, bool& field, std::optional<bool>& patchField) {
        if (newValueBool != field) {
            field = newValueBool;
            patchField = field;
            changed = true;
        }
    };

    if (flag == static_cast<int>(CLIENT_NICKNAME)) {
        if (std::string(newValue) != member->nickname) {
            member->nickname = newValue;
            patch.nickname = member->nickname;
            changed = true;
        }
    } else if (flag == static_cast<int>(CLIENT_FLAG_TALKING)) {
        long long parsed = 0;
        if (!parseInteger(newValue, parsed)) {
            return;
        }
        const auto selfId = static_cast<std::uint32_t>(member->clientId);
        const bool whispering = parsed != 0 &&
                                (member->talkStatus == protocol::TalkStatus::Whispering ||
                                 sdk_.clientWhispering(handler, selfId).value_or(false));
        const auto desired = mapTalkStatus(parsed != 0 ? STATUS_TALKING : STATUS_NOT_TALKING,
                                           whispering);
        if (!applyTalkTransition(*member, desired, now, patch)) {
            return;
        }
        snapshot_.updatedAtMs = now;
        protocol::DeltaPayload delta;
        delta.kind = protocol::DeltaKind::Talk;
        delta.clientId = member->clientId;
        delta.timestampMs = now;
        delta.talkStatus = desired;
        delta.properties = std::move(patch);
        publishDelta(std::move(delta));
        return;
    } else if (flag == static_cast<int>(CLIENT_INPUT_MUTED)) {
        long long parsed = 0;
        if (!parseInteger(newValue, parsed)) {
            return;
        }
        applyNumericBool(parsed == MUTEINPUT_MUTED, member->inputMuted, patch.inputMuted);
    } else if (flag == static_cast<int>(CLIENT_OUTPUT_MUTED)) {
        long long parsed = 0;
        if (!parseInteger(newValue, parsed)) {
            return;
        }
        applyNumericBool(parsed == MUTEOUTPUT_MUTED, member->outputMuted, patch.outputMuted);
    } else if (flag == static_cast<int>(CLIENT_INPUT_HARDWARE)) {
        long long parsed = 0;
        if (!parseInteger(newValue, parsed)) {
            return;
        }
        applyNumericBool(parsed == HARDWAREINPUT_DISABLED, member->inputHardwareDisabled,
                         patch.inputHardwareDisabled);
    } else if (flag == static_cast<int>(CLIENT_AWAY)) {
        long long parsed = 0;
        if (!parseInteger(newValue, parsed)) {
            return;
        }
        applyNumericBool(parsed != AWAY_NONE, member->away, patch.away);
    } else if (flag == static_cast<int>(CLIENT_IS_RECORDING)) {
        long long parsed = 0;
        if (!parseInteger(newValue, parsed)) {
            return;
        }
        applyNumericBool(parsed != 0, member->isRecording, patch.isRecording);
    } else if (flag == static_cast<int>(CLIENT_IS_PRIORITY_SPEAKER)) {
        long long parsed = 0;
        if (!parseInteger(newValue, parsed)) {
            return;
        }
        applyNumericBool(parsed != 0, member->prioritySpeaker, patch.prioritySpeaker);
    } else {
        return;
    }

    if (!changed) {
        return;
    }
    snapshot_.updatedAtMs = now;
    protocol::DeltaPayload delta;
    delta.kind = protocol::DeltaKind::MemberUpdate;
    delta.clientId = member->clientId;
    delta.timestampMs = now;
    delta.properties = std::move(patch);
    publishDelta(std::move(delta));
}

}  // namespace ts_overlay::state
