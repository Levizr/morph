#pragma once
#include <cstddef>
#include <string>
#include <string_view>

// HTML helpers shared by the native clipboard backends.
//
// The clipboard API exposes an HTML payload plus a plain-text companion.
// `to_text` derives that companion so the same copy can be pasted into
// plain-text fields; it is intentionally conservative: it strips markup,
// decodes the common entities, and normalises whitespace. Full HTML
// rendering belongs to a future <richtext> element, not to the clipboard.
namespace morph
{

namespace clipboard_html
{

namespace detail
{

inline bool ascii_iequals(std::string_view left, std::string_view right)
{
    if (left.size() != right.size())
    {
        return false;
    }
    for (std::size_t i = 0; i < left.size(); ++i)
    {
        char a = left[i];
        char b = right[i];
        if (a >= 'A' && a <= 'Z')
        {
            a = static_cast<char>(a - 'A' + 'a');
        }
        if (b >= 'A' && b <= 'Z')
        {
            b = static_cast<char>(b - 'A' + 'a');
        }
        if (a != b)
        {
            return false;
        }
    }
    return true;
}

inline void append_utf8(std::string& out, unsigned int codepoint)
{
    if (codepoint <= 0x7F)
    {
        out.push_back(static_cast<char>(codepoint));
    }
    else if (codepoint <= 0x7FF)
    {
        out.push_back(static_cast<char>(0xC0 | (codepoint >> 6)));
        out.push_back(static_cast<char>(0x80 | (codepoint & 0x3F)));
    }
    else if (codepoint <= 0xFFFF)
    {
        out.push_back(static_cast<char>(0xE0 | (codepoint >> 12)));
        out.push_back(static_cast<char>(0x80 | ((codepoint >> 6) & 0x3F)));
        out.push_back(static_cast<char>(0x80 | (codepoint & 0x3F)));
    }
    else if (codepoint <= 0x10FFFF)
    {
        out.push_back(static_cast<char>(0xF0 | (codepoint >> 18)));
        out.push_back(static_cast<char>(0x80 | ((codepoint >> 12) & 0x3F)));
        out.push_back(static_cast<char>(0x80 | ((codepoint >> 6) & 0x3F)));
        out.push_back(static_cast<char>(0x80 | (codepoint & 0x3F)));
    }
}

inline bool named_entity(std::string_view name, std::string& out)
{
    struct Entity
    {
        std::string_view name;
        std::string_view text;
    };
    static constexpr Entity entities[] = {
        {"amp", "&"},       {"lt", "<"},       {"gt", ">"},        {"quot", "\""},
        {"apos", "'"},      {"nbsp", " "},     {"ndash", "\xE2\x80\x93"},
        {"mdash", "\xE2\x80\x94"},              {"hellip", "\xE2\x80\xA6"},
        {"copy", "\xC2\xA9"},                   {"reg", "\xC2\xAE"},
        {"trade", "\xE2\x84\xA2"},              {"laquo", "\xC2\xAB"},
        {"raquo", "\xC2\xBB"},                  {"lsquo", "\xE2\x80\x98"},
        {"rsquo", "\xE2\x80\x99"},              {"ldquo", "\xE2\x80\x9C"},
        {"rdquo", "\xE2\x80\x9D"},              {"bull", "\xE2\x80\xA2"},
        {"middot", "\xC2\xB7"},                 {"deg", "\xC2\xB0"},
        {"plusmn", "\xC2\xB1"},                 {"times", "\xC3\x97"},
        {"divide", "\xC3\xB7"},                 {"euro", "\xE2\x82\xAC"},
        {"pound", "\xC2\xA3"},                  {"yen", "\xC2\xA5"},
        {"cent", "\xC2\xA2"},                   {"sect", "\xC2\xA7"},
        {"para", "\xC2\xB6"},                   {"dagger", "\xE2\x80\xA0"},
        {"Dagger", "\xE2\x80\xA1"},             {"permil", "\xE2\x80\xB0"},
        {"prime", "\xE2\x80\xB2"},              {"Prime", "\xE2\x80\xB3"},
        {"larr", "\xE2\x86\x90"},               {"uarr", "\xE2\x86\x91"},
        {"rarr", "\xE2\x86\x92"},               {"darr", "\xE2\x86\x93"},
        {"harr", "\xE2\x86\x94"},               {"ensp", "\xE2\x80\x82"},
        {"emsp", "\xE2\x80\x83"},               {"thinsp", "\xE2\x80\x89"},
        {"zwnj", "\xE2\x80\x8C"},               {"zwj", "\xE2\x80\x8D"},
        {"lrm", "\xE2\x80\x8E"},                {"rlm", "\xE2\x80\x8F"},
    };
    for (const Entity& entity : entities)
    {
        if (entity.name == name)
        {
            out.append(entity.text);
            return true;
        }
    }
    return false;
}

inline bool parse_codepoint(std::string_view text, unsigned int& value)
{
    if (text.empty())
    {
        return false;
    }
    unsigned int base = 10;
    std::size_t index = 0;
    if (text[0] == '#')
    {
        base = 10;
        index = 1;
        if (index < text.size() && (text[index] == 'x' || text[index] == 'X'))
        {
            base = 16;
            index++;
        }
    }
    if (index >= text.size())
    {
        return false;
    }
    unsigned int result = 0;
    for (; index < text.size(); ++index)
    {
        const char ch = text[index];
        unsigned int digit = 0;
        if (ch >= '0' && ch <= '9')
        {
            digit = static_cast<unsigned int>(ch - '0');
        }
        else if (base == 16 && ch >= 'a' && ch <= 'f')
        {
            digit = static_cast<unsigned int>(ch - 'a' + 10);
        }
        else if (base == 16 && ch >= 'A' && ch <= 'F')
        {
            digit = static_cast<unsigned int>(ch - 'A' + 10);
        }
        else
        {
            return false;
        }
        result = result * base + digit;
        if (result > 0x10FFFF)
        {
            return false;
        }
    }
    value = result;
    return true;
}

inline std::string_view tag_name(std::string_view tag)
{
    std::size_t start = 0;
    if (!tag.empty() && tag[0] == '/')
    {
        start = 1;
    }
    while (start < tag.size() && (tag[start] == ' ' || tag[start] == '\t' || tag[start] == '\n' ||
                                  tag[start] == '\r'))
    {
        start++;
    }
    std::size_t end = start;
    while (end < tag.size())
    {
        const char ch = tag[end];
        if (ch == ' ' || ch == '\t' || ch == '\n' || ch == '\r' || ch == '/' || ch == '>')
        {
            break;
        }
        end++;
    }
    return tag.substr(start, end - start);
}

inline bool skips_content(std::string_view name)
{
    return ascii_iequals(name, "script") || ascii_iequals(name, "style") ||
           ascii_iequals(name, "template") || ascii_iequals(name, "noscript");
}

inline bool block_tag(std::string_view name)
{
    static constexpr std::string_view blocks[] = {
        "address", "article", "aside", "blockquote", "div",    "dl",     "fieldset",
        "figcaption", "figure", "footer", "form", "h1",       "h2",     "h3",
        "h4",      "h5",       "h6",     "header", "hr",     "main",   "nav",
        "ol",      "p",        "pre",    "section", "table", "ul",     "body",
        "html",    "head",     "tr",     "li",      "dt",     "dd",     "caption",
        "thead",   "tbody",    "tfoot",
    };
    for (std::string_view block : blocks)
    {
        if (ascii_iequals(name, block))
        {
            return true;
        }
    }
    return false;
}

inline bool sets_break(std::string_view name)
{
    return ascii_iequals(name, "br") || ascii_iequals(name, "hr");
}

inline void append_break(std::string& out)
{
    if (!out.empty() && out.back() != '\n')
    {
        out.push_back('\n');
    }
}

} // namespace detail

/// Convert an HTML fragment to a plain-text companion.
inline std::string to_text(std::string_view html)
{
    std::string out;
    out.reserve(html.size());
    std::size_t index = 0;
    while (index < html.size())
    {
        const char ch = html[index];
        if (ch == '<')
        {
            if (html.substr(index, 4) == "<!--")
            {
                const std::size_t end = html.find("-->", index + 4);
                index = end == std::string_view::npos ? html.size() : end + 3;
                continue;
            }
            const std::size_t end = html.find('>', index + 1);
            if (end == std::string_view::npos)
            {
                break;
            }
            const std::string_view inner = html.substr(index + 1, end - index - 1);
            const bool closing = !inner.empty() && inner.front() == '/';
            const bool declaration =
                !inner.empty() && (inner.front() == '!' || inner.front() == '?');
            const std::string_view name = detail::tag_name(inner);
            index = end + 1;
            if (declaration || name.empty())
            {
                continue;
            }
            if (detail::skips_content(name))
            {
                if (!closing)
                {
                    const std::string close = "</" + std::string(name) + ">";
                    std::size_t scan = index;
                    while (scan < html.size())
                    {
                        const std::size_t open = html.find('<', scan);
                        if (open == std::string_view::npos)
                        {
                            scan = html.size();
                            break;
                        }
                        const std::size_t close_end = html.find('>', open + 1);
                        if (close_end == std::string_view::npos)
                        {
                            scan = html.size();
                            break;
                        }
                        const std::string_view candidate =
                            html.substr(open + 1, close_end - open - 1);
                        if (detail::ascii_iequals(detail::tag_name(candidate), name) &&
                            !candidate.empty() && candidate.front() == '/')
                        {
                            scan = close_end + 1;
                            break;
                        }
                        scan = close_end + 1;
                    }
                    index = scan;
                }
                continue;
            }
            if (detail::block_tag(name) || detail::sets_break(name))
            {
                detail::append_break(out);
            }
            continue;
        }
        if (ch == '&')
        {
            const std::size_t end = html.find(';', index + 1);
            if (end != std::string_view::npos && end - index <= 32)
            {
                const std::string_view entity = html.substr(index + 1, end - index - 1);
                unsigned int codepoint = 0;
                if (detail::parse_codepoint(entity, codepoint))
                {
                    detail::append_utf8(out, codepoint);
                    index = end + 1;
                    continue;
                }
                if (detail::named_entity(entity, out))
                {
                    index = end + 1;
                    continue;
                }
            }
            out.push_back(ch);
            index++;
            continue;
        }
        if (ch == '\r')
        {
            if (index + 1 < html.size() && html[index + 1] == '\n')
            {
                index++;
            }
            out.push_back('\n');
            index++;
            continue;
        }
        out.push_back(ch);
        index++;
    }

    // Collapse HTML whitespace, preserve paragraph breaks, and trim the
    // result so a copied paragraph does not paste with a trailing newline.
    std::string normalized;
    normalized.reserve(out.size());
    bool pending_space = false;
    bool pending_break = false;
    for (const char ch : out)
    {
        if (ch == '\n')
        {
            if (!normalized.empty())
            {
                pending_break = true;
            }
            pending_space = false;
            continue;
        }
        if (ch == ' ' || ch == '\t' || ch == '\f' || ch == '\v')
        {
            pending_space = !normalized.empty();
            continue;
        }
        if (pending_break)
        {
            if (normalized.back() != '\n')
            {
                normalized.push_back('\n');
            }
            if (normalized.size() >= 2 && normalized[normalized.size() - 2] == '\n')
            {
                normalized.pop_back();
            }
            pending_break = false;
        }
        if (pending_space && !normalized.empty() && normalized.back() != '\n')
        {
            normalized.push_back(' ');
        }
        pending_space = false;
        normalized.push_back(ch);
    }
    while (!normalized.empty() && (normalized.back() == '\n' || normalized.back() == ' '))
    {
        normalized.pop_back();
    }
    std::size_t start = 0;
    while (start < normalized.size() &&
           (normalized[start] == '\n' || normalized[start] == ' ' || normalized[start] == '\t'))
    {
        start++;
    }
    return normalized.substr(start);
}

} // namespace clipboard_html

} // namespace morph
