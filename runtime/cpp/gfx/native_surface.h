#pragma once
// Native surface glue for sokol backends (Phase 3). One device per
// process; one swapchain surface per window. Morph owns windows via
// GLFW (GLFW_NO_API for native backends); this layer creates the
// backend-native instance/device + per-window swapchain resources and
// hands sokol the sg_environment / sg_swapchain pieces it needs.
//
// Everything here is inside #ifdef MORPH_GFX_SOKOL and only compiled
// into sokol-selected builds (see morph-build gating). OpenGL-only
// binaries never see this header's declarations linked.
//
// Threading: createEnvironment() runs once on the main thread at first
// window creation (context still current there is irrelevant for native
// backends); makeSwapchain()/present() run on the presenter thread.
#ifdef MORPH_GFX_SOKOL

#include "sokol_select.h"
#include "vendor/sokol/sokol_gfx.h"

struct GLFWwindow;

namespace morph::gfx {

// Process-wide native device (instance/physical device/device/queue).
// Created once; destroyed at shutdownNative() (window teardown).
struct NativeDevice
{
#if defined(SOKOL_VULKAN)
    void *vkInstance = nullptr;
    void *vkPhysicalDevice = nullptr;
    void *vkDevice = nullptr;
    void *vkQueue = nullptr;
    uint32_t queueFamily = 0;
    uint32_t colorFormat = 0; // VkFormat probed from the first surface
#elif defined(SOKOL_METAL)
    void *mtlDevice = nullptr; // id<MTLDevice>
#elif defined(SOKOL_D3D11)
    void *d3dDevice = nullptr;        // ID3D11Device*
    void *d3dDeviceContext = nullptr; // ID3D11DeviceContext*
#endif
};

// Per-window swapchain resources. `swapchain` is ready to plug into
// sg_pass.swapchain; the rest is glue-owned and released on
// destroySurface(). Width/height track the last (re)created size.
struct NativeSurface
{
    sg_swapchain swapchain{};
    int width = 0, height = 0;
#if defined(SOKOL_VULKAN)
    void *vkSurface = nullptr;        // VkSurfaceKHR
    void *vkSwapchain = nullptr;      // VkSwapchainKHR
    // All swapchain images + views (acquire picks the current one;
    // the sg_swapchain struct is re-pointed per frame in acquire).
    void *vkColorImages[4] = {};
    void *vkColorViews[4] = {};
    uint32_t vkImageCount = 0;
    void *vkDepthImage = nullptr;     // VkImage
    void *vkDepthView = nullptr;      // VkImageView
    void *vkColorMem = nullptr;       // VkDeviceMemory
    void *vkDepthMem = nullptr;       // VkDeviceMemory
    // One semaphore pair per swapchain image: reusing a pair while the
    // previous present is still in flight is UB (and deadlocks WSI).
    void *vkRenderSems[4] = {};       // VkSemaphore (image available)
    void *vkPresentSems[4] = {};      // VkSemaphore (render finished)
    uint32_t vkImageIndex = 0;
    bool vkAcquired = false;
#elif defined(SOKOL_METAL)
    void *metalLayer = nullptr;       // CAMetalLayer*
    void *metalDrawable = nullptr;    // id<CAMetalDrawable> (per frame)
    void *metalDepthTex = nullptr;    // id<MTLTexture>
#elif defined(SOKOL_D3D11)
    void *d3dSwapChain = nullptr;     // IDXGISwapChain*
    void *d3dBackView = nullptr;      // ID3D11RenderTargetView* (back buffer)
    void *d3dDepthTex = nullptr;      // ID3D11Texture2D*
    void *d3dDepthView = nullptr;     // ID3D11DepthStencilView*
#endif
    bool valid = false;
};

// Create the process device + fill sg_desc.environment. `win` (may be
// null) is used once to probe the surface color format so the
// environment default matches what swapchains will actually use
// (pipelines are built against that default). False when the
// backend/OS cannot initialize (caller falls back to Morph OpenGL).
bool createNativeEnvironment(sg_desc &desc, NativeDevice &out,
                             GLFWwindow *win = nullptr);
// Fill sg_environment from an existing device (sokol setup path).
void fillEnvironment(const NativeDevice &dev, sg_environment &env);

// Create/recreate the window surface at (w,h). On resize the caller
// destroys and recreates (simple, correct; swapchain recreation is
// rare — window resizes, not per frame).
bool makeNativeSurface(GLFWwindow *win, const NativeDevice &dev, int w, int h,
                       NativeSurface &out);
void destroyNativeSurface(const NativeDevice &dev, NativeSurface &surf);

// Present the just-rendered frame. Vulkan: submit already happened
// inside sokol's commit? No — sokol records into a command buffer it
// submits on sg_commit for Vulkan? (It submits via its own queue
// submit in commit.) Present here queues the swapchain present with
// the semaphores sokol filled. Metal: drawable present via command
// buffer endEncoding handled by sokol; glue presents the drawable.
// D3D11: swapchain->Present.
void presentNativeSurface(const NativeDevice &dev, NativeSurface &surf);

// Acquire the next swapchain image BEFORE the render pass (Vulkan
// only; no-op elsewhere). Must be paired with presentNativeSurface().
// Returns false on OUT_OF_DATE (caller recreates) or failure.
bool acquireNextImage(const NativeDevice &dev, NativeSurface &surf);

// Teardown process device (after all surfaces destroyed).
void destroyNativeEnvironment(NativeDevice &dev);

} // namespace morph::gfx

#endif // MORPH_GFX_SOKOL
