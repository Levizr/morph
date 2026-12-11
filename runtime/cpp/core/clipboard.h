#pragma once
#include "clipboard_html.h"

#include <string>

// Clipboard access (native, cross-platform). Implemented by the platform
// backends in core/clipboard_native*.h; widgets use these helpers instead of
// touching GLFW/X11/Wayland/AppKit/Win32 directly.
//
// The backend is installed when the first window is created and can be
// replaced by tests, so the clipboard surface stays headless-testable.
// With no backend (or no live window), reads return an empty string and
// writes return false.
namespace morph
{

namespace clipboard_detail
{

struct Backend
{
    bool (*write_text)(const std::string&) = nullptr;
    std::string (*read_text)() = nullptr;
    bool (*write_html)(const std::string&, const std::string&) = nullptr;
    std::string (*read_html)() = nullptr;
    bool (*has_html)() = nullptr;
};

inline Backend& backend()
{
    static Backend value;
    return value;
}

inline void set_backend(Backend value)
{
    backend() = value;
}

} // namespace clipboard_detail

inline bool setClipboard(const std::string& text)
{
    const clipboard_detail::Backend& current = clipboard_detail::backend();
    return current.write_text ? current.write_text(text) : false;
}

inline std::string getClipboard()
{
    const clipboard_detail::Backend& current = clipboard_detail::backend();
    return current.read_text ? current.read_text() : std::string();
}

/// Write an HTML payload plus its plain-text companion. The companion is
/// what plain-text editors receive; pass an empty string when the caller
/// has no useful text form (the platform backend then derives one).
inline bool setClipboardHtml(const std::string& html, const std::string& plain_text)
{
    const clipboard_detail::Backend& current = clipboard_detail::backend();
    return current.write_html ? current.write_html(html, plain_text) : false;
}

inline bool setClipboardHtml(const std::string& html)
{
    return setClipboardHtml(html, clipboard_html::to_text(html));
}

inline std::string getClipboardHtml()
{
    const clipboard_detail::Backend& current = clipboard_detail::backend();
    return current.read_html ? current.read_html() : std::string();
}

inline bool hasClipboardHtml()
{
    const clipboard_detail::Backend& current = clipboard_detail::backend();
    return current.has_html ? current.has_html() : false;
}

} // namespace morph
