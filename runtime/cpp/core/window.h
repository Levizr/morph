#pragma once
#include <cstdlib>
#include <functional>
#include <atomic>
#include <condition_variable>
#include <mutex>
#include <thread>
#include "vendor/glad/glad.h"
#include <GLFW/glfw3.h>
#include <string>
#include "node.h"
#include "../render/gl_renderer.h"
#include "event.h"
#include "compositor.h"
#include "../renderers/renderer.h"
#include "render_frame.h"
#if defined(MORPH_GFX_SOKOL) && defined(MORPH_GFX_SOKOL_FIRST)
// Sokol-present builds only (chain head is a sokol backend): the window
// presents through SokolRenderer — on the shared GLFW GL context for
// GLCORE, or through a native swapchain surface (GLFW_NO_API windows)
// for Metal/D3D11/Vulkan. Every other build — including sokol
// compiled-but-not-first — keeps the Morph GLRenderer path exactly as
// before.
#include "gfx/sokol_renderer.h"
#include "gfx/native_surface.h"
#define MORPH_SOKOL_PRESENT 1
#endif

// Forward-declared (used only as an optional pointer in render signatures).
// Full definition lives in renderers/forge/damage.h.
struct DamageSet;

// One-shot sub-rect framebuffer capture (agent bridge): completed by
// MorphWindow::serviceCapture() on the presenting thread at the next
// present. rgba is tightly packed RGBA8, top-down rows, alpha forced
// opaque (window framebuffers rarely carry meaningful alpha).
struct CaptureResult
{
    std::mutex m;
    std::condition_variable cv;
    bool done = false;
    bool ok = false;
    int x = 0, y = 0, w = 0, h = 0; // actual rect (framebuffer px, top-origin)
    int fbW = 0, fbH = 0;
    std::vector<unsigned char> rgba;
};

// MORPH_PERF=1: committers log per-phase timings + DirtyStats per commit.
inline bool morphPerfEnabled()
{
    static int s_enabled = -1;
    if (s_enabled < 0)
        s_enabled = std::getenv("MORPH_PERF") != nullptr ? 1 : 0;
    return s_enabled != 0;
}

// Optional hook for dev tools to observe which nodes are repainted each frame.
// Left null in production builds — zero cost. Dev runtime sets it at startup.
using RepaintHookFn = void (*)(MorphNode *);
extern RepaintHookFn g_repaintHook;

class MorphWindow
{
    std::string m_title;
    int m_width, m_height;
    bool m_visible;
    // Fullscreen state owned by `setFullScreen` (GLFW has no getter
    // for it); the saved rect is where the window returns on exit.
    bool m_fullScreen = false;
    int m_savedX = 0, m_savedY = 0, m_savedW = 0, m_savedH = 0;
    bool m_vsync = true;
    GLFWwindow *m_handle = nullptr;
    MorphNode *m_root = nullptr;
    GLRenderer m_renderer; // fallback renderer (single-threaded path)
#ifdef MORPH_SOKOL_PRESENT
    morph::gfx::SokolRenderer m_sokolRenderer;
    bool m_sokolTried = false;
    bool m_sokolReady = false;
    // Sokol present (flash-style full redraw), executed on the
    // render-thread presenter (job kind 3) like flash. initSokolPresent()
    // runs once on the main thread before the presenter starts;
    // presentSokolFrame() runs on the presenter. GLCORE shares the GL
    // context; native backends present through m_sokolSurface.
    // Defined under MORPH_SOKOL_PRESENT.
    void initSokolPresent();
    void presentSokolFrame(RenderFrame *frame, int w, int h, const float clear[4]);
    morph::gfx::NativeSurface m_sokolSurface;
    bool m_sokolSurfaceLive = false;
    void ensureSokolSurface(int w, int h); // main thread (ctor/resize)
#endif
    Compositor *m_compositor = nullptr;

