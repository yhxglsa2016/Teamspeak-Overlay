#include "plugin/plugin_runtime.h"

#include <cstdint>
#include <ts3_functions.h>

namespace {

using ts_overlay::plugin::globalRuntime;

std::uint32_t toClientId(anyID clientId) noexcept {
    return static_cast<std::uint32_t>(clientId);
}

}  // namespace

extern "C" __declspec(dllexport) const char* ts3plugin_name() noexcept {
    try {
        return ts_overlay::plugin::kPluginName;
    } catch (...) {
        return "";
    }
}

extern "C" __declspec(dllexport) const char* ts3plugin_version() noexcept {
    try {
        return ts_overlay::plugin::kPluginVersion;
    } catch (...) {
        return "";
    }
}

extern "C" __declspec(dllexport) int ts3plugin_apiVersion() noexcept {
    try {
        return ts_overlay::plugin::kPluginApiVersion;
    } catch (...) {
        return 0;
    }
}

extern "C" __declspec(dllexport) const char* ts3plugin_author() noexcept {
    try {
        return ts_overlay::plugin::kPluginAuthor;
    } catch (...) {
        return "";
    }
}

extern "C" __declspec(dllexport) const char* ts3plugin_description() noexcept {
    try {
        return ts_overlay::plugin::kPluginDescription;
    } catch (...) {
        return "";
    }
}

extern "C" __declspec(dllexport) void ts3plugin_setFunctionPointers(
    const TS3Functions functions) noexcept {
    try {
        globalRuntime().setFunctionPointers(functions);
    } catch (...) {
    }
}

extern "C" __declspec(dllexport) int ts3plugin_init() noexcept {
    try {
        return globalRuntime().init();
    } catch (...) {
        return 1;
    }
}

extern "C" __declspec(dllexport) void ts3plugin_shutdown() noexcept {
    try {
        globalRuntime().shutdown();
    } catch (...) {
    }
}

extern "C" __declspec(dllexport) void ts3plugin_currentServerConnectionChanged(
    uint64 serverConnectionHandlerID) noexcept {
    try {
        globalRuntime().state().runHostCallback([&](auto& state) {
            state.onCurrentServerConnectionChanged(
                static_cast<std::uint64_t>(serverConnectionHandlerID));
        });
    } catch (...) {
    }
}

extern "C" __declspec(dllexport) void ts3plugin_onConnectStatusChangeEvent(
    uint64 serverConnectionHandlerID, int newStatus, unsigned int errorNumber) noexcept {
    try {
        globalRuntime().state().runHostCallback([&](auto& state) {
            state.onConnectStatusChange(
                static_cast<std::uint64_t>(serverConnectionHandlerID), newStatus, errorNumber);
        });
    } catch (...) {
    }
}

extern "C" __declspec(dllexport) void ts3plugin_onServerStopEvent(
    uint64 serverConnectionHandlerID, const char* shutdownMessage) noexcept {
    try {
        globalRuntime().state().runHostCallback([&](auto& state) {
            state.onServerStop(
                static_cast<std::uint64_t>(serverConnectionHandlerID), shutdownMessage);
        });
    } catch (...) {
    }
}

extern "C" __declspec(dllexport) void ts3plugin_onTalkStatusChangeEvent(
    uint64 serverConnectionHandlerID, int status, int isReceivedWhisper, anyID clientID) noexcept {
    try {
        globalRuntime().state().runHostCallback([&](auto& state) {
            state.onTalkStatusChange(
                static_cast<std::uint64_t>(serverConnectionHandlerID), status, isReceivedWhisper,
                toClientId(clientID));
        });
    } catch (...) {
    }
}

extern "C" __declspec(dllexport) void ts3plugin_onClientMoveEvent(
    uint64 serverConnectionHandlerID, anyID clientID, uint64 oldChannelID, uint64 newChannelID,
    int visibility, const char* moveMessage) noexcept {
    try {
        globalRuntime().state().runHostCallback([&](auto& state) {
            state.onClientMove(
                static_cast<std::uint64_t>(serverConnectionHandlerID), toClientId(clientID),
                static_cast<std::uint64_t>(oldChannelID), static_cast<std::uint64_t>(newChannelID),
                visibility, moveMessage);
        });
    } catch (...) {
    }
}

