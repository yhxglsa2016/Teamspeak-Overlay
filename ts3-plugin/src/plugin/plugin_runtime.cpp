#include "plugin/plugin_runtime.h"

namespace ts_overlay::plugin {

PluginRuntime::PluginRuntime()
    : state_(sdk_),
      worker_({
          [state = &state_](std::chrono::milliseconds timeout) {
              return state->waitNextEvent(timeout);
          },
          [state = &state_] { state->requestResync(); },
          [state = &state_] { state->shutdown(); },
      }, kPluginVersion, kPluginApiVersion) {}

void PluginRuntime::setFunctionPointers(const TS3Functions& functions) {
    sdk_.setFunctions(functions);
}

int PluginRuntime::init() {
    std::lock_guard<std::mutex> lock(lifecycleMutex_);
    worker_.stop();
    try {
        state_.initialize();
        if (!worker_.start()) {
            state_.shutdown();
            return 1;
        }
        sdk_.log(LogLevel_INFO, "TeamSpeak Overlay Bridge initialized", 0);
        return 0;
    } catch (...) {
        worker_.stop();
        state_.shutdown();
        throw;
    }
}

void PluginRuntime::shutdown() {
    std::lock_guard<std::mutex> lock(lifecycleMutex_);
    worker_.stop();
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
