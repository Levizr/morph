// Vulkan platform glue (Linux/Windows): instance + device creation,
// per-window KHR surface + swapchain, acquire/present, wired to
// sokol's sg_environment / sg_vulkan_swapchain contract.
//
// Compiled only into MORPH_GFX_SOKOL_VULKAN builds (morph-build
// gating; the guard checks the Morph define because SOKOL_VULKAN is
// only defined later, by sokol_select.h).
#if defined(MORPH_GFX_SOKOL) && defined(MORPH_GFX_SOKOL_VULKAN)

#include "native_surface.h"

// Platform surface entry points must be requested before vulkan.h.
#if defined(__linux__)
#define VK_USE_PLATFORM_XLIB_KHR 1
#ifndef MORPH_GLFW_X11_ONLY
#define VK_USE_PLATFORM_WAYLAND_KHR 1
#endif
#include <vulkan/vulkan.h>
#define GLFW_EXPOSE_NATIVE_X11
#ifndef MORPH_GLFW_X11_ONLY
#define GLFW_EXPOSE_NATIVE_WAYLAND
#endif
#include <GLFW/glfw3.h>
#include <GLFW/glfw3native.h>
#elif defined(_WIN32)
#define VK_USE_PLATFORM_WIN32_KHR 1
#include <vulkan/vulkan.h>
#include <GLFW/glfw3.h>
#include <GLFW/glfw3native.h>
#else
#include <vulkan/vulkan.h>
#endif

#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <vector>

