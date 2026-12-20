#include "state/plugin_state.h"

#include <Windows.h>

#include <algorithm>
#include <charconv>
#include <chrono>
#include <limits>
#include <stdexcept>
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

std::optional<std::string> relativeAvatarHint(const char* path, bool self) {
    // The SDK reports an existing cache file. Validate its spelling without opening it.
    std::size_t size = 0;
    while (size < 4096 && path[size] != '\0') {
        ++size;
    }
    constexpr std::string_view ownName = "avatar_";
    const bool shortName = self && size >= ownName.size() &&
        std::string_view(path, size).substr(size - ownName.size()) == ownName;
    const std::size_t hintLength = shortName ? 56 : 96;
    if (size <= hintLength || size == 4096) {
        return {};
    }
    std::string normalized(path, size);
    std::replace(normalized.begin(), normalized.end(), '/', '\\');
    const std::string_view hint(normalized.data() + size - hintLength, hintLength);
    const auto asciiServerName = [](char ch) {
        return (ch >= 'a' && ch <= 'z') || (ch >= 'A' && ch <= 'Z') ||
               (ch >= '0' && ch <= '9') || ch == '+' || ch == '=';
    };
    if (!std::all_of(hint.begin(), hint.begin() + 40, asciiServerName) ||
        hint.substr(40, 16) != R"(\clients\avatar_)" ||
        !std::all_of(hint.begin() + 56, hint.end(), [](char ch) { return ch >= 'a' && ch <= 'p'; })) {
        return {};
    }

    wchar_t appData[2048];
    const auto length = GetEnvironmentVariableW(L"APPDATA", appData, ARRAYSIZE(appData));
    if (!length || length >= ARRAYSIZE(appData)) {
        return {};
    }
    std::wstring root(appData, length);
    std::replace(root.begin(), root.end(), L'/', L'\\');
    if (root.back() != L'\\') {
        root += L'\\';
    }
    root += LR"(TS3Client\cache\)";
    wchar_t supplied[2048];
    const auto prefix = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, normalized.data(),
        static_cast<int>(size - hintLength), supplied, ARRAYSIZE(supplied));
    if (prefix != static_cast<int>(root.size()) ||
        CompareStringOrdinal(supplied, prefix, root.data(), static_cast<int>(root.size()), TRUE) != CSTR_EQUAL) {
        return {};
    }
    return std::string(hint);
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
    : sdk_(sdk), clock_(clock ? std::move(clock) : ClockFn(systemNowMs)),
      eventHandler_(std::move(eventHandler)), queue_(deltaCapacity) {}

PluginState::HostCall::HostCall(PluginState& state) : state_(state) {
    std::lock_guard<std::mutex> lock(state_.stateMutex_);
    acquired_ = state_.active_;
    if (acquired_) {
        ++state_.hostCalls_;
    }
}

