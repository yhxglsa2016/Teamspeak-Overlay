#include "sdk/ts3_sdk.h"

#include <limits>

namespace ts_overlay::sdk {

void SdkClient::setFunctions(const TS3Functions& functions) {
    functions_ = functions;
}

void SdkClient::clearFunctions() {
    functions_ = TS3Functions{};
}

std::optional<std::uint64_t> SdkClient::currentServerConnectionHandler() const {
    if (functions_.getCurrentServerConnectionHandlerID == nullptr) {
        return std::nullopt;
    }
    return static_cast<std::uint64_t>(functions_.getCurrentServerConnectionHandlerID());
}

std::optional<std::vector<std::uint64_t>> SdkClient::serverConnectionHandlers() const {
    if (!functions_.getServerConnectionHandlerList || !functions_.freeMemory) {
        return {};
    }
    uint64* raw = nullptr;
    const auto result = functions_.getServerConnectionHandlerList(&raw);
    const SdkOwnedMemory<uint64> owned(raw, functions_.freeMemory);
    if (result != ERROR_ok || !raw) {
        return {};
    }
    std::vector<std::uint64_t> ids;
    for (auto current = raw; *current != 0; ++current) {
        ids.push_back(*current);
    }
    return ids;
}

std::optional<bool> SdkClient::sendingWhisper(std::uint64_t handler,
                                              std::uint32_t clientId) const {
    int result = 0;
    if (!functions_.isWhispering || clientId > (std::numeric_limits<anyID>::max)() ||
        functions_.isWhispering(handler, static_cast<anyID>(clientId), &result) != ERROR_ok) {
        return {};
    }
    return result != 0;
}

std::optional<int> SdkClient::connectionStatus(std::uint64_t handler) const {
    if (functions_.getConnectionStatus == nullptr) {
        return std::nullopt;
    }
    int status = STATUS_DISCONNECTED;
    if (functions_.getConnectionStatus(handler, &status) != ERROR_ok) {
        return std::nullopt;
    }
    return status;
}

std::optional<std::uint32_t> SdkClient::selfClientId(std::uint64_t handler) const {
    if (functions_.getClientID == nullptr) {
        return std::nullopt;
    }
    anyID clientId = 0;
    if (functions_.getClientID(handler, &clientId) != ERROR_ok) {
        return std::nullopt;
    }
    return static_cast<std::uint32_t>(clientId);
}

std::optional<std::uint64_t> SdkClient::clientChannelId(std::uint64_t handler,
                                                        std::uint32_t clientId) const {
    if (functions_.getChannelOfClient == nullptr) {
        return std::nullopt;
    }
    if (clientId > std::numeric_limits<anyID>::max()) {
        return std::nullopt;
    }
    uint64 channelId = 0;
    if (functions_.getChannelOfClient(handler, static_cast<anyID>(clientId), &channelId) !=
        ERROR_ok) {
        return std::nullopt;
    }
    return static_cast<std::uint64_t>(channelId);
}

std::optional<std::vector<std::uint32_t>> SdkClient::channelClientIds(
    std::uint64_t handler, std::uint64_t channelId) const {
    if (functions_.getChannelClientList == nullptr || functions_.freeMemory == nullptr) {
        return std::nullopt;
    }
    anyID* raw = nullptr;
    const unsigned int error = functions_.getChannelClientList(handler, channelId, &raw);
    const SdkOwnedMemory<anyID> owned(raw, functions_.freeMemory);
    if (error != ERROR_ok || raw == nullptr) {
        return std::nullopt;
    }
    std::vector<std::uint32_t> ids;
    for (const anyID* current = raw; *current != 0; ++current) {
        ids.push_back(static_cast<std::uint32_t>(*current));
    }
    return ids;
}

std::optional<std::string> SdkClient::channelName(std::uint64_t handler,
                                                  std::uint64_t channelId) const {
    if (functions_.getChannelVariableAsString == nullptr || functions_.freeMemory == nullptr) {
        return std::nullopt;
    }
    char* raw = nullptr;
    const unsigned int error = functions_.getChannelVariableAsString(
        handler, channelId, static_cast<std::size_t>(CHANNEL_NAME), &raw);
    const SdkOwnedMemory<char> owned(raw, functions_.freeMemory);
    if (error != ERROR_ok || raw == nullptr) {
        return std::nullopt;
    }
    return std::string(raw);
}

std::optional<std::string> SdkClient::serverName(std::uint64_t handler) const {
    if (functions_.getServerVariableAsString == nullptr || functions_.freeMemory == nullptr) {
        return std::nullopt;
    }
    char* raw = nullptr;
    const unsigned int error = functions_.getServerVariableAsString(
        handler, static_cast<std::size_t>(VIRTUALSERVER_NAME), &raw);
    const SdkOwnedMemory<char> owned(raw, functions_.freeMemory);
    if (error != ERROR_ok || raw == nullptr) {
        return std::nullopt;
    }
    return std::string(raw);
}

std::optional<std::string> SdkClient::clientString(std::uint64_t handler,
                                                   std::uint32_t clientId,
                                                   std::size_t flag) const {
    if (functions_.getClientVariableAsString == nullptr || functions_.freeMemory == nullptr) {
        return std::nullopt;
    }
    if (clientId > std::numeric_limits<anyID>::max()) {
        return std::nullopt;
    }
    char* raw = nullptr;
    const unsigned int error = functions_.getClientVariableAsString(
        handler, static_cast<anyID>(clientId), flag, &raw);
    const SdkOwnedMemory<char> owned(raw, functions_.freeMemory);
    if (error != ERROR_ok || raw == nullptr) {
        return std::nullopt;
    }
    return std::string(raw);
}

std::optional<int> SdkClient::clientInt(std::uint64_t handler, std::uint32_t clientId,
                                        std::size_t flag) const {
    if (functions_.getClientVariableAsInt == nullptr) {
        return std::nullopt;
    }
    if (clientId > std::numeric_limits<anyID>::max()) {
        return std::nullopt;
    }
    int value = 0;
    const unsigned int error =
        functions_.getClientVariableAsInt(handler, static_cast<anyID>(clientId), flag, &value);
    if (error != ERROR_ok) {
        return std::nullopt;
    }
    return value;
}

ClientAttributes SdkClient::clientAttributes(std::uint64_t handler,
                                             std::uint32_t clientId) const {
    ClientAttributes attributes;
    attributes.nickname =
        clientString(handler, clientId, static_cast<std::size_t>(CLIENT_NICKNAME));

    if (const auto value = clientInt(handler, clientId,
                                     static_cast<std::size_t>(CLIENT_FLAG_TALKING))) {
        attributes.talking = *value == STATUS_TALKING;
    }
    if (const auto value = clientInt(handler, clientId,
                                     static_cast<std::size_t>(CLIENT_INPUT_MUTED))) {
        attributes.inputMuted = *value == MUTEINPUT_MUTED;
    }
    if (const auto value = clientInt(handler, clientId,
                                     static_cast<std::size_t>(CLIENT_OUTPUT_MUTED))) {
        attributes.outputMuted = *value == MUTEOUTPUT_MUTED;
    }
    if (const auto value = clientInt(handler, clientId,
                                     static_cast<std::size_t>(CLIENT_INPUT_HARDWARE))) {
        attributes.inputHardwareDisabled = *value == HARDWAREINPUT_DISABLED;
    }
    if (const auto value = clientInt(handler, clientId,
                                     static_cast<std::size_t>(CLIENT_AWAY))) {
        attributes.away = *value != AWAY_NONE;
    }
    if (const auto value = clientInt(handler, clientId,
                                     static_cast<std::size_t>(CLIENT_IS_RECORDING))) {
        attributes.isRecording = *value != 0;
    }
    if (const auto value = clientInt(handler, clientId,
                                     static_cast<std::size_t>(CLIENT_IS_PRIORITY_SPEAKER))) {
        attributes.prioritySpeaker = *value != 0;
    }
    attributes.whispering = clientWhispering(handler, clientId);
    return attributes;
}

std::optional<bool> SdkClient::clientWhispering(std::uint64_t handler,
                                               std::uint32_t clientId) const {
    auto readWhisper = [this, handler, clientId](
                           decltype(TS3Functions::isWhispering) function)
        -> std::optional<bool> {
        if (function == nullptr || clientId > std::numeric_limits<anyID>::max()) {
            return std::nullopt;
        }
        int result = 0;
        if (function(handler, static_cast<anyID>(clientId), &result) != ERROR_ok) {
            return std::nullopt;
        }
        return result != 0;
    };
    const auto ownWhisper = readWhisper(functions_.isWhispering);
    const auto receivedWhisper = readWhisper(functions_.isReceivingWhisper);
    if (ownWhisper || receivedWhisper) {
        return ownWhisper.value_or(false) || receivedWhisper.value_or(false);
    }
    return std::nullopt;
}

void SdkClient::log(LogLevel level, const char* message, std::uint64_t handler) const {
    if (functions_.logMessage == nullptr || message == nullptr) {
        return;
    }
    (void)functions_.logMessage(message, level, "TeamSpeak Overlay Bridge", handler);
}

}  // namespace ts_overlay::sdk