namespace morph::gfx {
namespace {

#define MORPH_VK_OK(call)                                                     \
    do                                                                        \
    {                                                                         \
        VkResult _r = (call);                                                 \
        if (_r != VK_SUCCESS)                                                 \
        {                                                                     \
            std::fprintf(stderr, "[morph-gfx] vulkan: %s failed (%d)\n",       \
                         #call, (int)_r);                                     \
            return false;                                                     \
        }                                                                     \
    } while (0)

uint32_t findMemoryType(VkPhysicalDevice phys, uint32_t typeBits,
                        VkMemoryPropertyFlags props)
{
    VkPhysicalDeviceMemoryProperties mp{};
    vkGetPhysicalDeviceMemoryProperties(phys, &mp);
    for (uint32_t i = 0; i < mp.memoryTypeCount; i++)
    {
        if ((typeBits & (1u << i)) &&
            (mp.memoryTypes[i].propertyFlags & props) == props)
            return i;
    }
    return 0;
}

bool createImage(VkDevice dev, VkPhysicalDevice phys, uint32_t w, uint32_t h,
                 VkFormat fmt, VkImageUsageFlags usage, VkImageAspectFlags aspect,
                 VkImage *outImg, VkDeviceMemory *outMem, VkImageView *outView)
{
    VkImageCreateInfo ci{};
    ci.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO;
    ci.imageType = VK_IMAGE_TYPE_2D;
    ci.format = fmt;
    ci.extent = {w, h, 1};
    ci.mipLevels = 1;
    ci.arrayLayers = 1;
    ci.samples = VK_SAMPLE_COUNT_1_BIT;
    ci.tiling = VK_IMAGE_TILING_OPTIMAL;
    ci.usage = usage;
    ci.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED;
    if (vkCreateImage(dev, &ci, nullptr, outImg) != VK_SUCCESS)
        return false;
    VkMemoryRequirements req{};
    vkGetImageMemoryRequirements(dev, *outImg, &req);
    VkMemoryAllocateInfo ai{};
    ai.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO;
    ai.allocationSize = req.size;
    ai.memoryTypeIndex = findMemoryType(phys, req.memoryTypeBits,
                                        VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT);
    if (vkAllocateMemory(dev, &ai, nullptr, outMem) != VK_SUCCESS)
        return false;
    if (vkBindImageMemory(dev, *outImg, *outMem, 0) != VK_SUCCESS)
        return false;
    VkImageViewCreateInfo vi{};
    vi.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO;
    vi.image = *outImg;
    vi.viewType = VK_IMAGE_VIEW_TYPE_2D;
    vi.format = fmt;
    vi.subresourceRange.aspectMask = aspect;
    vi.subresourceRange.levelCount = 1;
    vi.subresourceRange.layerCount = 1;
    return vkCreateImageView(dev, &vi, nullptr, outView) == VK_SUCCESS;
}

void destroyVkImage(VkDevice dev, VkImage *img, VkDeviceMemory *mem,
                    VkImageView *view)
{
    if (view && *view)
        vkDestroyImageView(dev, (VkImageView)*view, nullptr);
    if (img && *img)
        vkDestroyImage(dev, (VkImage)*img, nullptr);
    if (mem && *mem)
        vkFreeMemory(dev, (VkDeviceMemory)*mem, nullptr);
    if (view) *view = nullptr;
    if (img) *img = nullptr;
    if (mem) *mem = nullptr;
}

} // namespace

namespace {
// Probe surface formats via a temporary surface; returns the VkFormat
// to use as the sokol environment default (must match swapchains).
VkFormat probeSurfaceFormat(VkInstance inst, VkPhysicalDevice phys,
                            GLFWwindow *win)
{
    if (!win)
        return VK_FORMAT_R8G8B8A8_UNORM;
    VkSurfaceKHR probe = VK_NULL_HANDLE;
#if defined(__linux__)
#ifndef MORPH_GLFW_X11_ONLY
    if (glfwGetPlatform() == GLFW_PLATFORM_WAYLAND)
    {
        VkWaylandSurfaceCreateInfoKHR sci{};
        sci.sType = VK_STRUCTURE_TYPE_WAYLAND_SURFACE_CREATE_INFO_KHR;
        sci.display = glfwGetWaylandDisplay();
        sci.surface = glfwGetWaylandWindow(win);
        if (vkCreateWaylandSurfaceKHR(inst, &sci, nullptr, &probe) != VK_SUCCESS)
            return VK_FORMAT_R8G8B8A8_UNORM;
    }
    else
#endif
    {
        VkXlibSurfaceCreateInfoKHR sci{};
        sci.sType = VK_STRUCTURE_TYPE_XLIB_SURFACE_CREATE_INFO_KHR;
        sci.dpy = glfwGetX11Display();
        sci.window = glfwGetX11Window(win);
        if (vkCreateXlibSurfaceKHR(inst, &sci, nullptr, &probe) != VK_SUCCESS)
            return VK_FORMAT_R8G8B8A8_UNORM;
    }
#elif defined(_WIN32)
    {
        VkWin32SurfaceCreateInfoKHR sci{};
        sci.sType = VK_STRUCTURE_TYPE_WIN32_SURFACE_CREATE_INFO_KHR;
        sci.hinstance = GetModuleHandleA(nullptr);
        sci.hwnd = glfwGetWin32Window(win);
        if (vkCreateWin32SurfaceKHR(inst, &sci, nullptr, &probe) != VK_SUCCESS)
            return VK_FORMAT_R8G8B8A8_UNORM;
    }
#endif
    if (probe == VK_NULL_HANDLE)
        return VK_FORMAT_R8G8B8A8_UNORM;
    uint32_t fc = 0;
    vkGetPhysicalDeviceSurfaceFormatsKHR(phys, probe, &fc, nullptr);
    std::vector<VkSurfaceFormatKHR> fmts(fc);
    vkGetPhysicalDeviceSurfaceFormatsKHR(phys, probe, &fc, fmts.data());
    vkDestroySurfaceKHR(inst, probe, nullptr);
    for (auto &f : fmts)
    {
        if (f.format == VK_FORMAT_R8G8B8A8_UNORM)
            return f.format;
    }
    for (auto &f : fmts)
    {
        if (f.format == VK_FORMAT_B8G8R8A8_UNORM)
            return f.format;
    }
    return VK_FORMAT_R8G8B8A8_UNORM;
}
} // namespace

bool createNativeEnvironment(sg_desc &desc, NativeDevice &out, GLFWwindow *win)
{
    VkApplicationInfo app{};
    app.sType = VK_STRUCTURE_TYPE_APPLICATION_INFO;
    app.pApplicationName = "Morph";
    app.applicationVersion = VK_MAKE_VERSION(1, 0, 0);
    app.pEngineName = "Morph";
    app.engineVersion = VK_MAKE_VERSION(1, 0, 0);
    app.apiVersion = VK_API_VERSION_1_3;

    const char *exts[] = {
#if defined(__linux__)
        VK_KHR_SURFACE_EXTENSION_NAME,
#ifndef MORPH_GLFW_X11_ONLY
        "VK_KHR_wayland_surface",
#endif
        "VK_KHR_xlib_surface",
#elif defined(_WIN32)
        VK_KHR_SURFACE_EXTENSION_NAME,
        VK_KHR_WIN32_SURFACE_EXTENSION_NAME,
#endif
        // sokol's debug label path asserts on this pointer whenever
        // SOKOL_DEBUG is active in the impl TU (it is not defined in
        // this TU's declarations include, so cannot be predicated here).
        VK_EXT_DEBUG_UTILS_EXTENSION_NAME,
    };
    VkInstanceCreateInfo ici{};
    ici.sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO;
    ici.pApplicationInfo = &app;
    ici.enabledExtensionCount = (uint32_t)(sizeof(exts) / sizeof(exts[0]));
    ici.ppEnabledExtensionNames = exts;
    VkInstance inst = VK_NULL_HANDLE;
    MORPH_VK_OK(vkCreateInstance(&ici, nullptr, &inst));
    out.vkInstance = inst;

    uint32_t physCount = 0;
    MORPH_VK_OK(vkEnumeratePhysicalDevices(inst, &physCount, nullptr));
    if (physCount == 0)
    {
        std::fprintf(stderr, "[morph-gfx] vulkan: no physical devices\n");
        return false;
    }
    std::vector<VkPhysicalDevice> physList(physCount);
    MORPH_VK_OK(vkEnumeratePhysicalDevices(inst, &physCount, physList.data()));
    VkPhysicalDevice phys = physList[0];
    out.vkPhysicalDevice = phys;

    uint32_t queueCount = 0;
    vkGetPhysicalDeviceQueueFamilyProperties(phys, &queueCount, nullptr);
    std::vector<VkQueueFamilyProperties> queues(queueCount);
    vkGetPhysicalDeviceQueueFamilyProperties(phys, &queueCount, queues.data());
    uint32_t qfam = 0;
    bool found = false;
    for (uint32_t i = 0; i < queueCount; i++)
    {
        if (queues[i].queueFlags & VK_QUEUE_GRAPHICS_BIT)
        {
            qfam = i;
            found = true;
            break;
        }
    }
    if (!found)
    {
        std::fprintf(stderr, "[morph-gfx] vulkan: no graphics queue family\n");
        return false;
    }
    out.queueFamily = qfam;

    float prio = 1.0f;
    VkDeviceQueueCreateInfo qci{};
    qci.sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO;
    qci.queueFamilyIndex = qfam;
    qci.queueCount = 1;
    qci.pQueuePriorities = &prio;
    // sokol's Vulkan backend is built on descriptor buffers:
    // VK_EXT_descriptor_buffer (+ push_descriptor it may probe) are
    // required device extensions, not optional.
    static const char *kRequiredDevExts[] = {
        VK_KHR_SWAPCHAIN_EXTENSION_NAME,
        "VK_EXT_descriptor_buffer",
        "VK_KHR_push_descriptor",
        // Core-promoted feature extensions: enabling them (with the
        // feature structs above) is what makes validation accept the
        // feature enablement on all loaders.
        "VK_KHR_buffer_device_address",
        "VK_KHR_synchronization2",
        "VK_KHR_dynamic_rendering",
    };
    {
        uint32_t availCount = 0;
        vkEnumerateDeviceExtensionProperties(phys, nullptr, &availCount, nullptr);
        std::vector<VkExtensionProperties> avail(availCount);
        vkEnumerateDeviceExtensionProperties(phys, nullptr, &availCount, avail.data());
        for (const char *need : kRequiredDevExts)
        {
            bool ok = false;
            for (auto &e : avail)
            {
                if (std::strcmp(e.extensionName, need) == 0)
                {
                    ok = true;
                    break;
                }
            }
            if (!ok)
            {
                std::fprintf(stderr,
                             "[morph-gfx] vulkan: required device extension '%s' "
                             "not available — falling back to Morph OpenGL\n",
                             need);
                return false;
            }
        }
    }
    // sokol's Vulkan backend requires (descriptor buffers,
    // synchronization2, dynamic rendering, buffer device address).
    // Query first: enabling an unsupported feature is UB, so a device
    // missing any of them fails cleanly (Morph OpenGL fallback).
    {
        VkPhysicalDeviceDescriptorBufferFeaturesEXT qDesc{};
        qDesc.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DESCRIPTOR_BUFFER_FEATURES_EXT;
        VkPhysicalDeviceBufferDeviceAddressFeaturesEXT qAddr{};
        qAddr.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_BUFFER_DEVICE_ADDRESS_FEATURES_EXT;
        qDesc.pNext = &qAddr;
        VkPhysicalDeviceSynchronization2FeaturesKHR qSync{};
        qSync.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SYNCHRONIZATION_2_FEATURES_KHR;
        qAddr.pNext = &qSync;
        VkPhysicalDeviceDynamicRenderingFeaturesKHR qDyn{};
        qDyn.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DYNAMIC_RENDERING_FEATURES_KHR;
        qSync.pNext = &qDyn;
        VkPhysicalDeviceFeatures2 f2{};
        f2.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2;
        f2.pNext = &qDesc;
        vkGetPhysicalDeviceFeatures2(phys, &f2);
        const char *missing = nullptr;
        if (!qDesc.descriptorBuffer) missing = "descriptorBuffer";
        else if (!qAddr.bufferDeviceAddress) missing = "bufferDeviceAddress";
        else if (!qSync.synchronization2) missing = "synchronization2";
        else if (!qDyn.dynamicRendering) missing = "dynamicRendering";
        if (missing)
        {
            std::fprintf(stderr,
                         "[morph-gfx] vulkan: device lacks required feature '%s' — "
                         "falling back to Morph OpenGL\n",
                         missing);
            return false;
        }
    }
    VkPhysicalDeviceFeatures feats{};
    VkPhysicalDeviceDescriptorBufferFeaturesEXT descBufFeats{};
    descBufFeats.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DESCRIPTOR_BUFFER_FEATURES_EXT;
    descBufFeats.descriptorBuffer = VK_TRUE;
    VkPhysicalDeviceBufferDeviceAddressFeaturesEXT bufAddrFeats{};
    bufAddrFeats.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_BUFFER_DEVICE_ADDRESS_FEATURES_EXT;
    bufAddrFeats.bufferDeviceAddress = VK_TRUE;
    VkPhysicalDeviceSynchronization2FeaturesKHR syncFeats{};
    syncFeats.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SYNCHRONIZATION_2_FEATURES_KHR;
    syncFeats.synchronization2 = VK_TRUE;
    VkPhysicalDeviceDynamicRenderingFeaturesKHR dynFeats{};
    dynFeats.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DYNAMIC_RENDERING_FEATURES_KHR;
    dynFeats.dynamicRendering = VK_TRUE;
    descBufFeats.pNext = &bufAddrFeats;
    bufAddrFeats.pNext = &syncFeats;
    syncFeats.pNext = &dynFeats;
    VkDeviceCreateInfo dci{};
    dci.sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO;
    dci.queueCreateInfoCount = 1;
    dci.pQueueCreateInfos = &qci;
    dci.enabledExtensionCount = (uint32_t)(sizeof(kRequiredDevExts) / sizeof(kRequiredDevExts[0]));
    dci.ppEnabledExtensionNames = kRequiredDevExts;
    dci.pEnabledFeatures = &feats;
    dci.pNext = &descBufFeats;
    VkDevice dev = VK_NULL_HANDLE;
    MORPH_VK_OK(vkCreateDevice(phys, &dci, nullptr, &dev));
    out.vkDevice = dev;
    vkGetDeviceQueue(dev, qfam, 0, (VkQueue *)&out.vkQueue);
    if (!out.vkQueue)
    {
        std::fprintf(stderr, "[morph-gfx] vulkan: no queue\n");
        return false;
    }

    const VkFormat probedFmt = probeSurfaceFormat(inst, phys, win);
    out.colorFormat = probedFmt;
    sg_environment env{};
    env.defaults.color_format =
        probedFmt == VK_FORMAT_B8G8R8A8_UNORM ? SG_PIXELFORMAT_BGRA8
                                              : SG_PIXELFORMAT_RGBA8;
    env.defaults.depth_format = SG_PIXELFORMAT_DEPTH_STENCIL;
    env.defaults.sample_count = 1;
    env.vulkan.instance = inst;
    env.vulkan.physical_device = phys;
    env.vulkan.device = dev;
    env.vulkan.queue = out.vkQueue;
    env.vulkan.queue_family_index = qfam;
    desc.environment = env;
    std::fprintf(stderr, "[morph-gfx] vulkan environment created\n");
    return true;
}

void fillEnvironment(const NativeDevice &dev, sg_environment &env)
{
    env.vulkan.instance = dev.vkInstance;
    env.vulkan.physical_device = dev.vkPhysicalDevice;
    env.vulkan.device = dev.vkDevice;
    env.vulkan.queue = dev.vkQueue;
    env.vulkan.queue_family_index = dev.queueFamily;
}

bool makeNativeSurface(GLFWwindow *win, const NativeDevice &dev, int w, int h,
                       NativeSurface &out)
{
    if (!win || w <= 0 || h <= 0)
        return false;
    VkInstance inst = (VkInstance)dev.vkInstance;
    VkPhysicalDevice phys = (VkPhysicalDevice)dev.vkPhysicalDevice;
    VkDevice device = (VkDevice)dev.vkDevice;
    VkSurfaceKHR surface = VK_NULL_HANDLE;
#if defined(__linux__)
#ifndef MORPH_GLFW_X11_ONLY
    if (glfwGetPlatform() == GLFW_PLATFORM_WAYLAND)
    {
        VkWaylandSurfaceCreateInfoKHR sci{};
        sci.sType = VK_STRUCTURE_TYPE_WAYLAND_SURFACE_CREATE_INFO_KHR;
        sci.display = glfwGetWaylandDisplay();
        sci.surface = glfwGetWaylandWindow(win);
        MORPH_VK_OK(vkCreateWaylandSurfaceKHR(inst, &sci, nullptr, &surface));
    }
    else
#endif
    {
        VkXlibSurfaceCreateInfoKHR sci{};
        sci.sType = VK_STRUCTURE_TYPE_XLIB_SURFACE_CREATE_INFO_KHR;
        sci.dpy = glfwGetX11Display();
        sci.window = glfwGetX11Window(win);
        MORPH_VK_OK(vkCreateXlibSurfaceKHR(inst, &sci, nullptr, &surface));
    }
#elif defined(_WIN32)
    {
        VkWin32SurfaceCreateInfoKHR sci{};
        sci.sType = VK_STRUCTURE_TYPE_WIN32_SURFACE_CREATE_INFO_KHR;
        sci.hinstance = GetModuleHandleA(nullptr);
        sci.hwnd = glfwGetWin32Window(win);
        MORPH_VK_OK(vkCreateWin32SurfaceKHR(inst, &sci, nullptr, &surface));
    }
#endif
    if (surface == VK_NULL_HANDLE)
        return false;
    out.vkSurface = surface;

    // Surface caps/format/present mode.
    VkSurfaceCapabilitiesKHR caps{};
    MORPH_VK_OK(vkGetPhysicalDeviceSurfaceCapabilitiesKHR(phys, surface, &caps));
    uint32_t fmtCount = 0;
    MORPH_VK_OK(vkGetPhysicalDeviceSurfaceFormatsKHR(phys, surface, &fmtCount, nullptr));
    std::vector<VkSurfaceFormatKHR> fmts(fmtCount);
    MORPH_VK_OK(vkGetPhysicalDeviceSurfaceFormatsKHR(phys, surface, &fmtCount, fmts.data()));
    // The swapchain format MUST match sokol's environment default
    // (probed at environment creation): pipelines are built for that
    // format, and a mismatch makes every draw invalid (blank window).
    VkFormat colorFmt = (VkFormat)dev.colorFormat;
    bool offered = false;
    for (auto &f : fmts)
    {
        if (f.format == colorFmt)
        {
            offered = true;
            break;
        }
    }
    if (!offered)
    {
        std::fprintf(stderr,
                     "[morph-gfx] vulkan: surface lacks the probed color format %u — "
                     "falling back to Morph OpenGL\n",
                     (unsigned)colorFmt);
        return false;
    }
    uint32_t width = (uint32_t)w, height = (uint32_t)h;
    if (width < caps.minImageExtent.width)
        width = caps.minImageExtent.width;
    if (width > caps.maxImageExtent.width)
        width = caps.maxImageExtent.width;
    if (height < caps.minImageExtent.height)
        height = caps.minImageExtent.height;
    if (height > caps.maxImageExtent.height)
        height = caps.maxImageExtent.height;

    VkSwapchainCreateInfoKHR sci{};
    sci.sType = VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR;
    sci.surface = surface;
    sci.minImageCount = caps.minImageCount;
    sci.imageFormat = colorFmt;
    sci.imageColorSpace = VK_COLOR_SPACE_SRGB_NONLINEAR_KHR;
    sci.imageExtent = {width, height};
    sci.imageArrayLayers = 1;
    sci.imageUsage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT;
    sci.imageSharingMode = VK_SHARING_MODE_EXCLUSIVE;
    sci.preTransform = caps.currentTransform;
    sci.compositeAlpha = VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR;
    sci.presentMode = VK_PRESENT_MODE_FIFO_KHR;
    sci.clipped = VK_TRUE;
    VkSwapchainKHR swap = VK_NULL_HANDLE;
    MORPH_VK_OK(vkCreateSwapchainKHR(device, &sci, nullptr, &swap));
    out.vkSwapchain = swap;

    uint32_t imgCount = 0;
    MORPH_VK_OK(vkGetSwapchainImagesKHR(device, swap, &imgCount, nullptr));
    if (imgCount == 0 || imgCount > 4)
    {
        std::fprintf(stderr, "[morph-gfx] vulkan: unsupported swapchain image count %u\n",
                     imgCount);
        return false;
    }
    std::vector<VkImage> images(imgCount);
    MORPH_VK_OK(vkGetSwapchainImagesKHR(device, swap, &imgCount, images.data()));
    out.vkImageCount = imgCount;
    for (uint32_t i = 0; i < imgCount; i++)
    {
        out.vkColorImages[i] = images[i];
        VkImageViewCreateInfo vi{};
        vi.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO;
        vi.image = images[i];
        vi.viewType = VK_IMAGE_VIEW_TYPE_2D;
        vi.format = colorFmt;
        vi.subresourceRange.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
        vi.subresourceRange.levelCount = 1;
        vi.subresourceRange.layerCount = 1;
        VkImageView view = VK_NULL_HANDLE;
        MORPH_VK_OK(vkCreateImageView(device, &vi, nullptr, &view));
        out.vkColorViews[i] = view;
    }

    VkImage depthImg = VK_NULL_HANDLE;
    VkDeviceMemory depthMem = VK_NULL_HANDLE;
    VkImageView depthView = VK_NULL_HANDLE;
    if (!createImage(device, phys, width, height, VK_FORMAT_D32_SFLOAT_S8_UINT,
                     VK_IMAGE_USAGE_DEPTH_STENCIL_ATTACHMENT_BIT,
                     VK_IMAGE_ASPECT_DEPTH_BIT | VK_IMAGE_ASPECT_STENCIL_BIT,
                     &depthImg, &depthMem, &depthView))
    {
        if (!createImage(device, phys, width, height, VK_FORMAT_D32_SFLOAT,
                         VK_IMAGE_USAGE_DEPTH_STENCIL_ATTACHMENT_BIT,
                         VK_IMAGE_ASPECT_DEPTH_BIT, &depthImg, &depthMem,
                         &depthView))
        {
            std::fprintf(stderr, "[morph-gfx] vulkan: depth image failed\n");
            return false;
        }
    }
    out.vkDepthImage = depthImg;
    out.vkDepthMem = depthMem;
    out.vkDepthView = depthView;

    VkSemaphoreCreateInfo sem{};
    sem.sType = VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO;
    for (uint32_t i = 0; i < imgCount; i++)
    {
        MORPH_VK_OK(vkCreateSemaphore(device, &sem, nullptr,
                                      (VkSemaphore *)&out.vkRenderSems[i]));
        MORPH_VK_OK(vkCreateSemaphore(device, &sem, nullptr,
                                      (VkSemaphore *)&out.vkPresentSems[i]));
    }

    out.swapchain.invalid = false;
    out.swapchain.width = (int)width;
    out.swapchain.height = (int)height;
    out.swapchain.sample_count = 1;
    out.swapchain.color_format =
        colorFmt == VK_FORMAT_B8G8R8A8_UNORM ? SG_PIXELFORMAT_BGRA8
                                             : SG_PIXELFORMAT_RGBA8;
    out.swapchain.depth_format = SG_PIXELFORMAT_DEPTH_STENCIL;
    out.swapchain.vulkan.render_image = out.vkColorImages[0];
    out.swapchain.vulkan.render_view = out.vkColorViews[0];
    out.swapchain.vulkan.depth_stencil_image = out.vkDepthImage;
    out.swapchain.vulkan.depth_stencil_view = out.vkDepthView;
    out.swapchain.vulkan.render_finished_semaphore = out.vkRenderSems[0];
    out.swapchain.vulkan.present_complete_semaphore = out.vkPresentSems[0];
    out.width = (int)width;
    out.height = (int)height;
    out.valid = true;
    return true;
}

void destroyNativeSurface(const NativeDevice &dev, NativeSurface &surf)
{
    VkDevice device = (VkDevice)dev.vkDevice;
    if (!device)
        return;
    for (uint32_t i = 0; i < surf.vkImageCount; i++)
    {
        if (surf.vkRenderSems[i])
            vkDestroySemaphore(device, (VkSemaphore)surf.vkRenderSems[i], nullptr);
        if (surf.vkPresentSems[i])
            vkDestroySemaphore(device, (VkSemaphore)surf.vkPresentSems[i], nullptr);
    }
    destroyVkImage(device, (VkImage *)&surf.vkDepthImage,
                   (VkDeviceMemory *)&surf.vkDepthMem,
                   (VkImageView *)&surf.vkDepthView);
    for (uint32_t i = 0; i < surf.vkImageCount; i++)
    {
        if (surf.vkColorViews[i])
            vkDestroyImageView(device, (VkImageView)surf.vkColorViews[i], nullptr);
    }
    if (surf.vkSwapchain)
        vkDestroySwapchainKHR(device, (VkSwapchainKHR)surf.vkSwapchain, nullptr);
    if (surf.vkSurface)
        vkDestroySurfaceKHR((VkInstance)dev.vkInstance,
                            (VkSurfaceKHR)surf.vkSurface, nullptr);
    surf = NativeSurface{};
}

bool acquireNextImage(const NativeDevice &dev, NativeSurface &surf)
{
    VkDevice device = (VkDevice)dev.vkDevice;
    uint32_t idx = 0;
    // Semaphore direction (sokol's contract): acquire signals
    // present_complete_semaphore; sokol's submit waits it and signals
    // render_finished_semaphore; present waits that. (Swapping them
    // deadlocks: the submit waits forever on a never-signaled sem.)
    VkResult r = vkAcquireNextImageKHR(device, (VkSwapchainKHR)surf.vkSwapchain,
                                       100000000ull /*100ms*/,
                                       (VkSemaphore)surf.vkPresentSems[0],
                                       VK_NULL_HANDLE, &idx);
    if (r == VK_NOT_READY || r == VK_TIMEOUT)
        return false; // caller skips frame; next present retries
    if (r == VK_ERROR_OUT_OF_DATE_KHR || r == VK_SUBOPTIMAL_KHR)
        return false;
    if (r != VK_SUCCESS)
    {
        std::fprintf(stderr, "[morph-gfx] vulkan: acquire failed (%d)\n", (int)r);
        return false;
    }
    surf.vkImageIndex = idx;
    surf.vkAcquired = true;
    // Point sokol at the acquired image/view for this frame. Sokol
    // waits present_complete (signaled by acquire above) and signals
    // render_finished (waited by presentNativeSurface).
    surf.swapchain.vulkan.render_image = surf.vkColorImages[idx];
    surf.swapchain.vulkan.render_view = surf.vkColorViews[idx];
    surf.swapchain.vulkan.render_finished_semaphore = surf.vkRenderSems[0];
    surf.swapchain.vulkan.present_complete_semaphore = surf.vkPresentSems[0];
    return true;
}

void presentNativeSurface(const NativeDevice &dev, NativeSurface &surf)
{
    if (!surf.vkAcquired)
        return;
    VkDevice device = (VkDevice)dev.vkDevice;
    VkSwapchainKHR swap = (VkSwapchainKHR)surf.vkSwapchain;
    // Present waits the semaphore sokol's submit signals
    // (render_finished_semaphore in sokol's naming).
    VkSemaphore waitSem = (VkSemaphore)surf.vkRenderSems[0];
    VkPresentInfoKHR pi{};
    pi.sType = VK_STRUCTURE_TYPE_PRESENT_INFO_KHR;
    pi.waitSemaphoreCount = 1;
    pi.pWaitSemaphores = &waitSem;
    pi.swapchainCount = 1;
    pi.pSwapchains = &swap;
    pi.pImageIndices = &surf.vkImageIndex;
    VkResult r = vkQueuePresentKHR((VkQueue)dev.vkQueue, &pi);
    if (r != VK_SUCCESS && r != VK_SUBOPTIMAL_KHR && r != VK_ERROR_OUT_OF_DATE_KHR)
        std::fprintf(stderr, "[morph-gfx] vulkan: present failed (%d)\n", (int)r);
    surf.vkAcquired = false;
}

void destroyNativeEnvironment(NativeDevice &dev)
{
    if (dev.vkDevice)
        vkDestroyDevice((VkDevice)dev.vkDevice, nullptr);
    if (dev.vkInstance)
        vkDestroyInstance((VkInstance)dev.vkInstance, nullptr);
    dev = NativeDevice{};
}

} // namespace morph::gfx

#undef MORPH_VK_OK
#endif // MORPH_GFX_SOKOL && SOKOL_VULKAN
