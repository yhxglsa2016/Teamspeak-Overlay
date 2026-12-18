#pragma once

#include <array>
#include <cstdint>
#include <filesystem>

namespace ts_overlay::bridge {

class BridgeConfig {
public:
    BridgeConfig() = default;
    ~BridgeConfig();
    BridgeConfig(const BridgeConfig&) = delete;
    BridgeConfig& operator=(const BridgeConfig&) = delete;

    bool load(const std::filesystem::path& path);
    std::uint16_t port() const noexcept { return port_; }
    const std::array<std::uint8_t, 32>& key() const noexcept { return key_; }

private:
    std::uint16_t port_ = 0;
    std::array<std::uint8_t, 32> key_{};
};

std::filesystem::path defaultConfigPath();

}  // namespace ts_overlay::bridge
