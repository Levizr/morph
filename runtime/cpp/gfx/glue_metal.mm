// Metal platform glue (macOS): system device + CAMetalLayer surfaces.
// Compiled only into MORPH_GFX_SOKOL_METAL builds (Objective-C++ TU;
// guard checks the Morph define — see glue_vulkan.cpp note).
#if defined(MORPH_GFX_SOKOL) && defined(MORPH_GFX_SOKOL_METAL)

#include "native_surface.h"

#import <Metal/Metal.h>
#import <QuartzCore/QuartzCore.h>
// glfw3native.h only declares glfwGetCocoaWindow under this macro,
// and needs glfw3.h included first.
#define GLFW_EXPOSE_NATIVE_COCOA
#include <GLFW/glfw3.h>
#include <GLFW/glfw3native.h>

#include <cstdio>

namespace morph::gfx {

bool createNativeEnvironment(sg_desc &desc, NativeDevice &out, GLFWwindow *)
{
    id<MTLDevice> device = MTLCreateSystemDefaultDevice();
    if (!device)
    {
        std::fprintf(stderr, "[morph-gfx] metal: no system device\n");
        return false;
    }
    out.mtlDevice = (void *)CFBridgingRetain(device);
    sg_environment env{};
    env.defaults.color_format = SG_PIXELFORMAT_RGBA8;
    env.defaults.depth_format = SG_PIXELFORMAT_DEPTH_STENCIL;
    env.defaults.sample_count = 1;
    env.metal.device = out.mtlDevice;
    desc.environment = env;
    std::fprintf(stderr, "[morph-gfx] metal environment created\n");
    return true;
}

void fillEnvironment(const NativeDevice &dev, sg_environment &env)
{
    env.metal.device = dev.mtlDevice;
}

bool makeNativeSurface(GLFWwindow *win, const NativeDevice &dev, int w, int h,
                       NativeSurface &out)
{
    if (!win || w <= 0 || h <= 0)
        return false;
    NSWindow *nsWin = glfwGetCocoaWindow(win);
    if (!nsWin)
        return false;
    id<MTLDevice> device = (id<MTLDevice>)dev.mtlDevice;
    CAMetalLayer *layer = [CAMetalLayer layer];
    layer.device = device;
    layer.pixelFormat = MTLPixelFormatBGRA8Unorm;
    layer.framebufferOnly = YES;
    layer.contentsScale = [nsWin backingScaleFactor];
    layer.drawableSize = CGSizeMake(w, h);
    nsWin.contentView.layer = layer;
    nsWin.contentView.wantsLayer = YES;
    out.metalLayer = (void *)CFBridgingRetain(layer);

    MTLTextureDescriptor *depthDesc =
        [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatDepth32Float_Stencil8
                                                           width:w
                                                          height:h
                                                       mipmapped:NO];
    depthDesc.usage = MTLTextureUsageRenderTarget;
    depthDesc.storageMode = MTLStorageModePrivate;
    id<MTLTexture> depthTex = [device newTextureWithDescriptor:depthDesc];
    out.metalDepthTex = (void *)CFBridgingRetain(depthTex);

    out.swapchain.invalid = false;
    out.swapchain.width = w;
    out.swapchain.height = h;
    out.swapchain.sample_count = 1;
    out.swapchain.color_format = SG_PIXELFORMAT_RGBA8;
    out.swapchain.depth_format = SG_PIXELFORMAT_DEPTH_STENCIL;
    out.swapchain.metal.depth_stencil_texture = out.metalDepthTex;
    out.width = w;
    out.height = h;
    out.valid = true;
    return true;
}

void destroyNativeSurface(const NativeDevice &, NativeSurface &surf)
{
    if (surf.metalDrawable)
    {
        CFRelease(surf.metalDrawable);
        surf.metalDrawable = nullptr;
    }
    if (surf.metalDepthTex)
    {
        CFRelease(surf.metalDepthTex);
        surf.metalDepthTex = nullptr;
    }
    if (surf.metalLayer)
    {
        CFRelease(surf.metalLayer);
        surf.metalLayer = nullptr;
    }
    surf = NativeSurface{};
}

bool acquireNextImage(const NativeDevice &, NativeSurface &surf)
{
    CAMetalLayer *layer = (CAMetalLayer *)surf.metalLayer;
    if (!layer)
        return false;
    id<CAMetalDrawable> drawable = [layer nextDrawable];
    if (!drawable)
        return false;
    if (surf.metalDrawable)
        CFRelease(surf.metalDrawable);
    surf.metalDrawable = (void *)CFBridgingRetain(drawable);
    surf.swapchain.metal.current_drawable = surf.metalDrawable;
    return true;
}

void presentNativeSurface(const NativeDevice &, NativeSurface &surf)
{
    // sokol presents via its command buffer ending; the drawable is
    // presented when the command buffer commits (sokol handles it via
    // the drawable it encoded against). Nothing extra to do here.
    (void)surf;
}

void destroyNativeEnvironment(NativeDevice &dev)
{
    if (dev.mtlDevice)
    {
        CFRelease(dev.mtlDevice);
        dev.mtlDevice = nullptr;
    }
}

} // namespace morph::gfx

#endif // MORPH_GFX_SOKOL && SOKOL_METAL
