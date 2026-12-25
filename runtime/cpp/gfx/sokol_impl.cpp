// The single sokol_gfx implementation TU.
//
// This file is on the compile line ONLY when the app's graphics fallback
// chain selected a sokol backend (MORPH_GFX_SOKOL — see morph-build's
// runtime_sources_with_features). Morph-OpenGL-only builds never compile
// it, so the vendored sokol_gfx.h (pristine, pinned — see
// vendor/sokol/README.md) contributes no code, symbols, or strings to
// those binaries. The whole-file guard is belt-and-suspenders for manual
// compiles outside morph-build.
#ifdef MORPH_GFX_SOKOL

// Backend selection: exactly one per binary, translated from Morph's
// MORPH_GFX_SOKOL_* defines by sokol_select.h (shared with
// sokol_renderer.h so declarations and implementation can never disagree).
// MorphOpenGL is never selected here — Morph's own OpenGL implementation
// lives in render/gl_renderer.*, not sokol.
#include "gfx/sokol_select.h"

#define SOKOL_GFX_IMPL
#include "vendor/sokol/sokol_gfx.h"

#endif // MORPH_GFX_SOKOL
