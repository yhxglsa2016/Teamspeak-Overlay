#include "plugin/plugin_runtime.h"
#include "protocol/messages.h"
#include "sdk/ts3_sdk.h"
#include "state/plugin_state.h"

#include <ts3_functions.h>

#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <future>
#include <map>
#include <set>
#include <stdexcept>
#include <string>
#include <vector>

extern "C" {
const char* ts3plugin_name();
const char* ts3plugin_version();
int ts3plugin_apiVersion();
const char* ts3plugin_author();
const char* ts3plugin_description();
void ts3plugin_setFunctionPointers(const TS3Functions funcs);
int ts3plugin_init();
void ts3plugin_shutdown();
void ts3plugin_currentServerConnectionChanged(uint64 serverConnectionHandlerID);
void ts3plugin_onConnectStatusChangeEvent(uint64 serverConnectionHandlerID, int newStatus,
                                          unsigned int errorNumber);
void ts3plugin_onServerStopEvent(uint64 serverConnectionHandlerID, const char* shutdownMessage);
void ts3plugin_onTalkStatusChangeEvent(uint64 serverConnectionHandlerID, int status,
                                       int isReceivedWhisper, anyID clientID);
void ts3plugin_onClientMoveEvent(uint64 serverConnectionHandlerID, anyID clientID,
                                 uint64 oldChannelID, uint64 newChannelID, int visibility,
                                 const char* moveMessage);
void ts3plugin_onClientMoveMovedEvent(uint64 serverConnectionHandlerID, anyID clientID,
                                      uint64 oldChannelID, uint64 newChannelID, int visibility,
                                      anyID moverID, const char* moverName,
                                      const char* moverUniqueIdentifier, const char* moveMessage);
void ts3plugin_onClientMoveTimeoutEvent(uint64 serverConnectionHandlerID, anyID clientID,
                                        uint64 oldChannelID, uint64 newChannelID, int visibility,
                                        const char* timeoutMessage);
void ts3plugin_onClientMoveSubscriptionEvent(uint64 serverConnectionHandlerID, anyID clientID,
                                             uint64 oldChannelID, uint64 newChannelID,
                                             int visibility);
void ts3plugin_onClientKickFromChannelEvent(uint64 serverConnectionHandlerID, anyID clientID,
                                            uint64 oldChannelID, uint64 newChannelID,
                                            int visibility, anyID kickerID, const char* kickerName,
                                            const char* kickerUniqueIdentifier,
                                            const char* kickMessage);
void ts3plugin_onClientKickFromServerEvent(uint64 serverConnectionHandlerID, anyID clientID,
                                           uint64 oldChannelID, uint64 newChannelID, int visibility,
                                           anyID kickerID, const char* kickerName,
                                           const char* kickerUniqueIdentifier,
                                           const char* kickMessage);
void ts3plugin_onClientBanFromServerEvent(uint64 serverConnectionHandlerID, anyID clientID,
                                          uint64 oldChannelID, uint64 newChannelID, int visibility,
                                          anyID kickerID, const char* kickerName,
                                          const char* kickerUniqueIdentifier, uint64 time,
                                          const char* kickMessage);
void ts3plugin_onChannelSubscribeEvent(uint64 serverConnectionHandlerID, uint64 channelID);
void ts3plugin_onChannelSubscribeFinishedEvent(uint64 serverConnectionHandlerID);
void ts3plugin_onChannelUnsubscribeEvent(uint64 serverConnectionHandlerID, uint64 channelID);
void ts3plugin_onUpdateChannelEvent(uint64 serverConnectionHandlerID, uint64 channelID);
void ts3plugin_onUpdateChannelEditedEvent(uint64 serverConnectionHandlerID, uint64 channelID,
                                          anyID invokerID, const char* invokerName,
                                          const char* invokerUniqueIdentifier);
void ts3plugin_onUpdateClientEvent(uint64 serverConnectionHandlerID, anyID clientID,
                                   anyID invokerID, const char* invokerName,
                                   const char* invokerUniqueIdentifier);
void ts3plugin_onClientSelfVariableUpdateEvent(uint64 serverConnectionHandlerID, int flag,
                                               const char* oldValue, const char* newValue);
}

using namespace ts_overlay;

namespace {

class TestFailure : public std::runtime_error {
public:
    explicit TestFailure(const std::string& message) : std::runtime_error(message) {}
};

void check(bool condition, const std::string& message) {
    if (!condition) {
        throw TestFailure(message);
    }
}

struct FakeClient {
    std::string nickname;
    std::optional<std::string> avatarPath;
    std::optional<std::string> avatarFlag;
    int talking = 0;
    int whispering = 0;
    int receivingWhisper = 0;
    int inputMuted = MUTEINPUT_NONE;
    int outputMuted = MUTEOUTPUT_NONE;
    int inputHardware = HARDWAREINPUT_ENABLED;
    int away = AWAY_NONE;
    int isRecording = 0;
    int prioritySpeaker = 0;
};

struct FakeHandler {
    int status = STATUS_CONNECTION_ESTABLISHED;
    anyID selfClientId = 0;
    std::string serverName;
    std::map<anyID, FakeClient> clients;
    std::map<anyID, std::uint64_t> clientChannels;
    std::map<std::uint64_t, std::string> channelNames;
};

class FakeSdk {
public:
    static FakeSdk* g_fake;

    std::map<std::uint64_t, FakeHandler> handlers;
    std::uint64_t currentHandler = 0;

    std::function<void()> duringTalkQuery;
    std::function<void()> duringEnumeration;
    std::function<void()> duringWhisperQuery;
    bool failEnumeration = false;
    bool failConnectionStatus = false;
    bool failSelfClientId = false;
    bool failChannelOfClient = false;
    bool failChannelClientList = false;
    bool failChannelName = false;
    bool failServerName = false;
    bool failWhisperQueries = false;
    std::set<std::size_t> failClientIntFlags;
    std::set<std::size_t> failClientStringFlags;
    bool allocateOnClientStringError = false;
    bool throwOnLog = false;
    bool throwOnCurrentHandler = false;
    bool throwOnConnectionStatus = false;

    std::set<void*> liveAllocations;
    std::size_t allocationCount = 0;
    std::size_t freeMemoryCount = 0;
    std::size_t invalidFreeCount = 0;
    std::vector<std::string> logMessages;

    bool memoryBalanced() const {
        return liveAllocations.empty() && allocationCount == freeMemoryCount &&
               invalidFreeCount == 0;
    }

    TS3Functions functions() const {
        TS3Functions funcs{};
        funcs.freeMemory = &FakeSdk::stubFreeMemory;
        funcs.logMessage = &FakeSdk::stubLogMessage;
        funcs.getCurrentServerConnectionHandlerID = &FakeSdk::stubCurrentHandler;
        funcs.getServerConnectionHandlerList = &FakeSdk::stubHandlerList;
        funcs.getConnectionStatus = &FakeSdk::stubConnectionStatus;
        funcs.getClientID = &FakeSdk::stubGetClientId;
        funcs.getChannelOfClient = &FakeSdk::stubGetChannelOfClient;
        funcs.getChannelClientList = &FakeSdk::stubGetChannelClientList;
        funcs.getChannelVariableAsString = &FakeSdk::stubGetChannelString;
        funcs.getServerVariableAsString = &FakeSdk::stubGetServerString;
        funcs.getClientVariableAsInt = &FakeSdk::stubGetClientInt;
        funcs.getClientVariableAsString = &FakeSdk::stubGetClientString;
        funcs.getAvatar = &FakeSdk::stubGetAvatar;
        funcs.isWhispering = &FakeSdk::stubIsWhispering;
        funcs.isReceivingWhisper = &FakeSdk::stubIsReceivingWhisper;
        return funcs;
    }

private:
    static unsigned stubGetAvatar(uint64 handler, anyID client, char* path, std::size_t capacity) {
        const auto& entry = g_fake->handlers.at(handler).clients.at(client);
        if (!entry.avatarPath) {
            return ERROR_parameter_invalid;
        }
        if (entry.avatarPath->size() >= capacity) {
            return ERROR_parameter_invalid;
        }
        std::copy(entry.avatarPath->begin(), entry.avatarPath->end(), path);
        path[entry.avatarPath->size()] = '\0';
        return ERROR_ok;
    }

    void* allocateRaw(std::size_t bytes) {
        void* pointer = std::malloc(bytes);
        if (pointer == nullptr) {
            throw std::bad_alloc();
        }
        liveAllocations.insert(pointer);
        ++allocationCount;
        return pointer;
    }

    char* allocateString(const std::string& value) {
        char* buffer = static_cast<char*>(allocateRaw(value.size() + 1));
        std::memcpy(buffer, value.c_str(), value.size() + 1);
        return buffer;
    }

    static unsigned int stubHandlerList(uint64** result) {
        auto& fake = *g_fake;
        if (auto hook = std::move(fake.duringEnumeration)) {
            hook();
        }
        *result = static_cast<uint64*>(fake.allocateRaw((fake.handlers.size() + 1) * sizeof(uint64)));
        auto* out = *result;
        for (const auto& entry : fake.handlers) {
            *out++ = entry.first;
        }
        *out = 0;
        return fake.failEnumeration ? ERROR_parameter_invalid : ERROR_ok;
    }

    static unsigned int stubFreeMemory(void* pointer) {
        FakeSdk* fake = g_fake;
        if (fake == nullptr) {
            return 0;
        }
        if (pointer == nullptr) {
            return ERROR_ok;
        }
        const auto it = fake->liveAllocations.find(pointer);
        if (it == fake->liveAllocations.end()) {
            ++fake->invalidFreeCount;
            return ERROR_parameter_invalid;
        }
        std::free(pointer);
        fake->liveAllocations.erase(it);
        ++fake->freeMemoryCount;
        return ERROR_ok;
    }

    static unsigned int stubLogMessage(const char* message, LogLevel, const char*, uint64) {
        FakeSdk* fake = g_fake;
        if (fake == nullptr) {
            return ERROR_ok;
        }
        if (fake->throwOnLog) {
            throw std::runtime_error("log failure");
        }
        fake->logMessages.emplace_back(message != nullptr ? message : "");
        return ERROR_ok;
    }

    static uint64 stubCurrentHandler() {
        FakeSdk* fake = g_fake;
        if (fake == nullptr) {
            return 0;
        }
        if (fake->throwOnCurrentHandler) {
            throw std::runtime_error("current handler failure");
        }
        return fake->currentHandler;
    }

    static unsigned int stubConnectionStatus(uint64 handler, int* result) {
        FakeSdk* fake = g_fake;
        if (fake == nullptr || fake->failConnectionStatus || result == nullptr) {
            return ERROR_parameter_invalid;
        }
        if (fake->throwOnConnectionStatus) {
            throw std::runtime_error("connection status failure");
        }
        const auto it = fake->handlers.find(handler);
        if (it == fake->handlers.end()) {
            return ERROR_parameter_invalid;
        }
        *result = it->second.status;
        return ERROR_ok;
    }

    static unsigned int stubGetClientId(uint64 handler, anyID* result) {
        FakeSdk* fake = g_fake;
        if (fake == nullptr || fake->failSelfClientId || result == nullptr) {
            return ERROR_parameter_invalid;
        }
        const auto it = fake->handlers.find(handler);
        if (it == fake->handlers.end()) {
            return ERROR_parameter_invalid;
        }
        *result = it->second.selfClientId;
        return ERROR_ok;
    }

