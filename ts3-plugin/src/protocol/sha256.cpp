#include "sha256.h"

#include <algorithm>
#include <utility>

namespace ts_overlay::protocol {

namespace {

constexpr std::array<std::uint32_t, 64> kRoundConstants = {
    0x428a2f98U, 0x71374491U, 0xb5c0fbcfU, 0xe9b5dba5U, 0x3956c25bU, 0x59f111f1U, 0x923f82a4U,
    0xab1c5ed5U, 0xd807aa98U, 0x12835b01U, 0x243185beU, 0x550c7dc3U, 0x72be5d74U, 0x80deb1feU,
    0x9bdc06a7U, 0xc19bf174U, 0xe49b69c1U, 0xefbe4786U, 0x0fc19dc6U, 0x240ca1ccU, 0x2de92c6fU,
    0x4a7484aaU, 0x5cb0a9dcU, 0x76f988daU, 0x983e5152U, 0xa831c66dU, 0xb00327c8U, 0xbf597fc7U,
    0xc6e00bf3U, 0xd5a79147U, 0x06ca6351U, 0x14292967U, 0x27b70a85U, 0x2e1b2138U, 0x4d2c6dfcU,
    0x53380d13U, 0x650a7354U, 0x766a0abbU, 0x81c2c92eU, 0x92722c85U, 0xa2bfe8a1U, 0xa81a664bU,
    0xc24b8b70U, 0xc76c51a3U, 0xd192e819U, 0xd6990624U, 0xf40e3585U, 0x106aa070U, 0x19a4c116U,
    0x1e376c08U, 0x2748774cU, 0x34b0bcb5U, 0x391c0cb3U, 0x4ed8aa4aU, 0x5b9cca4fU, 0x682e6ff3U,
    0x748f82eeU, 0x78a5636fU, 0x84c87814U, 0x8cc70208U, 0x90befffaU, 0xa4506cebU, 0xbef9a3f7U,
    0xc67178f2U,
};

std::uint32_t rotr(std::uint32_t value, unsigned int count) {
    return (value >> count) | (value << (32U - count));
}

void compress(std::array<std::uint32_t, 8>& state, const std::uint8_t* block) {
    std::array<std::uint32_t, 64> w{};
    for (std::size_t i = 0; i < 16; ++i) {
        const std::size_t offset = i * 4U;
        w[i] = (static_cast<std::uint32_t>(block[offset]) << 24U) |
               (static_cast<std::uint32_t>(block[offset + 1U]) << 16U) |
               (static_cast<std::uint32_t>(block[offset + 2U]) << 8U) |
               static_cast<std::uint32_t>(block[offset + 3U]);
    }
    for (std::size_t i = 16; i < 64; ++i) {
        const std::uint32_t s0 =
            rotr(w[i - 15U], 7U) ^ rotr(w[i - 15U], 18U) ^ (w[i - 15U] >> 3U);
        const std::uint32_t s1 =
            rotr(w[i - 2U], 17U) ^ rotr(w[i - 2U], 19U) ^ (w[i - 2U] >> 10U);
        w[i] = w[i - 16U] + s0 + w[i - 7U] + s1;
    }

    std::uint32_t a = state[0];
    std::uint32_t b = state[1];
    std::uint32_t c = state[2];
    std::uint32_t d = state[3];
    std::uint32_t e = state[4];
    std::uint32_t f = state[5];
    std::uint32_t g = state[6];
    std::uint32_t h = state[7];

    for (std::size_t i = 0; i < 64; ++i) {
        const std::uint32_t s1 = rotr(e, 6U) ^ rotr(e, 11U) ^ rotr(e, 25U);
        const std::uint32_t ch = (e & f) ^ ((~e) & g);
        const std::uint32_t temp1 = h + s1 + ch + kRoundConstants[i] + w[i];
        const std::uint32_t s0 = rotr(a, 2U) ^ rotr(a, 13U) ^ rotr(a, 22U);
        const std::uint32_t maj = (a & b) ^ (a & c) ^ (b & c);
        const std::uint32_t temp2 = s0 + maj;

        h = g;
        g = f;
        f = e;
        e = d + temp1;
        d = c;
        c = b;
        b = a;
        a = temp1 + temp2;
    }

    state[0] += a;
    state[1] += b;
    state[2] += c;
    state[3] += d;
    state[4] += e;
    state[5] += f;
    state[6] += g;
    state[7] += h;
}

}  // namespace

Digest32 sha256(const std::uint8_t* data, std::size_t length) {
    std::array<std::uint32_t, 8> state = {
        0x6a09e667U, 0xbb67ae85U, 0x3c6ef372U, 0xa54ff53aU,
        0x510e527fU, 0x9b05688cU, 0x1f83d9abU, 0x5be0cd19U,
    };

    std::vector<std::uint8_t> padded;
    padded.reserve(length + 72U);
    if (length > 0U) {
        padded.insert(padded.end(), data, data + length);
    }
    padded.push_back(0x80U);
    while (padded.size() % 64U != 56U) {
        padded.push_back(0U);
    }
    const std::uint64_t bitLength = static_cast<std::uint64_t>(length) * 8U;
    for (int shift = 56; shift >= 0; shift -= 8) {
        padded.push_back(static_cast<std::uint8_t>((bitLength >> shift) & 0xFFU));
    }

    for (std::size_t offset = 0; offset < padded.size(); offset += 64U) {
        compress(state, padded.data() + offset);
    }

    Digest32 digest{};
    for (std::size_t i = 0; i < 8U; ++i) {
        digest[i * 4U] = static_cast<std::uint8_t>((state[i] >> 24U) & 0xFFU);
        digest[i * 4U + 1U] = static_cast<std::uint8_t>((state[i] >> 16U) & 0xFFU);
        digest[i * 4U + 2U] = static_cast<std::uint8_t>((state[i] >> 8U) & 0xFFU);
        digest[i * 4U + 3U] = static_cast<std::uint8_t>(state[i] & 0xFFU);
    }
    return digest;
}

Digest32 sha256(const std::vector<std::uint8_t>& data) {
    return sha256(data.data(), data.size());
}

Digest32 sha256(const std::string& data) {
    return sha256(reinterpret_cast<const std::uint8_t*>(data.data()), data.size());
}

Digest32 hmacSha256(const std::vector<std::uint8_t>& key,
                    const std::vector<std::uint8_t>& data) {
    std::array<std::uint8_t, 64> blockKey{};
    if (key.size() > blockKey.size()) {
        const Digest32 digest = sha256(key);
        std::copy(digest.begin(), digest.end(), blockKey.begin());
    } else if (!key.empty()) {
        std::copy(key.begin(), key.end(), blockKey.begin());
    }

    std::vector<std::uint8_t> inner;
    inner.reserve(64U + data.size());
    for (std::uint8_t byte : blockKey) {
        inner.push_back(static_cast<std::uint8_t>(byte ^ 0x36U));
    }
    inner.insert(inner.end(), data.begin(), data.end());
    const Digest32 innerDigest = sha256(inner);

    std::vector<std::uint8_t> outer;
    outer.reserve(96U);
    for (std::uint8_t byte : blockKey) {
        outer.push_back(static_cast<std::uint8_t>(byte ^ 0x5cU));
    }
    outer.insert(outer.end(), innerDigest.begin(), innerDigest.end());
    return sha256(outer);
}

Digest32 hmacSha256(const std::vector<std::uint8_t>& key, const std::string& data) {
    const std::vector<std::uint8_t> bytes(data.begin(), data.end());
    return hmacSha256(key, bytes);
}

std::string toHexLower(const std::uint8_t* data, std::size_t length) {
    static constexpr char kHex[] = "0123456789abcdef";
    std::string out;
    out.reserve(length * 2U);
    for (std::size_t i = 0; i < length; ++i) {
        out.push_back(kHex[(data[i] >> 4U) & 0x0FU]);
        out.push_back(kHex[data[i] & 0x0FU]);
    }
    return out;
}

std::string toHexLower(const Digest32& digest) {
    return toHexLower(digest.data(), digest.size());
}

bool decodeHexLower(const std::string& text, std::vector<std::uint8_t>& out) {
    out.clear();
    if (text.size() % 2U != 0U) {
        return false;
    }
    auto nibble = [](char value, std::uint8_t& result) -> bool {
        if (value >= '0' && value <= '9') {
            result = static_cast<std::uint8_t>(value - '0');
            return true;
        }
        if (value >= 'a' && value <= 'f') {
            result = static_cast<std::uint8_t>(value - 'a' + 10);
            return true;
        }
        return false;
    };
    out.reserve(text.size() / 2U);
    for (std::size_t i = 0; i < text.size(); i += 2U) {
        std::uint8_t high = 0;
        std::uint8_t low = 0;
        if (!nibble(text[i], high) || !nibble(text[i + 1U], low)) {
            out.clear();
            return false;
        }
        out.push_back(static_cast<std::uint8_t>((high << 4U) | low));
    }
    return true;
}

std::string serverProof(const std::vector<std::uint8_t>& token,
                        const std::string& clientNonce,
                        const std::string& serverNonce) {
    const std::string canonical = clientNonce + ":" + serverNonce;
    return toHexLower(hmacSha256(token, canonical));
}

std::string clientProof(const std::vector<std::uint8_t>& token,
                        const std::string& clientNonce,
                        const std::string& serverNonce) {
    const std::string canonical = serverNonce + ":" + clientNonce;
    return toHexLower(hmacSha256(token, canonical));
}

}  // namespace ts_overlay::protocol
