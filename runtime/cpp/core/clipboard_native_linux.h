#pragma once
#include "clipboard.h"
#include "clipboard_native_x11.h"

#if !defined(MORPH_GLFW_X11_ONLY)
#include "clipboard_native_wayland.h"
#endif

#include <GLFW/glfw3.h>

// Linux clipboard dispatcher. GLFW picks the window backend at init time;
// the clipboard follows the same choice so selection writes and reads land
// on the same clipboard namespace as the window.
namespace morph
{

namespace clipboard_native
{

inline void install()
{
    if (glfwGetCurrentContext() == nullptr)
    {
        clipboard_detail::set_backend({});
        return;
    }
#if defined(MORPH_GLFW_X11_ONLY)
    x11::install();
#else
    if (glfwGetPlatform() == GLFW_PLATFORM_WAYLAND)
    {
        wayland::install();
    }
    else
    {
        x11::install();
    }
#endif
}

} // namespace clipboard_native

} // namespace morph
