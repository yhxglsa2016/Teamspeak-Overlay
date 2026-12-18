#include "json.h"

#include <cstddef>
#include <limits>
#include <utility>

namespace ts_overlay::protocol {

namespace {

constexpr std::size_t kMaxJsonDepth = 64U;

class Parser {
public:
    explicit Parser(const std::string& text) : text_(text) {}

    bool parse(JsonValue& out) {
        skipWhitespace();
        if (!parseValue(out, 0)) {
            return false;
        }
        skipWhitespace();
        return position_ == text_.size();
    }

private:
    bool parseValue(JsonValue& out, std::size_t depth) {
        if (depth > kMaxJsonDepth || position_ >= text_.size()) {
            return false;
        }
        const char ch = text_[position_];
        if (ch == '{') {
            return parseObject(out, depth);
        }
        if (ch == '[') {
            return parseArray(out, depth);
        }
        if (ch == '"') {
            out.type = JsonType::String;
            return parseString(out.text);
        }
        if (ch == 't') {
            return parseLiteral("true", out, JsonType::Bool, true);
        }
        if (ch == 'f') {
            return parseLiteral("false", out, JsonType::Bool, false);
        }
        if (ch == 'n') {
            return parseLiteral("null", out, JsonType::Null, false);
        }
        if (ch == '-' || (ch >= '0' && ch <= '9')) {
            out.type = JsonType::Number;
            return parseNumber(out.text);
        }
        return false;
    }

    bool parseLiteral(const char* literal, JsonValue& out, JsonType type, bool boolean) {
        const std::size_t length = std::char_traits<char>::length(literal);
        if (text_.compare(position_, length, literal) != 0) {
            return false;
        }
        position_ += length;
        out.type = type;
        out.boolean = boolean;
        return true;
    }

    bool parseNumber(std::string& out) {
        const std::size_t start = position_;
        if (text_[position_] == '-') {
            ++position_;
            if (position_ >= text_.size()) {
                return false;
            }
        }
        if (text_[position_] == '0') {
            ++position_;
        } else if (text_[position_] >= '1' && text_[position_] <= '9') {
            while (position_ < text_.size() && text_[position_] >= '0' &&
                   text_[position_] <= '9') {
                ++position_;
            }
        } else {
            return false;
        }
        if (position_ < text_.size() && text_[position_] == '.') {
            ++position_;
            const std::size_t fractionStart = position_;
            while (position_ < text_.size() && text_[position_] >= '0' &&
                   text_[position_] <= '9') {
                ++position_;
            }
            if (position_ == fractionStart) {
                return false;
            }
        }
        if (position_ < text_.size() &&
            (text_[position_] == 'e' || text_[position_] == 'E')) {
            ++position_;
            if (position_ < text_.size() &&
                (text_[position_] == '+' || text_[position_] == '-')) {
                ++position_;
            }
            const std::size_t exponentStart = position_;
            while (position_ < text_.size() && text_[position_] >= '0' &&
                   text_[position_] <= '9') {
                ++position_;
            }
            if (position_ == exponentStart) {
                return false;
            }
        }
        out = text_.substr(start, position_ - start);
        return true;
    }

    static bool appendUtf8(std::string& out, std::uint32_t codepoint) {
        if (codepoint <= 0x7FU) {
            out.push_back(static_cast<char>(codepoint));
        } else if (codepoint <= 0x7FFU) {
            out.push_back(static_cast<char>(0xC0U | (codepoint >> 6U)));
            out.push_back(static_cast<char>(0x80U | (codepoint & 0x3FU)));
        } else if (codepoint <= 0xFFFFU) {
            out.push_back(static_cast<char>(0xE0U | (codepoint >> 12U)));
            out.push_back(static_cast<char>(0x80U | ((codepoint >> 6U) & 0x3FU)));
            out.push_back(static_cast<char>(0x80U | (codepoint & 0x3FU)));
        } else if (codepoint <= 0x10FFFFU) {
            out.push_back(static_cast<char>(0xF0U | (codepoint >> 18U)));
            out.push_back(static_cast<char>(0x80U | ((codepoint >> 12U) & 0x3FU)));
            out.push_back(static_cast<char>(0x80U | ((codepoint >> 6U) & 0x3FU)));
            out.push_back(static_cast<char>(0x80U | (codepoint & 0x3FU)));
        } else {
            return false;
        }
        return true;
    }