    // Render-thread presenter (flash mode): a dedicated thread owns
    // the GL context and executes present jobs (interpolation wait +
    // frame walk + flush + swap) while the main thread commits the
    // next frame. The context is current on exactly one thread at a
    // time: the presenter makes it current per job and releases to
    // nullptr after; main-thread GL fallbacks (forge present, dev
    // overlay, legacy render()) drain the presenter and re-acquire
    // explicitly. Started lazily on the first threaded flashPresent.
    std::thread m_presenter;
    std::atomic<bool> m_presenterStarted{false};
    std::mutex m_presentMutex;
    std::condition_variable m_presentCv;      // main -> presenter: job/stop
    std::condition_variable m_presentDoneCv;  // presenter -> main: job done
    bool m_presentRequested = false;  // guarded by m_presentMutex
    bool m_presentStop = false;
    // Suspension gate: while true the presenter parks between jobs
    // and never touches the GL context. acquireMainGlContext() sets
    // it before draining so a synchronous main-thread present can
    // never race a starting job for context ownership (the race
    // behind X_GLXMakeCurrent BadAccess crashes: makeCurrent from
    // two threads while the other still holds the context).
    bool m_presentSuspended = false;
    int m_presentKind = 0; // 0 = flash frame, 1 = blank (rootless), 2 = forge frame
    bool m_presentBusy = false;
    RenderFrame *m_presentingFrame = nullptr;
    RenderFrame *m_presentedFrame = nullptr;
    uint64_t m_presentedGen = 0;
    int m_presentW = 0, m_presentH = 0;
    float m_presentClear[4] = {1.0f, 1.0f, 1.0f, 1.0f};

    void ensurePresenterStarted();
    void postPresentJob(int kind);
    void stopPresenter();
    void drainPresenter();
    void presenterLoop();
    bool flashThreadingEligible();
    bool forgeThreadingEligible();
    // True when this window should run the forge renderer right now:
    // dev-switch mode, or compile-time forge builds.
    bool forgeModeActive() const
    {
#ifdef MORPH_FEATURE_DEV_RENDERER_SWITCH
        return activeRenderMode() == RenderMode::Forge;
#elif defined(MORPH_RENDERER_FORGE)
        return true;
#else
        return false;
#endif
    }
    void presentFlashFrame(RenderFrame *frame,
                           const std::function<void(GLRenderer &, DirtyStats &)> &overlayFn,
                           int w, int h, const float clear[4]);
    void presentBlankFlash(int w, int h);
#ifdef MORPH_FEATURE_CURSOR
    GLFWcursor *m_handCursor = nullptr;
    GLFWcursor *m_textCursor = nullptr;
#endif

    static void ortho(float *m, float l, float r, float b, float t, float n, float f)
    {
        m[0] = 2.0f / (r - l);
        m[4] = 0.0f;
        m[8] = 0.0f;
        m[12] = -(r + l) / (r - l);
        m[1] = 0.0f;
        m[5] = 2.0f / (t - b);
        m[9] = 0.0f;
        m[13] = -(t + b) / (t - b);
        m[2] = 0.0f;
        m[6] = 0.0f;
        m[10] = -2.0f / (f - n);
        m[14] = -(f + n) / (f - n);
        m[3] = 0.0f;
        m[7] = 0.0f;
        m[11] = 0.0f;
        m[15] = 1.0f;
    }

public:
    // Static GLFW callbacks are public so the dev runtime can chain them
    // after intercepting its own DevTools input.
    static void mouseButtonCb(GLFWwindow *win, int btn, int act, int mods);
    static void KeyCb(GLFWwindow* win, int key, int scancode, int action, int mods);
    static void CharCb(GLFWwindow* win, unsigned int codepoint);
    static void cursorPosCb(GLFWwindow *win, double mx, double my);
    static void windowSizeCb(GLFWwindow *win, int width, int height);
    static void windowRefreshCb(GLFWwindow *win);
    static void windowPosCb(GLFWwindow *win, int x, int y);
    static void scrollCb(GLFWwindow *win, double dx, double dy);
    static void windowFocusCb(GLFWwindow *win, int focused);

