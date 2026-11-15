#pragma once
// String extras for Morph's JS runtime: `String.prototype.at`,
// `codePointAt`, `concat`, plus the `String.fromCharCode` static.
//
// Morph strings are UTF-8, while JavaScript indexes UTF-16 code units.
// `at` and `codePointAt` walk UTF-8 code points; for BMP text that is
// identical to JS. For astral characters `at` returns the whole code
// point instead of a lone surrogate and `codePointAt` returns the full
// code point instead of the high surrogate. `morph check` keeps the
// accepted surface inside this documented subset.
#include <cstdint>
#include <string>
#include <utility>
#include <vector>

#include "js_types.h"

namespace morph
{
namespace string_detail
{
inline bool utf8_decode(
    const std::string& text,
    size_t offset,
    uint32_t& code_point,
    size_t& width)
{
    const auto lead = static_cast<unsigned char>(text[offset]);
    if (lead < 0x80)
    {
        code_point = lead;
        width = 1;
        return true;
    }
    size_t expected = 0;
    uint32_t value = 0;
    if ((lead & 0xE0) == 0xC0)
    {
        expected = 2;
        value = lead & 0x1F;
    }
    else if ((lead & 0xF0) == 0xE0)
    {
        expected = 3;
        value = lead & 0x0F;
    }
    else if ((lead & 0xF8) == 0xF0)
    {
        expected = 4;
        value = lead & 0x07;
    }
    else
    {
        code_point = lead;
        width = 1;
        return false;
    }
    if (offset + expected > text.size())
    {
        code_point = lead;
        width = 1;
        return false;
    }
    for (size_t i = 1; i < expected; ++i)
    {
        const auto next = static_cast<unsigned char>(text[offset + i]);
        if ((next & 0xC0) != 0x80)
        {
            code_point = lead;
            width = 1;
            return false;
        }
        value = (value << 6) | (next & 0x3F);
    }
    code_point = value;
    width = expected;
    return true;
}

struct CodePointSpan
{
    size_t offset;
    size_t width;
    uint32_t value;
};

inline std::vector<CodePointSpan> code_points(const std::string& text)
{
    std::vector<CodePointSpan> out;
    size_t offset = 0;
    while (offset < text.size())
    {
        uint32_t value = 0;
        size_t width = 1;
        (void)utf8_decode(text, offset, value, width);
        out.push_back(CodePointSpan{offset, width, value});
        offset += width;
    }
    return out;
}

inline int64_t normalize_index(int64_t index, int64_t length)
{
    if (index < 0)
    {
        index += length;
    }
    return index;
}

inline void append_code_unit(std::string& out, int64_t code)
{
    const uint32_t unit = static_cast<uint32_t>(code) & 0xFFFFu;
    if (unit < 0x80)
    {
        out.push_back(char(unit));
    }
    else if (unit < 0x800)
    {
        out.push_back(char(0xC0 | (unit >> 6)));
        out.push_back(char(0x80 | (unit & 0x3F)));
    }
    else
    {
        // Surrogate code units are preserved as three-byte sequences so
        // `fromCharCode` round-trips the code unit even though the result
        // is not valid Unicode text.
        out.push_back(char(0xE0 | (unit >> 12)));
        out.push_back(char(0x80 | ((unit >> 6) & 0x3F)));
        out.push_back(char(0x80 | (unit & 0x3F)));
    }
}
} // namespace string_detail

template <typename Receiver, typename Index>
inline JsValue js_string_at(const Receiver& receiver, const Index& index)
{
    const std::string text = _js_to_string(JsValue(receiver));
    const auto spans = string_detail::code_points(text);
    int64_t position =
        string_detail::normalize_index(js_to_integer(JsValue(index)), int64_t(spans.size()));
    if (position < 0 || position >= int64_t(spans.size()))
    {
        return JsValue(JsUndefined{});
    }
    const auto& span = spans[size_t(position)];
    return JsValue(text.substr(span.offset, span.width));
}

template <typename Receiver, typename Index>
inline JsValue js_string_code_point_at(const Receiver& receiver, const Index& index)
{
    const std::string text = _js_to_string(JsValue(receiver));
    const auto spans = string_detail::code_points(text);
    int64_t position =
        string_detail::normalize_index(js_to_integer(JsValue(index)), int64_t(spans.size()));
    if (position < 0 || position >= int64_t(spans.size()))
    {
        return JsValue(JsUndefined{});
    }
    return JsValue(int64_t(spans[size_t(position)].value));
}

/// Dynamic `.at`: arrays keep their element lookup, strings get the
/// code-point-aware path. Used when the receiver is a `JsValue`.
inline JsValue js_value_at(const JsValue& value, const JsValue& index)
{
    if (value.is_string())
    {
        return js_string_at(value, index);
    }
    if (value.is_array())
    {
        return std::get<JsArray>(value.inner).at(js_to_integer(index));
    }
    return JsValue(JsUndefined{});
}

namespace string_detail
{
template <typename T>
inline std::string concat_arg(const T& value)
{
    return _js_to_string(JsValue(value));
}

template <typename T>
inline std::string concat_arg(const std::vector<T>& value)
{
    return JsArray(value).join(JsValue(",")).value;
}
} // namespace string_detail

inline JsString js_string_concat()
{
    return JsString();
}

template <typename First, typename... Rest>
inline JsString js_string_concat(const First& first, const Rest&... rest)
{
    std::string out = string_detail::concat_arg(first);
    ((out += string_detail::concat_arg(rest)), ...);
    return JsString(std::move(out));
}

inline JsString js_string_from_char_code()
{
    return JsString();
}

template <typename First, typename... Rest>
inline JsString js_string_from_char_code(const First& first, const Rest&... rest)
{
    std::string out;
    const int64_t codes[] = {js_to_integer(JsValue(first)),
                             js_to_integer(JsValue(rest))...};
    for (const int64_t code : codes)
    {
        string_detail::append_code_unit(out, code);
    }
    return JsString(std::move(out));
}
} // namespace morph