    static unsigned int stubGetChannelOfClient(uint64 handler, anyID clientId, uint64* result) {
        FakeSdk* fake = g_fake;
        if (fake == nullptr || fake->failChannelOfClient || result == nullptr) {
            return ERROR_parameter_invalid;
        }
        const auto handlerIt = fake->handlers.find(handler);
        if (handlerIt == fake->handlers.end()) {
            return ERROR_parameter_invalid;
        }
        const auto it = handlerIt->second.clientChannels.find(clientId);
        if (it == handlerIt->second.clientChannels.end()) {
            return ERROR_parameter_invalid;
        }
        *result = it->second;
        return ERROR_ok;
    }

    static unsigned int stubGetChannelClientList(uint64 handler, uint64 channelId, anyID** result) {
        FakeSdk* fake = g_fake;
        if (fake == nullptr || fake->failChannelClientList || result == nullptr) {
            return ERROR_parameter_invalid;
        }
        const auto handlerIt = fake->handlers.find(handler);
        if (handlerIt == fake->handlers.end()) {
            return ERROR_parameter_invalid;
        }
        std::vector<anyID> ids;
        for (const auto& entry : handlerIt->second.clients) {
            const auto channelIt = handlerIt->second.clientChannels.find(entry.first);
            if (channelIt != handlerIt->second.clientChannels.end() &&
                channelIt->second == channelId) {
                ids.push_back(entry.first);
            }
        }
        anyID* array = static_cast<anyID*>(fake->allocateRaw(sizeof(anyID) * (ids.size() + 1)));
        for (std::size_t i = 0; i < ids.size(); ++i) {
            array[i] = ids[i];
        }
        array[ids.size()] = 0;
        *result = array;
        return ERROR_ok;
    }

    static unsigned int stubGetChannelString(uint64 handler, uint64 channelId, std::size_t flag,
                                             char** result) {
        FakeSdk* fake = g_fake;
        if (fake == nullptr || fake->failChannelName || result == nullptr ||
            flag != static_cast<std::size_t>(CHANNEL_NAME)) {
            return ERROR_parameter_invalid;
        }
        const auto handlerIt = fake->handlers.find(handler);
        if (handlerIt == fake->handlers.end()) {
            return ERROR_parameter_invalid;
        }
        const auto it = handlerIt->second.channelNames.find(channelId);
        if (it == handlerIt->second.channelNames.end()) {
            return ERROR_parameter_invalid;
        }
        *result = fake->allocateString(it->second);
        return ERROR_ok;
    }

    static unsigned int stubGetServerString(uint64 handler, std::size_t flag, char** result) {
        FakeSdk* fake = g_fake;
        if (fake == nullptr || fake->failServerName || result == nullptr ||
            flag != static_cast<std::size_t>(VIRTUALSERVER_NAME)) {
            return ERROR_parameter_invalid;
        }
        const auto it = fake->handlers.find(handler);
        if (it == fake->handlers.end()) {
            return ERROR_parameter_invalid;
        }
        *result = fake->allocateString(it->second.serverName);
        return ERROR_ok;
    }

    static unsigned int stubGetClientInt(uint64 handler, anyID clientId, std::size_t flag,
                                         int* result) {
        FakeSdk* fake = g_fake;
        if (fake == nullptr || result == nullptr) {
            return ERROR_parameter_invalid;
        }
        if (fake->failClientIntFlags.count(flag) != 0) {
            return ERROR_parameter_invalid;
        }
        const auto handlerIt = fake->handlers.find(handler);
        if (handlerIt == fake->handlers.end()) {
            return ERROR_parameter_invalid;
        }
        const auto clientIt = handlerIt->second.clients.find(clientId);
        if (clientIt == handlerIt->second.clients.end()) {
            return ERROR_parameter_invalid;
        }
        const FakeClient& client = clientIt->second;
        if (flag == static_cast<std::size_t>(CLIENT_FLAG_TALKING)) {
            *result = client.talking;
            if (auto hook = std::move(fake->duringTalkQuery)) {
                hook();
            }
        } else if (flag == static_cast<std::size_t>(CLIENT_INPUT_MUTED)) {
            *result = client.inputMuted;
        } else if (flag == static_cast<std::size_t>(CLIENT_OUTPUT_MUTED)) {
            *result = client.outputMuted;
        } else if (flag == static_cast<std::size_t>(CLIENT_INPUT_HARDWARE)) {
            *result = client.inputHardware;
        } else if (flag == static_cast<std::size_t>(CLIENT_AWAY)) {
            *result = client.away;
        } else if (flag == static_cast<std::size_t>(CLIENT_IS_RECORDING)) {
            *result = client.isRecording;
        } else if (flag == static_cast<std::size_t>(CLIENT_IS_PRIORITY_SPEAKER)) {
            *result = client.prioritySpeaker;
        } else {
            return ERROR_parameter_invalid;
        }
        return ERROR_ok;
    }

    static unsigned int stubGetClientString(uint64 handler, anyID clientId, std::size_t flag,
                                            char** result) {
        FakeSdk* fake = g_fake;
        if (fake == nullptr || result == nullptr ||
            (flag != static_cast<std::size_t>(CLIENT_NICKNAME) && flag != CLIENT_FLAG_AVATAR)) {
            return ERROR_parameter_invalid;
        }
        if (fake->failClientStringFlags.count(flag) != 0) {
            if (fake->allocateOnClientStringError) {
                *result = fake->allocateString("should-be-freed");
            }
            return ERROR_parameter_invalid;
        }
        const auto handlerIt = fake->handlers.find(handler);
        if (handlerIt == fake->handlers.end()) {
            return ERROR_parameter_invalid;
        }
        const auto clientIt = handlerIt->second.clients.find(clientId);
        if (clientIt == handlerIt->second.clients.end()) {
            return ERROR_parameter_invalid;
        }
        if (flag == CLIENT_FLAG_AVATAR) {
            if (!clientIt->second.avatarFlag) return ERROR_parameter_invalid;
            *result = fake->allocateString(*clientIt->second.avatarFlag);
            return ERROR_ok;
        }
        *result = fake->allocateString(clientIt->second.nickname);
        return ERROR_ok;
    }

    static unsigned int stubIsWhispering(uint64 handler, anyID clientId, int* result) {
        FakeSdk* fake = g_fake;
        if (fake == nullptr || result == nullptr || fake->failWhisperQueries) {
            return ERROR_parameter_invalid;
        }
        const auto handlerIt = fake->handlers.find(handler);
        if (handlerIt == fake->handlers.end()) {
            return ERROR_parameter_invalid;
        }
        const auto clientIt = handlerIt->second.clients.find(clientId);
        if (clientIt == handlerIt->second.clients.end()) {
            return ERROR_parameter_invalid;
        }
        *result = clientIt->second.whispering;
        if (auto hook = std::move(fake->duringWhisperQuery)) {
            hook();
        }
        return ERROR_ok;
    }

    static unsigned int stubIsReceivingWhisper(uint64 handler, anyID clientId, int* result) {
        FakeSdk* fake = g_fake;
        if (fake == nullptr || result == nullptr || fake->failWhisperQueries) {
            return ERROR_parameter_invalid;
        }
        const auto handlerIt = fake->handlers.find(handler);
        if (handlerIt == fake->handlers.end()) {
            return ERROR_parameter_invalid;
        }
        const auto clientIt = handlerIt->second.clients.find(clientId);
        if (clientIt == handlerIt->second.clients.end()) {
            return ERROR_parameter_invalid;
        }
        *result = clientIt->second.receivingWhisper;
        return ERROR_ok;
    }
};

FakeSdk* FakeSdk::g_fake = nullptr;

FakeClient makeClient(const std::string& nickname) {
    FakeClient client;
    client.nickname = nickname;
    return client;
}

void configureStandardHandler(FakeSdk& fake, std::uint64_t handlerId = 7) {
    FakeHandler& handler = fake.handlers[handlerId];
    handler.status = STATUS_CONNECTION_ESTABLISHED;
    handler.selfClientId = 5;
    handler.serverName = "Test Server";
    handler.channelNames[100] = "大厅";
    handler.channelNames[200] = "其他频道";
    handler.clients[5] = makeClient("Me");
    handler.clientChannels[5] = 100;
    FakeClient alice = makeClient("Alice");
    alice.inputMuted = MUTEINPUT_MUTED;
    alice.outputMuted = MUTEOUTPUT_MUTED;
    alice.inputHardware = HARDWAREINPUT_DISABLED;
    alice.away = AWAY_ZZZ;
    alice.isRecording = 1;
    alice.prioritySpeaker = 1;
    handler.clients[2] = alice;
    handler.clientChannels[2] = 100;
    handler.clients[9] = makeClient("Bob");
    handler.clientChannels[9] = 100;
    fake.currentHandler = handlerId;
}

struct Harness {
    FakeSdk fake;
    sdk::SdkClient sdk;
    std::vector<state::StateEvent> events;
    std::uint64_t now = 1000;
    std::function<void()> duringClock;
    state::PluginState state;

    explicit Harness(std::size_t deltaCapacity = queue::kDeltaCapacity)
        : sdk(),
          events(),
          state(sdk, [this]() {
                    if (auto hook = std::move(duringClock)) {
                        hook();
                    }
                    return now;
                },
                [this](const state::StateEvent& event) { events.push_back(event); }, deltaCapacity) {
        FakeSdk::g_fake = &fake;
        sdk.setFunctions(fake.functions());
    }

    ~Harness() {
        if (FakeSdk::g_fake == &fake) {
            FakeSdk::g_fake = nullptr;
        }
    }

    Harness(const Harness&) = delete;
    Harness& operator=(const Harness&) = delete;

    void clearEvents() { events.clear(); }

    std::vector<state::StateEvent> snapshotEvents() const {
        std::vector<state::StateEvent> result;
        for (const auto& event : events) {
            if (event.kind == state::StateEvent::Kind::Snapshot) {
                result.push_back(event);
            }
        }
        return result;
    }

    std::vector<state::StateEvent> deltaEvents() const {
        std::vector<state::StateEvent> result;
        for (const auto& event : events) {
            if (event.kind == state::StateEvent::Kind::Delta) {
                result.push_back(event);
            }
        }
        return result;
    }

