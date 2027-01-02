#pragma once
// Minimal non-throwing JSON scanning for the agent bridge.
//
// The bridge compiles into -fno-exceptions app builds, so the throwing
// dev JSON parser is unusable there. This scanner only walks the top
// level of one object: string values decode (ASCII \u exactly), other
// values are captured as raw spans (balanced objects/arrays, bare
// scalars). Nested objects are reached by rescanning their raw span —
// exactly what the bridge's params parsing needs. Not a validator:
// malformed input yields false with whatever was captured kept.

#include <cstdlib>
#include <functional>
#include <string>

namespace morph
{
namespace agent
{
namespace jsonscan
{

struct RawValue
{
    bool isString = false;
    std::string str; // decoded, when isString
    std::string raw; // raw span otherwise (numbers, objects, literals)
};

using Callback = std::function<void(const std::string& key, const RawValue& value)>;

inline std::string escape(const std::string& s)
{
    std::string out;
    out.reserve(s.size() + 2);
    static const char* hex = "0123456789abcdef";
    for (char c : s)
    {
        unsigned char u = (unsigned char)c;
        switch (c)
        {
        case '"': out += "\\\""; break;
        case '\\': out += "\\\\"; break;
        case '\n': out += "\\n"; break;
        case '\r': out += "\\r"; break;
        case '\t': out += "\\t"; break;
        default:
            if (u < 0x20)
            {
                out += "\\u00";
                out += hex[(u >> 4) & 0xF];
                out += hex[u & 0xF];
            }
            else
            {
                out += c;
            }
        }
    }
    return out;
}

inline void skipWs(const std::string& s, size_t& i)
{
    while (i < s.size() && (s[i] == ' ' || s[i] == '\t' || s[i] == '\n' || s[i] == '\r'))
        i++;
}

// s[i] == '"'. Decode into out (cleared first); advance past the close.
inline bool parseString(const std::string& s, size_t& i, std::string& out)
{
    out.clear();
    i++;
    while (i < s.size())
    {
        char c = s[i++];
        if (c == '"')
            return true;
        if (c != '\\')
        {
            out += c;
            continue;
        }
        if (i >= s.size())
            return false;
        char e = s[i++];
        switch (e)
        {
        case '"': out += '"'; break;
        case '\\': out += '\\'; break;
        case '/': out += '/'; break;
        case 'b': out += '\b'; break;
        case 'f': out += '\f'; break;
        case 'n': out += '\n'; break;
        case 'r': out += '\r'; break;
        case 't': out += '\t'; break;
        case 'u':
        {
            if (i + 4 > s.size())
                return false;
            unsigned cp = 0;
            for (int k = 0; k < 4; k++)
            {
                char h = s[i++];
                cp <<= 4;
                if (h >= '0' && h <= '9')
                    cp += (unsigned)(h - '0');
                else if (h >= 'a' && h <= 'f')
                    cp += (unsigned)(h - 'a' + 10);
                else if (h >= 'A' && h <= 'F')
                    cp += (unsigned)(h - 'A' + 10);
                else
                    return false;
            }
            out += (cp < 0x80) ? (char)cp : '?';
            break;
        }
        default: return false;
        }
    }
    return false;
}

// s[i] is '{' or '[': advance past the matching close (strings skipped).
inline bool skipBalanced(const std::string& s, size_t& i)
{
    int depth = 0;
    std::string tmp;
    while (i < s.size())
    {
        char c = s[i];
        if (c == '"')
        {
            if (!parseString(s, i, tmp))
                return false;
            continue;
        }
        if (c == '{' || c == '[')
        {
            depth++;
            i++;
        }
        else if (c == '}' || c == ']')
        {
            depth--;
            i++;
            if (depth == 0)
                return true;
            if (depth < 0)
                return false;
        }
        else
        {
            i++;
        }
    }
    return false;
}

// Walk the top level of object `s`, invoking cb per key in order.
// Returns false on malformed input (fields already reported stay reported).
inline bool scanTopObject(const std::string& s, const Callback& cb)
{
    size_t i = 0;
    skipWs(s, i);
    if (i >= s.size() || s[i] != '{')
        return false;
    i++;
    int depth = 1;
    while (i < s.size())
    {
        skipWs(s, i);
        if (i >= s.size())
            return false;
        char c = s[i];
        if (c == '}')
        {
            depth--;
            i++;
            return depth == 0;
        }
        if (c == ',')
        {
            i++;
            continue;
        }
        if (depth == 1 && c == '"')
        {
            std::string key;
            if (!parseString(s, i, key))
                return false;
            skipWs(s, i);
            if (i >= s.size() || s[i] != ':')
                return false;
            i++;
            skipWs(s, i);
            if (i >= s.size())
                return false;
            RawValue v;
            if (s[i] == '"')
            {
                v.isString = true;
                if (!parseString(s, i, v.str))
                    return false;
            }
            else if (s[i] == '{' || s[i] == '[')
            {
                size_t start = i;
                if (!skipBalanced(s, i))
                    return false;
                v.raw = s.substr(start, i - start);
            }
            else
            {
                size_t start = i;
                while (i < s.size() && s[i] != ',' && s[i] != '}')
                    i++;
                size_t end = i;
                while (end > start && (s[end - 1] == ' ' || s[end - 1] == '\t' ||
                                       s[end - 1] == '\n' || s[end - 1] == '\r'))
                    end--;
                v.raw = s.substr(start, end - start);
            }
            cb(key, v);
            continue;
        }
        // Nested content or stray scalar: skip structurally.
        if (c == '"')
        {
            std::string tmp;
            if (!parseString(s, i, tmp))
                return false;
        }
        else if (c == '{' || c == '[')
        {
            depth++;
            i++;
        }
        else if (c == ']' || c == '}')
        {
            depth--;
            i++;
            if (depth == 0)
                return true;
            if (depth < 0)
                return false;
        }
        else
        {
            i++;
        }
    }
    return false;
}

inline bool getField(const std::string& objectJson, const char* key, RawValue& out)
{
    if (objectJson.empty())
        return false;
    bool found = false;
    scanTopObject(objectJson, [&](const std::string& k, const RawValue& v) {
        if (k == key)
        {
            out = v;
            found = true;
        }
    });
    return found;
}

inline bool parseIntStrict(const std::string& raw, long long& out)
{
    if (raw.empty())
        return false;
    char* end = nullptr;
    long long v = std::strtoll(raw.c_str(), &end, 10);
    if (end != raw.c_str() + (long)raw.size())
        return false;
    out = v;
    return true;
}

} // namespace jsonscan
} // namespace agent
} // namespace morph
