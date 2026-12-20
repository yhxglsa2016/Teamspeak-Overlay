#pragma once

#include <ts3_functions.h>
#include <teamspeak/public_definitions.h>
#include <teamspeak/public_errors.h>
#include <teamspeak/public_rare_definitions.h>

#include <cstddef>
#include <cstdint>
#include <optional>
#include <string>
#include <utility>
#include <vector>

namespace ts_overlay::sdk {

// Owns a pointer returned by the TeamSpeak SDK and releases it through
// ts3Functions.freeMemory. Move-only so every allocation is freed once.
template <typename T>
class SdkOwnedMemory {
public:
    using FreeMemoryFn = unsigned int (*)(void*);

    SdkOwnedMemory() noexcept = default;
    SdkOwnedMemory(T* pointer, FreeMemoryFn freeMemory) noexcept
        : pointer_(pointer), freeMemory_(freeMemory) {}
    ~SdkOwnedMemory() noexcept { reset(); }

    SdkOwnedMemory(const SdkOwnedMemory&) = delete;
    SdkOwnedMemory& operator=(const SdkOwnedMemory&) = delete;

    SdkOwnedMemory(SdkOwnedMemory&& other) noexcept
        : pointer_(other.pointer_), freeMemory_(other.freeMemory_) {
        other.pointer_ = nullptr;
        other.freeMemory_ = nullptr;
    }

    SdkOwnedMemory& operator=(SdkOwnedMemory&& other) noexcept {
        if (this != &other) {
            reset();
            pointer_ = other.pointer_;
            freeMemory_ = other.freeMemory_;
            other.pointer_ = nullptr;
            other.freeMemory_ = nullptr;
        }
        return *this;
    }

    T* get() const noexcept { return pointer_; }
    explicit operator bool() const noexcept { return pointer_ != nullptr; }

    void reset() noexcept {
        if (pointer_ != nullptr && freeMemory_ != nullptr) {
            T* pointer = pointer_;
            FreeMemoryFn freeMemory = freeMemory_;
            pointer_ = nullptr;
            freeMemory_ = nullptr;
            try {
                (void)freeMemory(static_cast<void*>(pointer));
            } catch (...) {
            }
            return;
        }
        pointer_ = nullptr;
        freeMemory_ = nullptr;
    }

private:
    T* pointer_ = nullptr;
    FreeMemoryFn freeMemory_ = nullptr;
};

struct ClientAttributes {
    std::optional<std::string> nickname;
    std::optional<bool> talking;
    std::optional<bool> whispering;
    std::optional<bool> inputMuted;
    std::optional<bool> outputMuted;
    std::optional<bool> inputHardwareDisabled;
    std::optional<bool> away;
    std::optional<bool> isRecording;
    std::optional<bool> prioritySpeaker;
};

class SdkClient {
public:
    SdkClient() = default;

    void setFunctions(const TS3Functions& functions);
    void clearFunctions();

    const TS3Functions& functions() const noexcept { return functions_; }

    std::optional<std::uint64_t> currentServerConnectionHandler() const;
    std::optional<std::vector<std::uint64_t>> serverConnectionHandlers() const;
    std::optional<bool> sendingWhisper(std::uint64_t handler, std::uint32_t clientId) const;
    std::optional<bool> receivingWhisper(std::uint64_t handler, std::uint32_t clientId) const;
    std::optional<int> connectionStatus(std::uint64_t handler) const;
    std::optional<std::uint32_t> selfClientId(std::uint64_t handler) const;
    std::optional<std::uint64_t> clientChannelId(std::uint64_t handler, std::uint32_t clientId) const;
    std::optional<std::vector<std::uint32_t>> channelClientIds(std::uint64_t handler,
                                                              std::uint64_t channelId) const;
    std::optional<std::string> channelName(std::uint64_t handler, std::uint64_t channelId) const;
    std::optional<std::string> serverName(std::uint64_t handler) const;

    std::optional<std::string> clientString(std::uint64_t handler, std::uint32_t clientId,
                                            std::size_t flag) const;
    std::optional<int> clientInt(std::uint64_t handler, std::uint32_t clientId,
                                 std::size_t flag) const;
    std::optional<bool> clientWhispering(std::uint64_t handler, std::uint32_t clientId) const;
    std::optional<std::string> avatarPath(std::uint64_t handler, std::uint32_t clientId) const;
    ClientAttributes clientAttributes(std::uint64_t handler, std::uint32_t clientId) const;

    void log(LogLevel level, const char* message, std::uint64_t handler = 0) const;

private:
    TS3Functions functions_{};
};

}  // namespace ts_overlay::sdk
