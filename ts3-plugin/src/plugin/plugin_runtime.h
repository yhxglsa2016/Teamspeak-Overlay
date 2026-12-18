#pragma once

#include "sdk/ts3_sdk.h"
#include "state/plugin_state.h"
#include "worker/bridge_worker.h"

namespace ts_overlay::plugin {

inline constexpr const char kPluginName[] = "TeamSpeak Overlay Bridge";
inline constexpr const char kPluginVersion[] = "1.0.0";
inline constexpr const char kPluginAuthor[] = "yhxglsa2016";
inline constexpr const char kPluginDescription[] =
    "TeamSpeak Overlay 语音悬浮窗桥接插件，通过本地可信 TCP 实时同步语音频道与发言状态。";
inline constexpr int kPluginApiVersion = 26;

class PluginRuntime {
public:
    PluginRuntime();

    void setFunctionPointers(const TS3Functions& functions);
    int init();
    void shutdown();

    sdk::SdkClient& sdk() noexcept { return sdk_; }
    state::PluginState& state() noexcept { return state_; }

    void setClock(state::ClockFn clock);
    void setEventHandler(state::EventHandler eventHandler);

private:
    std::mutex lifecycleMutex_;
    sdk::SdkClient sdk_;
    state::PluginState state_;
    worker::BridgeWorker worker_;
};

PluginRuntime& globalRuntime();

}  // namespace ts_overlay::plugin
