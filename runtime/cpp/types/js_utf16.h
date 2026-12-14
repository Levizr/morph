#pragma once
// UTF-16 code-unit helpers.
//
// JavaScript strings are sequences of UTF-16 code units. Morph stores them
// as UTF-8 (compact, and the native interop type), so every JS index,
// length, and slice operation converts to a `std::u16string` view first.
// Surrogate halves round-trip as WTF-8 three-byte sequences so slicing can
// split an astral character without corrupting it.

#include <algorithm>
#include <cstdint>
#include <limits>
#include <string>

namespace morph::utf16 {

// Decode UTF-8 bytes into UTF-16 code units. Malformed sequences become
// U+FFFD (one per offending byte); encoded surrogate halves are preserved.
inline std::u16string decode(const std::string& text)
{
    std::u16string out;
    out.reserve(text.size());
    const auto* bytes = reinterpret_cast<const unsigned char*>(text.data());
    const size_t size = text.size();
    size_t i = 0;
    while (i < size)
    {
        const unsigned char lead = bytes[i];
        uint32_t code_point = 0;
        size_t width = 1;
        if (lead < 0x80)
        {
            code_point = lead;
        }
        else if ((lead & 0xE0) == 0xC0)
        {
            code_point = lead & 0x1F;
            width = 2;
        }
        else if ((lead & 0xF0) == 0xE0)
        {
            code_point = lead & 0x0F;
            width = 3;
        }
        else if ((lead & 0xF8) == 0xF0)
        {
            code_point = lead & 0x07;
            width = 4;
        }
        else
        {
            out.push_back(u'\xFFFD');
            ++i;
            continue;
        }
        if (i + width > size)
        {
            out.push_back(u'\xFFFD');
            ++i;
            continue;
        }
        bool valid = true;
        for (size_t k = 1; k < width; ++k)
        {
            if ((bytes[i + k] & 0xC0) != 0x80)
            {
                valid = false;
                break;
            }
            code_point = (code_point << 6) | (bytes[i + k] & 0x3F);
        }
        const bool overlong = (width == 2 && code_point < 0x80)
            || (width == 3 && code_point < 0x800)
            || (width == 4 && code_point < 0x10000);
        if (!valid || overlong || code_point > 0x10FFFF)
        {
            out.push_back(u'\xFFFD');
            ++i;
            continue;
        }
        i += width;
        if (code_point >= 0x10000)
        {
            code_point -= 0x10000;
            out.push_back(static_cast<char16_t>(0xD800 + (code_point >> 10)));
            out.push_back(static_cast<char16_t>(0xDC00 + (code_point & 0x3FF)));
        }
        else
        {
            out.push_back(static_cast<char16_t>(code_point));
        }
    }
    return out;
}

inline void append_code_point(std::string& out, uint32_t code_point)
{
    if (code_point <= 0x7F)
    {
        out.push_back(static_cast<char>(code_point));
    }
    else if (code_point <= 0x7FF)
    {
        out.push_back(static_cast<char>(0xC0 | (code_point >> 6)));
        out.push_back(static_cast<char>(0x80 | (code_point & 0x3F)));
    }
    else if (code_point <= 0xFFFF)
    {
        out.push_back(static_cast<char>(0xE0 | (code_point >> 12)));
        out.push_back(static_cast<char>(0x80 | ((code_point >> 6) & 0x3F)));
        out.push_back(static_cast<char>(0x80 | (code_point & 0x3F)));
    }
    else
    {
        out.push_back(static_cast<char>(0xF0 | (code_point >> 18)));
        out.push_back(static_cast<char>(0x80 | ((code_point >> 12) & 0x3F)));
        out.push_back(static_cast<char>(0x80 | ((code_point >> 6) & 0x3F)));
        out.push_back(static_cast<char>(0x80 | (code_point & 0x3F)));
    }
}

// Encode UTF-16 units back to UTF-8, joining surrogate pairs and preserving
// lone halves as WTF-8.
inline std::string encode(const std::u16string& units)
{
    std::string out;
    out.reserve(units.size());
    for (size_t i = 0; i < units.size(); ++i)
    {
        uint32_t code_point = units[i];
        if (code_point >= 0xD800 && code_point <= 0xDBFF && i + 1 < units.size())
        {
            const uint32_t low = units[i + 1];
            if (low >= 0xDC00 && low <= 0xDFFF)
            {
                code_point = 0x10000 + ((code_point - 0xD800) << 10) + (low - 0xDC00);
                ++i;
            }
        }
        append_code_point(out, code_point);
    }
    return out;
}

// Well-formed UTF-8 with surrogate pairs joined. Used at output
// boundaries (formatting/logging) so WTF-8 halves recombine.
inline std::string normalize(const std::string& text)
{
    return encode(decode(text));
}

// Display form: surrogate pairs join, lone halves become U+FFFD (what a
// terminal/Node prints for an unpaired surrogate).
inline std::string display(const std::string& text)
{
    std::u16string units = decode(text);
    for (size_t i = 0; i < units.size(); ++i)
    {
        if (units[i] >= 0xD800 && units[i] <= 0xDBFF)
        {
            if (i + 1 < units.size() && units[i + 1] >= 0xDC00 && units[i + 1] <= 0xDFFF)
            {
                ++i;
                continue;
            }
            units[i] = u'\xFFFD';
        }
        else if (units[i] >= 0xDC00 && units[i] <= 0xDFFF)
        {
            units[i] = u'\xFFFD';
        }
    }
    return encode(units);
}

inline int64_t length(const std::string& text)
{
    return static_cast<int64_t>(decode(text).size());
}

// JS `slice(start, end)`: negative positions count from the end.
inline std::string slice_units(const std::u16string& units, int64_t start, bool has_end, int64_t end)
{
    const int64_t len = static_cast<int64_t>(units.size());
    int64_t begin = start < 0 ? len + start : start;
    if (begin < 0) begin = 0;
    if (begin > len) begin = len;
    int64_t finish = len;
    if (has_end)
    {
        finish = end < 0 ? len + end : end;
        if (finish < 0) finish = 0;
        if (finish > len) finish = len;
    }
    if (finish <= begin) return std::string();
    return encode(units.substr(static_cast<size_t>(begin), static_cast<size_t>(finish - begin)));
}

inline std::string slice(const std::string& text, int64_t start)
{
    return slice_units(decode(text), start, false, 0);
}

inline std::string slice(const std::string& text, int64_t start, int64_t end)
{
    return slice_units(decode(text), start, true, end);
}

// JS `substring(start, end)`: clamps to [0, length] and swaps inverted
// bounds.
inline std::string substring(const std::string& text, int64_t start, int64_t end)
{
    const std::u16string units = decode(text);
    const int64_t len = static_cast<int64_t>(units.size());
    int64_t begin = start < 0 ? 0 : (start > len ? len : start);
    int64_t finish = end < 0 ? 0 : (end > len ? len : end);
    if (begin > finish) std::swap(begin, finish);
    return encode(units.substr(static_cast<size_t>(begin), static_cast<size_t>(finish - begin)));
}

inline std::string substring(const std::string& text, int64_t start)
{
    return substring(text, start, length(text));
}

// JS `substr(start, len)` is legacy but still used: negative start counts
// from the end, and the length is a code-unit count.
inline std::string substr(const std::string& text, int64_t start, int64_t count)
{
    const std::u16string units = decode(text);
    const int64_t len = static_cast<int64_t>(units.size());
    int64_t begin = start < 0 ? len + start : start;
    if (begin < 0) begin = 0;
    if (begin > len) return std::string();
    int64_t take = count < 0 ? len - begin : count;
    if (take < 0) take = 0;
    if (begin + take > len) take = len - begin;
    return encode(units.substr(static_cast<size_t>(begin), static_cast<size_t>(take)));
}

inline std::string char_at(const std::string& text, int64_t index)
{
    const std::u16string units = decode(text);
    if (index < 0 || index >= static_cast<int64_t>(units.size())) return std::string();
    return encode(std::u16string(1, units[static_cast<size_t>(index)]));
}

inline double code_unit_at(const std::string& text, int64_t index)
{
    const std::u16string units = decode(text);
    if (index < 0 || index >= static_cast<int64_t>(units.size())) {
        return std::numeric_limits<double>::quiet_NaN();
    }
    return static_cast<double>(units[static_cast<size_t>(index)]);
}

// JS indexOf: `from` is a code-unit offset.
inline int64_t index_of(const std::string& text, const std::string& search, int64_t from = 0)
{
    const std::u16string haystack = decode(text);
    const std::u16string needle = decode(search);
    if (from < 0) from = 0;
    if (from > static_cast<int64_t>(haystack.size())) return -1;
    const auto found = haystack.find(needle, static_cast<size_t>(from));
    return found == std::u16string::npos ? -1 : static_cast<int64_t>(found);
}

inline int64_t last_index_of(const std::string& text, const std::string& search, int64_t from = -1)
{
    const std::u16string haystack = decode(text);
    const std::u16string needle = decode(search);
    const int64_t len = static_cast<int64_t>(haystack.size());
    int64_t start = from < 0 ? len : from;
    if (start > len) start = len;
    const auto found = haystack.rfind(needle, static_cast<size_t>(start));
    return found == std::u16string::npos ? -1 : static_cast<int64_t>(found);
}

} // namespace morph::utf16
