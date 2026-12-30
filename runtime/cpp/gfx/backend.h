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

// True when the compiled sokol backend shares the current GL context
// (GLCORE). Native backends (Metal/D3D11/Vulkan) need their own
// device + per-window swapchain surfaces from the platform glue
// (native_surface.h) and GLFW_NO_API windows.
inline constexpr bool backendNeedsExternalEnvironment()
{
    return compiledBackend() != BackendKind::SokolGLCore;
}

inline constexpr bool backendIsNative()
{
    return compiledBackend() == BackendKind::SokolMetal ||
           compiledBackend() == BackendKind::SokolDirectX11 ||
           compiledBackend() == BackendKind::SokolVulkan;
}

// One-time startup diagnostic (called under #ifdef MORPH_GFX_SOKOL from
// MorphWindow): announces the compiled sokol backend exactly once.
// Defined in sokol_renderer.cpp — never linked into OpenGL-only builds.
void logCompiledBackend();

// sg_setup()/sg_shutdown() lifecycle. GLCORE uses the current GL
// context; native backends go through native_surface.h glue.
// `win` (native probe window, may be null) lets the glue match the
// surface color format before pipelines are built against it.
// (::GLFWwindow — the global GLFW type, declared in native_surface.h
// users include it there; a bare declaration here would name a nested
// morph::gfx::GLFWwindow instead.)
bool initSokol(::GLFWwindow *win = nullptr);
void shutdownSokol();

// Process-wide native device for native backends (null on GLCORE).
// Defined in sokol_renderer.cpp; storage owned there.
struct NativeDevice;
NativeDevice *nativeDevice();

} // namespace morph::gfx

#endif // MORPH_GFX_SOKOL