    void checkMemory(const std::string& context) const {
        check(fake.memoryBalanced(), context + ": SDK 内存分配与 freeMemory 数量不一致");
    }
};

const protocol::SnapshotMember& memberById(const protocol::SnapshotPayload& snapshot,
                                           std::uint64_t clientId) {
    for (const auto& member : snapshot.members) {
        if (member.clientId == clientId) {
            return member;
        }
    }
    throw TestFailure("快照中缺少成员 " + std::to_string(clientId));
}

void testInitSnapshotWhileInChannel() {
    Harness harness;
    configureStandardHandler(harness.fake);
    harness.fake.handlers.at(7).clients.at(5).talking = 1;
    harness.fake.handlers.at(7).clients.at(9).talking = 1;
    harness.state.initialize();

    check(harness.state.tryNextEvent()->revision == 1, "首份发送基线从 revision 1 起");
    const auto& snapshot = harness.state.snapshot();
    check(snapshot.syncState == protocol::SyncState::Ready, "T301 快照应为 Ready");
    check(snapshot.connectionId == 1, "connectionId 应为首个分配的世代");
    check(snapshot.selfClientId == 5, "selfClientId 应为 5");
    check(snapshot.channelId == 100, "channelId 应为 100");
    check(snapshot.serverName && *snapshot.serverName == "Test Server", "serverName 不应缺失");
    check(snapshot.channelName && *snapshot.channelName == "大厅", "channelName 不应缺失");
    check(snapshot.revision == 1, "首次快照 revision 应为 1");
    check(snapshot.updatedAtMs == 1000, "updatedAtMs 应使用注入时钟");
    check(snapshot.members.size() == 3, "频道应有 3 个成员");
    check(snapshot.members[0].clientId == 2 && snapshot.members[1].clientId == 5 &&
              snapshot.members[2].clientId == 9,
          "成员应按 clientId 升序排序");

    const auto& alice = memberById(snapshot, 2);
    check(alice.nickname == "Alice", "昵称应深拷贝");
    check(!alice.isSelf, "Alice 不是自己");
    check(alice.inputMuted && alice.outputMuted, "Alice 应闭麦且闭耳");
    check(alice.inputHardwareDisabled, "CLIENT_INPUT_HARDWARE == 0 应映射为 inputHardwareDisabled");
    check(alice.away && alice.isRecording && alice.prioritySpeaker,
          "Alice 应处于暂离、录音、优先发言者状态");
    check(alice.talkStatus == protocol::TalkStatus::Silent, "Alice 初始应沉默");
    check(!alice.talkStartedAtMs && !alice.lastTalkEndedAtMs, "初始时间戳应为空");

    const auto& me = memberById(snapshot, 5);
    check(me.isSelf && me.nickname == "Me", "自身成员标记错误");
    const auto& bob = memberById(snapshot, 9);
    check(me.talkStatus == protocol::TalkStatus::Talking && me.talkStartedAtMs == 1000,
          "初始快照应采集自身 CLIENT_FLAG_TALKING");
    check(bob.talkStatus == protocol::TalkStatus::Talking && bob.talkStartedAtMs == 1000,
          "初始快照应采集远端 CLIENT_FLAG_TALKING");
    check(!me.inputMuted && !me.outputMuted && !me.inputHardwareDisabled && !me.away &&
              !me.isRecording && !me.prioritySpeaker,
          "自身默认属性应为 false");
    check(harness.state.voiceSessionId() == 1, "首次会话 voiceSessionId 应为 1");

    const auto snapshotEvents = harness.snapshotEvents();
    check(snapshotEvents.size() == 1, "初始化应发出一个快照事件");
    check(snapshotEvents[0].voiceSessionId == 1, "快照事件会话号应为 1");
    check(harness.deltaEvents().empty(), "初始化不应产生增量事件");

    const std::string encoded = protocol::encodeSnapshotPayload(snapshot);
    protocol::SnapshotPayload parsed;
    check(protocol::parseSnapshotPayloadText(encoded, parsed), "快照应能通过协议编解码往返");
    check(parsed.members.size() == 3 && parsed.channelId == 100, "快照协议往返内容不一致");
    harness.checkMemory("初始化快照");
}

void testInitWithoutConnection() {
    Harness harness;
    configureStandardHandler(harness.fake);
    harness.fake.handlers[7].status = STATUS_CONNECTING;
    harness.state.initialize();
    const auto& snapshot = harness.state.snapshot();
    check(snapshot.syncState == protocol::SyncState::Invalidated, "未建立连接应为 Invalidated");
    check(snapshot.connectionId == 0, "未建立的 Handler 不分配连接 ID");
    check(snapshot.members.empty(), "未就绪快照不应包含成员");
    check(harness.state.currentHandler() == 7, "仍应记录当前 Handler");
    harness.checkMemory("未连接初始化");

    Harness noHandler;
    noHandler.fake.currentHandler = 0;
    noHandler.state.initialize();
    check(noHandler.state.snapshot().syncState == protocol::SyncState::Invalidated,
          "无 Handler 时应为 Invalidated");
    check(noHandler.state.snapshot().connectionId == 0, "无 Handler 时 connectionId 为 0");
    check(noHandler.state.currentHandler() == 0, "无 Handler 时当前 Handler 应为 0");
    noHandler.checkMemory("无 Handler 初始化");
}

void checkReceivedWhisperSurvivesOrdinaryStop(bool sdkReportsReceiving) {
    Harness harness;
    configureStandardHandler(harness.fake);
    harness.state.initialize();
    auto& sender = harness.fake.handlers[7].clients[9];

    harness.now = 1300;
    harness.state.onTalkStatusChange(7, STATUS_TALKING, 0, 9);
    harness.now = 1400;
    sender.receivingWhisper = sdkReportsReceiving ? 1 : 0;
    sender.talking = 1;
    harness.state.onTalkStatusChange(7, STATUS_TALKING, 1, 9);
    harness.clearEvents();

    harness.now = 1560;
    harness.state.onTalkStatusChange(7, STATUS_NOT_TALKING, 0, 9);
    const auto during = memberById(harness.state.snapshot(), 9);
    check(during.talkStatus == protocol::TalkStatus::Whispering,
          "普通发言停止时仍在接收耳语，应保留耳语高亮");
    check(during.talkStartedAtMs == 1300 && !during.lastTalkEndedAtMs,
          "普通发言停止不得改写耳语计时");
    check(harness.deltaEvents().empty(), "显示未变化时不得发布停止增量");

    harness.now = 1800;
    // An explicit whisper stop wins even when the SDK getter still lags.
    harness.state.onTalkStatusChange(7, STATUS_NOT_TALKING, 1, 9);
    const auto ended = memberById(harness.state.snapshot(), 9);
    check(ended.talkStatus == protocol::TalkStatus::Silent && ended.lastTalkEndedAtMs == 1800,
          "明确耳语停止必须清除高亮并记录时间");
    sender.receivingWhisper = 0;
    harness.now = 1900;
    harness.state.onTalkStatusChange(7, STATUS_TALKING, 0, 9);
    check(memberById(harness.state.snapshot(), 9).talkStatus == protocol::TalkStatus::Talking,
          "耳语结束后普通发言应恢复绿色");
}

void testReceivedWhisperSurvivesOrdinaryStop() {
    checkReceivedWhisperSurvivesOrdinaryStop(true);
    checkReceivedWhisperSurvivesOrdinaryStop(false);
}

void testTalkStatusEnumAndTimestamps() {
    Harness harness;
    configureStandardHandler(harness.fake);
    harness.state.initialize();
    harness.clearEvents();

    harness.now = 1200;
    harness.state.onTalkStatusChange(7, STATUS_TALKING, 0, 2);
    const auto alice = memberById(harness.state.snapshot(), 2);
    check(alice.talkStatus == protocol::TalkStatus::Talking, "TALKING 应映射为 talking");
    check(alice.talkStartedAtMs && *alice.talkStartedAtMs == 1200, "开始发言时间应为 1200");
    check(!alice.lastTalkEndedAtMs, "发言中 lastTalkEndedAtMs 应为空");
    auto deltas = harness.deltaEvents();
    check(deltas.size() == 1, "发言变化应产生 1 个 delta");
    const auto& talkDelta = *deltas[0].delta;
    check(talkDelta.kind == protocol::DeltaKind::Talk, "delta 类型应为 talk");
    check(talkDelta.clientId == 2 && talkDelta.timestampMs == 1200, "talk delta 字段错误");
    check(talkDelta.talkStatus && *talkDelta.talkStatus == protocol::TalkStatus::Talking,
          "talk delta 应携带 talkStatus");
    check(talkDelta.properties && talkDelta.properties->talkStartedAtMs &&
              *talkDelta.properties->talkStartedAtMs &&
              **talkDelta.properties->talkStartedAtMs == 1200,
          "talk delta 应携带开始时间补丁");

    harness.clearEvents();
    harness.now = 1300;
    harness.state.onTalkStatusChange(7, STATUS_TALKING, 0, 2);
    check(harness.deltaEvents().empty(), "重复 TALKING 不应产生 delta");
    check(*memberById(harness.state.snapshot(), 2).talkStartedAtMs == 1200,
          "重复 TALKING 不应重置开始时间");

    harness.now = 1400;
    harness.state.onTalkStatusChange(7, STATUS_TALKING, 1, 9);
    const auto bob = memberById(harness.state.snapshot(), 9);
    check(bob.talkStatus == protocol::TalkStatus::Whispering, "耳语应映射为 whispering");
    check(*bob.talkStartedAtMs == 1400, "耳语开始时间应为 1400");

    harness.now = 1500;
    harness.state.onTalkStatusChange(7, STATUS_TALKING_WHILE_DISABLED, 0, 2);
    const auto mutedAlice = memberById(harness.state.snapshot(), 2);
    check(mutedAlice.talkStatus == protocol::TalkStatus::Silent,
          "STATUS_TALKING_WHILE_DISABLED 应映射为 silent");
    check(!mutedAlice.talkStartedAtMs, "结束发言应清空 talkStartedAtMs");
    check(mutedAlice.lastTalkEndedAtMs && *mutedAlice.lastTalkEndedAtMs == 1500,
          "结束发言应记录 lastTalkEndedAtMs");

    harness.clearEvents();
    harness.now = 1600;
    harness.state.onTalkStatusChange(7, STATUS_NOT_TALKING, 0, 9);
    const auto endedBob = memberById(harness.state.snapshot(), 9);
    check(endedBob.talkStatus == protocol::TalkStatus::Silent, "NOT_TALKING 应为 silent");
    check(endedBob.lastTalkEndedAtMs && *endedBob.lastTalkEndedAtMs == 1600,
          "Bob 结束时间应为 1600");

    harness.clearEvents();
    harness.now = 1700;
    harness.state.onTalkStatusChange(7, STATUS_TALKING, 0, 77);
    check(harness.deltaEvents().empty(), "未知成员不应创建新成员或产生 delta");
    check(harness.state.snapshot().members.size() == 3, "未知成员不应进入快照");
    harness.checkMemory("发言状态");
}

void testClientPropertiesAndSelfVariableUpdates() {
    Harness harness;
    configureStandardHandler(harness.fake);
    harness.state.initialize();
    harness.clearEvents();

    auto& bob = harness.fake.handlers[7].clients[9];
    bob.nickname = "Bob 新昵称";
    bob.inputMuted = MUTEINPUT_MUTED;
    bob.outputMuted = MUTEOUTPUT_MUTED;
    bob.inputHardware = HARDWAREINPUT_DISABLED;
    bob.away = AWAY_ZZZ;
    bob.isRecording = 1;
    bob.prioritySpeaker = 1;
    harness.now = 2000;
    harness.state.onUpdateClient(7, 9);

    const auto updatedBob = memberById(harness.state.snapshot(), 9);
    check(updatedBob.nickname == "Bob 新昵称", "昵称更新失败");
    check(updatedBob.inputMuted && updatedBob.outputMuted && updatedBob.inputHardwareDisabled &&
              updatedBob.away && updatedBob.isRecording && updatedBob.prioritySpeaker,
          "布尔属性更新失败");
    auto deltas = harness.deltaEvents();
    check(deltas.size() == 1, "属性更新应产生 1 个 delta");
    const auto& patch = *deltas[0].delta->properties;
    check(deltas[0].delta->kind == protocol::DeltaKind::MemberUpdate, "应为 member_update delta");
    check(patch.nickname && *patch.nickname == "Bob 新昵称", "patch 应含昵称");
    check(patch.inputMuted && *patch.inputMuted, "patch 应含 inputMuted");
    check(patch.outputMuted && *patch.outputMuted, "patch 应含 outputMuted");
    check(patch.inputHardwareDisabled && *patch.inputHardwareDisabled, "patch 应含硬件禁用");
    check(patch.away && *patch.away && patch.isRecording && *patch.isRecording &&
              patch.prioritySpeaker && *patch.prioritySpeaker,
          "patch 应含其余属性");

    harness.clearEvents();
    harness.state.onUpdateClient(7, 9);
    check(harness.deltaEvents().empty(), "无变化时不应产生 delta");

    harness.fake.handlers[7].clients[9].inputHardware = HARDWAREINPUT_ENABLED;
    harness.now = 2050;
    harness.state.onUpdateClient(7, 9);
    check(!memberById(harness.state.snapshot(), 9).inputHardwareDisabled,
          "HARDWAREINPUT_ENABLED 应映射为 false");

    harness.clearEvents();
    harness.now = 2100;
    harness.state.onClientSelfVariableUpdate(7, static_cast<int>(CLIENT_INPUT_MUTED), "0", "1");
    harness.state.onClientSelfVariableUpdate(7, static_cast<int>(CLIENT_OUTPUT_MUTED), "0", "1");
    harness.state.onClientSelfVariableUpdate(7, static_cast<int>(CLIENT_INPUT_HARDWARE), "1", "0");
    harness.state.onClientSelfVariableUpdate(7, static_cast<int>(CLIENT_AWAY), "0", "1");
    harness.state.onClientSelfVariableUpdate(7, static_cast<int>(CLIENT_IS_RECORDING), "0", "1");
    harness.state.onClientSelfVariableUpdate(7, static_cast<int>(CLIENT_IS_PRIORITY_SPEAKER), "0",
                                            "1");
    harness.state.onClientSelfVariableUpdate(7, static_cast<int>(CLIENT_NICKNAME), "Me", "Me2");
    const auto self = memberById(harness.state.snapshot(), 5);
    check(self.inputMuted && self.outputMuted && self.inputHardwareDisabled && self.away &&
              self.isRecording && self.prioritySpeaker && self.nickname == "Me2",
          "自身变量更新转换失败");
    check(harness.deltaEvents().size() == 7, "7 次自身变量变化应产生 7 个 delta");

    harness.clearEvents();
    harness.now = 2200;
    harness.state.onClientSelfVariableUpdate(7, static_cast<int>(CLIENT_INPUT_HARDWARE), "0", "1");
    check(!memberById(harness.state.snapshot(), 5).inputHardwareDisabled,
          "自身硬件恢复应映射为 false");
    harness.clearEvents();
    harness.state.onClientSelfVariableUpdate(7, static_cast<int>(CLIENT_INPUT_MUTED), "1", "1");
    harness.state.onClientSelfVariableUpdate(7, static_cast<int>(CLIENT_INPUT_HARDWARE), "1", "2");
    harness.state.onClientSelfVariableUpdate(7, static_cast<int>(CLIENT_AWAY), "1", "garbage");
    harness.state.onClientSelfVariableUpdate(7, static_cast<int>(CLIENT_AWAY), "1", nullptr);
    harness.state.onClientSelfVariableUpdate(7, 9999, "0", "1");
    check(harness.deltaEvents().empty(), "无变化、非法值或未知 flag 不应产生 delta");
    harness.checkMemory("属性更新");
}

void testClientMoveEventsAndSelfChannelReset() {
    Harness harness;
    configureStandardHandler(harness.fake);
    harness.state.initialize();
    harness.clearEvents();

    auto& handler = harness.fake.handlers[7];
    handler.clients[6] = makeClient("Carol");
    handler.clientChannels[6] = 200;
    harness.now = 3000;
    harness.state.onClientMove(7, 6, 200, 100, ENTER_VISIBILITY, "joined");
    const auto joined = memberById(harness.state.snapshot(), 6);
    check(joined.nickname == "Carol" && !joined.isSelf, "onClientMove 进入频道成员错误");
    auto deltas = harness.deltaEvents();
    check(deltas.size() == 1 && deltas[0].delta->kind == protocol::DeltaKind::MemberJoined,
          "进入频道应产生 member_joined delta");
    check(deltas[0].delta->member && deltas[0].delta->member->clientId == 6,
          "member_joined 应携带完整成员");

    harness.clearEvents();
    harness.now = 3010;
    handler.clientChannels[6] = 200;
    harness.state.onClientMoveMoved(7, 6, 100, 200, RETAIN_VISIBILITY, "moved");
    deltas = harness.deltaEvents();
    check(deltas.size() == 1 && deltas[0].delta->kind == protocol::DeltaKind::MemberLeft,
          "被移动离开应产生 member_left delta");
    check(deltas[0].delta->reason && *deltas[0].delta->reason == "moved",
          "离开原因应为 moved");

    handler.clients[10] = makeClient("Ten");
    handler.clientChannels[10] = 100;
    harness.state.onClientMove(7, 10, 0, 100, ENTER_VISIBILITY, nullptr);
    harness.clearEvents();
    harness.now = 3020;
    handler.clientChannels[10] = 0;
    harness.state.onClientMoveTimeout(7, 10, 100, 0, LEAVE_VISIBILITY, nullptr);
    deltas = harness.deltaEvents();
    check(deltas.size() == 1 && deltas[0].delta->reason &&
              *deltas[0].delta->reason == "timeout",
          "超时离开原因应为 timeout");
    check(harness.state.snapshot().members.size() == 3, "超时成员应从快照移除");

    handler.clients[11] = makeClient("Eleven");
    handler.clientChannels[11] = 100;
    harness.state.onClientMove(7, 11, 0, 100, ENTER_VISIBILITY, nullptr);
    harness.clearEvents();
    handler.clientChannels[11] = 200;
    harness.state.onClientKickFromChannel(7, 11, 100, 200, RETAIN_VISIBILITY, "kick");
    deltas = harness.deltaEvents();
    check(deltas.size() == 1 && deltas[0].delta->reason &&
              *deltas[0].delta->reason == "kick_channel",
          "频道踢出原因应为 kick_channel");

    handler.clients[12] = makeClient("Twelve");
    handler.clientChannels[12] = 100;
    harness.state.onClientMove(7, 12, 0, 100, ENTER_VISIBILITY, nullptr);
    harness.clearEvents();
    handler.clientChannels[12] = 0;
    harness.state.onClientKickFromServer(7, 12, 100, 0, LEAVE_VISIBILITY, "kick");
    deltas = harness.deltaEvents();
    check(deltas.size() == 1 && deltas[0].delta->reason &&
              *deltas[0].delta->reason == "kick_server",
          "服务器踢出原因应为 kick_server");

    handler.clients[13] = makeClient("Thirteen");
    handler.clientChannels[13] = 100;
    harness.state.onClientMove(7, 13, 0, 100, ENTER_VISIBILITY, nullptr);
    harness.clearEvents();
    handler.clientChannels[13] = 0;
    harness.state.onClientBanFromServer(7, 13, 100, 0, LEAVE_VISIBILITY);
    deltas = harness.deltaEvents();
    check(deltas.size() == 1 && deltas[0].delta->reason && *deltas[0].delta->reason == "ban",
          "封禁原因应为 ban");

    harness.clearEvents();
    handler.clients[6] = makeClient("Carol");
    handler.clientChannels[6] = 300;
    harness.state.onClientMove(7, 6, 200, 300, RETAIN_VISIBILITY, nullptr);
    check(harness.deltaEvents().empty(), "非当前频道之间的移动应忽略");

    harness.clearEvents();
    harness.now = 3100;
    harness.state.onTalkStatusChange(7, STATUS_TALKING, 0, 5);
    check(memberById(harness.state.snapshot(), 5).talkStatus == protocol::TalkStatus::Talking,
          "自身发言状态应可更新");
    const std::uint64_t voiceBefore = harness.state.voiceSessionId();
    harness.clearEvents();
    handler.clientChannels[5] = 200;
    handler.clientChannels[9] = 200;
    handler.clients[9].inputMuted = MUTEINPUT_MUTED;
    (void)handler;
    harness.now = 3200;
    harness.state.onClientMove(7, 5, 100, 200, RETAIN_VISIBILITY, nullptr);
    const auto& snapshot = harness.state.snapshot();
    check(snapshot.channelId == 200 && snapshot.channelName &&
              *snapshot.channelName == "其他频道",
          "自身切频道后应重建目标频道快照");
    check(snapshot.members.size() == 3, "新频道应有自身、Bob 与被踢入的 Eleven 三个成员");
    check(harness.state.voiceSessionId() == voiceBefore + 1, "自身切频道应递增 voiceSessionId");
    check(harness.state.revision() == 0, "自身切频道应产生新快照版本");
    check(harness.deltaEvents().empty(), "自身切频道不应产生虚假进出 delta");
    check(harness.snapshotEvents().size() == 1 && harness.snapshotEvents()[0].voiceSessionId ==
                                                      harness.state.voiceSessionId(),
          "自身切频道应发布新会话快照");
    const auto& movedSelf = memberById(snapshot, 5);
    check(movedSelf.talkStatus == protocol::TalkStatus::Silent &&
              !movedSelf.talkStartedAtMs && !movedSelf.lastTalkEndedAtMs,
          "切频道后旧发言时间戳应清空");
    harness.checkMemory("成员移动");
}

void testSubscriptionAndChannelEvents() {
    Harness harness;
    configureStandardHandler(harness.fake);
    harness.state.initialize();
    const std::uint64_t initialSession = harness.state.voiceSessionId();
    const std::uint64_t initialRevision = harness.state.revision();
    harness.clearEvents();

    auto& handler = harness.fake.handlers[7];
    handler.clients[6] = makeClient("Carol");
    handler.clientChannels[6] = 100;
    harness.now = 4000;
    harness.state.onClientMoveSubscription(7, 6, 200, 100, ENTER_VISIBILITY);
    check(memberById(harness.state.snapshot(), 6).nickname == "Carol",
          "订阅可见性进入应更新快照");
    check(harness.state.voiceSessionId() == initialSession, "订阅变化不应切换语音会话");
    check(harness.state.tryNextEvent()->revision == initialRevision + 1, "订阅变化应生成新快照版本");
    check(harness.deltaEvents().empty(), "订阅可见性变化不应产生虚假动态 delta");
    check(harness.snapshotEvents().size() == 1, "订阅可见性变化应静默重建快照");

    harness.clearEvents();
    handler.clientChannels[6] = 200;
    harness.state.onClientMoveSubscription(7, 6, 100, 200, LEAVE_VISIBILITY);
    check(harness.state.snapshot().members.size() == 3, "订阅不可见应移除成员");
    check(harness.deltaEvents().empty(), "订阅不可见不应产生 member_left delta");
    check(harness.state.voiceSessionId() == initialSession, "订阅不可见不应切换语音会话");

    harness.clearEvents();
    handler.channelNames[100] = "大厅-改";
    harness.state.onChannelSubscribe(7, 100);
    harness.state.onChannelSubscribeFinished(7);
    harness.state.onChannelUnsubscribe(7, 100);
    const auto snaps = harness.snapshotEvents();
    check(snaps.size() == 3, "三个订阅事件应各自静默重建快照");
    check(harness.deltaEvents().empty(), "频道订阅事件不应产生 delta");
    check(harness.state.voiceSessionId() == initialSession, "频道订阅事件不应切换语音会话");
    check(harness.state.snapshot().channelName &&
              *harness.state.snapshot().channelName == "大厅-改",
          "频道订阅重建应读取最新频道名");

    harness.clearEvents();
    const std::uint64_t revisionBeforeUpdate = harness.state.revision();
    handler.channelNames[100] = "大厅-编辑1";
    harness.state.onUpdateChannel(7, 100);
    check(harness.state.snapshot().channelName &&
              *harness.state.snapshot().channelName == "大厅-编辑1",
          "onUpdateChannel 应更新频道名");
    handler.channelNames[100] = "大厅-编辑2";
    harness.state.onUpdateChannelEdited(7, 100);
    check(harness.state.snapshot().channelName &&
              *harness.state.snapshot().channelName == "大厅-编辑2",
          "onUpdateChannelEdited 应更新频道名");
    check(harness.state.tryNextEvent()->revision == revisionBeforeUpdate + 1, "频道更新应递增快照版本");
    check(harness.deltaEvents().empty(), "频道更新不应产生成员 delta");

    harness.clearEvents();
    handler.channelNames[200] = "其他频道-改";
    const std::uint64_t revisionBeforeOther = harness.state.revision();
    harness.state.onUpdateChannel(7, 200);
    harness.state.onUpdateChannelEdited(7, 200);
    check(harness.snapshotEvents().empty(), "非当前频道更新应忽略");
    check(harness.state.revision() == revisionBeforeOther, "非当前频道更新不应递增版本");

    harness.clearEvents();
    harness.state.onChannelSubscribe(8, 100);
    harness.state.onChannelSubscribeFinished(8);
    harness.state.onChannelUnsubscribe(8, 100);
    harness.state.onUpdateChannel(8, 100);
    harness.state.onUpdateChannelEdited(8, 100);
    harness.state.onClientMoveSubscription(8, 6, 200, 100, ENTER_VISIBILITY);
    check(harness.events.empty(), "非当前 Handler 的订阅与频道事件应忽略");
    harness.checkMemory("订阅与频道事件");
}

void testConnectionStatusAndServerStop() {
    Harness harness;
    configureStandardHandler(harness.fake);
    harness.state.initialize();
    const auto first = harness.state.tryNextEvent();
    check(first && first->connectionId == 1 && first->revision == 1, "首个连接基线错误");

    harness.state.onConnectStatusChange(7, STATUS_DISCONNECTED, 0);
    const auto removed = harness.state.tryNextEvent();
    check(removed && removed->kind == state::StateEvent::Kind::Removed &&
              removed->connectionId == first->connectionId && removed->revision == first->revision &&
              !harness.state.isReady(), "断线应终结当前 ID 和最近基线");

    harness.state.onConnectStatusChange(7, STATUS_CONNECTION_ESTABLISHED, 0);
    const auto second = harness.state.tryNextEvent();
    check(second && second->connectionId > first->connectionId && second->voiceSessionId == 1 &&
              second->revision == 1 && harness.state.isReady(), "Handler 重用必须获新世代");

    harness.state.onServerStop(7, "server shutting down");
    const auto stopped = harness.state.tryNextEvent();
    check(stopped && stopped->kind == state::StateEvent::Kind::Removed &&
              stopped->connectionId == second->connectionId, "服务器停止应移除该连接");
    harness.state.onConnectStatusChange(7, STATUS_DISCONNECTED, 0);
    check(!harness.state.tryNextEvent(), "服务器停止后的断线回调不重复移除");
    harness.checkMemory("连接状态");
}

void testMultiHandlerIsolation() {
    Harness harness;
    configureStandardHandler(harness.fake, 7);
    configureStandardHandler(harness.fake, 8);
    configureStandardHandler(harness.fake, 9);
    harness.fake.currentHandler = 7;
    harness.fake.handlers.at(9).status = STATUS_CONNECTING;
    harness.fake.handlers.at(8).clients.at(2).nickname = "Second";
    harness.state.initialize();
    check(harness.state.connectionIds() == std::vector<std::uint64_t>({1, 2}),
          "初始化应枚举全部已建立连接");
    const auto first = harness.state.tryNextEvent();
    const auto second = harness.state.tryNextEvent();
    check(first && second && first->current && !second->current &&
              memberById(*second->snapshot, 2).nickname == "Second", "后台快照归属错误");
    harness.clearEvents();
    harness.state.onTalkStatusChange(8, STATUS_TALKING, 0, 2);
    auto event = harness.state.tryNextEvent();
    check(event && event->delta && event->connectionId == second->connectionId &&
              event->delta->clientId == 2 &&
              memberById(harness.state.snapshot(), 2).talkStatus == protocol::TalkStatus::Silent,
          "后台服同 clientId 的发言不得污染前台服");
    harness.state.release(event->deltaBytes);

    harness.state.onCurrentServerConnectionChanged(8);
    check(harness.state.voiceSessionId() == second->voiceSessionId &&
              harness.state.revision() == second->revision && harness.snapshotEvents().empty(),
          "Tab 切换仅更新提示");
    check(memberById(harness.state.snapshot(), 2).talkStatus == protocol::TalkStatus::Talking,
          "Tab 切换应保留后台发言状态");

    harness.state.onServerStop(7, nullptr);
    check(harness.state.tryNextEvent()->connectionId == first->connectionId &&
              harness.state.isReady(), "后台移除不得清空前台连接");

    // Received whisper and talking while disabled do not qualify as self evidence.
    harness.state.onTalkStatusChange(8, STATUS_TALKING, 1, 5);
    check(harness.state.baseline(second->connectionId)->mic == protocol::MicEvidence::None,
          "接收耳语不能成为麦克风证据");
    harness.fake.handlers.at(8).clients.at(5).whispering = 1;
    harness.state.onTalkStatusChange(8, STATUS_TALKING, 1, 5);
    check(harness.state.baseline(second->connectionId)->mic == protocol::MicEvidence::High,
          "显式自身发送耳语应产生高可信证据");
    harness.state.onTalkStatusChange(8, STATUS_TALKING_WHILE_DISABLED, 0, 5);
    check(harness.state.baseline(second->connectionId)->mic == protocol::MicEvidence::None,
          "禁用发言应清除旧证据");
    harness.checkMemory("多 Handler 隔离");
}

void testEnumerationFailure() {
    Harness harness;
    configureStandardHandler(harness.fake);
    harness.fake.failEnumeration = true;
    harness.state.initialize();
    check(!harness.state.connectionIds() && !harness.state.healthy(),
          "枚举失败不能发布截断或空清单");
    harness.checkMemory("失败时带返回指针");
    harness.fake.failEnumeration = false;
    harness.state.onChannelSubscribeFinished(7);
    check(harness.state.connectionIds() == std::vector<std::uint64_t>({1}),
          "在宿主回调恢复完整枚举");
    harness.checkMemory("枚举重试");

    for (std::uint64_t handler = 100; handler < 164; ++handler) {
        harness.fake.handlers[handler].status = STATUS_CONNECTION_ESTABLISHED;
    }
    harness.state.shutdown();
    harness.state.initialize();
    check(!harness.state.connectionIds(), "65 个已建立 Handler 禁止提交截断清单");
    harness.fake.handlers[163].status = STATUS_DISCONNECTED;
    harness.state.onChannelSubscribeFinished(7);
    check(harness.state.connectionIds()->size() == 64, "容量恢复后应公布完整清单");
    harness.checkMemory("连接容量");

}

void testCaptureCannotOverwriteNewerCallback() {
    Harness harness;
    configureStandardHandler(harness.fake);
    harness.fake.handlers[7].clients[2].talking = 1;
    harness.state.initialize();
    const auto initial = harness.state.tryNextEvent();
    check(initial && memberById(*initial->snapshot, 2).talkStatus == protocol::TalkStatus::Talking,
          "测试应从发言状态开始");
    harness.fake.duringTalkQuery = [&] {
        // The getter already copied a now-stale 'talking' value.
        harness.fake.handlers[7].clients[2].talking = 0;
        harness.state.onTalkStatusChange(7, STATUS_NOT_TALKING, 0, 2);
    };
    harness.state.onChannelSubscribeFinished(7);
    const auto stop = harness.state.tryNextEvent();
    check(stop && stop->snapshot &&
              memberById(*stop->snapshot, 2).talkStatus == protocol::TalkStatus::Silent,
          "重入的停止发言必须领先于过期采集结果");

    harness.fake.duringTalkQuery = [&] {
        harness.state.onServerStop(7, nullptr);
        harness.state.onConnectStatusChange(7, STATUS_CONNECTION_ESTABLISHED, 0);
    };
    harness.state.onChannelSubscribeFinished(7);
    const auto removed = harness.state.tryNextEvent();
    const auto reconnected = harness.state.tryNextEvent();
    check(removed && removed->kind == state::StateEvent::Kind::Removed &&
              removed->connectionId == initial->connectionId && reconnected &&
              reconnected->connectionId > initial->connectionId && !harness.state.tryNextEvent(),
          "过期采集不得向复用同一 Handler 的新世代提交");
    harness.checkMemory("重入 SDK 采集");
}

void testSilentReentryRejectsOlderTalkEdit() {
    Harness harness;
    configureStandardHandler(harness.fake);
    harness.state.initialize();
    harness.state.tryNextEvent();
    harness.fake.handlers[7].clients[2].talking = 1;
    // onUpdateClient reads the flag before it reenters the SDK callback.
    harness.fake.duringTalkQuery = [&] {
        harness.fake.handlers[7].clients[2].talking = 0;
        harness.state.onTalkStatusChange(7, STATUS_NOT_TALKING, 0, 2);
    };
    harness.state.onUpdateClient(7, 2);
    check(memberById(harness.state.snapshot(), 2).talkStatus == protocol::TalkStatus::Silent,
          "no-op newer callback must disqualify the captured talking value");

    harness.fake.duringWhisperQuery = [&] {
        harness.state.onTalkStatusChange(7, STATUS_NOT_TALKING, 0, 5);
    };
    harness.state.onTalkStatusChange(7, STATUS_TALKING, 0, 5);
    check(memberById(harness.state.snapshot(), 5).talkStatus == protocol::TalkStatus::Silent &&
              harness.state.baseline(1)->mic == protocol::MicEvidence::None,
          "self-talk must discard its whisper getter result after a newer no-op stop");
}

void testSelfMoveInvalidatesBeforeCapture() {
    Harness harness;
    configureStandardHandler(harness.fake);
    harness.state.initialize();
    const auto initial = harness.state.tryNextEvent();
    auto& handler = harness.fake.handlers[7];
    handler.clientChannels[5] = 200;
    handler.clientChannels[2] = 200;
    harness.fake.duringTalkQuery = [&] {
        handler.clients[2].talking = 1;
        harness.state.onTalkStatusChange(7, STATUS_TALKING, 0, 2);
        const auto during = harness.state.baseline(initial->connectionId);
        check(during && during->voiceSessionId > initial->voiceSessionId &&
                  during->snapshot->syncState != protocol::SyncState::Ready,
              "the worker must never rebase the old channel during a self move");
    };
    harness.state.onClientMove(7, 5, 100, 200, 0, nullptr);
    const auto recovered = harness.state.tryNextEvent();
    check(recovered && recovered->snapshot &&
              recovered->snapshot->syncState == protocol::SyncState::Ready &&
              recovered->snapshot->channelId == 200 &&
              memberById(*recovered->snapshot, 2).talkStatus == protocol::TalkStatus::Talking,
          "capture must recover the new channel before the host goes quiet");

    handler.clientChannels[5] = 100;
    // The SDK still reports the wrong channel for self on both attempts.
    harness.fake.failChannelOfClient = true;
    harness.state.onClientMove(7, 5, 200, 100, 0, nullptr);
    harness.state.requestResync(initial->connectionId);
    const auto invalid = harness.state.tryNextEvent();
    check(invalid && invalid->voiceSessionId > recovered->voiceSessionId &&
              invalid->snapshot->syncState != protocol::SyncState::Ready,
          "a resync cannot resurrect the previous Ready snapshot");
}

void testMoveDoesNotRemoveReusedHandler() {
    Harness harness;
    configureStandardHandler(harness.fake);
    harness.fake.failEnumeration = true;
    harness.state.initialize();
    harness.state.onConnectStatusChange(7, STATUS_CONNECTION_ESTABLISHED, 0);
    harness.fake.failEnumeration = false;
    harness.fake.duringEnumeration = [&] {
        harness.state.onServerStop(7, nullptr);
        harness.state.onConnectStatusChange(7, STATUS_CONNECTION_ESTABLISHED, 0);
    };
    harness.state.onClientMove(7, 5, 100, 0, 0, nullptr);
    check(harness.state.connectionIds() == std::vector<std::uint64_t>({2}),
          "an old self leave must not remove the replacement connection");
}

void testPassiveAvatarLifecycle() {
    Harness harness;
    configureStandardHandler(harness.fake);
    harness.state.initialize();
    const auto initial = harness.state.tryNextEvent();
    const std::string hint = std::string(40, 'S') + R"(\clients\avatar_)" + std::string(40, 'a');
    const auto& report = [&](const char* path) { harness.state.onAvatarUpdated(7, 2, path); };
    // The callback uses UTF-8 even when the Windows account name is non-ASCII.
    wchar_t wide[2048];
    const auto length = GetEnvironmentVariableW(L"APPDATA", wide, ARRAYSIZE(wide));
    check(length > 0 && length < ARRAYSIZE(wide), "SDK harness needs an APPDATA root");
    char utf8[4096];
    const auto bytes = WideCharToMultiByte(CP_UTF8, 0, wide, static_cast<int>(length),
                                          utf8, ARRAYSIZE(utf8), nullptr, nullptr);
    check(bytes > 0, "encode synthetic cache path");
    const std::string path = std::string(utf8, bytes) + R"(\TS3Client\cache\)" + hint;
    // Successful empty SDK result models a download still in flight.
    auto& avatar = harness.fake.handlers[7].clients[2].avatarPath;
    avatar = "";
    harness.state.onUpdateClient(7, 2);
    check(!memberById(harness.state.snapshot(), 2).avatarCacheHint, "pending download has no hint");
    avatar = path;
    harness.state.onUpdateClient(7, 2);
    check(memberById(harness.state.snapshot(), 2).avatarCacheHint == hint,
          "SDK lookup can publish a cache hint without a passive callback");
    harness.clearEvents();
    auto& flag = harness.fake.handlers[7].clients[2].avatarFlag;
    flag = "first";
    harness.state.onUpdateClient(7, 2);
    auto refreshed = harness.state.tryNextEvent();
    check(refreshed && refreshed->delta->properties->avatarCacheHint == hint, "new member flag reloads same path");
    harness.state.onUpdateClient(7, 2);
    check(!harness.state.tryNextEvent(), "unchanged member flag avoids duplicate reload");
    flag = "second";
    harness.state.onUpdateClient(7, 2);
    refreshed = harness.state.tryNextEvent();
    check(refreshed && refreshed->delta->properties->avatarCacheHint == hint, "changed member flag reloads same path");
    auto& self = harness.fake.handlers[7].clients[5];
    self.avatarPath = path;
    harness.state.onClientSelfVariableUpdate(7, CLIENT_FLAG_AVATAR, "first", "second");
    refreshed = harness.state.tryNextEvent();
    check(refreshed && refreshed->delta->clientId == 5 && refreshed->delta->properties->avatarCacheHint == hint,
          "self flag triggers SDK lookup");
    avatar.reset();
    report(path.c_str());
    check(memberById(harness.state.snapshot(), 2).avatarCacheHint == hint,
          "the callback cache should retain the recognized relative hint");
    auto event = harness.state.tryNextEvent();
    check(event && event->delta && event->delta->properties->avatarCacheHint == hint,
          "passive callback publishes only its controlled relative hint");
    report(path.c_str()); // The host can overwrite the same path.
    event = harness.state.tryNextEvent();
    check(event && event->delta && event->delta->properties->avatarCacheHint == hint,
          "same-name replacement triggers another refresh");
    const std::string zeroSuffix = path.substr(0, path.size() - 40);
    self.avatarPath = zeroSuffix;
    harness.state.onClientSelfVariableUpdate(7, CLIENT_FLAG_AVATAR, "second", "third");
    event = harness.state.tryNextEvent();
    const auto selfHint = hint.substr(0, 56);
    check(event && event->delta->properties->avatarCacheHint == selfHint, "self-only short SDK path");
    harness.state.onAvatarUpdated(7, 5, zeroSuffix.c_str());
    event = harness.state.tryNextEvent();
    check(event && event->delta->properties->avatarCacheHint == selfHint, "self-only short callback");
    harness.state.onAvatarUpdated(7, 5, nullptr);
    event = harness.state.tryNextEvent();
    check(event && event->delta->properties->avatarCacheHint && !*event->delta->properties->avatarCacheHint,
          "self removal clears short path");
    self.avatarPath.reset();
    report(zeroSuffix.c_str());
    event = harness.state.tryNextEvent();
    check(event && event->delta && event->delta->properties->avatarCacheHint &&
              !*event->delta->properties->avatarCacheHint &&
              !memberById(harness.state.snapshot(), 2).avatarCacheHint,
          "a zero-suffix callback clears the old hint and never forwards the path");
    report(path.c_str());
    event = harness.state.tryNextEvent();
    check(event && event->delta && event->delta->properties->avatarCacheHint == hint,
          "a later recognized callback restores the hint");
    report(nullptr);
    event = harness.state.tryNextEvent();
    check(event && event->delta && event->delta->properties->avatarCacheHint &&
              !*event->delta->properties->avatarCacheHint,
          "null path is an explicit clear");
    report(path.c_str());
    harness.state.onChannelSubscribeFinished(7);
    check(memberById(*harness.state.baseline(initial->connectionId)->snapshot, 2).avatarCacheHint == hint,
          "same-channel baseline retains the host's mapping");
    auto& handler = harness.fake.handlers[7];
    handler.clientChannels[2] = 200;
    harness.state.onClientMove(7, 2, 100, 200, 0, nullptr);
    handler.clientChannels[2] = 100;
    harness.state.onClientMove(7, 2, 200, 100, 0, nullptr);
    check(!memberById(harness.state.snapshot(), 2).avatarCacheHint, "reused ID starts without a hint");
    report(path.c_str());
    handler.clientChannels[5] = 200;
    handler.clientChannels[2] = 200;
    harness.state.onClientMove(7, 5, 100, 200, 0, nullptr);
    check(!memberById(harness.state.snapshot(), 2).avatarCacheHint, "channel change clears old mappings");

    report(("C:\\untrusted\\" + hint).c_str());
    check(!memberById(harness.state.snapshot(), 2).avatarCacheHint, "reject foreign cache roots");
    harness.duringClock = [&] {
        harness.state.onServerStop(7, nullptr);
        harness.state.onConnectStatusChange(7, STATUS_CONNECTION_ESTABLISHED, 0);
    };
    report(path.c_str());
    check(!memberById(harness.state.snapshot(), 2).avatarCacheHint,
          "a stale avatar callback cannot update a replacement connection");
}

void testShutdownDrainsHostCapture() {
    using namespace std::chrono_literals;
    Harness harness;
    configureStandardHandler(harness.fake);
    harness.state.initialize();
    std::promise<void> entered;
    std::promise<void> proceed;
    auto resume = proceed.get_future();
    harness.fake.duringTalkQuery = [&] {
        entered.set_value();
        resume.wait();
    };
    auto capture = std::async(std::launch::async, [&] { harness.state.onChannelSubscribeFinished(7); });
    entered.get_future().wait();
    harness.state.shutdown();
    auto drain = std::async(std::launch::async, [&] { harness.state.drainHostCalls(); });
    const bool waited = drain.wait_for(30ms) == std::future_status::timeout;
    proceed.set_value();
    capture.get();
    check(waited && drain.wait_for(500ms) == std::future_status::ready &&
              !harness.state.tryNextEvent(), "停机应排空既有 SDK 查询并拒绝迟到提交");
    drain.get();
    harness.checkMemory("停机排空 SDK 采集");
}

void testSdkFailureToleranceAndBoundaries() {
    Harness harness;
    configureStandardHandler(harness.fake);
    for (std::size_t flag : {static_cast<std::size_t>(CLIENT_FLAG_TALKING),
                             static_cast<std::size_t>(CLIENT_INPUT_MUTED),
                             static_cast<std::size_t>(CLIENT_OUTPUT_MUTED),
                             static_cast<std::size_t>(CLIENT_INPUT_HARDWARE),
                             static_cast<std::size_t>(CLIENT_AWAY),
                             static_cast<std::size_t>(CLIENT_IS_RECORDING),
                             static_cast<std::size_t>(CLIENT_IS_PRIORITY_SPEAKER)}) {
        harness.fake.failClientIntFlags.insert(flag);
    }
    harness.fake.failClientStringFlags.insert(static_cast<std::size_t>(CLIENT_NICKNAME));
    harness.fake.allocateOnClientStringError = true;
    harness.fake.failChannelName = true;
    harness.fake.failServerName = true;
    harness.state.initialize();
    const auto& snapshot = harness.state.snapshot();
    check(snapshot.syncState == protocol::SyncState::Ready, "可选属性查询失败仍应就绪");
    check(!snapshot.channelName && !snapshot.serverName, "名称查询失败应回退为 null");
    check(snapshot.members.size() == 3, "属性查询失败不应丢失成员");
    const auto& member = memberById(snapshot, 2);
    check(member.nickname.empty(), "昵称查询失败应回落为空字符串");
    check(!member.inputMuted && !member.outputMuted && !member.inputHardwareDisabled &&
              !member.away && !member.isRecording && !member.prioritySpeaker,
          "布尔属性查询失败应回落为 false");
    check(harness.fake.allocationCount > 0 && harness.fake.freeMemoryCount ==
                                                 harness.fake.allocationCount,
          "失败的字符串查询返回的分配内存也应通过 freeMemory 释放");
    harness.checkMemory("可选属性查询失败");

    Harness listFailure;
    configureStandardHandler(listFailure.fake);
    listFailure.fake.failChannelClientList = true;
    listFailure.state.initialize();
    check(listFailure.state.snapshot().syncState == protocol::SyncState::Invalidated,
          "频道成员列表查询失败应标记未就绪");
    check(listFailure.state.snapshot().members.empty(), "频道成员列表失败时不应有成员");
    listFailure.checkMemory("成员列表查询失败");

    Harness noFunctions;
    TS3Functions emptyFunctions{};
    noFunctions.sdk.setFunctions(emptyFunctions);
    noFunctions.state.initialize();
    check(noFunctions.state.snapshot().syncState == protocol::SyncState::Invalidated,
          "缺少 SDK 函数指针时应安全降级为未就绪");
    noFunctions.checkMemory("空函数表");

    Harness partialFunctions;
    configureStandardHandler(partialFunctions.fake);
    TS3Functions partial = partialFunctions.fake.functions();
    partial.freeMemory = nullptr;
    partialFunctions.sdk.setFunctions(partial);
    partialFunctions.state.initialize();
    check(partialFunctions.state.snapshot().syncState == protocol::SyncState::Invalidated,
          "缺少 freeMemory 时应拒绝可能泄漏的查询");
    check(partialFunctions.fake.allocationCount == 0, "缺少 freeMemory 时不应调用分配型查询");
    partialFunctions.checkMemory("部分函数表");

    Harness updateFailure;
    configureStandardHandler(updateFailure.fake);
    updateFailure.state.initialize();
    updateFailure.clearEvents();
    updateFailure.fake.failClientStringFlags.insert(static_cast<std::size_t>(CLIENT_NICKNAME));
    updateFailure.fake.handlers[7].clients[9].nickname = "ShouldNotApply";
    updateFailure.state.onUpdateClient(7, 9);
    check(memberById(updateFailure.state.snapshot(), 9).nickname == "Bob",
          "属性查询失败不应覆盖已有昵称");
    check(updateFailure.deltaEvents().empty(), "属性查询失败且无其他变化不应产生 delta");
    updateFailure.checkMemory("更新查询失败");

    Harness boundary;
    configureStandardHandler(boundary.fake);
    FakeClient maxClient = makeClient(u8"边界😀");
    maxClient.inputHardware = HARDWAREINPUT_DISABLED;
    boundary.fake.handlers[7].clients[65535] = maxClient;
    boundary.fake.handlers[7].clientChannels[65535] = 100;
    boundary.state.initialize();
    const auto maxMember = memberById(boundary.state.snapshot(), 65535);
    check(maxMember.nickname == u8"边界😀", "最大 anyID 与 UTF-8 昵称应正确深拷贝");
    check(maxMember.inputHardwareDisabled, "最大 anyID 属性映射错误");
    boundary.fake.handlers[7].clients[65535].inputHardware = 2;
    boundary.state.onUpdateClient(7, 65535);
    check(!memberById(boundary.state.snapshot(), 65535).inputHardwareDisabled,
          "CLIENT_INPUT_HARDWARE 非 0 值应映射为 false");
    boundary.fake.handlers[7].clients[65535].inputHardware = HARDWAREINPUT_DISABLED;
    boundary.state.onUpdateClient(7, 65535);
    check(memberById(boundary.state.snapshot(), 65535).inputHardwareDisabled,
          "CLIENT_INPUT_HARDWARE == 0 边界映射错误");
    boundary.checkMemory("边界值");
}

void testRequiredQueryRecovery() {
    Harness harness;
    configureStandardHandler(harness.fake);
    auto& handler = harness.fake.handlers[7];
    harness.fake.failChannelClientList = true;
    harness.state.initialize();
    auto invalidated = harness.state.tryNextEvent();
    check(invalidated && invalidated->snapshot &&
              invalidated->snapshot->syncState == protocol::SyncState::Invalidated,
          "必需查询失败应发布 Invalidated");

    harness.fake.failChannelClientList = false;
    harness.state.onChannelSubscribeFinished(8);
    check(!harness.state.tryNextEvent(), "非当前 Handler 不应触发恢复");
    handler.status = STATUS_DISCONNECTED;
    harness.state.onChannelSubscribeFinished(7);
    check(!harness.state.isReady() && harness.state.tryNextEvent()->snapshot->syncState == protocol::SyncState::Invalidated,
          "未建立连接时订阅完成不能恢复");
    handler.status = STATUS_CONNECTION_ESTABLISHED;
    harness.state.onChannelSubscribeFinished(7);
    auto recovered = harness.state.tryNextEvent();
    check(recovered && recovered->snapshot && harness.state.isReady() &&
              recovered->snapshot->channelId == 100 && recovered->snapshot->members.size() == 3,
          "订阅完成应恢复有效快照");

    for (const bool movedByOther : {false, true}) {
        harness.fake.failSelfClientId = true;
        harness.state.onUpdateChannel(7, handler.clientChannels[5]);
        invalidated = harness.state.tryNextEvent();
        check(invalidated && invalidated->snapshot && !harness.state.isReady(),
              "自身 ID 查询失败应使频道失效");
        harness.fake.failSelfClientId = false;
        const auto oldChannel = handler.clientChannels[5];
        const auto newChannel = oldChannel == 100 ? 200u : 100u;
        handler.clientChannels[5] = newChannel;
        if (movedByOther) {
            harness.state.onClientMoveMoved(7, 5, oldChannel, newChannel, RETAIN_VISIBILITY, nullptr);
        } else {
            harness.state.onClientMove(7, 5, oldChannel, newChannel, RETAIN_VISIBILITY, nullptr);
        }
        recovered = harness.state.tryNextEvent();
        check(recovered && recovered->snapshot && harness.state.isReady() &&
                  recovered->snapshot->channelId == newChannel &&
                  memberById(*recovered->snapshot, 5).isSelf &&
                  recovered->voiceSessionId > invalidated->voiceSessionId &&
                  !harness.state.tryNextEvent(),
              "自身移动应静默恢复目标频道并开启新会话");
    }
    harness.checkMemory("必需查询恢复");
}

void testSelfWhisperCallbackOrder() {
    for (const bool selfVariableFirst : {false, true}) {
        for (const bool outgoing : {false, true}) {
            Harness harness;
            configureStandardHandler(harness.fake);
            harness.state.initialize();
            harness.clearEvents();
            auto& self = harness.fake.handlers[7].clients[5];
            self.talking = 1;
            self.whispering = outgoing ? 1 : 0;
            self.receivingWhisper = outgoing ? 0 : 1;
            const auto talk = [&]() {
                harness.state.onTalkStatusChange(7, STATUS_TALKING, self.receivingWhisper, 5);
            };
            const auto flag = [&]() {
                harness.state.onClientSelfVariableUpdate(7, CLIENT_FLAG_TALKING, "0", "1");
            };
            if (selfVariableFirst) {
                flag();
                talk();
            } else {
                talk();
                // 属性回调可先于 SDK 耳语查询结果更新。
                self.whispering = 0;
                self.receivingWhisper = 0;
                flag();
                harness.state.onUpdateClient(7, 5);
                self.whispering = outgoing ? 1 : 0;
                self.receivingWhisper = outgoing ? 0 : 1;
            }
            const auto deltas = harness.deltaEvents();
            check(deltas.size() == 1 && deltas.front().delta->talkStatus ==
                                            protocol::TalkStatus::Whispering,
                  "两类回调先后顺序均应只产生一次耳语开始增量");
            ++harness.now;
            harness.state.onChannelSubscribeFinished(7);
            const auto snapshot = harness.state.snapshot();
            const auto& member = memberById(snapshot, 5);
            check(member.talkStatus == protocol::TalkStatus::Whispering &&
                      member.talkStartedAtMs == harness.now - 1,
                  "重拍快照应保留本轮耳语状态与开始时间");
            harness.state.onClientSelfVariableUpdate(7, CLIENT_FLAG_TALKING, "1", "0");
            check(memberById(harness.state.snapshot(), 5).talkStatus ==
                      protocol::TalkStatus::Silent,
                  "本人停止发言应清除耳语状态");
        }
    }
}

void testSelfWhisperSurvivesUnavailableSdkQueries() {
    for (const bool queryFails : {false, true}) {
        for (const int stopStatus : {STATUS_NOT_TALKING, STATUS_TALKING_WHILE_DISABLED}) {
            Harness harness;
            configureStandardHandler(harness.fake);
            harness.state.initialize();
            auto& self = harness.fake.handlers[7].clients[5];
            self.talking = 1;
            self.whispering = 1;
            harness.state.onTalkStatusChange(7, STATUS_TALKING, 0, 5);
            const auto started = harness.now;
            const auto session = harness.state.voiceSessionId();
            check(memberById(harness.state.snapshot(), 5).talkStatus ==
                      protocol::TalkStatus::Whispering,
                  "SDK 已确认本人开始耳语");

            self.whispering = 0;
            harness.fake.failWhisperQueries = queryFails;
            ++harness.now;
            harness.clearEvents();
            harness.state.onTalkStatusChange(7, STATUS_TALKING, 0, 5);
            check(harness.deltaEvents().empty(), "普通发言回调不应降级已确认的本人耳语");
            harness.state.onChannelSubscribeFinished(7);
            const auto snapshot = harness.state.snapshot();
            const auto& member = memberById(snapshot, 5);
            check(harness.state.voiceSessionId() == session &&
                      member.talkStatus == protocol::TalkStatus::Whispering &&
                      member.talkStartedAtMs == started,
                  "同频道重拍应保留本人耳语及原开始时间");

            self.talking = 0;
            ++harness.now;
            harness.state.onTalkStatusChange(7, stopStatus, 0, 5);
            const auto stopped = harness.state.snapshot();
            const auto& silent = memberById(stopped, 5);
            check(silent.talkStatus == protocol::TalkStatus::Silent &&
                      !silent.talkStartedAtMs && silent.lastTalkEndedAtMs == harness.now,
                  "停止或禁用发言应清除耳语状态并记录结束时间");
            self.talking = 1;
            harness.state.onTalkStatusChange(7, STATUS_TALKING, 0, 5);
            check(memberById(harness.state.snapshot(), 5).talkStatus ==
                      protocol::TalkStatus::Talking,
                  "后续普通发言不应继承已结束的耳语状态");

            harness.state.onTalkStatusChange(7, STATUS_TALKING, 1, 5);
            harness.fake.handlers[7].clientChannels[5] = 200;
            harness.state.onClientMove(7, 5, 100, 200, RETAIN_VISIBILITY, nullptr);
            check(harness.state.voiceSessionId() == session + 1 &&
                      memberById(harness.state.snapshot(), 5).talkStatus ==
                          protocol::TalkStatus::Talking,
                  "切换频道后应按新会话的 SDK 状态建快照");
        }
    }
}

void testQueueOverflowAndRequestedResync() {
    Harness harness(2);
    configureStandardHandler(harness.fake);
    harness.state.initialize();
    const auto initial = harness.state.tryNextEvent();
    check(initial && initial->snapshot && initial->snapshot->members.size() == 3,
          "消费端必须首先收到初始快照");
    const auto session = initial->voiceSessionId;

    // The receiver already saw the start frame when the subsequent burst overflows.
    harness.state.onTalkStatusChange(7, STATUS_TALKING, 0, 2);
    const auto start = harness.state.tryNextEvent();
    check(start && start->delta && start->delta->talkStatus == protocol::TalkStatus::Talking,
          "接收端应已看到发言开始");
    harness.state.release(start->deltaBytes);
    harness.now = 1200;
    harness.state.onTalkStatusChange(7, STATUS_NOT_TALKING, 0, 2);
    auto& handler = harness.fake.handlers[7];
    handler.clients[6] = makeClient("Carol");
    handler.clientChannels[6] = 100;
    harness.state.onClientMove(7, 6, 200, 100, ENTER_VISIBILITY, nullptr);
    handler.clientChannels[9] = 200;
    harness.state.onClientMove(7, 9, 100, 200, LEAVE_VISIBILITY, nullptr);
    // A callback after overflow must still reach the recovery snapshot.
    handler.clients[6].nickname = "Carol Updated";
    harness.now = 1300;
    harness.state.onUpdateClient(7, 6);

    const auto allocations = harness.fake.allocationCount;
    const auto recovered = harness.state.tryNextEvent();
    check(recovered && recovered->snapshot && recovered->voiceSessionId == session,
          "T303 溢出后应优先收到当前会话的完整快照");
    const auto& members = recovered->snapshot->members;
    check(members.size() == 3 && members[0].clientId == 2 && members[1].clientId == 5 &&
              members[2].clientId == 6 && members[2].nickname == "Carol Updated",
          "T303 快照必须包含最新成员和属性，已离开的成员必须移除");
    check(members[0].talkStatus == protocol::TalkStatus::Silent && !members[0].talkStartedAtMs &&
              members[0].lastTalkEndedAtMs == 1200 && recovered->snapshot->updatedAtMs == 1300,
          "T303 恢复快照必须清除发言高亮并保留停止时间");
    check(recovered->revision > initial->revision &&
              !harness.state.tryNextEvent() && harness.fake.allocationCount == allocations,
          "溢出恢复应更新快照版本、清除失效增量且不查询 SDK");

    harness.state.onTalkStatusChange(7, STATUS_TALKING, 1, 6);
    harness.state.requestResync();
    harness.now = 1400;
    harness.state.onTalkStatusChange(7, STATUS_NOT_TALKING, 0, 6);
    const auto requested = harness.state.waitNextEvent(std::chrono::milliseconds(100));
    check(requested && requested->snapshot && requested->voiceSessionId == session &&
              requested->revision > recovered->revision &&
              memberById(*requested->snapshot, 6).lastTalkEndedAtMs == 1400 &&
              !harness.state.tryNextEvent(),
          "外部请求应丢弃待发增量并优先读取请求后的最新缓存");
    harness.state.onTalkStatusChange(7, STATUS_TALKING, 0, 6);
    const auto resumed = harness.state.tryNextEvent();
    check(resumed && resumed->delta && resumed->voiceSessionId == session &&
              resumed->delta->clientId == 6,
          "恢复快照取出后应继续推送当前会话的新增量");
    harness.checkMemory("T303 与主动重同步");
}

void testQueueSnapshotIsolation() {
    Harness harness;
    configureStandardHandler(harness.fake, 7);
    configureStandardHandler(harness.fake, 8);
    harness.fake.currentHandler = 7;
    harness.state.initialize();
    const auto first = harness.state.tryNextEvent();
    const auto second = harness.state.tryNextEvent();
    check(first && second && first->snapshot && second->snapshot, "两服应各有初始基线");
    harness.state.onTalkStatusChange(7, STATUS_TALKING, 0, 2);
    harness.state.onTalkStatusChange(8, STATUS_TALKING, 0, 2);
    harness.fake.handlers[8].clientChannels[5] = 200;
    harness.state.onClientMove(8, 5, 100, 200, RETAIN_VISIBILITY, nullptr);
    auto event = harness.state.tryNextEvent();
    check(event && event->connectionId == first->connectionId && event->delta,
          "其他服切频道不应清空本服待发增量");
    harness.state.release(event->deltaBytes);
    event = harness.state.tryNextEvent();
    check(event && event->connectionId == second->connectionId && event->snapshot &&
              event->snapshot->channelId == 200 && event->revision == 1 &&
              event->voiceSessionId == second->voiceSessionId + 1 && !harness.state.tryNextEvent(),
          "自身切频道应建立新语音会话并替换本服旧增量");
    harness.state.shutdown();
    harness.state.drainHostCalls();
    harness.state.requestResync();
    check(!harness.state.tryNextEvent(), "停机后拒绝重同步");
    harness.state.initialize();
    check(harness.state.tryNextEvent()->connectionId > second->connectionId,
          "插件重新初始化不得复用旧 ID");
}

void testExportedCallbacksAndExceptionGuard() {
    plugin::PluginRuntime& runtime = plugin::globalRuntime();
    runtime.setEventHandler(nullptr);
    runtime.shutdown();

    FakeSdk fake;
    FakeSdk::g_fake = &fake;
    configureStandardHandler(fake);
    fake.handlers[7].clients[10] = makeClient("Ten");
    fake.handlers[7].clientChannels[10] = 100;
    fake.handlers[7].clients[11] = makeClient("Eleven");
    fake.handlers[7].clientChannels[11] = 100;
    fake.handlers[7].clients[12] = makeClient("Twelve");
    fake.handlers[7].clientChannels[12] = 100;
    fake.handlers[7].clients[13] = makeClient("Thirteen");
    fake.handlers[7].clientChannels[13] = 100;

    std::uint64_t clock = 7000;
    runtime.setClock([&clock]() { return clock; });

    check(std::string(ts3plugin_name()) == "TeamSpeak Overlay Bridge", "插件名称不应变化");
    check(std::string(ts3plugin_version()) == "1.1.0", "插件版本应与 v1.1.0 清单一致");
    check(ts3plugin_apiVersion() == 26, "插件 API 版本应为 26");
    check(std::string(ts3plugin_author()) == "yhxglsa2016", "作者应为 yhxglsa2016");
    check(std::string(ts3plugin_description()).find("语音悬浮窗") != std::string::npos,
          "插件描述应保持简体中文");

    const TS3Functions funcs = fake.functions();
    ts3plugin_setFunctionPointers(funcs);
    check(ts3plugin_init() == 0, "插件初始化应返回 0");
    const auto& initial = runtime.state().snapshot();
    check(initial.syncState == protocol::SyncState::Ready && initial.members.size() == 7,
          "导出插件启用应采集完整频道快照");
    const auto initialFrame = runtime.state().tryNextEvent();
    check(initialFrame && initialFrame->snapshot && initialFrame->snapshot->members.size() == 7,
          "导出插件启用应将快照接入发送队列");
    const auto initialSession = runtime.state().voiceSessionId();

    ts3plugin_currentServerConnectionChanged(7);
    check(runtime.state().isReady(), "切换当前 Handler 回调应可用");
    ts3plugin_onConnectStatusChangeEvent(7, STATUS_CONNECTION_ESTABLISHED, 0);
    clock = 7100;
    ts3plugin_onTalkStatusChangeEvent(7, STATUS_TALKING, 0, 2);
    check(memberById(runtime.state().snapshot(), 2).talkStatus == protocol::TalkStatus::Talking,
          "导出发言回调应更新状态");
    ts3plugin_onTalkStatusChangeEvent(7, STATUS_TALKING, 1, 9);
    ts3plugin_onTalkStatusChangeEvent(7, STATUS_TALKING_WHILE_DISABLED, 0, 2);
    ts3plugin_onTalkStatusChangeEvent(7, STATUS_NOT_TALKING, 0, 9);

    fake.handlers[7].clients[9].nickname = "Bob Updated";
    ts3plugin_onUpdateClientEvent(7, 9, 0, nullptr, nullptr);
    check(memberById(runtime.state().snapshot(), 9).nickname == "Bob Updated",
          "导出成员属性回调应生效");

    ts3plugin_onClientSelfVariableUpdateEvent(7, static_cast<int>(CLIENT_INPUT_MUTED), "0", "1");
    check(memberById(runtime.state().snapshot(), 5).inputMuted,
          "导出自变量回调应生效");

    fake.handlers[7].clients[6] = makeClient("Carol");
    fake.handlers[7].clientChannels[6] = 100;
    ts3plugin_onClientMoveEvent(7, 6, 200, 100, ENTER_VISIBILITY, nullptr);
    check(memberById(runtime.state().snapshot(), 6).nickname == "Carol",
          "导出移动进入回调应生效");
    fake.handlers[7].clientChannels[6] = 200;
    ts3plugin_onClientMoveMovedEvent(7, 6, 100, 200, RETAIN_VISIBILITY, 5, "m", "uid", "m");
    fake.handlers[7].clientChannels[10] = 0;
    ts3plugin_onClientMoveTimeoutEvent(7, 10, 100, 0, LEAVE_VISIBILITY, nullptr);
    fake.handlers[7].clientChannels[11] = 200;
    ts3plugin_onClientKickFromChannelEvent(7, 11, 100, 200, RETAIN_VISIBILITY, 5, "k", "ku", "k");
    fake.handlers[7].clientChannels[12] = 0;
    ts3plugin_onClientKickFromServerEvent(7, 12, 100, 0, LEAVE_VISIBILITY, 5, "k", "ku", "k");
    fake.handlers[7].clientChannels[13] = 0;
    ts3plugin_onClientBanFromServerEvent(7, 13, 100, 0, LEAVE_VISIBILITY, 5, "k", "ku", 60, "b");

    fake.handlers[7].clients[14] = makeClient("Fourteen");
    fake.handlers[7].clientChannels[14] = 100;
    ts3plugin_onClientMoveSubscriptionEvent(7, 14, 200, 100, ENTER_VISIBILITY);
    check(memberById(runtime.state().snapshot(), 14).nickname == "Fourteen",
          "导出订阅可见性回调应生效");

    ts3plugin_onChannelSubscribeEvent(7, 100);
    ts3plugin_onChannelSubscribeFinishedEvent(7);
    ts3plugin_onChannelUnsubscribeEvent(7, 100);
    fake.handlers[7].channelNames[100] = "大厅-导出更新";
    ts3plugin_onUpdateChannelEvent(7, 100);
    check(runtime.state().snapshot().channelName &&
              *runtime.state().snapshot().channelName == "大厅-导出更新",
          "导出频道更新回调应生效");
    ts3plugin_onUpdateChannelEditedEvent(7, 100, 0, nullptr, nullptr);

    check(runtime.state().voiceSessionId() >= initialSession, "会话号应保持单调");
    ts3plugin_onServerStopEvent(7, "stop");
    check(runtime.state().snapshot().syncState == protocol::SyncState::Invalidated,
          "导出服务器停止回调应失效快照");

    fake.throwOnLog = true;
    check(ts3plugin_init() == 1, "日志回调抛出异常时初始化应返回失败码 1");
    check(!runtime.state().tryNextEvent(), "初始化失败后队列应停止并清空");
    fake.throwOnLog = false;
    check(ts3plugin_init() == 0, "恢复正常后初始化应成功");

    fake.throwOnConnectionStatus = true;
    ts3plugin_onConnectStatusChangeEvent(7, STATUS_CONNECTION_ESTABLISHED, 0);
    fake.throwOnConnectionStatus = false;
    const auto failedCapture = runtime.state().tryNextEvent();
    check(failedCapture && failedCapture->snapshot &&
              failedCapture->snapshot->syncState == protocol::SyncState::Invalidated &&
              !runtime.state().tryNextEvent(),
          "SDK 采集异常后的新会话应只提供无效快照");

    ts3plugin_onChannelSubscribeFinishedEvent(7);
    const auto recovered = runtime.state().tryNextEvent();
    check(recovered && recovered->snapshot && runtime.state().isReady() &&
              recovered->snapshot->channelId == 100,
          "SDK 恢复后，导出的订阅完成回调应发布有效快照");

    fake.throwOnCurrentHandler = true;
    check(ts3plugin_init() == 1, "查询当前 Handler 抛出异常时初始化应返回失败码 1");
    fake.throwOnCurrentHandler = false;

    ts3plugin_shutdown();
    runtime.setEventHandler(nullptr);
    check(fake.memoryBalanced(), "导出回调测试结束时 SDK 内存应全部释放");
    check(fake.allocationCount > 0, "导出回调测试应实际发生 SDK 分配");
    if (FakeSdk::g_fake == &fake) {
        FakeSdk::g_fake = nullptr;
    }
}

using TestFunction = void (*)();

}  // namespace

