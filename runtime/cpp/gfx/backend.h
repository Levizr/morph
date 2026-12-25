#pragma once
// Graphics backend identity for sokol-enabled builds.
//
// This header is only *referenced* under `#ifdef MORPH_GFX_SOKOL` (see
// core/window.cpp). In a Morph-OpenGL-only build it is never included, the
// gfx/ translation units are not on the compile line, and no define,
// symbol, or string from this layer reaches the binary. The header itself
// deliberately knows nothing about sokol types (no sg_*), so including it
// can never pull sokol_gfx.h into a TU.
#ifdef MORPH_GFX_SOKOL

namespace morph::gfx {

enum class BackendKind {
    SokolMetal,
    SokolDirectX11,
    SokolWebGPU,
    SokolVulkan,
    SokolGLCore,
};

// The one sokol backend compiled into this binary (compile-time selected,
// exactly like sokol itself). Morph's own OpenGL is always available as the
// fallback path in the same binary when the chain lists it.
inline constexpr BackendKind compiledBackend()
{
#ifdef MORPH_GFX_SOKOL_METAL
    return BackendKind::SokolMetal;
#elif defined(MORPH_GFX_SOKOL_D3D11)
    return BackendKind::SokolDirectX11;
#elif defined(MORPH_GFX_SOKOL_WGPU)
    return BackendKind::SokolWebGPU;
#elif defined(MORPH_GFX_SOKOL_VULKAN)
    return BackendKind::SokolVulkan;
#else
    return BackendKind::SokolGLCore;
#endif
}

inline constexpr const char *compiledBackendName()
{
    switch (compiledBackend())
    {
        case BackendKind::SokolMetal: return "metal";
        case BackendKind::SokolDirectX11: return "directx11";
        case BackendKind::SokolWebGPU: return "webgpu";
        case BackendKind::SokolVulkan: return "vulkan";
        case BackendKind::SokolGLCore: return "glcore";
    }
    return "unknown";
}

// True when the compiled sokol backend can be set up with default
// environment values (GLCORE/DUMMY share the current GL context). Metal,
// D3D11, WebGPU, and Vulkan need externally created device/instance
// objects from the per-OS surface glue (graphics phase 3) — initSokol()
// logs that and returns false there instead of calling sg_setup blind.
inline constexpr bool backendNeedsExternalEnvironment()
{
    return compiledBackend() != BackendKind::SokolGLCore;
}

// One-time startup diagnostic (called under #ifdef MORPH_GFX_SOKOL from
// MorphWindow): announces the compiled sokol backend exactly once.
// Defined in sokol_renderer.cpp — never linked into OpenGL-only builds.
void logCompiledBackend();

// sg_setup()/sg_shutdown() lifecycle for the GLCORE parity backend.
// Returns false (with a log line) for backends that still need their
// platform glue. Phase 1: validates the vendored sokol build + backend
// selection end-to-end (compile + link + setup) without touching window
// creation — Morph windows are still Morph-OpenGL driven until
// SokolRenderer wiring (graphics phase 2).
bool initSokol();
void shutdownSokol();

} // namespace morph::gfx

#endif // MORPH_GFX_SOKOL
