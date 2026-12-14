#pragma once
#include "js_utf16.h"
#include <string>
#include <algorithm>
#include <cctype>
#include <vector>
struct JsNumber;

struct JsString {
    std::string value;

    JsString() : value() {}
    JsString(char* v) : value(std::string(v)) {}
    JsString(const char* v) : value(v) {}
    JsString(std::string v) : value(std::move(v)) {}
    JsString(const JsNumber& num);  // defined in js_value.h after JsNumber exists

    // ── Accessors ──

    // JS strings are UTF-16 code-unit sequences: an astral character
    // counts as two, regardless of its UTF-8 byte width.
    size_t length() const { return size_t(morph::utf16::length(value)); }
    size_t size() const { return size_t(morph::utf16::length(value)); }
    bool empty() const { return value.empty(); }

    // ── JS String methods ──

    JsString toUpperCase() const {
        std::string out = value;
        for (auto& c : out) c = char(std::toupper(static_cast<unsigned char>(c)));
        return out;
    }

    JsString toLowerCase() const {
        std::string out = value;
        for (auto& c : out) c = char(std::tolower(static_cast<unsigned char>(c)));
        return out;
    }

    std::string to_std_string() const {
        std::string out = value;
        return out;
    }

    JsString substring(int64_t start) const {
        return morph::utf16::substring(value, start);
    }

    JsString substring(int64_t start, int64_t end) const {
        return morph::utf16::substring(value, start, end);
    }

    JsString slice(int64_t start) const {
        return morph::utf16::slice(value, start);
    }

    JsString slice(int64_t start, int64_t end) const {
        return morph::utf16::slice(value, start, end);
    }

    JsString charAt(int64_t idx) const {
        return morph::utf16::char_at(value, idx);
    }

    int64_t indexOf(const JsString& sub, int64_t from = 0) const {
        return morph::utf16::index_of(value, sub.value, from);
    }

    int64_t lastIndexOf(const JsString& sub, int64_t from = -1) const {
        return morph::utf16::last_index_of(value, sub.value, from);
    }

    bool startsWith(const JsString& prefix, int64_t position = 0) const {
        const int64_t len = morph::utf16::length(value);
        int64_t start = position < 0 ? 0 : position;
        if (start > len) start = len;
        const int64_t prefix_len = morph::utf16::length(prefix.value);
        if (start + prefix_len > len) return false;
        return morph::utf16::index_of(value, prefix.value, start) == start;
    }

    bool endsWith(const JsString& suffix) const {
        return endsWith(suffix, morph::utf16::length(value));
    }
    bool endsWith(const JsString& suffix, int64_t end_position) const {
        const int64_t len = morph::utf16::length(value);
        int64_t end = end_position < 0 ? 0 : end_position;
        if (end > len) end = len;
        const int64_t suffix_len = morph::utf16::length(suffix.value);
        if (suffix_len > end) return false;
        return morph::utf16::index_of(value, suffix.value, end - suffix_len) == end - suffix_len;
    }

    bool includes(const JsString& sub, int64_t position = 0) const {
        return morph::utf16::index_of(value, sub.value, position) != -1;
    }

    JsString padStart(int64_t target, const JsString& pad = JsString(" ")) const {
        std::u16string units = morph::utf16::decode(value);
        if (int64_t(units.size()) >= target) return *this;
        std::u16string filler = morph::utf16::decode(pad.value);
        if (filler.empty()) filler = u" ";
        std::u16string prefix;
        while (int64_t(prefix.size() + units.size()) < target) prefix += filler;
        prefix.resize(size_t(target - int64_t(units.size())));
        return JsString(morph::utf16::encode(prefix + units));
    }

    JsString padEnd(int64_t target, const JsString& pad = JsString(" ")) const {
        std::u16string units = morph::utf16::decode(value);
        if (int64_t(units.size()) >= target) return *this;
        std::u16string filler = morph::utf16::decode(pad.value);
        if (filler.empty()) filler = u" ";
        while (int64_t(units.size()) < target) units += filler;
        units.resize(size_t(target));
        return JsString(morph::utf16::encode(units));
    }

    JsString repeat(int64_t count) const {
        if (count <= 0) return JsString();
        std::string out;
        out.reserve(value.size() * size_t(count));
        for (int64_t i = 0; i < count; ++i) out += value;
        return JsString(std::move(out));
    }

    JsString trimStart() const {
        auto begin = std::find_if_not(value.begin(), value.end(), [](unsigned char c) {
            return std::isspace(c) != 0;
        });
        return JsString(std::string(begin, value.end()));
    }

    JsString trimEnd() const {
        auto end = std::find_if_not(value.rbegin(), value.rend(), [](unsigned char c) {
            return std::isspace(c) != 0;
        }).base();
        return JsString(std::string(value.begin(), end));
    }

    JsString replaceAll(const JsString& search, const JsString& replacement) const {
        if (search.value.empty()) return *this;
        std::string out = value;
        size_t pos = 0;
        while ((pos = out.find(search.value, pos)) != std::string::npos) {
            out.replace(pos, search.value.size(), replacement.value);
            pos += replacement.value.size();
        }
        return JsString(std::move(out));
    }

    JsString replace(const JsString& search, const JsString& replacement) const {
        std::string out = value;
        size_t pos = 0;
        while ((pos = out.find(search.value, pos)) != std::string::npos) {
            out.replace(pos, search.value.length(), replacement.value);
            pos += replacement.value.length();
        }
        return out;
    }

    JsString trim() const {
        auto s = value;
        auto not_space = [](unsigned char c) { return !std::isspace(c); };
        s.erase(s.begin(), std::find_if(s.begin(), s.end(), not_space));
        s.erase(std::find_if(s.rbegin(), s.rend(), not_space).base(), s.end());
        return s;
    }

    // Simplified split — returns vector, not JsArray (avoids circular dep)
    std::vector<JsString> split(const JsString& delim) const;

    // ── Operators ──

    JsString operator+(const JsString& o) const { return value + o.value; }
    JsString& operator+=(const JsString& o) { value += o.value; return *this; }

    // Indexing: str[i] returns the i-th UTF-16 code unit as a string.
    JsString operator[](size_t idx) const {
        return morph::utf16::char_at(value, int64_t(idx));
    }

    bool operator==(const JsString& o) const { return value == o.value; }
    bool operator!=(const JsString& o) const { return value != o.value; }
    bool operator<(const JsString& o) const { return value < o.value; }

    JsString toString() const { return value; }
    operator std::string() const { return value; }
};

// ── Mixed-type comparison operators ──

inline bool operator==(const std::string& a, const JsString& b) { return a == b.value; }
inline bool operator==(const JsString& a, const std::string& b) { return a.value == b; }
inline bool operator!=(const std::string& a, const JsString& b) { return a != b.value; }
inline bool operator!=(const JsString& a, const std::string& b) { return a.value != b; }

// `JsString + std::string` (and the reverse) follow JS string concatenation.
// Without these exact overloads the compiler sees two user-defined
// conversions (`JsString -> std::string` and `std::string -> JsString`) and
// rejects the expression as ambiguous.
inline JsString operator+(const JsString& a, const std::string& b) { return a.value + b; }
inline JsString operator+(const std::string& a, const JsString& b) { return a + b.value; }

// ── std::formatter for std::format ──
// See types/js_value_format.h (included by default via js_types.h).
