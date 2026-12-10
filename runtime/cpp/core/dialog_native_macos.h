#pragma once

// macOS dialog backend, implemented in dialog_macos.mm with AppKit. The
// dispatcher in dialog_native.h exposes the same install() surface as the
// other platforms.
namespace morph
{

namespace dialog_native
{

bool available();
void install();

} // namespace dialog_native

} // namespace morph
