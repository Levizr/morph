#pragma once
#include <cctype>
#include <string>
#include <vector>

// Shared parsing for the `morphDialog.showOpen` filter option.
//
// The public syntax is `"Name | *.png *.jpg"`. The Linux backend forwards the
// raw string to zenity, while macOS wants file extensions and Windows wants
// wildcard patterns. Parsing lives here so both platform backends agree on
// separators, whitespace, and the all-files wildcard, and so the rules can be
// tested without a platform UI.
namespace morph
{

namespace dialog_native
{

namespace detail
{

struct FilterParts
{
    std::string label = "Files";
    std::vector<std::string> patterns;
};

struct WindowsFilter
{
    std::string label;
    std::string patterns;
};

inline std::string trim_filter_text(const std::string& value)
{
    std::size_t start = 0;
    while (start < value.size() && std::isspace(static_cast<unsigned char>(value[start])))
    {
        start++;
    }
    std::size_t end = value.size();
    while (end > start && std::isspace(static_cast<unsigned char>(value[end - 1])))
    {
        end--;
    }
    return value.substr(start, end - start);
}

inline FilterParts parse_filter(const std::string& filter)
{
    FilterParts parts;
    std::string patterns = filter;
    const std::size_t bar = filter.find('|');
    if (bar != std::string::npos)
    {
        const std::string label = trim_filter_text(filter.substr(0, bar));
        if (!label.empty())
        {
            parts.label = label;
        }
        patterns = filter.substr(bar + 1);
    }

    // Accept spaces, semicolons, and commas between patterns.
    for (char& c : patterns)
    {
        if (c == ';' || c == ',')
        {
            c = ' ';
        }
    }

    std::size_t start = 0;
    while (start < patterns.size())
    {
        while (start < patterns.size() && std::isspace(static_cast<unsigned char>(patterns[start])))
        {
            start++;
        }
        std::size_t end = start;
        while (end < patterns.size() && !std::isspace(static_cast<unsigned char>(patterns[end])))
        {
            end++;
        }
        if (end > start)
        {
            parts.patterns.push_back(patterns.substr(start, end - start));
        }
        start = end;
    }
    return parts;
}

inline bool all_files(const FilterParts& parts)
{
    for (const std::string& pattern : parts.patterns)
    {
        if (pattern == "*" || pattern == "*.*")
        {
            return true;
        }
    }
    return false;
}

// `"*.md"` / `".md"` / `"md"` → `"md"`; wildcard fragments are not valid
// extension filters, so they are dropped.
inline std::string pattern_extension(const std::string& pattern)
{
    std::string extension = pattern;
    while (!extension.empty() && (extension.front() == '*' || extension.front() == '.'))
    {
        extension.erase(extension.begin());
    }
    if (extension.empty() || extension.find('*') != std::string::npos ||
        extension.find('?') != std::string::npos)
    {
        return {};
    }
    const std::size_t dot = extension.rfind('.');
    if (dot != std::string::npos)
    {
        extension = extension.substr(dot + 1);
    }
    return extension;
}

inline std::vector<std::string> filter_extensions(const FilterParts& parts)
{
    std::vector<std::string> extensions;
    if (all_files(parts))
    {
        return extensions;
    }
    for (const std::string& pattern : parts.patterns)
    {
        const std::string extension = pattern_extension(pattern);
        if (!extension.empty())
        {
            extensions.push_back(extension);
        }
    }
    return extensions;
}

inline std::string windows_pattern(const std::string& pattern)
{
    if (pattern.empty() || pattern == "*" || pattern == "*.*")
    {
        return "*.*";
    }
    if (pattern.find('*') != std::string::npos || pattern.find('?') != std::string::npos)
    {
        return pattern;
    }
    if (pattern.front() == '.')
    {
        return "*" + pattern;
    }
    return "*." + pattern;
}

// UTF-8 label plus ASCII wildcard patterns, ready for OPENFILENAMEW once each
// part is widened and separated with NULs.
inline WindowsFilter windows_filter(const FilterParts& parts)
{
    WindowsFilter filter;
    if (parts.patterns.empty())
    {
        return filter;
    }
    filter.label = parts.label.empty() ? "Files" : parts.label;
    for (const std::string& pattern : parts.patterns)
    {
        if (!filter.patterns.empty())
        {
            filter.patterns += ';';
        }
        filter.patterns += windows_pattern(pattern);
    }
    if (filter.patterns.empty())
    {
        filter.patterns = "*.*";
    }
    return filter;
}

} // namespace detail

} // namespace dialog_native

} // namespace morph
