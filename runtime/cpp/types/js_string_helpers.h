#pragma once
#include "js_utf16.h"

// String helper functions for native std::string to mimic JavaScript string methods
// These are used when the compiler chooses native std::string over JsString

#include <string>
#include <vector>
#include <algorithm>
#include <cctype>
#include <type_traits>

struct JsArray;
struct JsValue;

namespace morph::strutil {

// Convert to uppercase
inline std::string to_upper(std::string s) {
    std::transform(s.begin(), s.end(), s.begin(), ::toupper);
    return s;
}

// Convert to lowercase
inline std::string to_lower(std::string s) {
    std::transform(s.begin(), s.end(), s.begin(), ::tolower);
    return s;
}

// Recombine surrogate halves for display (WTF-8 -> UTF-8).
inline std::string utf16_display(const std::string& s) {
    return morph::utf16::display(s);
}

// JS `.length`: UTF-16 code units, not UTF-8 bytes.
inline int utf16_length(const std::string& s) {
    return (int)morph::utf16::length(s);
}

// Get character at index (returns empty string if out of bounds)
inline std::string char_at(const std::string& s, int idx) {
    return morph::utf16::char_at(s, idx);
}

// Find index of substring (returns -1 if not found)
inline int index_of(const std::string& s, const std::string& search, int from = 0) {
    return (int)morph::utf16::index_of(s, search, from);
}

// Find last index of substring
inline int last_index_of(const std::string& s, const std::string& search, int from = -1) {
    return (int)morph::utf16::last_index_of(s, search, from);
}

// Substring from start to end (exclusive)
inline std::string substring(const std::string& s, int start, int end) {
    return morph::utf16::substring(s, start, end);
}
inline std::string substring(const std::string& s, int start) {
    return morph::utf16::substring(s, start);
}

// Substr from start with length
inline std::string substr(const std::string& s, int start, int len) {
    return morph::utf16::substr(s, start, len);
}
inline std::string substr(const std::string& s, int start) {
    return morph::utf16::substr(s, start, (int)morph::utf16::length(s) - start);
}

// Slice (similar to substring but handles negative indices)
inline std::string slice(const std::string& s, int start, int end) {
    return morph::utf16::slice(s, start, end);
}
inline std::string slice(const std::string& s, int start) {
    return morph::utf16::slice(s, start);
}

// Trim whitespace from both ends
inline std::string trim(std::string s) {
    const char* ws = " \t\n\r\f\v";
    size_t start = s.find_first_not_of(ws);
    if (start == std::string::npos) return std::string();
    size_t end = s.find_last_not_of(ws);
    return s.substr(start, end - start + 1);
}

// Trim from start
inline std::string trim_start(std::string s) {
    const char* ws = " \t\n\r\f\v";
    size_t start = s.find_first_not_of(ws);
    if (start == std::string::npos) return std::string();
    return s.substr(start);
}

// Trim from end
inline std::string trim_end(std::string s) {
    const char* ws = " \t\n\r\f\v";
    size_t end = s.find_last_not_of(ws);
    if (end == std::string::npos) return std::string();
    return s.substr(0, end + 1);
}

// Replace first occurrence
inline std::string replace(const std::string& s, const std::string& search, const std::string& replace) {
    if (search.empty()) return s;
    std::string result = s;
    size_t pos = result.find(search);
    if (pos != std::string::npos) {
        result.replace(pos, search.length(), replace);
    }
    return result;
}

// Replace with a callback: `str.replace(search, fn)`. JS passes
// (match, offset, wholeString); a one-parameter callback is also legal.
template <typename Fn>
inline std::string replace_fn(const std::string& s, const std::string& search, Fn&& fn) {
    if (search.empty()) return s;
    const size_t pos = s.find(search);
    if (pos == std::string::npos) return s;
    std::string replacement;
    if constexpr (std::is_invocable_v<Fn, std::string>) {
        replacement = fn(search);
    } else {
        replacement = fn(search, (int64_t)pos, s);
    }
    return s.substr(0, pos) + replacement + s.substr(pos + search.size());
}

template <typename Fn>
inline std::string replace_all_fn(const std::string& s, const std::string& search, Fn&& fn) {
    if (search.empty()) return s;
    std::string out;
    size_t start = 0;
    size_t pos = s.find(search);
    while (pos != std::string::npos) {
        out += s.substr(start, pos - start);
        if constexpr (std::is_invocable_v<Fn, std::string>) {
            out += fn(search);
        } else {
            out += fn(search, (int64_t)pos, s);
        }
        start = pos + search.size();
        pos = s.find(search, start);
    }
    out += s.substr(start);
    return out;
}

// Replace all occurrences
inline std::string replace_all(const std::string& s, const std::string& search, const std::string& replace) {
    if (search.empty()) return s;
    std::string result = s;
    size_t pos = 0;
    while ((pos = result.find(search, pos)) != std::string::npos) {
        result.replace(pos, search.length(), replace);
        pos += replace.length();
    }
    return result;
}

// Split by separator
inline std::vector<std::string> split(const std::string& s, const std::string& sep) {
    std::vector<std::string> result;
    if (sep.empty()) {
        const std::u16string units = morph::utf16::decode(s);
        for (char16_t unit : units) {
            result.push_back(morph::utf16::encode(std::u16string(1, unit)));
        }
        return result;
    }
    size_t start = 0;
    size_t end = s.find(sep);
    while (end != std::string::npos) {
        result.push_back(s.substr(start, end - start));
        start = end + sep.length();
        end = s.find(sep, start);
    }
    result.push_back(s.substr(start));
    return result;
}

// split(separator, limit): limit is a non-negative integer; 0 returns [].
inline std::vector<std::string> split(const std::string& s, const std::string& sep, int64_t limit) {
    if (limit <= 0) return {};
    auto parts = split(s, sep);
    if ((int64_t)parts.size() > limit) parts.resize((size_t)limit);
    return parts;
}

// Pad targets are UTF-16 code-unit lengths, and padding may split a
// surrogate pair exactly like JavaScript.
inline std::string pad_start(const std::string& s, int len, const std::string& pad = " ") {
    std::u16string value = morph::utf16::decode(s);
    if ((int)value.size() >= len) return s;
    std::u16string filler = morph::utf16::decode(pad);
    if (filler.empty()) filler = u" ";
    std::u16string prefix;
    while ((int)(prefix.size() + value.size()) < len) prefix += filler;
    prefix.resize((size_t)len - value.size());
    return morph::utf16::encode(prefix + value);
}

inline std::string pad_end(const std::string& s, int len, const std::string& pad = " ") {
    std::u16string value = morph::utf16::decode(s);
    if ((int)value.size() >= len) return s;
    std::u16string filler = morph::utf16::decode(pad);
    if (filler.empty()) filler = u" ";
    while ((int)value.size() < len) value += filler;
    value.resize((size_t)len);
    return morph::utf16::encode(value);
}

// Repeat string
inline std::string repeat(const std::string& s, int count) {
    if (count <= 0) return std::string();
    std::string result;
    result.reserve(s.size() * count);
    for (int i = 0; i < count; ++i) result += s;
    return result;
}

// Offset argument shared by startsWith/endsWith/includes: clamp into
// [0, length] (NaN handled by the caller's integer conversion). Positions
// are UTF-16 code units.
inline int64_t clamp_search_position(const std::string& s, int64_t position) {
    const int64_t len = morph::utf16::length(s);
    if (position <= 0) return 0;
    if (position >= len) return len;
    return position;
}

// Starts with
inline bool starts_with(const std::string& s, const std::string& prefix) {
    return morph::utf16::index_of(s, prefix) == 0;
}
inline bool starts_with(const std::string& s, const std::string& prefix, int position) {
    const int64_t start = clamp_search_position(s, position);
    const int64_t prefix_len = morph::utf16::length(prefix);
    if (start + prefix_len > morph::utf16::length(s)) return false;
    return morph::utf16::index_of(s, prefix, start) == start;
}

// Ends with
inline bool ends_with(const std::string& s, const std::string& suffix) {
    const int64_t len = morph::utf16::length(s);
    const int64_t suffix_len = morph::utf16::length(suffix);
    if (suffix_len > len) return false;
    return morph::utf16::index_of(s, suffix, len - suffix_len) == len - suffix_len;
}
inline bool ends_with(const std::string& s, const std::string& suffix, int end_position) {
    const int64_t end = clamp_search_position(s, end_position);
    const int64_t suffix_len = morph::utf16::length(suffix);
    if (suffix_len > end) return false;
    return morph::utf16::index_of(s, suffix, end - suffix_len) == end - suffix_len;
}

// Includes
inline bool includes(const std::string& s, const std::string& substr) {
    return morph::utf16::index_of(s, substr) != -1;
}
inline bool includes(const std::string& s, const std::string& substr, int position) {
    const int64_t start = clamp_search_position(s, position);
    return morph::utf16::index_of(s, substr, start) != -1;
}

// Locale compare (simplified)
inline int locale_compare(const std::string& a, const std::string& b) {
    if (a < b) return -1;
    if (a > b) return 1;
    return 0;
}

// Normalize (simplified - no-op)
inline std::string normalize(const std::string& s) {
    return s;
}

// To locale upper/lower (simplified - use standard)
inline std::string to_locale_upper(const std::string& s) {
    return to_upper(s);
}

inline std::string to_locale_lower(const std::string& s) {
    return to_lower(s);
}

// Convert to string (JS semantics: booleans become "true"/"false",
// strings pass through; numbers use std::to_string).
template <typename T, typename = std::enable_if_t<std::is_arithmetic_v<T>>>
inline std::string to_string(T n) {
    return std::to_string(n);
}
inline std::string to_string(const std::string& s) {
    return s;
}
inline std::string to_string(const char* s) {
    return s ? s : "";
}
inline std::string to_string(bool b) {
    return b ? "true" : "false";
}
inline std::string to_string(const JsArray& a);
// Array receivers routed here by name (the fallback translator emits
// strutil forms for shared string/array method names): coerce indices,
// delegate to JsArray. Defined in js_value.h (needs complete JsArray).
inline JsArray slice(const JsArray& a, const JsValue& b, const JsValue& c);
inline JsArray slice(const JsArray& a, const JsValue& b);
inline bool includes(const JsArray& a, const JsValue& b);
inline int64_t index_of(const JsArray& a, const JsValue& b, const JsValue& c);
inline int64_t last_index_of(const JsArray& a, const JsValue& b, const JsValue& c);

} // namespace morph::strutil