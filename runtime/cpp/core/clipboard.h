#pragma once
#include <string>

// Clipboard access (GLFW-backed, cross-platform). Implemented in
// core/window.cpp; widgets use these instead of touching GLFW directly.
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
    bool (*write)(const std::string&) = nullptr;
    std::string (*read)() = nullptr;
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
    return current.write ? current.write(text) : false;
}

inline std::string getClipboard()
{
    const clipboard_detail::Backend& current = clipboard_detail::backend();
    return current.read ? current.read() : std::string();
}

} // namespace morph
