#pragma once
// JavaScript global helpers: coercing isNaN/isFinite, URI encode/decode,
// atob/btoa, structuredClone, and crypto.randomUUID. Every helper takes
// JsValue so arguments follow JavaScript conversion order. Throwing paths
// use catchable JsValue errors; the build enables -fexceptions whenever
// this header is included (see generated_needs_exceptions).
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <functional>
#include <random>
#include <string>
#include <type_traits>
#include <unordered_map>
#include <utility>
#include <vector>

#include "js_convert.h"
#include "js_value.h"

namespace morph
{

// ── Catchable global errors ─────────────────────────────────────

[[noreturn]] inline void throw_uri_error(const char* what)
{
#ifdef __cpp_exceptions
    throw JsValue(JsObject{{"name", JsValue("URIError")}, {"message", JsValue(what)}});
#else
    (void)what;
    std::abort();
#endif
}

[[noreturn]] inline void throw_invalid_character_error(const char* what)
{
#ifdef __cpp_exceptions
    throw JsValue(
        JsObject{{"name", JsValue("InvalidCharacterError")}, {"message", JsValue(what)}});
#else
    (void)what;
    std::abort();
#endif
}

[[noreturn]] inline void throw_data_clone_error(const char* what)
{
#ifdef __cpp_exceptions
    throw JsValue(
        JsObject{{"name", JsValue("DataCloneError")}, {"message", JsValue(what)}});
#else
    (void)what;
    std::abort();
#endif
}

// Expression-position throw for callbacks that structuredClone cannot
// serialize (source-level function values).
[[noreturn]] inline JsValue js_data_clone_error(const char* what)
{
    throw_data_clone_error(what);
}

// ── Coercing isNaN / isFinite ───────────────────────────────────

inline bool js_global_is_nan(const JsValue& value)
{
    return std::isnan(js_to_number(value).as_double());
}

inline bool js_global_is_finite(const JsValue& value)
{
    return std::isfinite(js_to_number(value).as_double());
}

// ── URI helpers ─────────────────────────────────────────────────

namespace globals_detail
{
inline bool uri_hex(unsigned char c, int& out)
{
    if (c >= '0' && c <= '9')
    {
        out = c - '0';
        return true;
    }
    if (c >= 'a' && c <= 'f')
    {
        out = c - 'a' + 10;
        return true;
    }
    if (c >= 'A' && c <= 'F')
    {
        out = c - 'A' + 10;
        return true;
    }
    return false;
}

inline bool uri_reserved(unsigned char c)
{
    switch (c)
    {
    case ';':
    case '/':
    case '?':
    case ':':
    case '@':
    case '&':
    case '=':
    case '+':
    case '$':
    case ',':
    case '#':
        return true;
    default:
        return false;
    }
}

inline bool uri_unreserved(unsigned char c, bool component)
{
    if ((c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z') || (c >= '0' && c <= '9'))
    {
        return true;
    }
    switch (c)
    {
    case '-':
    case '_':
    case '.':
    case '!':
    case '~':
    case '*':
    case '\'':
    case '(':
    case ')':
        return true;
    default:
        break;
    }
    if (!component)
    {
        switch (c)
        {
        case ';':
        case '/':
        case '?':
        case ':':
        case '@':
        case '&':
        case '=':
        case '+':
        case '$':
        case ',':
        case '#':
            return true;
        default:
            break;
        }
    }
    return false;
}

// Code point widths for UTF-8 validation. Returns 0 for a continuation
// byte or an invalid lead.
inline size_t utf8_width(unsigned char c)
{
    if (c < 0x80)
    {
        return 1;
    }
    if ((c & 0xE0) == 0xC0)
    {
        return 2;
    }
    if ((c & 0xF0) == 0xE0)
    {
        return 3;
    }
    if ((c & 0xF8) == 0xF0)
    {
        return 4;
    }
    return 0;
}

inline uint32_t utf8_code_point(const std::vector<unsigned char>& bytes, size_t width)
{
    if (width == 1)
    {
        return bytes[0];
    }
    uint32_t cp = bytes[0] & (0xFF >> (width + 1));
    for (size_t i = 1; i < width; ++i)
    {
        cp = (cp << 6) | (bytes[i] & 0x3F);
    }
    return cp;
}

inline void append_utf8(std::string& out, uint32_t cp)
{
    if (cp < 0x80)
    {
        out.push_back(char(cp));
    }
    else if (cp < 0x800)
    {
        out.push_back(char(0xC0 | (cp >> 6)));
        out.push_back(char(0x80 | (cp & 0x3F)));
    }
    else if (cp < 0x10000)
    {
        out.push_back(char(0xE0 | (cp >> 12)));
        out.push_back(char(0x80 | ((cp >> 6) & 0x3F)));
        out.push_back(char(0x80 | (cp & 0x3F)));
    }
    else
    {
        out.push_back(char(0xF0 | (cp >> 18)));
        out.push_back(char(0x80 | ((cp >> 12) & 0x3F)));
        out.push_back(char(0x80 | ((cp >> 6) & 0x3F)));
        out.push_back(char(0x80 | (cp & 0x3F)));
    }
}

// True when the byte sequence is a shortest-form UTF-8 scalar value
// (no overlongs, surrogates, or values past U+10FFFF). URI decoders throw
// URIError for those, matching the ECMAScript percent-decode algorithm.
inline bool utf8_scalar(const std::vector<unsigned char>& bytes)
{
    const size_t width = bytes.size();
    if (width == 0 || width > 4 || width != utf8_width(bytes[0]))
    {
        return false;
    }
    for (size_t i = 1; i < width; ++i)
    {
        if ((bytes[i] & 0xC0) != 0x80)
        {
            return false;
        }
    }
    const uint32_t cp = utf8_code_point(bytes, width);
    if (width == 2 && cp < 0x80)
    {
        return false;
    }
    if (width == 3 && cp < 0x800)
    {
        return false;
    }
    if (width == 4 && cp < 0x10000)
    {
        return false;
    }
    if (cp > 0x10FFFF || (cp >= 0xD800 && cp <= 0xDFFF))
    {
        return false;
    }
    return true;
}

inline std::string encode_uri_text(const std::string& text, bool component)
{
    static const char* hex = "0123456789ABCDEF";
    std::string out;
    out.reserve(text.size());
    for (const unsigned char c : text)
    {
        if (uri_unreserved(c, component))
        {
            out.push_back(char(c));
        }
        else
        {
            out.push_back('%');
            out.push_back(hex[(c >> 4) & 0xF]);
            out.push_back(hex[c & 0xF]);
        }
    }
    return out;
}

inline std::string decode_uri_text(const std::string& text, bool component)
{
    std::string out;
    out.reserve(text.size());
    size_t i = 0;
    while (i < text.size())
    {
        const unsigned char c = static_cast<unsigned char>(text[i]);
        if (c != '%')
        {
            out.push_back(char(c));
            ++i;
            continue;
        }
        if (i + 2 >= text.size())
        {
            throw_uri_error("URI malformed");
        }
        int hi = 0;
        int lo = 0;
        if (!uri_hex(static_cast<unsigned char>(text[i + 1]), hi)
            || !uri_hex(static_cast<unsigned char>(text[i + 2]), lo))
        {
            throw_uri_error("URI malformed");
        }
        const unsigned char first = static_cast<unsigned char>((hi << 4) | lo);
        const size_t escape_start = i;
        i += 3;
        if (first < 0x80)
        {
            if (!component && uri_reserved(first))
            {
                // decodeURI leaves reserved escapes spelled as written.
                out.append(text, escape_start, 3);
            }
            else
            {
                out.push_back(char(first));
            }
            continue;
        }
        const size_t width = utf8_width(first);
        if (width < 2)
        {
            throw_uri_error("URI malformed");
        }
        std::vector<unsigned char> bytes;
        bytes.reserve(width);
        bytes.push_back(first);
        while (bytes.size() < width)
        {
            if (i + 2 >= text.size() || text[i] != '%')
            {
                throw_uri_error("URI malformed");
            }
            int h = 0;
            int l = 0;
            if (!uri_hex(static_cast<unsigned char>(text[i + 1]), h)
                || !uri_hex(static_cast<unsigned char>(text[i + 2]), l))
            {
                throw_uri_error("URI malformed");
            }
            bytes.push_back(static_cast<unsigned char>((h << 4) | l));
            i += 3;
        }
        if (!utf8_scalar(bytes))
        {
            throw_uri_error("URI malformed");
        }
        out.append(reinterpret_cast<const char*>(bytes.data()), bytes.size());
    }
    return out;
}

inline std::string value_text(const JsValue& value)
{
    return js_to_string(value).value;
}

// btoa converts UTF-8 text to the Latin-1 code points JavaScript sees, so
// `btoa("é")` encodes 0xE9 like a browser. Invalid UTF-8 bytes are passed
// through as their byte value, which keeps atob/btoa round trips lossless.
inline unsigned char latin1_byte(const std::string& text, size_t& index)
{
    const unsigned char first = static_cast<unsigned char>(text[index]);
    if (first < 0x80)
    {
        ++index;
        return first;
    }
    const size_t width = utf8_width(first);
    if (width < 2 || index + width > text.size())
    {
        ++index;
        return first;
    }
    std::vector<unsigned char> bytes;
    bytes.reserve(width);
    bytes.push_back(first);
    for (size_t i = 1; i < width; ++i)
    {
        const unsigned char next = static_cast<unsigned char>(text[index + i]);
        if ((next & 0xC0) != 0x80)
        {
            ++index;
            return first;
        }
        bytes.push_back(next);
    }
    if (!utf8_scalar(bytes))
    {
        ++index;
        return first;
    }
    const uint32_t cp = utf8_code_point(bytes, width);
    if (cp > 0xFF)
    {
        throw_invalid_character_error(
            "The string to be encoded contains characters outside of the Latin1 range.");
    }
    index += width;
    return static_cast<unsigned char>(cp);
}

inline int base64_value(unsigned char c)
{
    if (c >= 'A' && c <= 'Z')
    {
        return c - 'A';
    }
    if (c >= 'a' && c <= 'z')
    {
        return c - 'a' + 26;
    }
    if (c >= '0' && c <= '9')
    {
        return c - '0' + 52;
    }
    if (c == '+')
    {
        return 62;
    }
    if (c == '/')
    {
        return 63;
    }
    return -1;
}

inline bool base64_space(unsigned char c)
{
    return c == '\t' || c == '\n' || c == '\f' || c == '\r' || c == ' ';
}
} // namespace globals_detail

inline JsString js_encode_uri(const JsValue& value)
{
    return JsString(globals_detail::encode_uri_text(globals_detail::value_text(value), false));
}

inline JsString js_encode_uri_component(const JsValue& value)
{
    return JsString(globals_detail::encode_uri_text(globals_detail::value_text(value), true));
}

inline JsString js_decode_uri(const JsValue& value)
{
    return JsString(globals_detail::decode_uri_text(globals_detail::value_text(value), false));
}

inline JsString js_decode_uri_component(const JsValue& value)
{
    return JsString(globals_detail::decode_uri_text(globals_detail::value_text(value), true));
}

// ── atob / btoa ─────────────────────────────────────────────────

inline JsString js_btoa(const JsValue& value)
{
    static const char* alphabet =
        "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    const std::string text = globals_detail::value_text(value);
    std::string out;
    size_t index = 0;
    while (index < text.size())
    {
        const unsigned char a = globals_detail::latin1_byte(text, index);
        const bool has_b = index < text.size();
        const unsigned char b = has_b ? globals_detail::latin1_byte(text, index) : 0;
        const bool has_c = index < text.size();
        const unsigned char c = has_c ? globals_detail::latin1_byte(text, index) : 0;
        out.push_back(alphabet[a >> 2]);
        out.push_back(alphabet[((a & 0x03) << 4) | (b >> 4)]);
        out.push_back(has_b ? alphabet[((b & 0x0F) << 2) | (c >> 6)] : '=');
        out.push_back(has_c ? alphabet[c & 0x3F] : '=');
    }
    return JsString(out);
}

inline JsString js_atob(const JsValue& value)
{
    const std::string text = globals_detail::value_text(value);
    // Forgiving-base64: strip ASCII whitespace, allow omitted padding.
    std::string clean;
    clean.reserve(text.size());
    for (const unsigned char c : text)
    {
        if (!globals_detail::base64_space(c))
        {
            clean.push_back(char(c));
        }
    }
    if (clean.size() % 4 == 1)
    {
        throw_invalid_character_error("The string to be decoded is not correctly encoded.");
    }
    size_t length = clean.size();
    size_t padding = 0;
    while (padding < 2 && length > 0 && clean[length - 1] == '=')
    {
        --length;
        ++padding;
    }
    for (size_t i = 0; i < length; ++i)
    {
        if (globals_detail::base64_value(static_cast<unsigned char>(clean[i])) < 0)
        {
            throw_invalid_character_error("The string to be decoded is not correctly encoded.");
        }
    }
    std::string out;
    out.reserve((length * 3) / 4 + 1);
    size_t i = 0;
    while (i + 4 <= length)
    {
        const int a = globals_detail::base64_value(static_cast<unsigned char>(clean[i]));
        const int b = globals_detail::base64_value(static_cast<unsigned char>(clean[i + 1]));
        const int c = globals_detail::base64_value(static_cast<unsigned char>(clean[i + 2]));
        const int d = globals_detail::base64_value(static_cast<unsigned char>(clean[i + 3]));
        globals_detail::append_utf8(out, static_cast<uint32_t>((a << 2) | (b >> 4)));
        globals_detail::append_utf8(
            out, static_cast<uint32_t>(((b & 0x0F) << 4) | (c >> 2)));
        globals_detail::append_utf8(out, static_cast<uint32_t>(((c & 0x03) << 6) | d));
        i += 4;
    }
    const size_t remaining = length - i;
    if (remaining == 2)
    {
        const int a = globals_detail::base64_value(static_cast<unsigned char>(clean[i]));
        const int b = globals_detail::base64_value(static_cast<unsigned char>(clean[i + 1]));
        globals_detail::append_utf8(out, static_cast<uint32_t>((a << 2) | (b >> 4)));
    }
    else if (remaining == 3)
    {
        const int a = globals_detail::base64_value(static_cast<unsigned char>(clean[i]));
        const int b = globals_detail::base64_value(static_cast<unsigned char>(clean[i + 1]));
        const int c = globals_detail::base64_value(static_cast<unsigned char>(clean[i + 2]));
        globals_detail::append_utf8(
            out, static_cast<uint32_t>((a << 2) | (b >> 4)));
        globals_detail::append_utf8(
            out, static_cast<uint32_t>(((b & 0x0F) << 4) | (c >> 2)));
    }
    return JsString(out);
}

// ── structuredClone (JsValue domain) ────────────────────────────

namespace globals_detail
{
inline JsValue clone_value(const JsValue& value, std::unordered_map<const void*, JsValue>& seen);

inline JsValue clone_array(const JsArray& array, std::unordered_map<const void*, JsValue>& seen)
{
    const void* key = array.elements.get();
    if (const auto it = seen.find(key); it != seen.end())
    {
        return it->second;
    }
    JsArray out;
    seen.emplace(key, JsValue(out));
    for (int64_t i = 0; i < static_cast<int64_t>(array.length()); ++i)
    {
        out.push(clone_value(array[i], seen));
    }
    return JsValue(out);
}

inline JsValue clone_object(const JsObject& object, std::unordered_map<const void*, JsValue>& seen)
{
    const void* key = object.properties.get();
    if (const auto it = seen.find(key); it != seen.end())
    {
        return it->second;
    }
    JsObject out;
    seen.emplace(key, JsValue(out));
    for (const auto& [name, member] : *object.properties)
    {
        out.set(name, clone_value(member, seen));
    }
    return JsValue(out);
}

inline JsValue clone_value(const JsValue& value, std::unordered_map<const void*, JsValue>& seen)
{
    if (value.is_array())
    {
        return clone_array(std::get<JsArray>(value.inner), seen);
    }
    if (value.is_object())
    {
        return clone_object(std::get<JsObject>(value.inner), seen);
    }
    if (value.is_function() || value.is_constructor())
    {
        throw_data_clone_error("function values cannot be cloned");
    }
    return value;
}
} // namespace globals_detail

inline JsValue js_structured_clone(const JsValue& value)
{
    std::unordered_map<const void*, JsValue> seen;
    return globals_detail::clone_value(value, seen);
}

// Source-level function values never reach the JsValue overload; the
// translator emits js_data_clone_error() for them. This template catches a
// hand-written C++ function passed directly and throws the same error.
template <typename F>
    requires std::is_invocable_v<F&>
JsValue js_structured_clone(F&&)
{
    throw_data_clone_error("function values cannot be cloned");
}

// ── crypto.randomUUID ───────────────────────────────────────────

inline JsString js_random_uuid()
{
    std::random_device device;
    uint8_t bytes[16];
    for (auto& byte : bytes)
    {
        byte = static_cast<uint8_t>(device() & 0xFF);
    }
    bytes[6] = static_cast<uint8_t>((bytes[6] & 0x0F) | 0x40);
    bytes[8] = static_cast<uint8_t>((bytes[8] & 0x3F) | 0x80);
    static const char* hex = "0123456789abcdef";
    std::string out;
    out.reserve(36);
    for (int i = 0; i < 16; ++i)
    {
        if (i == 4 || i == 6 || i == 8 || i == 10)
        {
            out.push_back('-');
        }
        out.push_back(hex[(bytes[i] >> 4) & 0xF]);
        out.push_back(hex[bytes[i] & 0xF]);
    }
    return JsString(out);
}

} // namespace morph