int main() {
    const TestFunction tests[] = {
        &testInitSnapshotWhileInChannel,
        &testInitWithoutConnection,
        &testReceivedWhisperSurvivesOrdinaryStop,
        &testTalkStatusEnumAndTimestamps,
        &testClientPropertiesAndSelfVariableUpdates,
        &testClientMoveEventsAndSelfChannelReset,
        &testSubscriptionAndChannelEvents,
        &testConnectionStatusAndServerStop,
        &testMultiHandlerIsolation,
        &testEnumerationFailure,
        &testCaptureCannotOverwriteNewerCallback,
        &testSilentReentryRejectsOlderTalkEdit,
        &testSelfMoveInvalidatesBeforeCapture,
        &testPassiveAvatarLifecycle,
        &testMoveDoesNotRemoveReusedHandler,
        &testShutdownDrainsHostCapture,
        &testSdkFailureToleranceAndBoundaries,
        &testRequiredQueryRecovery,
        &testSelfWhisperCallbackOrder,
        &testSelfWhisperSurvivesUnavailableSdkQueries,
        &testQueueOverflowAndRequestedResync,
        &testQueueSnapshotIsolation,
        &testExportedCallbacksAndExceptionGuard,
    };
    std::size_t passed = 0;
    for (const TestFunction test : tests) {
        try {
            test();
            ++passed;
        } catch (const std::exception& error) {
            std::fprintf(stderr, "测试失败: %s\n", error.what());
            return 1;
        } catch (...) {
            std::fprintf(stderr, "测试失败: 未知异常\n");
            return 1;
        }
    }
    std::printf("plugin_tests: %zu/%zu 通过\n", passed, sizeof(tests) / sizeof(tests[0]));
    return 0;
}
