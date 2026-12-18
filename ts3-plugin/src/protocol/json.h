#pragma once

#include <cstdint>
#include <map>
#include <string>
#include <vector>

namespace ts_overlay::protocol {

enum class JsonType {
    Null,
    Bool,
    Number,
    String,
    Array,
    Object,
};

struct JsonValue {
    JsonType type = JsonType::Null;
    bool boolean = false;
    std::string text;
    std::vector<JsonValue> array;
    std::map<std::string, JsonValue> object;

    const JsonValue* find(const std::string& key) const {
        if (type != JsonType::Object) {
            return nullptr;
        }
        const auto it = object.find(key);
        return it == object.end() ? nullptr : &it->second;
    }
};

bool isValidUtf8(const std::string& text);
bool parseJson(const std::string& text, JsonValue& out);
void appendJsonString(std::string& out, const std::string& value);
bool parseU64Number(const std::string& raw, std::uint64_t& out);
std::size_t utf8CodepointCount(const std::string& text);

}  // namespace ts_overlay::protocol
