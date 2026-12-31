// Direct3D 11 platform glue (Windows): device/context creation, DXGI
// swapchain on the GLFW HWND, backbuffer + depth views for sokol.
// Compiled only into MORPH_GFX_SOKOL_D3D11 builds (guard checks the
// Morph define — see glue_vulkan.cpp note).
#if defined(MORPH_GFX_SOKOL) && defined(MORPH_GFX_SOKOL_D3D11)

#include "native_surface.h"

#include <d3d11.h>
#include <dxgi.h>
// glfw3native.h only declares glfwGetWin32Window under this macro
// (mirrors glue_vulkan.cpp's X11/Wayland defines), and needs glfw3.h
// included first.
#define GLFW_EXPOSE_NATIVE_WIN32
#include <GLFW/glfw3.h>
#include <GLFW/glfw3native.h>

#include <cstdio>

namespace morph::gfx {
namespace {

bool SUCCEEDED_HR(HRESULT hr)
{
    return hr >= 0;
}

void releaseVoid(void *&p)
{
    if (p)
    {
        ((IUnknown *)p)->Release();
        p = nullptr;
    }
}

} // namespace

bool createNativeEnvironment(sg_desc &desc, NativeDevice &out, GLFWwindow *)
{
    D3D_FEATURE_LEVEL levels[] = {D3D_FEATURE_LEVEL_11_0};
    D3D_FEATURE_LEVEL got{};
    ID3D11Device *device = nullptr;
    ID3D11DeviceContext *context = nullptr;
    HRESULT hr = D3D11CreateDevice(nullptr, D3D_DRIVER_TYPE_HARDWARE, nullptr, 0,
                                   levels, 1, D3D11_SDK_VERSION, &device, &got,
                                   &context);
    if (!SUCCEEDED_HR(hr) || got < D3D_FEATURE_LEVEL_11_0)
    {
        std::fprintf(stderr,
                     "[morph-gfx] d3d11: D3D11CreateDevice failed (0x%08lx)\n",
                     (unsigned long)hr);
        if (device)
            device->Release();
        if (context)
            context->Release();
        return false;
    }
    out.d3dDevice = device;
    out.d3dDeviceContext = context;
    sg_environment env{};
    env.defaults.color_format = SG_PIXELFORMAT_RGBA8;
    env.defaults.depth_format = SG_PIXELFORMAT_DEPTH_STENCIL;
    env.defaults.sample_count = 1;
    env.d3d11.device = device;
    env.d3d11.device_context = context;
    desc.environment = env;
    std::fprintf(stderr, "[morph-gfx] d3d11 environment created\n");
    return true;
}

void fillEnvironment(const NativeDevice &dev, sg_environment &env)
{
    env.d3d11.device = dev.d3dDevice;
    env.d3d11.device_context = dev.d3dDeviceContext;
}

bool makeNativeSurface(GLFWwindow *win, const NativeDevice &dev, int w, int h,
                       NativeSurface &out)
{
    if (!win || w <= 0 || h <= 0)
        return false;
    ID3D11Device *device = (ID3D11Device *)dev.d3dDevice;
    // Canonical factory creation (as in MS samples): CreateDXGIFactory1
    // returns a factory guaranteed compatible with the device's DXGI
    // implementation. Walking device->adapter->parent instead can hand
    // back a factory from a different DXGI implementation than the
    // device's (observed under Wine/DXVK: CreateSwapChain UNSUPPORTED).
    IDXGIFactory1 *factory = nullptr;
    if (!SUCCEEDED_HR(CreateDXGIFactory1(__uuidof(IDXGIFactory1),
                                         (void **)&factory)) || !factory)
        return false;

    DXGI_SWAP_CHAIN_DESC sd{};
    sd.BufferDesc.Width = (UINT)w;
    sd.BufferDesc.Height = (UINT)h;
    sd.BufferDesc.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
    sd.BufferDesc.RefreshRate.Numerator = 60;
    sd.BufferDesc.RefreshRate.Denominator = 1;
    sd.BufferDesc.Scaling = DXGI_MODE_SCALING_UNSPECIFIED;
    sd.BufferDesc.ScanlineOrdering = DXGI_MODE_SCANLINE_ORDER_UNSPECIFIED;
    sd.SampleDesc.Count = 1;
    sd.SampleDesc.Quality = 0;
    sd.BufferUsage = DXGI_USAGE_RENDER_TARGET_OUTPUT;
    sd.BufferCount = 1;
    sd.OutputWindow = glfwGetWin32Window(win);
    sd.Windowed = TRUE;
    sd.SwapEffect = DXGI_SWAP_EFFECT_DISCARD;
    IDXGISwapChain *swap = nullptr;
    HRESULT hr = factory->CreateSwapChain(device, &sd, &swap);
    factory->Release();
    if (!SUCCEEDED_HR(hr))
    {
        std::fprintf(stderr, "[morph-gfx] d3d11: CreateSwapChain failed (0x%08lx)\n",
                     (unsigned long)hr);
        return false;
    }
    out.d3dSwapChain = swap;

    ID3D11Texture2D *back = nullptr;
    hr = swap->GetBuffer(0, __uuidof(ID3D11Texture2D), (void **)&back);
    if (!SUCCEEDED_HR(hr) || !back)
        return false;
    ID3D11RenderTargetView *backView = nullptr;
    hr = device->CreateRenderTargetView(back, nullptr, &backView);
    back->Release();
    if (!SUCCEEDED_HR(hr))
        return false;
    out.d3dBackView = backView;

    D3D11_TEXTURE2D_DESC dd{};
    dd.Width = (UINT)w;
    dd.Height = (UINT)h;
    dd.MipLevels = 1;
    dd.ArraySize = 1;
    dd.Format = DXGI_FORMAT_D24_UNORM_S8_UINT;
    dd.SampleDesc.Count = 1;
    dd.Usage = D3D11_USAGE_DEFAULT;
    dd.BindFlags = D3D11_BIND_DEPTH_STENCIL;
    ID3D11Texture2D *depthTex = nullptr;
    hr = device->CreateTexture2D(&dd, nullptr, &depthTex);
    if (!SUCCEEDED_HR(hr))
        return false;
    out.d3dDepthTex = depthTex;
    ID3D11DepthStencilView *depthView = nullptr;
    hr = device->CreateDepthStencilView(depthTex, nullptr, &depthView);
    if (!SUCCEEDED_HR(hr))
        return false;
    out.d3dDepthView = depthView;

    out.swapchain.invalid = false;
    out.swapchain.width = w;
    out.swapchain.height = h;
    out.swapchain.sample_count = 1;
    out.swapchain.color_format = SG_PIXELFORMAT_RGBA8;
    out.swapchain.depth_format = SG_PIXELFORMAT_DEPTH_STENCIL;
    out.swapchain.d3d11.render_view = out.d3dBackView;
    out.swapchain.d3d11.depth_stencil_view = out.d3dDepthView;
    out.width = w;
    out.height = h;
    out.valid = true;
    return true;
}

void destroyNativeSurface(const NativeDevice &, NativeSurface &surf)
{
    releaseVoid(surf.d3dDepthView);
    releaseVoid(surf.d3dDepthTex);
    releaseVoid(surf.d3dBackView);
    releaseVoid(surf.d3dSwapChain);
    surf = NativeSurface{};
}

bool acquireNextImage(const NativeDevice &, NativeSurface &)
{
    return true; // D3D11 swapchains need no acquire step
}

void presentNativeSurface(const NativeDevice &, NativeSurface &surf)
{
    if (surf.d3dSwapChain)
        ((IDXGISwapChain *)surf.d3dSwapChain)->Present(1, 0);
}

void destroyNativeEnvironment(NativeDevice &dev)
{
    releaseVoid(dev.d3dDeviceContext);
    releaseVoid(dev.d3dDevice);
}

} // namespace morph::gfx

#endif // MORPH_GFX_SOKOL && SOKOL_D3D11