    bool parseHex4(std::uint32_t& value) {
        if (position_ + 4U > text_.size()) {
            return false;
        }
        value = 0;
        for (std::size_t i = 0; i < 4U; ++i) {
            const char ch = text_[position_ + i];
            std::uint32_t digit = 0;
            if (ch >= '0' && ch <= '9') {
                digit = static_cast<std::uint32_t>(ch - '0');
            } else if (ch >= 'a' && ch <= 'f') {
                digit = static_cast<std::uint32_t>(ch - 'a' + 10);
            } else if (ch >= 'A' && ch <= 'F') {
                digit = static_cast<std::uint32_t>(ch - 'A' + 10);
            } else {
                return false;
            }
            value = (value << 4U) | digit;
        }
        position_ += 4U;
        return true;
    }

    bool parseString(std::string& out) {
        if (position_ >= text_.size() || text_[position_] != '"') {
            return false;
        }
        ++position_;
        out.clear();
        while (position_ < text_.size()) {
            const unsigned char ch = static_cast<unsigned char>(text_[position_]);
            if (ch == '"') {
                ++position_;
                return true;
            }
            if (ch < 0x20U) {
                return false;
            }
            if (ch != '\\') {
                out.push_back(static_cast<char>(ch));
                ++position_;
                continue;
            }
            ++position_;
            if (position_ >= text_.size()) {
                return false;
            }
            const char escape = text_[position_++];
            switch (escape) {
                case '"':
                    out.push_back('"');
                    break;
                case '\\':
                    out.push_back('\\');
                    break;
                case '/':
                    out.push_back('/');
                    break;
                case 'b':
                    out.push_back('\b');
                    break;
                case 'f':
                    out.push_back('\f');
                    break;
                case 'n':
                    out.push_back('\n');
                    break;
                case 'r':
                    out.push_back('\r');
                    break;
                case 't':
                    out.push_back('\t');
                    break;
                case 'u': {
                    std::uint32_t codepoint = 0;
                    if (!parseHex4(codepoint)) {
                        return false;
                    }
                    if (codepoint >= 0xD800U && codepoint <= 0xDBFFU) {
                        if (position_ + 2U > text_.size() || text_[position_] != '\\' ||
                            text_[position_ + 1U] != 'u') {
                            return false;
                        }
                        position_ += 2U;
                        std::uint32_t low = 0;
                        if (!parseHex4(low) || low < 0xDC00U || low > 0xDFFFU) {
                            return false;
                        }
                        codepoint = 0x10000U + ((codepoint - 0xD800U) << 10U) + (low - 0xDC00U);
                    } else if (codepoint >= 0xDC00U && codepoint <= 0xDFFFU) {
                        return false;
                    }
                    if (!appendUtf8(out, codepoint)) {
                        return false;
                    }
                    break;
                }
                default:
                    return false;
            }
        }
        return false;
    }

    bool parseArray(JsonValue& out, std::size_t depth) {
        ++position_;
        out.type = JsonType::Array;
        out.array.clear();
        skipWhitespace();
        if (position_ < text_.size() && text_[position_] == ']') {
            ++position_;
            return true;
        }
        while (position_ < text_.size()) {
            JsonValue item;
            skipWhitespace();
            if (!parseValue(item, depth + 1U)) {
                return false;
            }
            out.array.push_back(std::move(item));
            skipWhitespace();
            if (position_ >= text_.size()) {
                return false;
            }
            if (text_[position_] == ',') {
                ++position_;
                continue;
            }
            if (text_[position_] == ']') {
                ++position_;
                return true;
            }
            return false;
        }
        return false;
    }

    bool parseObject(JsonValue& out, std::size_t depth) {
        ++position_;
        out.type = JsonType::Object;
        out.object.clear();
        skipWhitespace();
        if (position_ < text_.size() && text_[position_] == '}') {
            ++position_;
            return true;
        }
        while (position_ < text_.size()) {
            skipWhitespace();
            std::string key;
            if (!parseString(key)) {
                return false;
            }
            skipWhitespace();
            if (position_ >= text_.size() || text_[position_] != ':') {
                return false;
            }
            ++position_;
            skipWhitespace();
            JsonValue value;
            if (!parseValue(value, depth + 1U)) {
                return false;
            }
            if (out.object.find(key) != out.object.end()) {
                return false;
            }
            out.object.emplace(std::move(key), std::move(value));
            skipWhitespace();
            if (position_ >= text_.size()) {
                return false;
            }
            if (text_[position_] == ',') {
                ++position_;
                continue;
            }
            if (text_[position_] == '}') {
                ++position_;
                return true;
            }
            return false;
        }
        return false;
    }

