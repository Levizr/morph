#pragma once
// JavaScript URL / URLSearchParams subset. The parser covers hierarchical
// URLs (special schemes plus generic `scheme://` forms), relative
// resolution against a base, dot-segment normalization, and
// application/x-www-form-urlencoded query handling. Internationalized
// hostnames and the full WHATWG state machine are out of scope;
// `morph check` keeps URL values inside this subset.
#include <algorithm>
#include <cctype>
#include <cstdint>
#include <memory>
#include <string>
#include <type_traits>
#include <utility>
#include <vector>
#include "js_types.h"

namespace morph
{
namespace url_detail
{
inline bool is_ascii_alpha(unsigned char c)
{
    return (c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z');
}

inline bool is_ascii_digit(unsigned char c)
{
    return c >= '0' && c <= '9';
}

inline bool is_ascii_alnum(unsigned char c)
{
    return is_ascii_alpha(c) || is_ascii_digit(c);
}

inline std::string ascii_lower(std::string text)
{
    for (auto& c : text)
    {
        if (c >= 'A' && c <= 'Z')
        {
            c = char(c - 'A' + 'a');
        }
    }
    return text;
}

// Manual port parse: `std::stoi` throws on overflow, and generated apps may
// build with -fno-exceptions. The WHATWG parser rejects ports above 65535.
inline bool parse_port(const std::string& text, int& out)
{
    if (text.empty())
    {
        return false;
    }
    int value = 0;
    for (const unsigned char c : text)
    {
        if (!is_ascii_digit(c))
        {
            return false;
        }
        value = value * 10 + (c - '0');
        if (value > 65535)
        {
            return false;
        }
    }
    out = value;
    return true;
}

inline bool is_special_scheme(const std::string& scheme)
{
    return scheme == "http" || scheme == "https" || scheme == "ws" || scheme == "wss"
        || scheme == "ftp" || scheme == "file";
}

inline int default_port(const std::string& scheme)
{
    if (scheme == "http" || scheme == "ws")
    {
        return 80;
    }
    if (scheme == "https" || scheme == "wss")
    {
        return 443;
    }
    if (scheme == "ftp")
    {
        return 21;
    }
    return 0;
}

inline int hex_value(unsigned char c)
{
    if (c >= '0' && c <= '9')
    {
        return c - '0';
    }
    if (c >= 'a' && c <= 'f')
    {
        return c - 'a' + 10;
    }
    if (c >= 'A' && c <= 'F')
    {
        return c - 'A' + 10;
    }
    return -1;
}

inline std::string percent_decode(const std::string& text, bool plus_as_space)
{
    std::string out;
    out.reserve(text.size());
    for (size_t i = 0; i < text.size(); ++i)
    {
        const unsigned char c = static_cast<unsigned char>(text[i]);
        if (plus_as_space && c == '+')
        {
            out.push_back(' ');
            continue;
        }
        if (c == '%' && i + 2 < text.size())
        {
            const int hi = hex_value(static_cast<unsigned char>(text[i + 1]));
            const int lo = hex_value(static_cast<unsigned char>(text[i + 2]));
            if (hi >= 0 && lo >= 0)
            {
                out.push_back(char((hi << 4) | lo));
                i += 2;
                continue;
            }
        }
        out.push_back(char(c));
    }
    return out;
}

inline std::string percent_encode(const std::string& text, bool form)
{
    static const char* hex = "0123456789ABCDEF";
    std::string out;
    out.reserve(text.size());
    for (const unsigned char c : text)
    {
        const bool safe = is_ascii_alnum(c) || c == '*' || c == '-' || c == '.' || c == '_';
        if (safe)
        {
            out.push_back(char(c));
        }
        else if (form && c == ' ')
        {
            out.push_back('+');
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

// Path percent-encode set: keep URL path punctuation and existing escapes,
// encode spaces, controls, and the characters that would change structure.
inline std::string encode_path(const std::string& text)
{
    static const char* hex = "0123456789ABCDEF";
    std::string out;
    out.reserve(text.size());
    for (size_t i = 0; i < text.size(); ++i)
    {
        const unsigned char c = static_cast<unsigned char>(text[i]);
        if (c == '%' && i + 2 < text.size()
            && hex_value(static_cast<unsigned char>(text[i + 1])) >= 0
            && hex_value(static_cast<unsigned char>(text[i + 2])) >= 0)
        {
            out.append(text, i, 3);
            i += 2;
            continue;
        }
        const bool safe = is_ascii_alnum(c) || c == '-' || c == '.' || c == '_' || c == '~'
            || c == '!' || c == '$' || c == '&' || c == '\'' || c == '(' || c == ')'
            || c == '*' || c == '+' || c == ',' || c == ';' || c == '=' || c == ':'
            || c == '@' || c == '/';
        if (safe)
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

// RFC 3986 dot-segment removal for absolute paths.
inline std::string normalize_path(const std::string& path)
{
    if (path.empty())
    {
        return path;
    }
    const bool absolute = path.front() == '/';
    const bool trailing = path.back() == '/';
    std::vector<std::string> segments;
    size_t start = 0;
    while (start <= path.size())
    {
        const size_t slash = path.find('/', start);
        const size_t end = slash == std::string::npos ? path.size() : slash;
        std::string segment = path.substr(start, end - start);
        if (segment == ".")
        {
            // skip
        }
        else if (segment == "..")
        {
            if (!segments.empty())
            {
                segments.pop_back();
            }
        }
        else if (!segment.empty())
        {
            segments.push_back(std::move(segment));
        }
        if (slash == std::string::npos)
        {
            break;
        }
        start = slash + 1;
    }
    std::string out;
    if (absolute)
    {
        out.push_back('/');
    }
    for (size_t i = 0; i < segments.size(); ++i)
    {
        if (i > 0)
        {
            out.push_back('/');
        }
        out += segments[i];
    }
    if (trailing && (out.empty() || out.back() != '/'))
    {
        out.push_back('/');
    }
    if (out.empty() && absolute)
    {
        out = "/";
    }
    return out;
}

inline void parse_query(const std::string& raw, JsArray& out)
{
    std::string query = raw;
    if (!query.empty() && query.front() == '?')
    {
        query.erase(query.begin());
    }
    size_t start = 0;
    while (start <= query.size())
    {
        const size_t amp = query.find('&', start);
        const size_t end = amp == std::string::npos ? query.size() : amp;
        if (end > start)
        {
            const std::string pair = query.substr(start, end - start);
            const size_t eq = pair.find('=');
            const std::string name = eq == std::string::npos ? pair : pair.substr(0, eq);
            const std::string value = eq == std::string::npos ? std::string() : pair.substr(eq + 1);
            out.push(JsArray{JsValue(percent_decode(name, true)),
                             JsValue(percent_decode(value, true))});
        }
        if (amp == std::string::npos)
        {
            break;
        }
        start = amp + 1;
    }
}
} // namespace url_detail

class URLSearchParams
{
public:
    using Entry = std::pair<std::string, std::string>;

    URLSearchParams() : m_entries(std::make_shared<std::vector<Entry>>()) {}

    explicit URLSearchParams(const JsValue& init)
        : m_entries(std::make_shared<std::vector<Entry>>())
    {
        init_from(init);
    }

    URLSearchParams(const URLSearchParams&) = default;
    URLSearchParams& operator=(const URLSearchParams&) = default;

    int64_t size() const
    {
        return static_cast<int64_t>(m_entries->size());
    }

    void append(const JsValue& name, const JsValue& value)
    {
        m_entries->emplace_back(_js_to_string(name), _js_to_string(value));
    }

    void set(const JsValue& name, const JsValue& value)
    {
        const std::string key = _js_to_string(name);
        const std::string text = _js_to_string(value);
        for (size_t i = 0; i < m_entries->size(); ++i)
        {
            if ((*m_entries)[i].first == key)
            {
                (*m_entries)[i].second = text;
                // Later duplicates are removed; the first slot keeps its
                // insertion position, matching the spec.
                for (size_t j = m_entries->size(); j-- > i + 1;)
                {
                    if ((*m_entries)[j].first == key)
                    {
                        m_entries->erase(m_entries->begin() + static_cast<std::ptrdiff_t>(j));
                    }
                }
                return;
            }
        }
        m_entries->emplace_back(key, text);
    }

    void remove(const JsValue& name)
    {
        const std::string key = _js_to_string(name);
        m_entries->erase(
            std::remove_if(
                m_entries->begin(),
                m_entries->end(),
                [&](const Entry& entry) { return entry.first == key; }),
            m_entries->end());
    }

    void remove(const JsValue& name, const JsValue& value)
    {
        const std::string key = _js_to_string(name);
        const std::string text = _js_to_string(value);
        m_entries->erase(
            std::remove_if(
                m_entries->begin(),
                m_entries->end(),
                [&](const Entry& entry) { return entry.first == key && entry.second == text; }),
            m_entries->end());
    }

    JsValue get(const JsValue& name) const
    {
        const std::string key = _js_to_string(name);
        for (const auto& entry : *m_entries)
        {
            if (entry.first == key)
            {
                return JsValue(entry.second);
            }
        }
        return JsValue(JsNull{});
    }

    JsArray getAll(const JsValue& name) const
    {
        const std::string key = _js_to_string(name);
        JsArray out;
        for (const auto& entry : *m_entries)
        {
            if (entry.first == key)
            {
                out.push(JsValue(entry.second));
            }
        }
        return out;
    }

    bool has(const JsValue& name) const
    {
        const std::string key = _js_to_string(name);
        for (const auto& entry : *m_entries)
        {
            if (entry.first == key)
            {
                return true;
            }
        }
        return false;
    }

    bool has(const JsValue& name, const JsValue& value) const
    {
        const std::string key = _js_to_string(name);
        const std::string text = _js_to_string(value);
        for (const auto& entry : *m_entries)
        {
            if (entry.first == key && entry.second == text)
            {
                return true;
            }
        }
        return false;
    }

    void sort()
    {
        std::stable_sort(
            m_entries->begin(),
            m_entries->end(),
            [](const Entry& a, const Entry& b) { return a.first < b.first; });
    }

    JsArray keys() const
    {
        JsArray out;
        for (const auto& entry : *m_entries)
        {
            out.push(JsValue(entry.first));
        }
        return out;
    }

    JsArray values() const
    {
        JsArray out;
        for (const auto& entry : *m_entries)
        {
            out.push(JsValue(entry.second));
        }
        return out;
    }

    JsArray entries() const
    {
        JsArray out;
        for (const auto& entry : *m_entries)
        {
            out.push(JsArray{JsValue(entry.first), JsValue(entry.second)});
        }
        return out;
    }

    template <typename F>
    void forEach(F&& callback) const
    {
        for (const auto& entry : *m_entries)
        {
            const JsValue value(entry.second);
            const JsValue key(entry.first);
            if constexpr (std::is_invocable_v<F&, JsValue, JsValue, URLSearchParams>)
            {
                (void)callback(value, key, *this);
            }
            else if constexpr (std::is_invocable_v<F&, JsValue, JsValue>)
            {
                (void)callback(value, key);
            }
            else
            {
                (void)callback(value);
            }
        }
    }

    std::string to_string() const
    {
        std::string out;
        for (size_t i = 0; i < m_entries->size(); ++i)
        {
            if (i > 0)
            {
                out.push_back('&');
            }
            out += url_detail::percent_encode((*m_entries)[i].first, true);
            out.push_back('=');
            out += url_detail::percent_encode((*m_entries)[i].second, true);
        }
        return out;
    }

    JsString toString() const
    {
        return JsString(to_string());
    }

    // Params objects are always truthy and stringify to the query text.
    operator bool() const { return true; }
    operator std::string() const { return to_string(); }

    bool operator==(const URLSearchParams& other) const
    {
        return to_string() == other.to_string();
    }

    bool operator!=(const URLSearchParams& other) const { return !(*this == other); }

    // Replace the query from a raw `?a=1&b=2` string (URL parsing).
    void assign_raw(const std::string& raw)
    {
        m_entries->clear();
        parse_string(raw);
    }

private:
    void parse_string(const std::string& init)
    {
        JsArray pairs;
        url_detail::parse_query(init, pairs);
        for (size_t i = 0; i < pairs.length(); ++i)
        {
            const JsArray pair = std::get<JsArray>(pairs[static_cast<int64_t>(i)].inner);
            m_entries->emplace_back(
                _js_to_string(pair[int64_t(0)]),
                _js_to_string(pair[int64_t(1)]));
        }
    }

    void init_from(const JsValue& init)
    {
        if (init.is_undefined() || init.is_null())
        {
            return;
        }
        if (init.is_string())
        {
            parse_string(std::get<JsString>(init.inner).value);
            return;
        }
        if (init.is_array())
        {
            const JsArray pairs = std::get<JsArray>(init.inner);
            for (size_t i = 0; i < pairs.length(); ++i)
            {
                const JsValue& item = pairs[static_cast<int64_t>(i)];
                if (!item.is_array())
                {
                    throw_js_type_error("URLSearchParams entries must be arrays");
                }
                const JsArray pair = std::get<JsArray>(item.inner);
                if (pair.length() < 2)
                {
                    throw_js_type_error("URLSearchParams entries must have two elements");
                }
                m_entries->emplace_back(
                    _js_to_string(pair[int64_t(0)]),
                    _js_to_string(pair[int64_t(1)]));
            }
            return;
        }
        if (init.is_object())
        {
            const JsObject object = std::get<JsObject>(init.inner);
            for (const auto& key : object.keys())
            {
                m_entries->emplace_back(key, _js_to_string(object.get(key)));
            }
            return;
        }
        parse_string(_js_to_string(init));
    }

    std::shared_ptr<std::vector<Entry>> m_entries;
};

namespace url_detail
{
struct UrlParts
{
    std::string scheme;
    std::string username;
    std::string password;
    std::string host;
    std::string port;
    std::string path;
    std::string hash;
    bool special = false;
    bool has_authority = false;
    URLSearchParams params;
};

inline bool split_scheme(const std::string& input, std::string& scheme, std::string& rest)
{
    const size_t colon = input.find(':');
    if (colon == std::string::npos || colon == 0
        || !is_ascii_alpha(static_cast<unsigned char>(input[0])))
    {
        return false;
    }
    for (size_t i = 1; i < colon; ++i)
    {
        const unsigned char c = static_cast<unsigned char>(input[i]);
        if (!(is_ascii_alnum(c) || c == '+' || c == '-' || c == '.'))
        {
            return false;
        }
    }
    scheme = ascii_lower(input.substr(0, colon));
    rest = input.substr(colon + 1);
    return true;
}

inline bool split_authority(
    const std::string& authority,
    UrlParts& parts)
{
    std::string host_port = authority;
    const size_t at = authority.rfind('@');
    if (at != std::string::npos)
    {
        const std::string userinfo = authority.substr(0, at);
        host_port = authority.substr(at + 1);
        const size_t colon = userinfo.find(':');
        if (colon == std::string::npos)
        {
            parts.username = percent_decode(userinfo, false);
        }
        else
        {
            parts.username = percent_decode(userinfo.substr(0, colon), false);
            parts.password = percent_decode(userinfo.substr(colon + 1), false);
        }
    }
    std::string host;
    std::string port;
    if (!host_port.empty() && host_port.front() == '[')
    {
        const size_t close = host_port.find(']');
        if (close == std::string::npos)
        {
            return false;
        }
        host = host_port.substr(0, close + 1);
        if (close + 1 < host_port.size())
        {
            if (host_port[close + 1] != ':')
            {
                return false;
            }
            port = host_port.substr(close + 2);
        }
    }
    else
    {
        const size_t colon = host_port.rfind(':');
        if (colon == std::string::npos)
        {
            host = host_port;
        }
        else
        {
            host = host_port.substr(0, colon);
            port = host_port.substr(colon + 1);
        }
    }
    if (!port.empty())
    {
        int value = 0;
        if (!parse_port(port, value))
        {
            return false;
        }
        if (value == default_port(parts.scheme))
        {
            port.clear();
        }
        else
        {
            port = std::to_string(value);
        }
    }
    parts.host = ascii_lower(host);
    parts.port = port;
    parts.has_authority = true;
    return true;
}

inline void split_path_query_hash(
    const std::string& rest,
    UrlParts& parts)
{
    std::string tail = rest;
    const size_t hash_pos = tail.find('#');
    if (hash_pos != std::string::npos)
    {
        parts.hash = tail.substr(hash_pos);
        tail.erase(hash_pos);
    }
    const size_t query_pos = tail.find('?');
    if (query_pos != std::string::npos)
    {
        parts.params.assign_raw(tail.substr(query_pos));
        tail.erase(query_pos);
    }
    parts.path = normalize_path(encode_path(tail));
    if (parts.special && (parts.path.empty() || parts.path.front() != '/'))
    {
        parts.path.insert(parts.path.begin(), '/');
    }
}

inline bool parse_absolute(const std::string& input, UrlParts& out)
{
    std::string scheme;
    std::string rest;
    if (!split_scheme(input, scheme, rest))
    {
        return false;
    }
    out = UrlParts{};
    out.scheme = scheme;
    out.special = is_special_scheme(scheme);
    if (rest.rfind("//", 0) == 0)
    {
        const size_t authority_end = rest.find_first_of("/?#", 2);
        const std::string authority =
            authority_end == std::string::npos ? rest.substr(2) : rest.substr(2, authority_end - 2);
        if (!split_authority(authority, out))
        {
            return false;
        }
        const std::string tail =
            authority_end == std::string::npos ? std::string() : rest.substr(authority_end);
        split_path_query_hash(tail, out);
        if (out.special && out.path.empty())
        {
            out.path = "/";
        }
        return true;
    }
    if (out.special)
    {
        // `http:foo` is relative to the scheme in WHATWG; keep the simple
        // absolute-only interpretation and let a base resolve it.
        return false;
    }
    // Opaque URL: everything after the scheme is the path.
    split_path_query_hash(rest, out);
    return true;
}

inline bool resolve_relative(const std::string& input, const UrlParts& base, UrlParts& out)
{
    out = base;
    out.hash.clear();
    if (input.empty())
    {
        return true;
    }
    if (input.rfind("//", 0) == 0)
    {
        const size_t authority_end = input.find_first_of("/?#", 2);
        const std::string authority =
            authority_end == std::string::npos ? input.substr(2) : input.substr(2, authority_end - 2);
        UrlParts fresh;
        fresh.scheme = base.scheme;
        fresh.special = base.special;
        if (!split_authority(authority, fresh))
        {
            return false;
        }
        const std::string tail =
            authority_end == std::string::npos ? std::string() : input.substr(authority_end);
        split_path_query_hash(tail, fresh);
        if (fresh.special && fresh.path.empty())
        {
            fresh.path = "/";
        }
        out = fresh;
        return true;
    }
    if (input.front() == '#')
    {
        out.hash = input;
        return true;
    }
    if (input.front() == '?')
    {
        out.params.assign_raw(input);
        return true;
    }
    if (input.front() == '/')
    {
        out.params = URLSearchParams();
        split_path_query_hash(input, out);
        return true;
    }
    // Merge with the base directory (RFC 3986 5.2.3).
    std::string tail = input;
    const size_t hash_pos = tail.find('#');
    std::string hash;
    if (hash_pos != std::string::npos)
    {
        hash = tail.substr(hash_pos);
        tail.erase(hash_pos);
    }
    std::string query;
    const size_t query_pos = tail.find('?');
    if (query_pos != std::string::npos)
    {
        query = tail.substr(query_pos);
        tail.erase(query_pos);
    }
    const size_t slash = base.path.rfind('/');
    std::string merged =
        (slash == std::string::npos ? std::string() : base.path.substr(0, slash + 1)) + tail;
    out.path = normalize_path(encode_path(merged));
    if (out.special && (out.path.empty() || out.path.front() != '/'))
    {
        out.path.insert(out.path.begin(), '/');
    }
    out.params.assign_raw(query);
    out.hash = hash;
    return true;
}

inline bool parse_url(
    const std::string& input,
    const UrlParts* base,
    UrlParts& out)
{
    std::string scheme;
    std::string rest;
    if (split_scheme(input, scheme, rest))
    {
        return parse_absolute(input, out);
    }
    if (base == nullptr)
    {
        return false;
    }
    return resolve_relative(input, *base, out);
}

inline std::string serialize(const UrlParts& parts)
{
    std::string out = parts.scheme + ":";
    if (parts.has_authority)
    {
        out += "//";
        if (!parts.username.empty() || !parts.password.empty())
        {
            out += percent_encode(parts.username, false);
            if (!parts.password.empty())
            {
                out += ":";
                out += percent_encode(parts.password, false);
            }
            out += "@";
        }
        out += parts.host;
        if (!parts.port.empty())
        {
            out += ":";
            out += parts.port;
        }
    }
    out += parts.path;
    const std::string query = parts.params.to_string();
    if (!query.empty())
    {
        out += "?";
        out += query;
    }
    out += parts.hash;
    return out;
}
} // namespace url_detail

class URL
{
public:
    explicit URL(const JsValue& input)
        : m_parts(parse_or_throw(_js_to_string(input), nullptr))
    {
    }

    URL(const JsValue& input, const JsValue& base)
        : m_parts(parse_or_throw(_js_to_string(input), &base))
    {
    }

    URL(const URL&) = default;
    URL& operator=(const URL&) = default;

    JsString href() const
    {
        return JsString(url_detail::serialize(*m_parts));
    }

    JsString toString() const
    {
        return href();
    }

    JsString protocol() const
    {
        return JsString(m_parts->scheme + ":");
    }

    JsString username() const
    {
        return JsString(m_parts->username);
    }

    JsString password() const
    {
        return JsString(m_parts->password);
    }

    JsString hostname() const
    {
        return JsString(m_parts->host);
    }

    JsString host() const
    {
        return JsString(
            m_parts->port.empty() ? m_parts->host : m_parts->host + ":" + m_parts->port);
    }

    JsString port() const
    {
        return JsString(m_parts->port);
    }

    JsString pathname() const
    {
        return JsString(m_parts->path);
    }

    JsString search() const
    {
        const std::string query = m_parts->params.to_string();
        return JsString(query.empty() ? std::string() : "?" + query);
    }

    JsString hash() const
    {
        return JsString(m_parts->hash);
    }

    JsString origin() const
    {
        if (!m_parts->special || m_parts->scheme == "file")
        {
            return JsString("null");
        }
        return JsString(m_parts->scheme + "://" + m_parts->host);
    }

    URLSearchParams searchParams() const
    {
        return m_parts->params;
    }

    // URL values are always truthy, compare by serialized href, and
    // stringify to it (matching `String(url)` / `url + ""`).
    operator bool() const { return true; }
    operator std::string() const { return url_detail::serialize(*m_parts); }

    bool operator==(const URL& other) const
    {
        return url_detail::serialize(*m_parts) == url_detail::serialize(*other.m_parts);
    }

    bool operator!=(const URL& other) const { return !(*this == other); }

private:
    static std::shared_ptr<url_detail::UrlParts> parse_or_throw(
        const std::string& input,
        const JsValue* base)
    {
        std::shared_ptr<url_detail::UrlParts> parsed;
        if (base != nullptr && !base->is_undefined() && !base->is_null())
        {
            url_detail::UrlParts base_parts;
            if (!url_detail::parse_url(_js_to_string(*base), nullptr, base_parts))
            {
                throw_js_type_error("Invalid base URL");
            }
            parsed = std::make_shared<url_detail::UrlParts>();
            if (!url_detail::parse_url(input, &base_parts, *parsed))
            {
                throw_js_type_error("Invalid URL");
            }
        }
        else
        {
            parsed = std::make_shared<url_detail::UrlParts>();
            if (!url_detail::parse_url(input, nullptr, *parsed))
            {
                throw_js_type_error("Invalid URL");
            }
        }
        return parsed;
    }

    std::shared_ptr<url_detail::UrlParts> m_parts;
};
inline bool js_instanceof_builtin(const URL&, JsBuiltinTag tag)
{
    return tag == JsBuiltinTag::Object || tag == JsBuiltinTag::URL;
}

inline bool js_instanceof_builtin(const URLSearchParams&, JsBuiltinTag tag)
{
    return tag == JsBuiltinTag::Object || tag == JsBuiltinTag::URLSearchParams;
}
} // namespace morph

#ifndef MORPH_NO_FORMAT
#include <format>

template <>
struct std::formatter<morph::URL> : std::formatter<std::string>
{
    template <typename FormatContext>
    auto format(const morph::URL& value, FormatContext& ctx) const
    {
        return std::formatter<std::string>::format(std::string(value), ctx);
    }
};

template <>
struct std::formatter<morph::URLSearchParams> : std::formatter<std::string>
{
    template <typename FormatContext>
    auto format(const morph::URLSearchParams& value, FormatContext& ctx) const
    {
        return std::formatter<std::string>::format(value.to_string(), ctx);
    }
};
#endif
