#include <ts3_functions.h>

namespace {
constexpr auto pluginName = "TeamSpeak Overlay Bridge";
constexpr auto pluginVersion = "1.0.0";
constexpr auto pluginAuthor = "yhxglsa2016";
constexpr auto pluginDescription = "TeamSpeak Overlay 语音悬浮窗桥接插件（M0 生命周期验证版）";
constexpr int pluginApiVersion = 26;

decltype(TS3Functions::logMessage) logMessage = nullptr;
}

extern "C" __declspec(dllexport) const char* ts3plugin_name() noexcept {
    try {
        return pluginName;
    } catch (...) {
        return "";
    }
}

extern "C" __declspec(dllexport) const char* ts3plugin_version() noexcept {
    try {
        return pluginVersion;
    } catch (...) {
        return "";
    }
}

extern "C" __declspec(dllexport) int ts3plugin_apiVersion() noexcept {
    try {
        return pluginApiVersion;
    } catch (...) {
        return 0;
    }
}

extern "C" __declspec(dllexport) const char* ts3plugin_author() noexcept {
    try {
        return pluginAuthor;
    } catch (...) {
        return "";
    }
}

extern "C" __declspec(dllexport) const char* ts3plugin_description() noexcept {
    try {
        return pluginDescription;
    } catch (...) {
        return "";
    }
}

extern "C" __declspec(dllexport) void ts3plugin_setFunctionPointers(const TS3Functions functions) noexcept {
    try {
        logMessage = functions.logMessage;
    } catch (...) {
        logMessage = nullptr;
    }
}

extern "C" __declspec(dllexport) int ts3plugin_init() noexcept {
    try {
        if (logMessage != nullptr) {
            logMessage("M0 plugin initialized", LogLevel_INFO, pluginName, 0);
        }
        return 0;
    } catch (...) {
        return 1;
    }
}

extern "C" __declspec(dllexport) void ts3plugin_shutdown() noexcept {
    try {
        if (logMessage != nullptr) {
            logMessage("M0 plugin shut down", LogLevel_INFO, pluginName, 0);
        }
    } catch (...) {
    }
}