PluginState::HostCall::~HostCall() {
    if (acquired_) {
        std::lock_guard<std::mutex> lock(state_.stateMutex_);
        if (--state_.hostCalls_ == 0) {
            state_.hostDrained_.notify_all();
        }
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

std::uint64_t PluginState::nowMs() const {
    ClockFn clock;
    {
        std::lock_guard<std::mutex> lock(stateMutex_);
        clock = clock_;
    }
    return clock();
}

void PluginState::notify(const StateEvent& event) {
    EventHandler handler;
    {
        std::lock_guard<std::mutex> lock(stateMutex_);
        handler = eventHandler_;
    }
    if (handler) {
        handler(event);
    }
}

protocol::SnapshotPayload PluginState::snapshot() const {
    std::shared_ptr<const protocol::SnapshotPayload> snapshot;
    std::uint64_t revision = 0;
    {
        std::lock_guard<std::mutex> lock(stateMutex_);
        const auto it = connections_.find(currentHandler_);
        if (it != connections_.end()) {
            snapshot = {it->second.cache, &it->second.cache->snapshot};
            revision = it->second.revision;
        }
    }
    auto result = snapshot ? *snapshot : protocol::SnapshotPayload{};
    result.revision = revision;
    return result;
}

bool PluginState::isReady() const {
    std::lock_guard<std::mutex> lock(stateMutex_);
    const auto it = connections_.find(currentHandler_);
    return it != connections_.end() && it->second.cache->snapshot.syncState == protocol::SyncState::Ready;
}

std::uint64_t PluginState::currentHandler() const {
    std::lock_guard<std::mutex> lock(stateMutex_);
    return currentHandler_;
}

std::uint64_t PluginState::voiceSessionId() const {
    std::lock_guard<std::mutex> lock(stateMutex_);
    const auto it = connections_.find(currentHandler_);
    return it != connections_.end() ? it->second.voice : 0;
}

std::uint64_t PluginState::revision() const {
    std::lock_guard<std::mutex> lock(stateMutex_);
    const auto it = connections_.find(currentHandler_);
    return it != connections_.end() ? it->second.revision : 0;
}

void PluginState::initialize() {
    {
        std::lock_guard<std::mutex> lock(stateMutex_);
        queue_.reset();
        active_ = true;
        enumerated_ = false;
        ++topologyVersion_;
    }
    const auto focus = sdk_.currentServerConnectionHandler().value_or(0);
    onCurrentServerConnectionChanged(focus);
    enumerate();
}

void PluginState::shutdown() {
    decltype(connections_) retired;
    queue::RetiredEvents dropped;
    {
        std::lock_guard<std::mutex> lock(stateMutex_);
        active_ = false;
        enumerated_ = false;
        ++topologyVersion_;
        currentHandler_ = 0;
        queue_.stop(dropped);
        retired.swap(connections_);
    }
}

void PluginState::drainHostCalls() {
    std::unique_lock<std::mutex> lock(stateMutex_);
    hostDrained_.wait(lock, [this] { return hostCalls_ == 0; });
}

bool PluginState::addConnection(std::uint64_t handler, std::shared_ptr<const Cache> initial,
                                queue::RetiredEvents& dropped) {
    if (connections_.count(handler)) {
        return true;
    }
    if (connections_.size() == queue::kConnectionCapacity ||
        lastConnectionId_ == (std::numeric_limits<std::uint64_t>::max)()) {
        enumerated_ = false;
        return false;
    }
    const auto id = lastConnectionId_ + 1;
    Connection connection;
    connection.id = id;
    connection.cache = std::move(initial);
    connections_.emplace(handler, std::move(connection));
    lastConnectionId_ = id;
    mark(id, StateEvent::Kind::Snapshot, dropped);
    return true;
}

void PluginState::enumerate() {
    HostCall lease(*this);
    if (!lease) {
        return;
    }
    std::uint64_t version;
    {
        std::lock_guard<std::mutex> lock(stateMutex_);
        if (enumerated_) {
            return;
        }
        version = topologyVersion_;
    }

    const auto ids = sdk_.serverConnectionHandlers();
    if (!ids) {
        return;
    }
    std::vector<std::uint64_t> established;
    for (const auto handler : *ids) {
        const auto status = sdk_.connectionStatus(handler);
        if (!status) {
            return;
        }
        if (*status == STATUS_CONNECTION_ESTABLISHED) {
            established.push_back(handler);
        }
    }
    std::sort(established.begin(), established.end());
    established.erase(std::unique(established.begin(), established.end()), established.end());
    if (established.size() > queue::kConnectionCapacity) {
        return;
    }

    auto empty = std::make_shared<Cache>();
    decltype(connections_) retired;
    queue::RetiredEvents dropped;
    {
        std::lock_guard<std::mutex> lock(stateMutex_);
        if (!active_ || version != topologyVersion_ || enumerated_) {
            return;
        }
        for (auto it = connections_.begin(); it != connections_.end();) {
            const auto handler = it->first;
            if (!std::binary_search(established.begin(), established.end(), handler)) {
                queue_.push(makeEvent(handler, it->second, StateEvent::Kind::Removed), dropped);
                retired.insert(connections_.extract(it++));
            } else {
                ++it;
            }
        }
        for (const auto handler : established) {
            if (!addConnection(handler, empty, dropped)) {
                return;
            }
        }
        enumerated_ = true;
        ++topologyVersion_;
    }
    for (const auto handler : established) {
        rebuildSnapshot(handler);
    }
}

void PluginState::mark(std::uint64_t id, StateEvent::Kind kind, queue::RetiredEvents& dropped) {
    StateEvent event;
    event.kind = kind;
    event.connectionId = id;
    queue_.push(std::move(event), dropped);
}

StateEvent PluginState::makeEvent(std::uint64_t handler, const Connection& connection,
                                   StateEvent::Kind kind) const {
    StateEvent event;
    event.kind = kind;
    event.connectionId = connection.id;
    event.voiceSessionId = connection.voice;
    event.revision = connection.revision;
    event.current = currentHandler_ == handler;
    event.reason = connection.cache->reason;
    event.mic = connection.cache->mic;
    if (kind == StateEvent::Kind::Snapshot) {
        event.snapshot = {connection.cache, &connection.cache->snapshot};
    }
    return event;
}

StateEvent PluginState::prepareBaseline(std::uint64_t handler, Connection& connection,
                                        queue::RetiredEvents& dropped) {
    if (connection.revision == (std::numeric_limits<std::uint64_t>::max)()) {
        throw std::overflow_error("TS3 revision exhausted");
    }
    auto event = makeEvent(handler, connection, StateEvent::Kind::Snapshot);
    queue_.rebase(connection.id, dropped);
    event.revision = ++connection.revision;
    return event;
}

std::optional<std::vector<std::uint64_t>> PluginState::connectionIds(std::size_t newSessionLength) {
    queue::RetiredEvents dropped;
    std::lock_guard<std::mutex> lock(stateMutex_);
    if (!active_ || !enumerated_) {
        return {};
    }
    if (newSessionLength) {
        queue_.beginTransport(newSessionLength, dropped);
    }
    if (!queue_.healthy()) {
        return {};
    }
    std::vector<std::uint64_t> ids;
    ids.reserve(connections_.size());
    for (const auto& entry : connections_) {
        ids.push_back(entry.second.id);
    }
    std::sort(ids.begin(), ids.end());
    return ids;
}

std::vector<StateEvent> PluginState::takeRemovals() {
    std::lock_guard<std::mutex> lock(stateMutex_);
    return queue_.takeRemovals();
}

std::optional<StateEvent> PluginState::baseline(std::uint64_t id) {
    queue::RetiredEvents dropped;
    std::lock_guard<std::mutex> lock(stateMutex_);
    for (auto& [handler, connection] : connections_) {
        if (connection.id == id) {
            return prepareBaseline(handler, connection, dropped);
        }
    }
    return {};
}

void PluginState::requestResync(std::uint64_t id) {
    queue::RetiredEvents dropped;
    std::lock_guard<std::mutex> lock(stateMutex_);
    for (const auto& entry : connections_) {
        if (id == 0 || entry.second.id == id) {
            mark(entry.second.id, StateEvent::Kind::Snapshot, dropped);
        }
    }
}

bool PluginState::canSend(const StateEvent& event) {
    std::lock_guard<std::mutex> lock(stateMutex_);
    if (!active_ || !enumerated_) {
        return false;
    }
    for (const auto& entry : connections_) {
        const auto& connection = entry.second;
        if (connection.id == event.connectionId) {
            return connection.voice == event.voiceSessionId && connection.revision == event.revision &&
                   !queue_.baselinePending(event.connectionId);
        }
    }
    return false;
}

bool PluginState::healthy() {
    std::lock_guard<std::mutex> lock(stateMutex_);
    return active_ && enumerated_ && queue_.healthy();
}

std::optional<StateEvent> PluginState::tryNextEvent() {
    queue::RetiredEvents dropped;
    std::lock_guard<std::mutex> lock(stateMutex_);
    auto event = queue_.tryPop();
    if (!event || event->kind == StateEvent::Kind::Removed || event->kind == StateEvent::Kind::Delta) {
        return event;
    }
    for (auto& [handler, connection] : connections_) {
        if (connection.id == event->connectionId) {
            if (event->kind == StateEvent::Kind::Snapshot || connection.revision == 0) {
                return prepareBaseline(handler, connection, dropped);
            }
            return makeEvent(handler, connection, event->kind);
        }
    }
    return {};
}

std::optional<StateEvent> PluginState::waitNextEvent(std::chrono::milliseconds timeout) {
    queue_.waitForWork(timeout);
    return tryNextEvent();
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

protocol::SnapshotMember* PluginState::findMember(Cache& cache, std::uint32_t clientId) {
    auto& members = cache.snapshot.members;
    const auto it = std::lower_bound(members.begin(), members.end(), clientId,
        [](const auto& member, auto id) { return member.clientId < id; });
    return it != members.end() && it->clientId == clientId ? &*it : nullptr;
}

PluginState::Cache PluginState::captureSnapshot(std::uint64_t handler, const Cache* previous) {
    Cache result;
    auto& snapshot = result.snapshot;
    snapshot.updatedAtMs = nowMs();
    if (sdk_.connectionStatus(handler) != STATUS_CONNECTION_ESTABLISHED) {
        return result;
    }
    const auto self = sdk_.selfClientId(handler);
    const auto channel = self ? sdk_.clientChannelId(handler, *self) : std::nullopt;
    const auto ids = channel && *channel ? sdk_.channelClientIds(handler, *channel) : std::nullopt;
    if (!ids || *self == 0 || std::find(ids->begin(), ids->end(), *self) == ids->end()) {
        return result;
    }
    snapshot.selfClientId = *self;
    snapshot.channelId = *channel;
    const bool sameChannel = previous && previous->snapshot.channelId == *channel;
    auto sorted = *ids;
    std::sort(sorted.begin(), sorted.end());
    sorted.erase(std::unique(sorted.begin(), sorted.end()), sorted.end());
    snapshot.serverName = sdk_.serverName(handler);
    snapshot.channelName = sdk_.channelName(handler, *channel);
    std::size_t textBytes = (snapshot.serverName ? snapshot.serverName->size() : 0) +
                            (snapshot.channelName ? snapshot.channelName->size() : 0);
    for (const auto id : sorted) {
        const auto attributes = sdk_.clientAttributes(handler, id);
        auto member = makeMember(id, attributes, snapshot.updatedAtMs);
        member.isSelf = id == *self;
        textBytes += member.nickname.size();
        if (textBytes > protocol::kMaxSnapshotBytes || snapshot.members.size() >= 4096) {
            Cache limited;
            limited.reason = protocol::InvalidationReason::ResourceLimit;
            return limited;
        }
        if (sameChannel) {
            const auto& members = previous->snapshot.members;
            const auto old = std::lower_bound(members.begin(), members.end(), id,
                [](const auto& candidate, auto key) { return candidate.clientId < key; });
            if (old != members.end() && old->clientId == id) {
                member.avatarCacheHint = old->avatarCacheHint;
                if (member.isSelf && old->talkStatus == protocol::TalkStatus::Whispering &&
                    attributes.talking.value_or(true)) {
                    member.talkStatus = protocol::TalkStatus::Whispering;
                }
                const bool active = member.talkStatus != protocol::TalkStatus::Silent;
                const bool wasActive = old->talkStatus != protocol::TalkStatus::Silent;
                if (active && wasActive) {
                    member.talkStartedAtMs = old->talkStartedAtMs;
                }
                member.lastTalkEndedAtMs = !active && wasActive
                    ? std::optional<std::uint64_t>(snapshot.updatedAtMs) : old->lastTalkEndedAtMs;
            }
        }
        if (const auto flag = sdk_.clientString(handler, id, CLIENT_FLAG_AVATAR)) {
            result.avatarFlags[id] = *flag;
        }
        if (const auto path = sdk_.avatarPath(handler, id)) {
            member.avatarCacheHint = relativeAvatarHint(path->c_str(), member.isSelf);
        }
        if (member.isSelf) {
            const auto sendsWhisper = sdk_.sendingWhisper(handler, id);
            result.outgoingWhisper = attributes.talking.value_or(true) &&
                sendsWhisper.value_or(sameChannel && previous->outgoingWhisper);
            const bool continuedSpeech = sameChannel && previous->mic == protocol::MicEvidence::High &&
                attributes.talking.value_or(true) && member.talkStatus != protocol::TalkStatus::Silent;
            if (result.outgoingWhisper || continuedSpeech) {
                result.mic = protocol::MicEvidence::High;
            }
        }
        snapshot.members.push_back(std::move(member));
    }
    snapshot.syncState = protocol::SyncState::Ready;
    return result;
}

void PluginState::rebuildSnapshot(std::uint64_t handler, std::uint64_t newChannel,
                                  std::uint64_t channelFilter, const Connection* expected) {
    HostCall lease(*this);
    if (!lease) {
        return;
    }
    auto invalidated = newChannel ? std::make_shared<Cache>() : nullptr;
    for (int attempt = 0; attempt < 2; ++attempt) {
        auto captured = std::make_shared<Cache>();
        Connection before;
        std::shared_ptr<const Cache> retired;
        queue::RetiredEvents dropped;
        {
            std::lock_guard<std::mutex> lock(stateMutex_);
            const auto it = connections_.find(handler);
            if (!active_ || it == connections_.end()) {
                return;
            }
            auto& current = it->second;
            if (attempt == 0 && !current.matches(expected)) {
                return;
            }
            if (invalidated) {
                if (current.voice == (std::numeric_limits<std::uint64_t>::max)()) {
                    throw std::overflow_error("TS3 voice session exhausted");
                }
                invalidated->snapshot.connectionId = current.id;
                invalidated->reason = protocol::InvalidationReason::Syncing;
                retired = std::exchange(current.cache, std::move(invalidated));
                ++current.voice;
                current.revision = 0;
                current.expectedChannel = newChannel;
                current.dirty = true;
                mark(current.id, StateEvent::Kind::Snapshot, dropped);
            }
            const auto& snapshot = current.cache->snapshot;
            if (channelFilter && snapshot.syncState == protocol::SyncState::Ready &&
                snapshot.channelId != channelFilter && !current.dirty) {
                return;
            }
            if (current.capturing) {
                ++current.captureVersion;
                current.dirty = true;
                return;
            }
            current.capturing = true;
            before = current;
        }
        try {
            *captured = captureSnapshot(handler, before.cache.get());
        } catch (...) {
            // An SDK exception leaves the draft invalidated.
        }
        StateEvent observed;
        {
            std::lock_guard<std::mutex> lock(stateMutex_);
            const auto it = connections_.find(handler);
            if (!active_ || it == connections_.end() || it->second.id != before.id) {
                return;
            }
            auto& current = it->second;
            current.capturing = false;
            if (current.voice != before.voice || current.cache != before.cache ||
                current.captureVersion != before.captureVersion) {
                current.dirty = true;
                continue;
            }
            if (current.expectedChannel && captured->snapshot.channelId != current.expectedChannel) {
                current.dirty = true;
                continue;
            }
            captured->snapshot.connectionId = current.id;
            if (before.cache->snapshot.channelId != 0 &&
                before.cache->snapshot.channelId != captured->snapshot.channelId) {
                if (current.voice == (std::numeric_limits<std::uint64_t>::max)()) {
                    throw std::overflow_error("TS3 voice session exhausted");
                }
                ++current.voice;
                current.revision = 0;
            }
            mark(current.id, StateEvent::Kind::Snapshot, dropped);
            current.cache = std::move(captured);
            current.dirty = current.cache->snapshot.syncState != protocol::SyncState::Ready;
            if (!current.dirty) {
                current.expectedChannel = 0;
                current.selfClient = current.cache->snapshot.selfClientId;
            }
            observed = makeEvent(handler, current, StateEvent::Kind::Snapshot);
        }
        notify(observed);
        return;
    }
}

void PluginState::onCurrentServerConnectionChanged(std::uint64_t handler) {
    queue::RetiredEvents dropped;
    std::lock_guard<std::mutex> lock(stateMutex_);
    if (!active_ || handler == currentHandler_) {
        return;
    }
    const auto old = connections_.find(currentHandler_);
    const auto next = connections_.find(handler);
    currentHandler_ = handler;
    if (old != connections_.end()) {
        mark(old->second.id, StateEvent::Kind::Hints, dropped);
    }
    if (next != connections_.end()) {
        mark(next->second.id, StateEvent::Kind::Hints, dropped);
    }
}

void PluginState::onConnectStatusChange(std::uint64_t handler, int status, unsigned int) {
    if (handler == 0) {
        return;
    }
    HostCall lease(*this);
    if (!lease) {
        return;
    }
    if (status != STATUS_CONNECTION_ESTABLISHED) {
        onServerStop(handler, nullptr);
        enumerate();
        return;
    }
    auto initial = std::make_shared<Cache>();
    queue::RetiredEvents dropped;
    {
        std::lock_guard<std::mutex> lock(stateMutex_);
        if (!active_) {
            return;
        }
        ++topologyVersion_;
        addConnection(handler, initial, dropped);
    }
    enumerate();
    rebuildSnapshot(handler);
}

void PluginState::onServerStop(std::uint64_t handler, const char*) {
    removeConnection(handler, nullptr);
}

void PluginState::removeConnection(std::uint64_t handler, const Connection* expected) {
    std::shared_ptr<const Cache> retired;
    queue::RetiredEvents dropped;
    StateEvent removed;
    {
        std::lock_guard<std::mutex> lock(stateMutex_);
        if (!active_) {
            return;
        }
        const auto it = connections_.find(handler);
        if (expected && (it == connections_.end() || !it->second.matches(expected))) {
            return;
        }
        ++topologyVersion_;
        if (it == connections_.end()) {
            return;
        }
        removed = makeEvent(handler, it->second, StateEvent::Kind::Removed);
        queue_.push(removed, dropped);
        retired = std::move(it->second.cache);
        connections_.erase(it);
    }
    notify(removed);
}

void PluginState::edit(std::uint64_t handler, const Edit& change, const Connection* expected) {
    HostCall lease(*this);
    if (!lease) {
        return;
    }
    if (!expected) {
        enumerate();
    }
    Connection before;
    {
        std::lock_guard<std::mutex> lock(stateMutex_);
        const auto it = connections_.find(handler);
        if (!active_ || it == connections_.end() || !it->second.matches(expected)) {
            return;
        }
        ++it->second.captureVersion;
        before = it->second;
    }
    if (before.cache->snapshot.syncState != protocol::SyncState::Ready) {
        rebuildSnapshot(handler);
        return;
    }
    editReady(handler, before, change);
}

void PluginState::editReady(std::uint64_t handler, const Connection& before, const Edit& change) {
    auto draft = std::make_shared<Cache>(*before.cache);
    const auto now = nowMs();
    auto delta = change(*draft, now);
    const auto textSizes = delta ? std::optional(protocol::measureDeltaText(*delta)) : std::nullopt;
    const bool micChanged = draft->mic != before.cache->mic;
    const bool changed = delta || micChanged || draft->outgoingWhisper != before.cache->outgoingWhisper;
    draft->snapshot.updatedAtMs = now;

    const auto& snapshot = draft->snapshot;
    std::size_t textBytes = (snapshot.serverName ? snapshot.serverName->size() : 0) +
                            (snapshot.channelName ? snapshot.channelName->size() : 0);
    for (const auto& member : snapshot.members) {
        textBytes += member.nickname.size();
    }
    const bool limited = textBytes > protocol::kMaxSnapshotBytes || snapshot.members.size() > 4096;
    if (limited) {
        draft = std::make_shared<Cache>();
        draft->snapshot.connectionId = before.id;
        draft->reason = protocol::InvalidationReason::ResourceLimit;
    }
    std::optional<StateEvent> observed;
    queue::RetiredEvents dropped;
    bool conflicted = false;
    {
        std::lock_guard<std::mutex> lock(stateMutex_);
        const auto it = connections_.find(handler);
        if (!active_ || it == connections_.end() || it->second.id != before.id ||
            it->second.voice != before.voice) {
            return;
        }
        auto& current = it->second;
        if (current.cache != before.cache || current.captureVersion != before.captureVersion) {
            current.dirty = true;
            conflicted = true;
        } else if (limited) {
            mark(current.id, StateEvent::Kind::Snapshot, dropped);
            current.cache = std::move(draft);
            current.dirty = true;
            observed = makeEvent(handler, current, StateEvent::Kind::Snapshot);
        } else if (changed) {
            if (delta) {
                auto event = makeEvent(handler, current, StateEvent::Kind::Delta);
                event.delta = std::move(delta);
                event.textSizes = textSizes;
                // The observer is only installed by the SDK harness.
                if (eventHandler_) {
                    observed = event;
                }
                queue_.push(std::move(event), dropped);
            }
            if (micChanged) {
                mark(current.id, StateEvent::Kind::Hints, dropped);
            }
            current.cache = std::move(draft);
        }
    }
    if (observed) {
        notify(*observed);
    }
    if (conflicted || (before.dirty && !limited)) {
        rebuildSnapshot(handler);
    }
}

void PluginState::onTalkStatusChange(std::uint64_t handler, int status, int received,
                                     std::uint32_t clientId) {
    edit(handler, [&](Cache& cache, std::uint64_t now) -> std::optional<protocol::DeltaPayload> {
        auto* member = findMember(cache, clientId);
        if (!member) {
            return {};
        }
        if (member->isSelf) {
            cache.outgoingWhisper = status == STATUS_TALKING &&
                (sdk_.sendingWhisper(handler, clientId).value_or(false) || cache.outgoingWhisper);
            cache.mic = status == STATUS_TALKING && (received == 0 || cache.outgoingWhisper)
                ? protocol::MicEvidence::High : protocol::MicEvidence::None;
        }
        // An ordinary stop can arrive while the same remote client is still
        // whispering to us. The aggregate talking flag can still be set when
        // the per-whisper getter is false. Neither signal establishes a new whisper.
        if (!member->isSelf && status == STATUS_NOT_TALKING && received == 0 &&
            member->talkStatus == protocol::TalkStatus::Whispering &&
            (sdk_.receivingWhisper(handler, clientId).value_or(false) ||
             sdk_.clientInt(handler, clientId, CLIENT_FLAG_TALKING) == 1)) {
            return {};
        }
        const bool whispering = received != 0 || (member->isSelf &&
            (cache.outgoingWhisper || member->talkStatus == protocol::TalkStatus::Whispering));
        const auto desired = mapTalkStatus(status, whispering);
        protocol::MemberPatch patch;
        if (!applyTalkTransition(*member, desired, now, patch)) {
            return {};
        }
        protocol::DeltaPayload delta;
        delta.kind = protocol::DeltaKind::Talk;
        delta.clientId = clientId;
        delta.timestampMs = now;
        delta.talkStatus = desired;
        delta.properties = std::move(patch);
        return delta;
    });
}

void PluginState::handleClientMove(std::uint64_t handler, std::uint32_t clientId,
                                   std::uint64_t oldChannel, std::uint64_t newChannel,
                                   const char* reason) {
    if (oldChannel == newChannel) {
        return;
    }
    HostCall lease(*this);
    if (!lease) {
        return;
    }
    // Enumeration can re-enter the plugin and reuse the same SDK handler.
    Connection before;
    {
        std::lock_guard<std::mutex> lock(stateMutex_);
        const auto it = connections_.find(handler);
        if (it != connections_.end()) {
            before = it->second;
        }
    }
    enumerate();
    if (!before.cache) {
        return;  // Newly discovered connections receive a full baseline.
    }
    const bool selfMove = before.selfClient == clientId;
    if (selfMove || before.cache->snapshot.syncState != protocol::SyncState::Ready) {
        if (selfMove && newChannel == 0) {
            removeConnection(handler, &before);
        } else {
            rebuildSnapshot(handler, selfMove ? newChannel : 0, 0, &before);
        }
        return;
    }
    edit(handler, [&](Cache& cache, std::uint64_t now) -> std::optional<protocol::DeltaPayload> {
        auto& snapshot = cache.snapshot;
        if (clientId == snapshot.selfClientId) {
            return {};
        }
        const auto channel = snapshot.channelId;
        auto it = std::lower_bound(snapshot.members.begin(), snapshot.members.end(), clientId,
            [](const auto& member, auto id) { return member.clientId < id; });
        const bool present = it != snapshot.members.end() && it->clientId == clientId;
        protocol::DeltaPayload delta;
        delta.clientId = clientId;
        delta.timestampMs = now;
        if (newChannel == channel && !present) {
            delta.kind = protocol::DeltaKind::MemberJoined;
            delta.member = makeMember(clientId, sdk_.clientAttributes(handler, clientId), now);
            if (const auto flag = sdk_.clientString(handler, clientId, CLIENT_FLAG_AVATAR)) {
                cache.avatarFlags[clientId] = *flag;
            }
            if (const auto path = sdk_.avatarPath(handler, clientId)) {
                delta.member->avatarCacheHint = relativeAvatarHint(path->c_str(), false);
            }
            snapshot.members.insert(it, *delta.member);
        } else if (oldChannel == channel && present) {
            delta.kind = protocol::DeltaKind::MemberLeft;
            delta.reason = reason;
            cache.avatarFlags.erase(clientId);
            snapshot.members.erase(it);
        } else {
            return {};
        }
        return delta;
    }, &before);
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
    (void)clientId;
    (void)oldChannelId;
    (void)newChannelId;
    (void)visibility;
    rebuildSnapshot(handler);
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

void PluginState::onChannelSubscribe(std::uint64_t handler, std::uint64_t) {
    onChannelSubscribeFinished(handler);
}

void PluginState::onChannelSubscribeFinished(std::uint64_t handler) {
    enumerate();
    rebuildSnapshot(handler);
}

void PluginState::onChannelUnsubscribe(std::uint64_t handler, std::uint64_t) {
    onChannelSubscribeFinished(handler);
}

void PluginState::onUpdateChannel(std::uint64_t handler, std::uint64_t channelId) {
    enumerate();
    rebuildSnapshot(handler, 0, channelId);
}

void PluginState::onUpdateChannelEdited(std::uint64_t handler, std::uint64_t channelId) {
    onUpdateChannel(handler, channelId);
}

void PluginState::onAvatarUpdated(std::uint64_t handler, std::uint32_t clientId, const char* path) {
    HostCall lease(*this);
    if (!lease) {
        return;
    }
    Connection before;
    {
        std::lock_guard<std::mutex> lock(stateMutex_);
        const auto it = connections_.find(handler);
        if (!active_ || it == connections_.end() ||
            it->second.cache->snapshot.syncState != protocol::SyncState::Ready) {
            return;
        }
        ++it->second.captureVersion;
        before = it->second;
    }
    editReady(handler, before, [&](Cache& cache, std::uint64_t now) -> std::optional<protocol::DeltaPayload> {
        auto* member = findMember(cache, clientId);
        if (!member) {
            return {};
        }
        member->avatarCacheHint = path && *path
            ? relativeAvatarHint(path, clientId == cache.snapshot.selfClientId) : std::nullopt;
        protocol::MemberPatch patch;
        patch.avatarCacheHint = member->avatarCacheHint;
        protocol::DeltaPayload delta;
        delta.kind = protocol::DeltaKind::MemberUpdate;
        delta.clientId = clientId;
        delta.timestampMs = now;
        delta.properties = std::move(patch);
        return delta;
    });
}

void PluginState::onUpdateClient(std::uint64_t handler, std::uint32_t clientId) {
    edit(handler, [&](Cache& cache, std::uint64_t now) -> std::optional<protocol::DeltaPayload> {
        auto* member = findMember(cache, clientId);
        if (!member) {
            return {};
        }
        const auto attributes = sdk_.clientAttributes(handler, clientId);
        if (member->isSelf && attributes.talking == false) {
            cache.mic = protocol::MicEvidence::None;
            cache.outgoingWhisper = false;
        }
        protocol::MemberPatch patch;
        bool changed = false;

        const auto flag = sdk_.clientString(handler, clientId, CLIENT_FLAG_AVATAR);
        const auto previous = cache.avatarFlags.find(clientId);
        const bool avatarChanged = flag &&
            (previous == cache.avatarFlags.end() || previous->second != *flag);
        if (const auto path = sdk_.avatarPath(handler, clientId)) {
            const auto hint = relativeAvatarHint(path->c_str(), clientId == cache.snapshot.selfClientId);
            if (hint != member->avatarCacheHint || (avatarChanged && hint)) {
                if (flag) {
                    cache.avatarFlags[clientId] = *flag;
                }
                member->avatarCacheHint = hint;
                patch.avatarCacheHint = hint;
                changed = true;
            }
        }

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
            return {};
        }
        protocol::DeltaPayload delta;
        delta.kind = protocol::DeltaKind::MemberUpdate;
        delta.clientId = static_cast<std::uint64_t>(clientId);
        delta.timestampMs = now;
        delta.properties = std::move(patch);
        return delta;
    });
}

void PluginState::onClientSelfVariableUpdate(std::uint64_t handler, int flag, const char* oldValue,
                                             const char* newValue) {
    (void)oldValue;
    if (!newValue && flag != static_cast<int>(CLIENT_FLAG_AVATAR)) {
        return;
    }
    edit(handler, [&](Cache& cache, std::uint64_t now) -> std::optional<protocol::DeltaPayload> {
        auto* member = findMember(cache, static_cast<std::uint32_t>(cache.snapshot.selfClientId));
        if (!member) {
            return {};
        }
        protocol::MemberPatch patch;
        bool changed = false;

        auto applyNumericBool = [&](bool newValueBool, bool& field, std::optional<bool>& patchField) {
            if (newValueBool != field) {
                field = newValueBool;
                patchField = field;
                changed = true;
            }
        };

        if (flag == static_cast<int>(CLIENT_FLAG_AVATAR)) {
            const auto id = static_cast<std::uint32_t>(member->clientId);
            const auto path = sdk_.avatarPath(handler, id);
            if (!path) {
                return {};
            }
            if (newValue) {
                cache.avatarFlags[id] = newValue;
            }
            member->avatarCacheHint = relativeAvatarHint(path->c_str(), true);
            patch.avatarCacheHint = member->avatarCacheHint;
            changed = true;
        } else if (flag == static_cast<int>(CLIENT_NICKNAME)) {
            if (std::string(newValue) != member->nickname) {
                member->nickname = newValue;
                patch.nickname = member->nickname;
                changed = true;
            }
        } else if (flag == static_cast<int>(CLIENT_FLAG_TALKING)) {
            long long parsed = 0;
            if (!parseInteger(newValue, parsed)) {
                return {};
            }
            const auto selfId = static_cast<std::uint32_t>(member->clientId);
            const bool whispering = parsed == STATUS_TALKING &&
                                    (member->talkStatus == protocol::TalkStatus::Whispering ||
                                     sdk_.clientWhispering(handler, selfId).value_or(false));
            const auto desired = mapTalkStatus(static_cast<int>(parsed),
                                               whispering);
            if (desired == protocol::TalkStatus::Silent) {
                cache.outgoingWhisper = false;
                cache.mic = protocol::MicEvidence::None;
            }
            if (!applyTalkTransition(*member, desired, now, patch)) {
                return {};
            }
                protocol::DeltaPayload delta;
            delta.kind = protocol::DeltaKind::Talk;
            delta.clientId = member->clientId;
            delta.timestampMs = now;
            delta.talkStatus = desired;
            delta.properties = std::move(patch);
            return delta;
        } else if (flag == static_cast<int>(CLIENT_INPUT_MUTED)) {
            long long parsed = 0;
            if (!parseInteger(newValue, parsed)) {
                return {};
            }
            applyNumericBool(parsed == MUTEINPUT_MUTED, member->inputMuted, patch.inputMuted);
        } else if (flag == static_cast<int>(CLIENT_OUTPUT_MUTED)) {
            long long parsed = 0;
            if (!parseInteger(newValue, parsed)) {
                return {};
            }
            applyNumericBool(parsed == MUTEOUTPUT_MUTED, member->outputMuted, patch.outputMuted);
        } else if (flag == static_cast<int>(CLIENT_INPUT_HARDWARE)) {
            long long parsed = 0;
            if (!parseInteger(newValue, parsed)) {
                return {};
            }
            applyNumericBool(parsed == HARDWAREINPUT_DISABLED, member->inputHardwareDisabled,
                             patch.inputHardwareDisabled);
        } else if (flag == static_cast<int>(CLIENT_AWAY)) {
            long long parsed = 0;
            if (!parseInteger(newValue, parsed)) {
                return {};
            }
            applyNumericBool(parsed != AWAY_NONE, member->away, patch.away);
        } else if (flag == static_cast<int>(CLIENT_IS_RECORDING)) {
            long long parsed = 0;
            if (!parseInteger(newValue, parsed)) {
                return {};
            }
            applyNumericBool(parsed != 0, member->isRecording, patch.isRecording);
        } else if (flag == static_cast<int>(CLIENT_IS_PRIORITY_SPEAKER)) {
            long long parsed = 0;
            if (!parseInteger(newValue, parsed)) {
                return {};
            }
            applyNumericBool(parsed != 0, member->prioritySpeaker, patch.prioritySpeaker);
        } else {
            return {};
        }

        if (!changed) {
            return {};
        }
        protocol::DeltaPayload delta;
        delta.kind = protocol::DeltaKind::MemberUpdate;
        delta.clientId = member->clientId;
        delta.timestampMs = now;
        delta.properties = std::move(patch);
        return delta;
    });
}

}  // namespace ts_overlay::state
