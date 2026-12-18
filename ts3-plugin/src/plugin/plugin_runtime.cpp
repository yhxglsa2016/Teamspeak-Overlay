#include "plugin/plugin_runtime.h"

namespace ts_overlay::plugin {

PluginRuntime::PluginRuntime() : sdk_(), state_(sdk_) {}

void PluginRuntime::setFunctionPointers(const TS3Functions& functions) {
    sdk_.setFunctions(functions);
}

int PluginRuntime::init() try {
    state_.initialize();
    sdk_.log(LogLevel_INFO, "TeamSpeak Overlay Bridge initialized", 0);
    return 0;
} catch (...) {
    state_.shutdown();
    throw;
}

void PluginRuntime::shutdown() {
    state_.shutdown();
    sdk_.log(LogLevel_INFO, "TeamSpeak Overlay Bridge shut down", 0);
}

void PluginRuntime::setClock(state::ClockFn clock) {
    state_.setClock(std::move(clock));
}

void PluginRuntime::setEventHandler(state::EventHandler eventHandler) {
    state_.setEventHandler(std::move(eventHandler));
}

PluginRuntime& globalRuntime() {
    static PluginRuntime runtime;
    return runtime;
}

}  // namespace ts_overlay::plugin
