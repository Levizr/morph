#pragma once
#include "clipboard.h"

// macOS clipboard backend (NSPasteboard). Implemented in clipboard_macos.mm
// so the runtime does not need Objective-C++ in every translation unit.
#if defined(__APPLE__)

namespace morph
{

namespace clipboard_native
{

void install();

} // namespace clipboard_native

} // namespace morph

#endif
