#include "sdk/ts3_sdk.h"

#include <limits>
#include <teamspeak/public_errors_rare.h>

namespace ts_overlay::sdk {

namespace {

std::optional<bool> readWhisper(decltype(TS3Functions::isWhispering) function,
                                std::uint64_t handler, std::uint32_t clientId) {
    int result = 0;
    if (!function || clientId > (std::numeric_limits<anyID>::max)() ||
        function(handler, static_cast<anyID>(clientId), &result) != ERROR_ok) {
        return std::nullopt;
    }
    return result != 0;
}

}  // namespace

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
    return readWhisper(functions_.isWhispering, handler, clientId);
}

std::optional<bool> SdkClient::receivingWhisper(std::uint64_t handler,
                                               std::uint32_t clientId) const {
    return readWhisper(functions_.isReceivingWhisper, handler, clientId);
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
    const auto ownWhisper = sendingWhisper(handler, clientId);
    const auto receivedWhisper = receivingWhisper(handler, clientId);
    if (ownWhisper || receivedWhisper) {
        return ownWhisper.value_or(false) || receivedWhisper.value_or(false);
    }
    return std::nullopt;
}

std::optional<std::string> SdkClient::avatarPath(std::uint64_t handler,
                                                 std::uint32_t clientId) const {
    if (!functions_.getAvatar || clientId == 0 ||
        clientId > (std::numeric_limits<anyID>::max)()) {
        return std::nullopt;
    }
    char path[4096]{};
    const auto status = functions_.getAvatar(handler, static_cast<anyID>(clientId),
                                             path, sizeof(path));
    if (status == ERROR_database_empty_result) {
        return std::string{};
    }
    if (status != ERROR_ok) {
        return std::nullopt;
    }
    const auto end = std::char_traits<char>::find(path, sizeof(path), '\0');
    return end ? std::optional<std::string>(std::string(path, static_cast<std::size_t>(end - path))) : std::nullopt;
}

void SdkClient::log(LogLevel level, const char* message, std::uint64_t handler) const {
    if (functions_.logMessage == nullptr || message == nullptr) {
        return;
    }
    (void)functions_.logMessage(message, level, "TeamSpeak Overlay Bridge", handler);
}

}  // namespace ts_overlay::sdk
