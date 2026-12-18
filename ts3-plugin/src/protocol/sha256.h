#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <string>
#include <vector>

namespace ts_overlay::protocol {

using Digest32 = std::array<std::uint8_t, 32>;

Digest32 sha256(const std::uint8_t* data, std::size_t length);
Digest32 sha256(const std::vector<std::uint8_t>& data);
Digest32 sha256(const std::string& data);

Digest32 hmacSha256(const std::vector<std::uint8_t>& key,
                    const std::vector<std::uint8_t>& data);
Digest32 hmacSha256(const std::vector<std::uint8_t>& key, const std::string& data);

std::string toHexLower(const std::uint8_t* data, std::size_t length);
std::string toHexLower(const Digest32& digest);
bool decodeHexLower(const std::string& text, std::vector<std::uint8_t>& out);

std::string serverProof(const std::vector<std::uint8_t>& token,
                        const std::string& clientNonce,
                        const std::string& serverNonce);
std::string clientProof(const std::vector<std::uint8_t>& token,
                        const std::string& clientNonce,
                        const std::string& serverNonce);

}  // namespace ts_overlay::protocol