    // Synthetic input injection (agent bridge): the GLFW callbacks above
    // are thin wrappers over these, so injected events take the identical
    // hit-test + dispatch path as real pointer/key input.
    void injectMouseButton(int button, int action, int mods, float x, float y);
    void injectMouseMove(float x, float y);
    void injectScroll(float x, float y, float dx, float dy, int mods);
    void injectKey(int key, int scancode, int action, int mods, float x, float y);
    void injectChar(unsigned int codepoint);

public:
    MorphWindow(const std::string &title, int width, int height, bool visible = true);
    ~MorphWindow();
    void addChild(MorphNode *node)
    {
        m_root = node;
        // A root arriving after first paint (open-before-mount, navigate)
        // must schedule a frame — otherwise the window stays blank.
        m_pendingRender = true;
    }
    // Detach + delete the root tree (navigate-away, unmount). The window
    // (chrome, GL context, WID) survives — only the page dies.
    void clearRoot()
    {
        delete m_root;
        m_root = nullptr;
        m_pendingRender = true;
    }
    // Detach the root tree WITHOUT deleting (page cache) — ownership
    // moves to the caller (held in a unique_ptr, reattached or destroyed
    // on eviction). The emptied window schedules a frame so it repaints.
    MorphNode* takeRoot()
    {
        MorphNode* detached = m_root;
        m_root = nullptr;
        m_pendingRender = true;
        return detached;
    }
    void update(float dt)
    {
        if (m_root)
            m_root->update(dt);
    }
    static void clearHoverState();
    static void clearActiveState();
    void setTitle(const std::string &title);
    void show();
    void hide();
    void maximize();
    void unmaximize();
    void minimize();
    void restore();
    void focus();
    void setFullScreen(bool fullScreen);
    bool isMaximized() const;
    bool isMinimized() const;
    bool isFocused() const;
    bool isFullScreen() const { return m_fullScreen; }
    // Show/hide flag only (Electron `isVisible` basis): unlike
    // `isVisible()` this does not require a live GLFW handle, so it
    // also reads correctly for registered headless windows.
    bool visibleFlag() const { return m_visible; }
    const std::string &title() const { return m_title; }
    void setSize(int width, int height);
    void setPosition(int x, int y);
    void position(int& x, int& y) const;
    void setFloating(bool floating);
    void setConstraints(int minWidth, int minHeight, int maxWidth, int maxHeight);
    int width() const { return m_width; }
    int height() const { return m_height; }
    GLFWwindow *handle() const { return m_handle; }
    bool shouldClose() const { return m_handle && glfwWindowShouldClose(m_handle); }
    void clearShouldClose()
    {
        if (m_handle)
            glfwSetWindowShouldClose(m_handle, 0);
    }
    bool isVisible() const { return m_visible && m_handle && !glfwWindowShouldClose(m_handle); }

    // Force a full layout + paint on the next pump. Used when pixels may
    // have been discarded or covered by another window (see close/hide
    // paths and the GLFW refresh callback).
    void requestRepaint() {
        m_pendingRender = true;
        if (m_root) m_root->markDirty(SubtreeDirty);
    }

    // Docked devtools: the panel occupies the right side (or bottom edge) of
    // the window and the app's layout is constrained to the remaining content
    // area, so the panel never covers app elements (browser-style docking).
    void setDevtoolsWidth(float w) {
        m_devtoolsWidth = w < 0.0f ? 0.0f : w;
        m_pendingRender = true;
        if (m_root) m_root->markDirty(SubtreeDirty);
    }
    void setDevtoolsHeight(float h) {
        m_devtoolsHeight = h < 0.0f ? 0.0f : h;
        m_pendingRender = true;
        if (m_root) m_root->markDirty(SubtreeDirty);
    }
    float devtoolsWidth() const { return m_devtoolsWidth; }
    float devtoolsHeight() const { return m_devtoolsHeight; }
    // App content area (window minus the devtools strip). Clamped so the app
    // never collapses to zero even if the user drags the panel very wide/tall.
    float contentWidth() const {
        float cw = (float)m_width - m_devtoolsWidth;
        return cw < 120.0f ? 120.0f : cw;
    }
    float contentHeight() const {
        float ch = (float)m_height - m_devtoolsHeight;
        return ch < 120.0f ? 120.0f : ch;
    }

