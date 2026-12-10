#pragma once
#include "dialog.h"

// Platform dialog backend installed when the first window is created.
//
//   Linux   zenity (argv, no shell)
//   macOS   AppKit NSOpenPanel / NSSavePanel / NSAlert
//   Windows Win32 common file dialogs, MessageBox, and a native prompt dialog
//
// Unsupported platforms and builds without MORPH_FEATURE_DIALOG keep the
// no-backend fallback from dialog.h.

#if defined(__linux__)
#include "dialog_native_linux.h"
#elif defined(__APPLE__)
#include "dialog_native_macos.h"
#elif defined(_WIN32)
#include "dialog_native_windows.h"
#else

namespace morph
{

namespace dialog_native
{

inline void install()
{
    morph::dialog::set_backend({});
}

} // namespace dialog_native

} // namespace morph

#endif
