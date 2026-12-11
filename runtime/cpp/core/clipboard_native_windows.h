#pragma once
#include "clipboard.h"
#include "clipboard_html.h"

// Windows clipboard backend. Rich text uses the registered "HTML Format"
// clipboard format (CF_HTML), with CF_UNICODETEXT as the plain companion.
// The CF_HTML payload carries byte offsets to a fragment so consumers can
// paste just the copied fragment rather than a full document.

#if defined(_WIN32)

#include <algorithm>
#include <cctype>
#include <cstddef>
#include <cstdio>
#include <cstring>
#include <string>

#ifndef NOMINMAX
#define NOMINMAX
#endif
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>

namespace morph
{

namespace clipboard_native
{

namespace detail
{

inline std::wstring widen(const std::string& value)
{
    if (value.empty())
    {
        return std::wstring();
    }
    const int length = MultiByteToWideChar(CP_UTF8, 0, value.data(),
                                           static_cast<int>(value.size()), nullptr, 0);
    if (length <= 0)
    {
        return std::wstring();
    }
    std::wstring text(static_cast<std::size_t>(length), L'\0');
    MultiByteToWideChar(CP_UTF8, 0, value.data(), static_cast<int>(value.size()), text.data(),
                        length);
    return text;
}

inline std::string narrow(const std::wstring& value)
{
    if (value.empty())
    {
        return std::string();
    }
    const int length = WideCharToMultiByte(CP_UTF8, 0, value.data(),
                                           static_cast<int>(value.size()), nullptr, 0, nullptr,
                                           nullptr);
    if (length <= 0)
    {
        return std::string();
    }
    std::string text(static_cast<std::size_t>(length), '\0');
    WideCharToMultiByte(CP_UTF8, 0, value.data(), static_cast<int>(value.size()), text.data(),
                        length, nullptr, nullptr);
    return text;
}

inline UINT html_format()
{
    static const UINT format = RegisterClipboardFormatW(L"HTML Format");
    return format;
}

inline HWND owner_window()
{
    const HWND active = GetActiveWindow();
    if (active)
    {
        return active;
    }
    const HWND foreground = GetForegroundWindow();
    DWORD process = 0;
    GetWindowThreadProcessId(foreground, &process);
    return process == GetCurrentProcessId() ? foreground : nullptr;
}

inline bool open_clipboard()
{
    for (int attempt = 0; attempt < 10; ++attempt)
    {
        if (OpenClipboard(owner_window()))
        {
            return true;
        }
        Sleep(1);
    }
    return false;
}

/// Build a CF_HTML payload with a fragment and fixed-width byte offsets.
inline std::string build_cf_html(const std::string& fragment)
{
    const std::string prefix = "<html><body>\r\n<!--StartFragment-->";
    const std::string suffix = "<!--EndFragment-->\r\n</body></html>";

    // The header fields are ten digits wide. Compute lengths with a zeroed
    // header first, then rewrite the same fixed-size fields.
    char header[256];
    std::snprintf(header, sizeof(header),
                  "Version:0.9\r\n"
                  "StartHTML:%010zu\r\n"
                  "EndHTML:%010zu\r\n"
                  "StartFragment:%010zu\r\n"
                  "EndFragment:%010zu\r\n",
                  static_cast<std::size_t>(0), static_cast<std::size_t>(0),
                  static_cast<std::size_t>(0), static_cast<std::size_t>(0));
    const std::size_t header_size = std::strlen(header);
    const std::size_t start_html = header_size;
    const std::size_t start_fragment = start_html + prefix.size();
    const std::size_t end_fragment = start_fragment + fragment.size();
    const std::size_t end_html = end_fragment + suffix.size();
    std::snprintf(header, sizeof(header),
                  "Version:0.9\r\n"
                  "StartHTML:%010zu\r\n"
                  "EndHTML:%010zu\r\n"
                  "StartFragment:%010zu\r\n"
                  "EndFragment:%010zu\r\n",
                  start_html, end_html, start_fragment, end_fragment);

    std::string out(header);
    out += prefix;
    out += fragment;
    out += suffix;
    return out;
}

inline bool parse_offset(const std::string& data, const char* key, std::size_t& value)
{
    const std::size_t found = data.find(key);
    if (found == std::string::npos)
    {
        return false;
    }
    std::size_t index = found + std::strlen(key);
    while (index < data.size() && (data[index] == ' ' || data[index] == '\t'))
    {
        index++;
    }
    std::size_t result = 0;
    bool any = false;
    while (index < data.size() && std::isdigit(static_cast<unsigned char>(data[index])))
    {
        result = result * 10 + static_cast<std::size_t>(data[index] - '0');
        index++;
        any = true;
    }
    if (!any)
    {
        return false;
    }
    value = result;
    return true;
}

/// Extract the fragment from a CF_HTML payload, tolerating producers that
/// omit the offset header and only include the fragment markers.
inline std::string extract_cf_html(const std::string& data)
{
    std::size_t start_fragment = 0;
    std::size_t end_fragment = 0;
    if (parse_offset(data, "StartFragment:", start_fragment) &&
        parse_offset(data, "EndFragment:", end_fragment) && start_fragment <= end_fragment &&
        end_fragment <= data.size())
    {
        return data.substr(start_fragment, end_fragment - start_fragment);
    }

    const std::string start_marker = "<!--StartFragment-->";
    const std::string end_marker = "<!--EndFragment-->";
    const std::size_t start = data.find(start_marker);
    if (start != std::string::npos)
    {
        const std::size_t content = start + start_marker.size();
        const std::size_t end = data.find(end_marker, content);
        if (end != std::string::npos)
        {
            return data.substr(content, end - content);
        }
        return data.substr(content);
    }

    std::size_t start_html = 0;
    std::size_t end_html = 0;
    if (parse_offset(data, "StartHTML:", start_html) &&
        parse_offset(data, "EndHTML:", end_html) && start_html <= end_html &&
        end_html <= data.size())
    {
        return data.substr(start_html, end_html - start_html);
    }
    return data;
}

inline bool set_unicode_text(const std::string& text)
{
    const std::wstring wide = widen(text);
    const std::size_t bytes = (wide.size() + 1) * sizeof(wchar_t);
    HGLOBAL memory = GlobalAlloc(GMEM_MOVEABLE, bytes);
    if (memory == nullptr)
    {
        return false;
    }
    void* target = GlobalLock(memory);
    if (target == nullptr)
    {
        GlobalFree(memory);
        return false;
    }
    std::memcpy(target, wide.c_str(), bytes);
    GlobalUnlock(memory);
    if (SetClipboardData(CF_UNICODETEXT, memory) == nullptr)
    {
        GlobalFree(memory);
        return false;
    }
    return true;
}

inline bool set_html_format(const std::string& html)
{
    const std::string payload = build_cf_html(html);
    HGLOBAL memory = GlobalAlloc(GMEM_MOVEABLE, payload.size() + 1);
    if (memory == nullptr)
    {
        return false;
    }
    void* target = GlobalLock(memory);
    if (target == nullptr)
    {
        GlobalFree(memory);
        return false;
    }
    std::memcpy(target, payload.c_str(), payload.size() + 1);
    GlobalUnlock(memory);
    if (SetClipboardData(html_format(), memory) == nullptr)
    {
        GlobalFree(memory);
        return false;
    }
    return true;
}

inline std::string clipboard_text()
{
    HANDLE handle = GetClipboardData(CF_UNICODETEXT);
    if (handle == nullptr)
    {
        return std::string();
    }
    const wchar_t* text = static_cast<const wchar_t*>(GlobalLock(handle));
    if (text == nullptr)
    {
        return std::string();
    }
    const std::string result = narrow(text);
    GlobalUnlock(handle);
    return result;
}

inline std::string clipboard_html()
{
    const UINT format = html_format();
    if (format == 0)
    {
        return std::string();
    }
    HANDLE handle = GetClipboardData(format);
    if (handle == nullptr)
    {
        return std::string();
    }
    const char* data = static_cast<const char*>(GlobalLock(handle));
    if (data == nullptr)
    {
        return std::string();
    }
    std::size_t size = GlobalSize(handle);
    while (size > 0 && data[size - 1] == '\0')
    {
        size--;
    }
    const std::string payload(data, size);
    GlobalUnlock(handle);
    return extract_cf_html(payload);
}

inline bool write_text(const std::string& text)
{
    if (!open_clipboard())
    {
        return false;
    }
    const bool ok = EmptyClipboard() != 0 && set_unicode_text(text);
    CloseClipboard();
    return ok;
}

inline bool write_html(const std::string& html, const std::string& plain)
{
    if (!open_clipboard())
    {
        return false;
    }
    const std::string text = plain.empty() ? clipboard_html::to_text(html) : plain;
    const bool ok = EmptyClipboard() != 0 && set_unicode_text(text) && set_html_format(html);
    CloseClipboard();
    return ok;
}

inline std::string read_text()
{
    if (!open_clipboard())
    {
        return std::string();
    }
    std::string text = clipboard_text();
    if (text.empty())
    {
        const std::string html = clipboard_html();
        if (!html.empty())
        {
            text = clipboard_html::to_text(html);
        }
    }
    CloseClipboard();
    return text;
}

inline std::string read_html()
{
    if (!open_clipboard())
    {
        return std::string();
    }
    const std::string html = clipboard_html();
    CloseClipboard();
    return html;
}

inline bool has_html()
{
    const UINT format = html_format();
    return format != 0 && IsClipboardFormatAvailable(format) != 0;
}

} // namespace detail

inline void install()
{
    clipboard_detail::set_backend(
        {detail::write_text, detail::read_text, detail::write_html, detail::read_html,
         detail::has_html});
}

} // namespace clipboard_native

} // namespace morph

#endif