    // Single-threaded render (legacy / fallback)
    void render(std::function<void(GLRenderer &, DirtyStats &)> overlayFn = {});

    // New: commit a frame for the compositor thread
    void commitFrame();

    // Render the latest interpolated frame (main thread, GL context current)
    void renderFrame(std::function<void(GLRenderer &, DirtyStats &)> overlayFn = {});

    // Background color for glClear: the body node's bgColor in every render
    // mode (flash/forge/dev), falling back to white when nothing is visible.
    // out receives {r,g,b,a} in 0..1.
    void bodyClearColor(float out[4]) const;

    // Draw the flat node tree into the renderer's current target (used by the
    // forge retained-FBO present path). GL context must be current; callers
    // bind the target framebuffer beforehand.
    // damageClip (optional): when set, nodes whose drawn rect does not touch
    // the damage are skipped — their pixels are already correct in the retained
    // surface. Clipping nodes never skip (their clip reveals descendants).
    void drawFrameNodes(const DamageSet *damageClip = nullptr);
    // Same, but skips one subtree (background restore behind a moved
    // layer: everything repaints except the leaf, which is blitted).
    void drawFrameNodesExcluding(int skipIdx, const DamageSet *damageClip = nullptr);
    // Capture one leaf's raster into a caller-owned FBO (mover-layer
    // promotion). The caller sizes the FBO 1px larger than the leaf box
    // on every side; the raster lands at (1,1) so no rect edge touches
    // the FBO boundary (edge derivatives match a fresh raster exactly).
    // Captures raw (no blending) and flushes. Returns false for
    // non-capturable nodes (text, children). Caller binds the main
    // target afterwards.
    bool captureNodeLayer(int nodeIdx, unsigned int fbo, int w, int h);
#ifdef MORPH_SOKOL_PRESENT
    // Forge-on-sokol raster: walk the current frame into the window's
    // SokolRenderer (presenter thread). damageClip culls nodes whose
    // drawn rect does not touch the damage (same contract as
    // drawFrameNodes); skipIdx excludes one subtree (-1 = none).
    void drawFrameNodesSokol(const DamageSet *damageClip = nullptr, int skipIdx = -1);
#endif

    // Start/stop compositor thread
    void startCompositor(bool vsync = true);
    void stopCompositor();

    // Render-thread presenter introspection/control (flash mode).
    // presenterActive(): the dedicated present thread exists; main
    // thread must then stay GL-free outside the acquire/release pair.
    bool presenterActive() const { return m_presenterStarted.load(std::memory_order_acquire); }
    // Suspend the presenter (no new jobs start), drain any in-flight
    // present, then make this window's context current on the calling
    // (main) thread. No-op when no presenter. Pair with
    // releaseMainGlContext().
    void acquireMainGlContext();
    // Suspend + drain this window's presenter without taking the
    // context (used by the pump before binding ANOTHER window's
    // context on main, so a cross-window makeCurrent can never steal
    // a context the presenter is using). Pair with resumePresenter().
    void suspendPresenter();
    void resumePresenter();
    // Release the context to nullptr (presenter re-acquires per job,
    // so it never steals a context from main). No-op without presenter.
    void releaseMainGlContext();
    // Backpressure for the double-buffered frame channel: block until
    // the presenter is no longer reading `target` (the back buffer a
    // commit is about to overwrite), or is idle.
    void waitFrameBufferFree(RenderFrame *target);