    void skipWhitespace() {
        while (position_ < text_.size()) {
            const char ch = text_[position_];
            if (ch == ' ' || ch == '\t' || ch == '\n' || ch == '\r') {
                ++position_;
            } else {
                break;
            }
        }
    }

    const std::string& text_;
    std::size_t position_ = 0;
};

}  // namespace

bool isValidUtf8(const std::string& text) {
    std::size_t i = 0;
    while (i < text.size()) {
        const std::uint8_t first = static_cast<std::uint8_t>(text[i]);
        if (first <= 0x7FU) {
            ++i;
            continue;
        }
        std::size_t length = 0;
        std::uint32_t codepoint = 0;
        std::uint32_t minimum = 0;
        if ((first & 0xE0U) == 0xC0U) {
            length = 2;
            codepoint = first & 0x1FU;
            minimum = 0x80U;
        } else if ((first & 0xF0U) == 0xE0U) {
            length = 3;
            codepoint = first & 0x0FU;
            minimum = 0x800U;
        } else if ((first & 0xF8U) == 0xF0U) {
            length = 4;
            codepoint = first & 0x07U;
            minimum = 0x10000U;
        } else {
            return false;
        }
        if (i + length > text.size()) {
            return false;
        }
        for (std::size_t k = 1; k < length; ++k) {
            const std::uint8_t next = static_cast<std::uint8_t>(text[i + k]);
            if ((next & 0xC0U) != 0x80U) {
                return false;
            }
            codepoint = (codepoint << 6U) | (next & 0x3FU);
        }
        if (codepoint < minimum || codepoint > 0x10FFFFU ||
            (codepoint >= 0xD800U && codepoint <= 0xDFFFU)) {
            return false;
        }
        i += length;
    }
    return true;
}

bool parseJson(const std::string& text, JsonValue& out) {
    if (!isValidUtf8(text)) {
        return false;
    }
    out = JsonValue{};
    Parser parser(text);
    return parser.parse(out);
}

void appendJsonString(std::string& out, const std::string& value) {
    static constexpr char kHex[] = "0123456789abcdef";
    out.push_back('"');
    for (std::size_t i = 0; i < value.size(); ++i) {
        const unsigned char byte = static_cast<unsigned char>(value[i]);
        switch (byte) {
            case '"':
                out += "\\\"";
                break;
            case '\\':
                out += "\\\\";
                break;
            case '\b':
                out += "\\b";
                break;
            case '\f':
                out += "\\f";
                break;
            case '\n':
                out += "\\n";
                break;
            case '\r':
                out += "\\r";
                break;
            case '\t':
                out += "\\t";
                break;
            default:
                if (byte < 0x20U) {
                    out += "\\u00";
                    out.push_back(kHex[(byte >> 4U) & 0x0FU]);
                    out.push_back(kHex[byte & 0x0FU]);
                } else {
                    out.push_back(static_cast<char>(byte));
                }
                break;
        }
    }
    out.push_back('"');
}

bool parseU64Number(const std::string& raw, std::uint64_t& out) {
    if (raw.empty()) {
        return false;
    }
    for (char ch : raw) {
        if (ch < '0' || ch > '9') {
            return false;
        }
    }
    std::uint64_t value = 0;
    constexpr std::uint64_t kMax = std::numeric_limits<std::uint64_t>::max();
    for (char ch : raw) {
        const std::uint64_t digit = static_cast<std::uint64_t>(ch - '0');
        if (value > (kMax - digit) / 10U) {
            return false;
        }
        value = value * 10U + digit;
    }
    out = value;
    return true;
}

std::size_t utf8CodepointCount(const std::string& text) {
    std::size_t count = 0;
    for (char raw : text) {
        const unsigned char byte = static_cast<unsigned char>(raw);
        if ((byte & 0xC0U) != 0x80U) {
            ++count;
        }
    }
    return count;
}

}  // namespace ts_overlay::protocol
