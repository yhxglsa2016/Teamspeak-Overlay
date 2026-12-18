#include "bridge/bridge_config.h"

#include <windows.h>
#include <wincrypt.h>

#include <algorithm>
#include <charconv>
#include <string>
#include <string_view>
#include <vector>

namespace ts_overlay::bridge {
namespace {

constexpr std::size_t kMaxBase64Bytes = 4096;
constexpr std::string_view kPortPrefix = "[bridge]\r\nport=";
constexpr std::string_view kTokenPrefix = "\r\ntokenDpapi=";

class ReadHandle {
public:
    explicit ReadHandle(const std::filesystem::path& path)
        : handle(CreateFileW(path.c_str(), GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_DELETE,
                             nullptr, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr)) {}

    ~ReadHandle() {
        if (handle != INVALID_HANDLE_VALUE) {
            CloseHandle(handle);
        }
    }

    ReadHandle(const ReadHandle&) = delete;
    ReadHandle& operator=(const ReadHandle&) = delete;
    const HANDLE handle;
};

struct Plaintext {
    ~Plaintext() {
        if (blob.pbData) {
            SecureZeroMemory(blob.pbData, blob.cbData);
            LocalFree(blob.pbData);
        }
    }
    DATA_BLOB blob{};
};

std::string readIni(const std::filesystem::path& path) {
    // Share deletion so an open reader cannot prevent the server's atomic replacement.
    ReadHandle file(path);
    if (file.handle == INVALID_HANDLE_VALUE || GetFileType(file.handle) != FILE_TYPE_DISK) {
        return {};
    }
    constexpr std::size_t kMaxIniBytes = kPortPrefix.size() + 5 + kTokenPrefix.size() +
                                         kMaxBase64Bytes + 2;
    std::string text(kMaxIniBytes + 1, '\0');
    std::size_t used = 0;
    while (used < text.size()) {
        DWORD read = 0;
        if (!ReadFile(file.handle, text.data() + used, static_cast<DWORD>(text.size() - used),
                      &read, nullptr)) {
            return {};
        }
        if (read == 0) {
            text.resize(used);
            return text;
        }
        used += read;
    }
    return {};
}

std::vector<BYTE> decodeCiphertext(std::string_view text) {
    if (text.empty() || text.size() > kMaxBase64Bytes || text.size() % 4 != 0) {
        return {};
    }
    std::vector<BYTE> bytes(text.size() / 4 * 3);
    DWORD size = static_cast<DWORD>(bytes.size());
    if (!CryptStringToBinaryA(text.data(), static_cast<DWORD>(text.size()),
                              CRYPT_STRING_BASE64 | CRYPT_STRING_STRICT, bytes.data(),
                              &size, nullptr, nullptr)) {
        return {};
    }
    bytes.resize(size);
    // Round-trip to reject whitespace, noncanonical padding and alternate alphabets.
    std::string canonical(text.size() + 1, '\0');
    DWORD canonicalSize = static_cast<DWORD>(canonical.size());
    if (bytes.empty() ||
        !CryptBinaryToStringA(bytes.data(), size, CRYPT_STRING_BASE64 | CRYPT_STRING_NOCRLF,
                              canonical.data(), &canonicalSize) ||
        std::string_view(canonical.data(), canonicalSize) != text) {
        return {};
    }
    return bytes;
}

}  // namespace

std::filesystem::path defaultConfigPath() {
    const DWORD required = GetEnvironmentVariableW(L"APPDATA", nullptr, 0);
    if (required == 0) {
        return {};
    }
    std::wstring appData(required, L'\0');
    const DWORD count = GetEnvironmentVariableW(L"APPDATA", appData.data(), required);
    if (count == 0 || count >= required) {
        return {};
    }
    appData.resize(count);
    const std::filesystem::path root(appData);
    if (!root.is_absolute()) {
        return {};
    }
    return root / L"TeamSpeakOverlay" / L"ts3_bridge.ini";
}

BridgeConfig::~BridgeConfig() {
    SecureZeroMemory(key_.data(), key_.size());
}

bool BridgeConfig::load(const std::filesystem::path& path) {
    port_ = 0;
    SecureZeroMemory(key_.data(), key_.size());
    const auto text = readIni(path);
    const std::string_view ini(text);
    if (ini.substr(0, kPortPrefix.size()) != kPortPrefix ||
        ini.substr(ini.size() - 2) != "\r\n") {
        return false;
    }
    const auto tokenStart = ini.find(kTokenPrefix, kPortPrefix.size());
    if (tokenStart == std::string_view::npos) {
        return false;
    }
    const auto portText = ini.substr(kPortPrefix.size(), tokenStart - kPortPrefix.size());
    unsigned int port = 0;
    const auto end = portText.data() + portText.size();
    const auto parsed = std::from_chars(portText.data(), end, port);
    if (parsed.ec != std::errc{} || parsed.ptr != end || portText.front() == '0' ||
        port < 1024 || port > 65535) {
        return false;
    }
    const auto cipherStart = tokenStart + kTokenPrefix.size();
    auto bytes = decodeCiphertext(ini.substr(cipherStart, ini.size() - cipherStart - 2));
    if (bytes.empty()) {
        return false;
    }
    DATA_BLOB ciphertext{static_cast<DWORD>(bytes.size()), bytes.data()};
    Plaintext plaintext;
    if (!CryptUnprotectData(&ciphertext, nullptr, nullptr, nullptr, nullptr,
                            CRYPTPROTECT_UI_FORBIDDEN, &plaintext.blob) ||
        plaintext.blob.cbData != key_.size() || !plaintext.blob.pbData) {
        return false;
    }
    std::copy_n(plaintext.blob.pbData, key_.size(), key_.begin());
    port_ = static_cast<std::uint16_t>(port);
    return true;
}

}  // namespace ts_overlay::bridge
