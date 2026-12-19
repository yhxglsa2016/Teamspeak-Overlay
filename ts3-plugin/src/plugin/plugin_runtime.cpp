#include "plugin/plugin_runtime.h"

namespace ts_overlay::plugin {

PluginRuntime::PluginRuntime()
    : state_(sdk_),
      worker_({
          [state = &state_](std::chrono::milliseconds timeout) {
              return state->waitNextEvent(timeout);
          },
          [state = &state_](std::size_t length) { return state->connectionIds(length); },
          [state = &state_] { return state->takeRemovals(); },
          [state = &state_](std::uint64_t id) { return state->baseline(id); },
          [state = &state_](std::uint64_t id) { state->requestResync(id); },
          [state = &state_](std::size_t bytes) { state->release(bytes); },
          [state = &state_] { return state->healthy(); },
          [state = &state_](const state::StateEvent& event) { return state->canSend(event); },
          [state = &state_] { state->shutdown(); },
          [state = &state_] { state->drainHostCalls(); },
      }, kPluginVersion, kPluginApiVersion) {}

PluginRuntime::LifecycleOperation::LifecycleOperation(PluginRuntime& runtime)
    : runtime_(runtime) {
    std::unique_lock<std::mutex> lock(runtime_.lifecycleMutex_);
    runtime_.lifecycleChanged_.wait(lock, [this] { return !runtime_.transitioning_; });
    runtime_.transitioning_ = true;
}

PluginRuntime::LifecycleOperation::~LifecycleOperation() {
    {
        std::lock_guard<std::mutex> lock(runtime_.lifecycleMutex_);
        runtime_.initialized_ = initialized;
        runtime_.transitioning_ = false;
    }
    runtime_.lifecycleChanged_.notify_one();
}

void PluginRuntime::setFunctionPointers(const TS3Functions& functions) {
    std::lock_guard<std::mutex> lock(lifecycleMutex_);
    if (!transitioning_ && !initialized_) {
        sdk_.setFunctions(functions);
    }
}

int PluginRuntime::init() {
    LifecycleOperation operation(*this);
    worker_.stop();
    try {
        state_.initialize();
        if (!worker_.start()) {
            state_.shutdown();
            state_.drainHostCalls();
            return 1;
        }
        sdk_.log(LogLevel_INFO, "TeamSpeak Overlay Bridge initialized", 0);
        operation.initialized = true;
        return 0;
    } catch (...) {
        worker_.stop();
        state_.shutdown();
        state_.drainHostCalls();
        throw;
    }
}

void PluginRuntime::shutdown() {
    LifecycleOperation operation(*this);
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