extern "C" __declspec(dllexport) void ts3plugin_onClientMoveMovedEvent(
    uint64 serverConnectionHandlerID, anyID clientID, uint64 oldChannelID, uint64 newChannelID,
    int visibility, anyID moverID, const char* moverName, const char* moverUniqueIdentifier,
    const char* moveMessage) noexcept {
    (void)moverID;
    (void)moverName;
    (void)moverUniqueIdentifier;
    try {
        globalRuntime().state().runHostCallback([&](auto& state) {
            state.onClientMoveMoved(
                static_cast<std::uint64_t>(serverConnectionHandlerID), toClientId(clientID),
                static_cast<std::uint64_t>(oldChannelID), static_cast<std::uint64_t>(newChannelID),
                visibility, moveMessage);
        });
    } catch (...) {
    }
}

extern "C" __declspec(dllexport) void ts3plugin_onClientMoveTimeoutEvent(
    uint64 serverConnectionHandlerID, anyID clientID, uint64 oldChannelID, uint64 newChannelID,
    int visibility, const char* timeoutMessage) noexcept {
    try {
        globalRuntime().state().runHostCallback([&](auto& state) {
            state.onClientMoveTimeout(
                static_cast<std::uint64_t>(serverConnectionHandlerID), toClientId(clientID),
                static_cast<std::uint64_t>(oldChannelID), static_cast<std::uint64_t>(newChannelID),
                visibility, timeoutMessage);
        });
    } catch (...) {
    }
}

extern "C" __declspec(dllexport) void ts3plugin_onClientMoveSubscriptionEvent(
    uint64 serverConnectionHandlerID, anyID clientID, uint64 oldChannelID, uint64 newChannelID,
    int visibility) noexcept {
    try {
        globalRuntime().state().runHostCallback([&](auto& state) {
            state.onClientMoveSubscription(
                static_cast<std::uint64_t>(serverConnectionHandlerID), toClientId(clientID),
                static_cast<std::uint64_t>(oldChannelID), static_cast<std::uint64_t>(newChannelID),
                visibility);
        });
    } catch (...) {
    }
}

extern "C" __declspec(dllexport) void ts3plugin_onClientKickFromChannelEvent(
    uint64 serverConnectionHandlerID, anyID clientID, uint64 oldChannelID, uint64 newChannelID,
    int visibility, anyID kickerID, const char* kickerName, const char* kickerUniqueIdentifier,
    const char* kickMessage) noexcept {
    (void)kickerID;
    (void)kickerName;
    (void)kickerUniqueIdentifier;
    try {
        globalRuntime().state().runHostCallback([&](auto& state) {
            state.onClientKickFromChannel(
                static_cast<std::uint64_t>(serverConnectionHandlerID), toClientId(clientID),
                static_cast<std::uint64_t>(oldChannelID), static_cast<std::uint64_t>(newChannelID),
                visibility, kickMessage);
        });
    } catch (...) {
    }
}

extern "C" __declspec(dllexport) void ts3plugin_onClientKickFromServerEvent(
    uint64 serverConnectionHandlerID, anyID clientID, uint64 oldChannelID, uint64 newChannelID,
    int visibility, anyID kickerID, const char* kickerName, const char* kickerUniqueIdentifier,
    const char* kickMessage) noexcept {
    (void)kickerID;
    (void)kickerName;
    (void)kickerUniqueIdentifier;
    try {
        globalRuntime().state().runHostCallback([&](auto& state) {
            state.onClientKickFromServer(
                static_cast<std::uint64_t>(serverConnectionHandlerID), toClientId(clientID),
                static_cast<std::uint64_t>(oldChannelID), static_cast<std::uint64_t>(newChannelID),
                visibility, kickMessage);
        });
    } catch (...) {
    }
}

extern "C" __declspec(dllexport) void ts3plugin_onClientBanFromServerEvent(
    uint64 serverConnectionHandlerID, anyID clientID, uint64 oldChannelID, uint64 newChannelID,
    int visibility, anyID kickerID, const char* kickerName, const char* kickerUniqueIdentifier,
    uint64 time, const char* kickMessage) noexcept {
    (void)kickerID;
    (void)kickerName;
    (void)kickerUniqueIdentifier;
    (void)time;
    (void)kickMessage;
    try {
        globalRuntime().state().runHostCallback([&](auto& state) {
            state.onClientBanFromServer(
                static_cast<std::uint64_t>(serverConnectionHandlerID), toClientId(clientID),
                static_cast<std::uint64_t>(oldChannelID), static_cast<std::uint64_t>(newChannelID),
                visibility);
        });
    } catch (...) {
    }
}

