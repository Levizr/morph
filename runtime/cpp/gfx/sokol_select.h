#pragma once
// sokol backend selection, translated from Morph's MORPH_GFX_SOKOL_*
// defines (emitted by morph-codegen's feature_set from the resolved
// graphics fallback chain). Include BEFORE sokol_gfx.h in every TU that
// touches it — sokol requires exactly one backend defined per binary.
// This header defines macros only; it never includes sokol_gfx.h itself,
// so declarations-only users (sokol_renderer.h) and the single
// implementation TU (sokol_impl.cpp) share one selection.
#ifdef MORPH_GFX_SOKOL
#if defined(MORPH_GFX_SOKOL_METAL)
#define SOKOL_METAL
#elif defined(MORPH_GFX_SOKOL_D3D11)
#define SOKOL_D3D11
#elif defined(MORPH_GFX_SOKOL_WGPU)
#define SOKOL_WGPU
#elif defined(MORPH_GFX_SOKOL_VULKAN)
#define SOKOL_VULKAN
#else
// Internal parity backend (sokol's own OpenGL) — Phase 2 dev harness;
// also the safe default if a sub-define is ever missing.
#define SOKOL_GLCORE
#endif
#endif // MORPH_GFX_SOKOL
