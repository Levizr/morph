#pragma once
#include "clipboard.h"

// Platform clipboard backend installed when the first window is created.
//
//   Linux   X11 selection (background owner) or Wayland data source
//   macOS   NSPasteboard (text + public.html)
//   Windows Win32 clipboard (CF_UNICODETEXT + CF_HTML)
//
// Unsupported platforms keep the no-backend fallback from clipboard.h.

#if defined(__linux__) && !defined(__ANDROID__)
#include "clipboard_native_linux.h"
#elif defined(__APPLE__)
#include "clipboard_native_macos.h"
#elif defined(_WIN32)
#include "clipboard_native_windows.h"
#else

namespace morph
{

namespace clipboard_native
{

inline void install()
{
    morph::clipboard_detail::set_backend({});
}

} // namespace clipboard_native

} // namespace morph

#endif