extern "C" __declspec(dllexport) void ts3plugin_onChannelSubscribeEvent(
    uint64 serverConnectionHandlerID, uint64 channelID) noexcept {
    try {
        globalRuntime().state().runHostCallback([&](auto& state) {
            state.onChannelSubscribe(
                static_cast<std::uint64_t>(serverConnectionHandlerID),
                static_cast<std::uint64_t>(channelID));
        });
    } catch (...) {
    }
}

extern "C" __declspec(dllexport) void ts3plugin_onChannelSubscribeFinishedEvent(
    uint64 serverConnectionHandlerID) noexcept {
    try {
        globalRuntime().state().runHostCallback([&](auto& state) {
            state.onChannelSubscribeFinished(
                static_cast<std::uint64_t>(serverConnectionHandlerID));
        });
    } catch (...) {
    }
}

extern "C" __declspec(dllexport) void ts3plugin_onChannelUnsubscribeEvent(
    uint64 serverConnectionHandlerID, uint64 channelID) noexcept {
    try {
        globalRuntime().state().runHostCallback([&](auto& state) {
            state.onChannelUnsubscribe(
                static_cast<std::uint64_t>(serverConnectionHandlerID),
                static_cast<std::uint64_t>(channelID));
        });
    } catch (...) {
    }
}

extern "C" __declspec(dllexport) void ts3plugin_onUpdateChannelEvent(
    uint64 serverConnectionHandlerID, uint64 channelID) noexcept {
    try {
        globalRuntime().state().runHostCallback([&](auto& state) {
            state.onUpdateChannel(
                static_cast<std::uint64_t>(serverConnectionHandlerID),
                static_cast<std::uint64_t>(channelID));
        });
    } catch (...) {
    }
}

extern "C" __declspec(dllexport) void ts3plugin_onUpdateChannelEditedEvent(
    uint64 serverConnectionHandlerID, uint64 channelID, anyID invokerID, const char* invokerName,
    const char* invokerUniqueIdentifier) noexcept {
    (void)invokerID;
    (void)invokerName;
    (void)invokerUniqueIdentifier;
    try {
        globalRuntime().state().runHostCallback([&](auto& state) {
            state.onUpdateChannelEdited(
                static_cast<std::uint64_t>(serverConnectionHandlerID),
                static_cast<std::uint64_t>(channelID));
        });
    } catch (...) {
    }
}

extern "C" __declspec(dllexport) void ts3plugin_onAvatarUpdated(
    uint64 serverConnectionHandlerID, anyID clientID, const char* avatarPath) {
    try {
        globalRuntime().state().runHostCallback([&](auto& state) {
            state.onAvatarUpdated(static_cast<std::uint64_t>(serverConnectionHandlerID),
                                  toClientId(clientID), avatarPath);
        });
    } catch (...) {
    }
}

extern "C" __declspec(dllexport) void ts3plugin_onUpdateClientEvent(
    uint64 serverConnectionHandlerID, anyID clientID, anyID invokerID, const char* invokerName,
    const char* invokerUniqueIdentifier) noexcept {
    (void)invokerID;
    (void)invokerName;
    (void)invokerUniqueIdentifier;
    try {
        globalRuntime().state().runHostCallback([&](auto& state) {
            state.onUpdateClient(
                static_cast<std::uint64_t>(serverConnectionHandlerID), toClientId(clientID));
        });
    } catch (...) {
    }
}

extern "C" __declspec(dllexport) void ts3plugin_onClientSelfVariableUpdateEvent(
    uint64 serverConnectionHandlerID, int flag, const char* oldValue,
    const char* newValue) noexcept {
    try {
        globalRuntime().state().runHostCallback([&](auto& state) {
            state.onClientSelfVariableUpdate(
                static_cast<std::uint64_t>(serverConnectionHandlerID), flag, oldValue, newValue);
        });
    } catch (...) {
    }
}