    // Dirty rendering accessors (for devtools)
    DirtyStats &dirtyStats() { return m_dirtyStats; }
    GLRenderer &renderer() { return m_renderer; }
#ifdef MORPH_SOKOL_PRESENT
    morph::gfx::SokolRenderer &sokolRenderer() { return m_sokolRenderer; }
    bool sokolPresentReady() const { return m_sokolReady; }
    morph::gfx::NativeSurface &sokolSurface() { return m_sokolSurface; }
    bool sokolSurfaceLive() const { return m_sokolSurfaceLive; }
#endif
    // Per-window compositor frame channel (double-buffered frames plus
    // the pending/interpolated handshake). One channel per window is
    // what lets two windows render without sharing a frame.
    FrameChannel &frameChannel() { return m_frameChannel; }
    bool hasRoot() const { return m_root != nullptr; }
    MorphNode* root() const { return m_root; }

private:
    void renderNode(Renderer &r, const RenderFrame *frame, int nodeIdx,
                    const DamageSet *damageClip = nullptr,
                    float scrollOffset = 0.0f,
                    int skipIdx = -1,
                    float scrollOffsetX = 0.0f);
    static void drawOpsForNode(Renderer &r, const RenderFrame *frame, int nodeIdx,
                               float ox, float oy);
    static void drawScrollbar(Renderer &r, const FlatRenderNode &node,
                              float sx, float sy, float sw, float sh);

    DirtyStats m_dirtyStats;
    FrameChannel m_frameChannel;
    bool m_prevHadDirty = true;
    bool m_pendingRender = true;
    float m_devtoolsWidth = 0.0f;
    float m_devtoolsHeight = 0.0f;
    std::string m_shotPath;
    int m_shotFrames = 1;
    int m_shotTaken = 0;
    bool m_shotDone = false;
    std::mutex m_captureMutex;
    std::shared_ptr<CaptureResult> m_pendingCapture;
    int m_captureX = 0, m_captureY = 0, m_captureW = 0, m_captureH = 0;

public:
    bool hasPendingRender() const
    {
        if (m_pendingRender)
            return true;
        if (m_root && !m_root->isFullyClean())
            return true;
        return false;
    }
    void clearPendingRender() { m_pendingRender = false; }
    void notifyPendingRender() { m_pendingRender = true; }

    // True while the tree has time-driven work even if the last commit left
    // every dirty flag clean (running transitions/animations, smooth scroll).
    bool isAnimating() const { return m_root && m_root->isAnimating(); }
    // Seconds until the tree next needs update() for sparse work, or -1.
    double nextUpdateDelay() const { return m_root ? m_root->nextUpdateDelay() : -1.0; }

    // Test hook: when MORPH_SCREENSHOT is set, saves the Nth presented
    // frame (MORPH_SCREENSHOT_FRAMES, default 1) to that path as binary
    // PPM and keeps running. Captures only this window's backbuffer —
    // never the desktop. Empty path (normal runs) costs one branch.
    void maybeScreenshot();

    // Agent capture: queue a one-shot sub-rect readback (framebuffer px,
    // top-origin rect, clamped at service time) completed pre-swap at
    // the next present on the presenting thread. One pending capture
    // per window; a new request replaces an unserviced one.
    void requestCapture(int x, int y, int w, int h,
                        const std::shared_ptr<CaptureResult>& out);
    void serviceCapture();
};

// Shared dirty-tree helpers used by both the fallback single-threaded path
// (window.cpp) and the flash renderer. Non-static so renderers can call them.
int countNodes(MorphNode *n);
void recordPaintTree(MorphNode *n, Renderer &r, DirtyStats &stats);
void syncPaintDirtyTree(MorphNode *n);

// ── Clipboard (GLFW-backed, cross-platform) ─────────────────────
// Declared in clipboard.h, implemented in window.cpp.
#include "clipboard.h"
