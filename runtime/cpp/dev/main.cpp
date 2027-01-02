#include <cstdio>
#include <cstring>
#include <cstdlib>
#include <csignal>
#include <chrono>
#include <algorithm>
#include <memory>
#include <filesystem>
#include <thread>
#include <string>
#include <functional>

#ifdef _WIN32
#include <windows.h>
#else
#include <unistd.h>
#include <dlfcn.h>
#endif

#include "vendor/glad/glad.h"
#include <GLFW/glfw3.h>

#include "../core/window.h"
#include "../core/window_manager.h"
#include "../core/animation_frame.h"
#include "../renderers/forge/forge.h"
#include "../core/node.h"
#include "../core/renderer.h"
#include "../core/wake.h"
#include "../render/gl_renderer.h"
#include "../reactivity/signal.h"
#include "../reactivity/task.h"
#include "../reactivity/microtask.h"

#include "dev_socket.h"
#include "ir_deserializer.h"
#include "inspector.h"
#include "signal_store.h"
#include "node_registry.h"
#include "dev_log.h"

static volatile bool g_running = true;
static void signalHandler(int) { g_running = false; }

// Nap the main loop without entering GLFW's Wayland wait path. On
// Wayland, glfwWaitEventsTimeout() dispatches libdecor's queue from
// inside its own dispatch, which aborts in
// wl_display_dispatch_queue_pending (system GLFW 3.4 + libdecor-gtk)
// seconds after startup, as soon as a configure event lands during an
// idle wait — the window "closes" itself with SIGABRT. The loop polls
// events and the dev socket at the top of every turn, so a plain sleep
// is sufficient; worker wake-ups via glfwPostEmptyEvent are delayed by
// at most the nap length.
static void napLoop(double seconds) {
    if (glfwGetPlatform() == GLFW_PLATFORM_WAYLAND) {
        if (seconds < 0) seconds = 0.05;
        std::this_thread::sleep_for(std::chrono::duration<double>(seconds));
        return;
    }
    if (seconds < 0)
        glfwWaitEvents();
    else
        glfwWaitEventsTimeout(seconds);
}

// ── Logic library loading (dlopen on POSIX, LoadLibrary on Windows) ──
static void* g_logic_handle = nullptr;
static std::string g_logic_path;

static bool fileExists(const char* path) {
    FILE* f = fopen(path, "rb");
    if (f) {
        fclose(f);
        return true;
    }
    return false;
}

static void* libraryLoad(const char* path) {
#ifdef _WIN32
    return (void*)LoadLibraryA(path);
#else
    return dlopen(path, RTLD_NOW);
#endif
}

static void* librarySym(void* handle, const char* name) {
#ifdef _WIN32
    return (void*)GetProcAddress((HMODULE)handle, name);
#else
    return dlsym(handle, name);
#endif
}

static const char* libraryError() {
#ifdef _WIN32
    return "LoadLibrary failed";
#else
    return dlerror();
#endif
}

static void close_logic() {
    if (g_logic_handle) {
        void (*cleanup)() = (void (*)())librarySym(g_logic_handle, "morph_logic_cleanup");
        if (cleanup) cleanup();
        // Callbacks registered by the outgoing library point into code that
        // is about to be unmapped. Drop them while the library is still
        // loaded. (Production keeps one library for life, so it never needs
        // this.)
        morph::reset_tasks();
        morph::clear_animation_frames();
        morph::clear_microtasks();
        WindowManager::get().clearCloseHandlers(0);
#ifdef _WIN32
        FreeLibrary((HMODULE)g_logic_handle);
#else
        for (int i = 0; i < 5; i++) {
            int rc = dlclose(g_logic_handle);
            if (rc == 0) {
                // Verify truly unloaded: RTLD_NOLOAD returns NULL if not loaded
                if (!g_logic_path.empty()) {
                    void* still = dlopen(g_logic_path.c_str(), RTLD_NOLOAD | RTLD_NOW);
                    if (!still) break;
                    dlclose(still);
                } else {
                    break;
                }
            }
            std::this_thread::sleep_for(std::chrono::milliseconds(10));
        }
#endif
        g_logic_handle = nullptr;
    }
}

static void open_logic(const std::string& path, NodeRegistry& registry, SignalStore& store) {
    close_logic();
    g_logic_path = path;
    void* handle = libraryLoad(path.c_str());
    if (!handle) {
        // dlerror() clears on read: capture once so the log line and the
        // DevTools entry share the same message (a second call returns
        // null and std::string(nullptr) terminates the runtime).
        const char* raw = libraryError();
        std::string err = raw ? raw : "unknown load error";
        fprintf(stderr, "[morph] failed to load logic library: %s\n", err.c_str());
        devLogAdd(LOG_ERROR, "logic library failed to load: " + err);
        return;
    }
    void (*init)(NodeRegistry&, SignalStore&) =
        (void (*)(NodeRegistry&, SignalStore&))librarySym(handle, "morph_logic_init");
    if (!init) {
        const char* raw = libraryError();
        std::string err = raw ? raw : "morph_logic_init not exported";
        fprintf(stderr, "[morph] morph_logic_init not found in logic library: %s\n", err.c_str());
        devLogAdd(LOG_ERROR, "logic library missing morph_logic_init: " + err);
#ifdef _WIN32
        FreeLibrary((HMODULE)handle);
#else
        dlclose(handle);
#endif
        return;
    }
    init(registry, store);
    // Module init is a task boundary: drain microtasks queued by top-level
    // code before the first event-loop turn.
    morph::run_microtasks();
    g_logic_handle = handle;
    devLogAdd(LOG_OK, "logic library loaded & initialized (registry has " +
              std::to_string(registry.size()) + " nodes)");
}

// Re-initialize logic in place when the same library is already loaded.
// Avoids unload/reload so file-scope state (signal statics, effect
// signatures) survives hot reloads of styles/tree without re-running effects.
static void reinit_logic(NodeRegistry& registry, SignalStore& store) {
    if (!g_logic_handle) {
        open_logic(g_logic_path, registry, store);
        return;
    }
    void (*cleanup)() = (void (*)())librarySym(g_logic_handle, "morph_logic_cleanup");
    if (cleanup) cleanup();
    void (*rewire)(NodeRegistry&, SignalStore&) =
        (void (*)(NodeRegistry&, SignalStore&))librarySym(g_logic_handle, "morph_logic_rewire");
    if (rewire) {
        rewire(registry, store);
    } else {
        void (*init)(NodeRegistry&, SignalStore&) =
            (void (*)(NodeRegistry&, SignalStore&))librarySym(g_logic_handle, "morph_logic_init");
        if (init) init(registry, store);
    }
    morph::run_microtasks();
}

static bool reload_logic(const std::string& path, NodeRegistry& registry, SignalStore& store) {
    close_logic();
    open_logic(path, registry, store);
    return g_logic_handle != nullptr;
}

// ── DevTools (global for GLFW callbacks) ────────────────
static DevTools* g_devtools = nullptr;

// Lazily-created horizontal-resize cursor for the DevTools panel resize handle.
static GLFWcursor* s_ewCursor = nullptr;
static GLFWcursor* ewResizeCursor() {
    if (!s_ewCursor)
        s_ewCursor = glfwCreateStandardCursor(GLFW_HRESIZE_CURSOR);
    return s_ewCursor;
}

static GLFWcursor* s_nsCursor = nullptr;
static GLFWcursor* nsResizeCursor() {
    if (!s_nsCursor)
        s_nsCursor = glfwCreateStandardCursor(GLFW_VRESIZE_CURSOR);
    return s_nsCursor;
}

// ── Undocked DevTools window ───────────────────────────────────────────
// A second top-level GLFW window (context shared with the main one) hosts
// the panel when dock mode is Window, like Chrome's undocked DevTools.
static GLFWwindow* s_panelWin = nullptr;
static std::unique_ptr<GLRenderer> s_panelRenderer;
static bool s_panelNeedsRender = true;
static std::chrono::steady_clock::time_point s_lastPanelRender;
static std::chrono::steady_clock::time_point s_lastAppRender;

static void panelOrtho(float* m, float w, float h) {
    std::memset(m, 0, sizeof(float) * 16);
    m[0] = 2.0f / w;
    m[5] = -2.0f / h;
    m[10] = -1.0f;
    m[12] = -1.0f;
    m[13] = 1.0f;
    m[15] = 1.0f;
}

static void saveDevtoolsConfig(DevTools& dt, int winW, int winH) {
    dt.saveConfig((float)winW, (float)winH);
}

// Swap interval applies to the current context, so swap contexts around the
// call instead of assuming the main window is current.
static void setSwapInterval(GLFWwindow* target, int interval) {
    if (!target) return;
    GLFWwindow* prev = glfwGetCurrentContext();
    glfwMakeContextCurrent(target);
    glfwSwapInterval(interval);
    glfwMakeContextCurrent(prev ? prev : target);
}

static void applyDevtoolsInsets(MorphWindow& window, DevTools& dt) {
    float wantW = 0.0f, wantH = 0.0f;
    if (dt.open && dt.dock() == DevTools::Dock::Right)
        wantW = dt.panelWidth((float)window.width());
    else if (dt.open && dt.dock() == DevTools::Dock::Bottom)
        wantH = dt.panelHeight((float)window.height());
    if (window.devtoolsWidth() != wantW) window.setDevtoolsWidth(wantW);
    if (window.devtoolsHeight() != wantH) window.setDevtoolsHeight(wantH);
}

static void createPanelWindow(MorphWindow& mainWin, DevTools& dt) {
    if (s_panelWin) return;
    GLFWwindow* mainHandle = mainWin.handle();
    if (!mainHandle) return;
    const int w = std::max((int)DevTools::kMinPanelW, (int)dt.m_panelW);
    const int h = std::max((int)DevTools::kMinPanelH, (int)dt.m_panelH);

    glfwWindowHint(GLFW_VISIBLE, GLFW_FALSE);
#ifdef GLFW_WAYLAND_APP_ID
    glfwWindowHintString(GLFW_WAYLAND_APP_ID, "Morph DevTools");
#endif
    s_panelWin = glfwCreateWindow(w, h, "Morph DevTools", nullptr, mainHandle);
    glfwWindowHint(GLFW_VISIBLE, GLFW_TRUE);
    if (!s_panelWin) {
        fprintf(stderr, "[morph] failed to create undocked DevTools window\n");
        return;
    }

    int mx = 0, my = 0, mw = 0, mh = 0;
    glfwGetWindowPos(mainHandle, &mx, &my);
    glfwGetWindowSize(mainHandle, &mw, &mh);
    if (glfwGetPlatform() != GLFW_PLATFORM_WAYLAND)
        glfwSetWindowPos(s_panelWin, mx + mw + 12, my + 48);
    glfwSetWindowSizeLimits(s_panelWin, (int)DevTools::kMinPanelW,
                            (int)DevTools::kMinPanelH, GLFW_DONT_CARE,
                            GLFW_DONT_CARE);

    glfwSetKeyCallback(s_panelWin, [](GLFWwindow* win, int key, int, int action, int) {
        (void)win;
        if (!g_devtools || action != GLFW_PRESS) return;
        if (key == GLFW_KEY_F12) g_devtools->toggle();
        else if (key == GLFW_KEY_F2) g_devtools->toggleInspect();
        else if (key == GLFW_KEY_ESCAPE) g_devtools->cancelInspect();
    });
    glfwSetMouseButtonCallback(s_panelWin, [](GLFWwindow* win, int btn, int act, int) {
        if (!g_devtools || btn != GLFW_MOUSE_BUTTON_1) return;
        double mxp = 0.0, myp = 0.0;
        glfwGetCursorPos(win, &mxp, &myp);
        int pw = 0, ph = 0;
        glfwGetWindowSize(win, &pw, &ph);
        g_devtools->mouseX = (float)mxp;
        g_devtools->mouseY = (float)myp;
        if (act == GLFW_PRESS) g_devtools->handleClick((float)mxp, (float)myp,
                                                      (float)pw, (float)ph);
        else g_devtools->endLogDrag();
        s_panelNeedsRender = true;
    });
    glfwSetScrollCallback(s_panelWin, [](GLFWwindow* win, double, double dy) {
        if (!g_devtools || !g_devtools->open) return;
        double mxp = 0.0, myp = 0.0;
        glfwGetCursorPos(win, &mxp, &myp);
        g_devtools->mouseX = (float)mxp;
        g_devtools->mouseY = (float)myp;
        g_devtools->scroll((float)dy);
        s_panelNeedsRender = true;
    });
    glfwSetCursorPosCallback(s_panelWin, [](GLFWwindow* win, double mxp, double myp) {
        if (!g_devtools) return;
        int pw = 0, ph = 0;
        glfwGetWindowSize(win, &pw, &ph);
        g_devtools->mouseX = (float)mxp;
        g_devtools->mouseY = (float)myp;
        g_devtools->handleCursorPos((float)mxp, (float)myp, (float)pw, (float)ph);
        s_panelNeedsRender = true;
    });

    GLFWwindow* prev = glfwGetCurrentContext();
    glfwMakeContextCurrent(s_panelWin);
    // The main window already paces the process against the compositor; if
    // the panel context also blocks on vsync, both swaps serialize and the
    // app drops to half rate. Let the panel swap immediately instead.
    glfwSwapInterval(0);
    s_panelRenderer = std::make_unique<GLRenderer>();
    glfwMakeContextCurrent(prev ? prev : mainHandle);
    s_panelNeedsRender = true;
}

static void destroyPanelWindow(MorphWindow& mainWin) {
    if (!s_panelWin) return;
    GLFWwindow* prev = glfwGetCurrentContext();
    glfwMakeContextCurrent(s_panelWin);
    s_panelRenderer.reset();
    glfwMakeContextCurrent(prev ? prev : mainWin.handle());
    glfwDestroyWindow(s_panelWin);
    s_panelWin = nullptr;
    mainWin.notifyPendingRender();
}

// Keep the undocked window and the main-window insets in sync with the
// DevTools state. Runs after glfwPollEvents so a panel-window menu click
// never destroys its own GLFW window inside that window's callback.
//
// The panel window is created once and then hidden/shown instead of being
// destroyed on every dock transition. Destroying a Wayland surface while its
// configure/input events are still queued trips a libdecor assertion in
// GLFW 3.4 (wl_display_dispatch_queue_pending -> abort).
static void syncDevtools(MorphWindow& window, DevTools& dt) {
    const bool wantPanel = dt.open && dt.dock() == DevTools::Dock::Window;
    if (wantPanel && !s_panelWin) createPanelWindow(window, dt);
    if (s_panelWin) {
        if (glfwWindowShouldClose(s_panelWin)) {
            glfwSetWindowShouldClose(s_panelWin, 0);
            dt.close();
        }
        const bool shown =
            glfwGetWindowAttrib(s_panelWin, GLFW_VISIBLE) == GLFW_TRUE;
        const bool show = dt.open && dt.dock() == DevTools::Dock::Window;
        if (show && !shown) {
            glfwSetWindowSize(s_panelWin,
                              std::max((int)DevTools::kMinPanelW, (int)dt.m_panelW),
                              std::max((int)DevTools::kMinPanelH, (int)dt.m_panelH));
            int mx = 0, my = 0, mw = 0, mh = 0;
            glfwGetWindowPos(window.handle(), &mx, &my);
            glfwGetWindowSize(window.handle(), &mw, &mh);
            if (glfwGetPlatform() != GLFW_PLATFORM_WAYLAND)
                glfwSetWindowPos(s_panelWin, mx + mw + 12, my + 48);
            glfwShowWindow(s_panelWin);
            // While the floating panel is open the whole loop must stay
            // responsive even if the main window is covered or iconified.
            // Compositor-throttled main-window swaps can otherwise stall
            // panel input and animation; pace app frames ourselves instead.
            setSwapInterval(window.handle(), 0);
            s_panelNeedsRender = true;
        } else if (!show && shown) {
            glfwHideWindow(s_panelWin);
            setSwapInterval(window.handle(), 1);
            glfwSetCursor(window.handle(), nullptr);
            window.notifyPendingRender();
        }
    }
    applyDevtoolsInsets(window, dt);
}

static void renderPanelWindow(MorphWindow& mainWin, DevTools& dt) {
    if (!s_panelWin || !s_panelRenderer || !dt.open) return;
    int winW = 0, winH = 0;
    glfwGetWindowSize(s_panelWin, &winW, &winH);
    int fbW = 0, fbH = 0;
    glfwGetFramebufferSize(s_panelWin, &fbW, &fbH);
    if (winW <= 0 || winH <= 0 || fbW <= 0 || fbH <= 0) return;

    // Keep docked geometry in step with OS resizing of the floating panel.
    dt.m_panelW = (float)std::max(winW, (int)DevTools::kMinPanelW);
    dt.m_panelH = (float)std::max(winH, (int)DevTools::kMinPanelH);

    GLFWwindow* prev = glfwGetCurrentContext();
    glfwMakeContextCurrent(s_panelWin);
    glViewport(0, 0, fbW, fbH);
    s_panelRenderer->setFBHeight(fbH);
    float proj[16];
    panelOrtho(proj, (float)winW, (float)winH);
    s_panelRenderer->setClearColor(0.055f, 0.059f, 0.076f, 1.0f);
    s_panelRenderer->clear();
    s_panelRenderer->setProjection(proj);
    dt.renderPanel(*s_panelRenderer, (float)winW, (float)winH);
    s_panelRenderer->flush(proj);
    glfwSwapBuffers(s_panelWin);
    if (!glfwGetWindowAttrib(s_panelWin, GLFW_VISIBLE))
        glfwShowWindow(s_panelWin); // first frame is already painted
    glfwMakeContextCurrent(prev ? prev : mainWin.handle());
    s_panelNeedsRender = false;
}

static void collectRepaint(MorphNode* n) {
    if (g_devtools) g_devtools->noteRepaint(n);
}

static void keyCb(GLFWwindow* win, int key, int scancode, int action, int mods) {
    if (g_devtools && action == GLFW_PRESS) {
        if (key == GLFW_KEY_F12) {
            g_devtools->toggle();
            return;
        }
        if (key == GLFW_KEY_F2 && g_devtools->open) { g_devtools->toggleInspect(); return; }
        if (key == GLFW_KEY_ESCAPE && (g_devtools->open || g_devtools->inspecting)) {
            g_devtools->cancelInspect();
            return;
        }
    }
    MorphWindow::KeyCb(win, key, scancode, action, mods);
}

static void mouseCb(GLFWwindow* win, int btn, int act, int mods) {
    if (btn != GLFW_MOUSE_BUTTON_1 || !g_devtools) {
        MorphWindow::mouseButtonCb(win, btn, act, mods);
        return;
    }
    double mx, my;
    glfwGetCursorPos(win, &mx, &my);
    int w = 0, h = 0;
    glfwGetWindowSize(win, &w, &h);
    // Toast close button sits above all other dev chrome.
    if (act == GLFW_PRESS &&
        g_devtools->handleToastClick((float)mx, (float)my, (float)w)) {
        if (auto* mwin = (MorphWindow*)glfwGetWindowUserPointer(win))
            mwin->notifyPendingRender();
        return;
    }
    // A resize drag owns the mouse until release, even when the pointer
    // moves over the app area or past the panel's clamped edge. Handle it
    // before the build control so its release cannot be swallowed.
    if (g_devtools->m_resizing) {
        if (act == GLFW_RELEASE) {
            g_devtools->m_resizing = false;
            glfwSetCursor(win, nullptr);
            saveDevtoolsConfig(*g_devtools, w, h);
        }
        if (auto* mwin = (MorphWindow*)glfwGetWindowUserPointer(win))
            mwin->notifyPendingRender();
        return;
    }
    // The floating build control lives outside the panel and must consume
    // clicks even when DevTools is closed.
    if (g_devtools->handleBuildButtonMouse((float)mx, (float)my, (float)w, (float)h,
                                           act == GLFW_PRESS)) {
        if (auto* mwin = (MorphWindow*)glfwGetWindowUserPointer(win))
            mwin->notifyPendingRender();
        return;
    }
    if (g_devtools->open && g_devtools->dock() != DevTools::Dock::Window &&
        (g_devtools->pointInPanel((float)mx, (float)my, (float)w, (float)h) ||
         g_devtools->inResizeZone((float)mx, (float)my, (float)w, (float)h))) {
        if (act == GLFW_PRESS) {
            if (g_devtools->inResizeZone((float)mx, (float)my, (float)w, (float)h))
                g_devtools->beginResize((float)mx, (float)my);
            else
                g_devtools->handleClick((float)mx, (float)my, (float)w, (float)h);
        } else if (act == GLFW_RELEASE) {
            g_devtools->endLogDrag();
        }
        if (auto* mwin = (MorphWindow*)glfwGetWindowUserPointer(win))
            mwin->notifyPendingRender();
        return; // consumed by the panel
    }
    if (g_devtools->inspecting && act == GLFW_PRESS) {
        g_devtools->selectHovered();
        return; // consumed by inspect mode
    }
    MorphWindow::mouseButtonCb(win, btn, act, mods);
}

static void scrollCb(GLFWwindow* win, double dx, double dy) {
    if (g_devtools && g_devtools->open &&
        g_devtools->dock() != DevTools::Dock::Window) {
        double mx, my;
        glfwGetCursorPos(win, &mx, &my);
        int w = 0, h = 0;
        glfwGetWindowSize(win, &w, &h);
        if (g_devtools->pointInPanel((float)mx, (float)my, (float)w, (float)h)) {
            g_devtools->mouseX = (float)mx;
            g_devtools->mouseY = (float)my;
            g_devtools->scroll((float)dy);
            if (auto* mwin = (MorphWindow*)glfwGetWindowUserPointer(win))
                mwin->notifyPendingRender();
            return;
        }
    }
    MorphWindow::scrollCb(win, dx, dy);
}

static void cursorCb(GLFWwindow* win, double mx, double my) {
    if (g_devtools) {
        int w = 0, h = 0;
        glfwGetWindowSize(win, &w, &h);
        g_devtools->mouseX = (float)mx;
        g_devtools->mouseY = (float)my;
        if (g_devtools->m_resizing) {
            g_devtools->dragResize((float)mx, (float)my, (float)w, (float)h);
            glfwSetCursor(win, g_devtools->dock() == DevTools::Dock::Right
                                  ? ewResizeCursor()
                                  : nsResizeCursor());
            if (auto* mwin = (MorphWindow*)glfwGetWindowUserPointer(win))
                mwin->notifyPendingRender();
            return;
        }
        if (g_devtools->handleBuildButtonMove((float)mx, (float)my, (float)w, (float)h)) {
            if (auto* mwin = (MorphWindow*)glfwGetWindowUserPointer(win))
                mwin->notifyPendingRender();
        }
        if (g_devtools->open && g_devtools->dock() != DevTools::Dock::Window) {
            if (g_devtools->inResizeZone((float)mx, (float)my, (float)w, (float)h)) {
                glfwSetCursor(win, g_devtools->dock() == DevTools::Dock::Right
                                      ? ewResizeCursor()
                                      : nsResizeCursor());
                return;
            }
            if (g_devtools->pointInPanel((float)mx, (float)my, (float)w, (float)h)) {
                // The panel has no custom cursor states; clear a resize
                // cursor left over from the divider so it never sticks.
                glfwSetCursor(win, nullptr);
                g_devtools->handleCursorPos((float)mx, (float)my, (float)w, (float)h);
                return;
            }
        }
    }
    MorphWindow::cursorPosCb(win, mx, my);
}

// Handle non-IR control messages (errors + logs) from the Python client.
static bool handleControlMessage(const std::string& msg, bool haveDevtools) {
    if (msg.find("__error__") == std::string::npos &&
        msg.find("__log__") == std::string::npos &&
        msg.find("__logic_status__") == std::string::npos) {
        return false;
    }
    JsonValue in;
    try {
        in = JsonValue::parse(msg);
    } catch (std::exception&) {
        return false;
    }
    if (in.type() != JsonType::Object) return false;
    if (in.has("__error__")) {
        std::string err = in["__error__"].asString();
        fprintf(stderr, "[morph] error from client: %s\n", err.c_str());
        devLogAdd(LOG_ERROR, err);
        if (haveDevtools && g_devtools) {
            g_devtools->logicBuildFailed();
            g_devtools->showToast(LOG_ERROR, err);
        }
        return true;
    }
    if (in.has("__logic_status__")) {
        auto& status = in["__logic_status__"];
        bool stale = status.has("stale") && status["stale"].asBool();
        bool building = status.has("building") && status["building"].asBool();
        if (haveDevtools && g_devtools) {
            g_devtools->setLogicStatus(stale, building);
        }
        return true;
    }
    if (in.has("__log__")) {
        auto& l = in["__log__"];
        std::string lvl = l["level"].asString();
        std::string txt = l["msg"].asString();
        int level = LOG_INFO;
        if (lvl == "error") level = LOG_ERROR;
        else if (lvl == "warn") level = LOG_WARN;
        else if (lvl == "ok") level = LOG_OK;
        devLogAdd(level, txt);
        if (haveDevtools && (level == LOG_ERROR || level == LOG_WARN))
            g_devtools->showToast(level, txt);
        // Only echo warnings/errors to the terminal; info/ok updates (file
        // changed, hot reloaded) are shown as a single-line spinner on the
        // Python side and kept in the DevTools log panel.
        if (level == LOG_ERROR || level == LOG_WARN)
            fprintf(stderr, "[morph] log[%s]: %s\n", devLogLevelName(level), txt.c_str());
        return true;
    }
    return false;
}

int main() {
    signal(SIGINT, signalHandler);
    signal(SIGTERM, signalHandler);

    // Unbuffered stdio so piped logs appear in real time, in order
    setvbuf(stdout, nullptr, _IONBF, 0);
    setvbuf(stderr, nullptr, _IONBF, 0);

    // ── Socket server ──────────────────────────────────────
    DevSocket sock;
    if (!sock.listen()) {
        fprintf(stderr, "[morph] dev server: failed to create socket\n");
        return 1;
    }

    // ── Wait for first client connection ───────────────────
    while (g_running && !sock.acceptClient()) {
        std::this_thread::sleep_for(std::chrono::milliseconds(100)); // no GLFW yet
    }
    if (!g_running) return 0;
    if (!sock.isConnected()) {
        fprintf(stderr, "[morph] dev server: no client connected\n");
        return 1;
    }

    // ── Read first IR (skipping any control/error messages) ──
    std::string json;
    while (g_running) {
        if (!sock.readMessage(json, 2000)) {
            if (!sock.isConnected()) {
                fprintf(stderr, "[morph] dev server: client disconnected during read\n");
                return 1;
            }
            continue;
        }
        if (json.empty()) continue;
        if (handleControlMessage(json, false)) {
            json.clear();
            continue;
        }
        break;
    }
    if (!g_running) return 0;
    if (json.empty()) {
        fprintf(stderr, "[morph] dev server: empty IR, exiting\n");
        return 1;
    }

    // ── Parse IR, extract window config ────────────────────
    JsonValue root;
    try {
        root = JsonValue::parse(json);
    } catch (std::exception& e) {
        fprintf(stderr, "[morph] dev server: JSON parse error: %s\n", e.what());
        return 1;
    }

    NodeRegistry registry;
    SignalStore signalStore;
    std::vector<StateVarInfo> stateVars;
    DevWindowConfig config;
    MorphNode* rootNode = nullptr;
    if (!parseIR(root, rootNode, config, registry, stateVars)) {
        fprintf(stderr, "[morph] dev server: failed to parse IR\n");
        return 1;
    }

    // Handle renderer selection from config
    if (config.renderer == "forge") {
#ifdef MORPH_FEATURE_DEV_RENDERER_SWITCH
        setRenderMode(RenderMode::Forge);
#endif
        fprintf(stderr, "[morph] renderer: forge (selected via config)\n");
    } else {
#ifdef MORPH_FEATURE_DEV_RENDERER_SWITCH
        setRenderMode(RenderMode::Flash);
#endif
        fprintf(stderr, "[morph] renderer: flash (default)\n");
    }

    // Create signals from state vars
    for (auto& sv : stateVars) {
        const std::string& raw = sv.init;
        if (sv.type == "int")
            signalStore.get_or_create<int>(sv.getter, std::stoi(raw));
        else if (sv.type == "double")
            signalStore.get_or_create<double>(sv.getter, std::stod(raw));
        else if (sv.type == "bool")
            signalStore.get_or_create<bool>(sv.getter, raw == "true");
        else if (sv.type == "std::string")
            signalStore.get_or_create<std::string>(sv.getter, raw);
    }

    // Load the logic library — prefer path from IR, fallback to env var
    std::string logicSoPath;
    if (root.has("logic_so_path")) {
        logicSoPath = root["logic_so_path"].asString();
    }
    if (logicSoPath.empty()) {
        const char* logicPath = getenv("MORPH_LOGIC_PATH");
        if (logicPath && *logicPath) {
            logicSoPath = logicPath;
        } else {
#ifdef _WIN32
            logicSoPath = "logic.dll";
#else
            logicSoPath = "/tmp/morph_cache/logic.so";
#endif
        }
    }
    // ── Init GLFW and create window ────────────────────────
    glfwSetErrorCallback([](int code, const char* msg) {
        fprintf(stderr, "[morph] GLFW error %d: %s\n", code, msg);
    });

    // Testing on Wayland sessions: GLFW 3.4 auto-prefers Wayland with no
    // fallback. X11 can be forced via MORPH_GLFW_X11 env var.
    if (std::getenv("MORPH_GLFW_X11") != nullptr) {
#ifdef GLFW_PLATFORM_X11
        glfwInitHint(GLFW_PLATFORM, GLFW_PLATFORM_X11);
#endif
    }
    if (!glfwInit()) {
        fprintf(stderr, "[morph] glfwInit() failed\n");
        return 1;
    }

    // Worker threads (fetch replies, signals, timers) wake the event loop so
    // dev mode does not have to poll for async work.
    morph::set_wake_hook(&glfwPostEmptyEvent);

    {
    MorphWindow window(config.title, config.width, config.height, config.visible);
    if (!window.handle()) {
        fprintf(stderr, "[morph] glfwCreateWindow failed — cannot create OpenGL window\n");
        fprintf(stderr, "[morph] On Wayland, try: GDK_BACKEND=x11 GDK_DEBUG=x11-override\n");
        glfwTerminate();
        return 1;
    }
    window.setConstraints(config.minWidth, config.minHeight, config.maxWidth, config.maxHeight);
    window.addChild(rootNode);
    // MorphWindow restores the previous (usually null) context after creation;
    // the dev runtime has no generated main to rebind, so make the window's
    // context current before the first commit or every shader compile fails.
    glfwMakeContextCurrent(window.handle());

    // The dev runtime hosts exactly one window. Register it under WID 0 so
    // generated logic resolves `useWindow()` / title / closed / on('close')
    // through the same `WindowManager` as build mode. The registry holds a
    // non-owning alias: the stack object below owns the lifetime.
    WindowManager::get().registerWindow(
        0, std::shared_ptr<MorphWindow>(&window, [](MorphWindow*) {}));

    // Logic loads after the window is registered so component bodies that
    // read window state see the same values they would in a build.
    if (fileExists(logicSoPath.c_str())) {
        open_logic(logicSoPath, registry, signalStore);
    } else {
        fprintf(stderr, "[morph] no logic library found at %s (interactivity disabled)\n",
                logicSoPath.c_str());
    }

    // ── DevTools ─────────────────────────────────────────────
    DevTools devtools;
    g_devtools = &devtools;
    {
        std::error_code ec;
        auto cwd = std::filesystem::current_path(ec);
        if (!ec) {
            devtools.loadConfig((cwd / ".morph" / "devtools.json").string(),
                                (float)window.width(), (float)window.height());
        }
    }
    // Headless/automated UI checks can start with the panel already open
    // without synthesising an F12 keypress.
    if (std::getenv("MORPH_DEVTOOLS_OPEN") != nullptr) devtools.open = true;
    devtools.onBuildLogic = [&sock]() { sock.sendMessage("{\"__build_logic__\":true}"); };
    devtools.onSetAutoBuild = [&sock](bool enabled) {
        sock.sendMessage(enabled ? "{\"__auto_build_logic__\":true}"
                                 : "{\"__auto_build_logic__\":false}");
    };
    devtools.onDockChanged = [&devtools, &window]() {
        saveDevtoolsConfig(devtools, window.width(), window.height());
    };
    syncDevtools(window, devtools);
    g_repaintHook = collectRepaint;
    glfwSetKeyCallback(window.handle(), keyCb);
    glfwSetMouseButtonCallback(window.handle(), mouseCb);
    glfwSetScrollCallback(window.handle(), scrollCb);
    glfwSetCursorPosCallback(window.handle(), cursorCb);

    // ── Start compositor thread ─────────────────────────────
    window.startCompositor(true); // vsync on

    // ── Main loop ───────────────────────────────────────────
    auto lastFrameTime = std::chrono::steady_clock::now();

    while (g_running && !window.shouldClose() && !WindowManager::get().closed(0)) {
        // Process all pending GLFW events (non-blocking)
        glfwPollEvents();

        // Apply DevTools dock/window transitions after event callbacks so a
        // menu click inside the floating panel never destroys its own window
        // mid-callback.
        syncDevtools(window, devtools);
        const bool floatingPanel =
            s_panelWin && devtools.open &&
            devtools.dock() == DevTools::Dock::Window;

        // Check for new IR from socket
        std::string msg;
        while (sock.readMessage(msg, 0)) {
            if (msg.empty()) continue;

            // Control messages (errors + logs) from Python
            if (handleControlMessage(msg, true)) {
                window.notifyPendingRender();
                continue;
            }

            // Parse new IR and rebuild tree
            JsonValue newRoot;
            try {
                newRoot = JsonValue::parse(msg);
            } catch (std::exception&) {
                fprintf(stderr, "[morph] dev server: bad JSON from client\n");
                continue;
            }

            NodeRegistry newRegistry;
            std::vector<StateVarInfo> newStateVars;
            DevWindowConfig newConfig;
            MorphNode* newNode = nullptr;
            if (parseIR(newRoot, newNode, newConfig, newRegistry, newStateVars)) {
                // Apply window config (title + constraints; resizing disrupts dev flow)
                window.setTitle(newConfig.title);
                window.setConstraints(newConfig.minWidth, newConfig.minHeight,
                                      newConfig.maxWidth, newConfig.maxHeight);
                if (newConfig.renderer == "forge")
                    setRenderMode(RenderMode::Forge);
                else
                    setRenderMode(RenderMode::Flash);
                // Replace node tree
                window.addChild(newNode);
                deleteNodeTree(rootNode);
                rootNode = newNode;
                registry = std::move(newRegistry);
                devtools.hoveredNode = nullptr; // tree changed, clear stale ref
                devtools.selectedNode = nullptr; // tree changed, clear stale ref
                devtools.clearRepaintTimers(); // nodes will be deleted
                MorphWindow::clearHoverState(); // clear stale hover pointer
                MorphWindow::clearActiveState(); // clear stale :active pointer

                // Add any new signals from updated state vars
                for (auto& sv : newStateVars) {
                    if (!signalStore.has(sv.getter)) {
                        const std::string& raw = sv.init;
                        if (sv.type == "int")
                            signalStore.get_or_create<int>(sv.getter, std::stoi(raw));
                        else if (sv.type == "double")
                            signalStore.get_or_create<double>(sv.getter, std::stod(raw));
                        else if (sv.type == "bool")
                            signalStore.get_or_create<bool>(sv.getter, raw == "true");
                        else if (sv.type == "std::string")
                            signalStore.get_or_create<std::string>(sv.getter, raw);
                    }
                }
                // If the logic .so is unchanged, re-init in place so effects
                // aren't torn down/re-run (no stale "startup" output per edit).
                // Otherwise do a full close + reopen.
                std::string reloadPath = logicSoPath;
                if (newRoot.has("logic_so_path")) {
                    reloadPath = newRoot["logic_so_path"].asString();
                }
                if (g_logic_handle && !reloadPath.empty() && reloadPath == g_logic_path) {
                    reinit_logic(registry, signalStore);
                    devLogAdd(LOG_INFO, "logic re-initialized in place");
                } else {
                    reload_logic(reloadPath, registry, signalStore);
                    devLogAdd(LOG_OK, "hot reloaded logic (" + reloadPath + ")");
                }
                devtools.logicBuilding = false; // IR arrives after a build/compile
                window.notifyPendingRender();
            } else {
                fprintf(stderr, "[morph] dev server: failed to parse IR from client\n");
            }
        }

        // Re-accept client if disconnected
        if (!sock.isConnected()) {
            sock.acceptClient();
        }

        const bool iconified =
            glfwGetWindowAttrib(window.handle(), GLFW_ICONIFIED) == GLFW_TRUE;
        const bool appRunnable = window.isVisible() && !iconified;
        auto now = std::chrono::steady_clock::now();
        // Floating DevTools: pace app logic and animation at 60fps even
        // though the loop wakes more often to service the panel. A hidden
        // app is not advanced, matching the old blocking-wait behavior.
        bool appFrame = true;
        float appWait = 0.002f;
        if (floatingPanel) {
            constexpr float kAppStep = 1.0f / 60.0f;
            const float sinceApp =
                std::chrono::duration<float>(now - s_lastAppRender).count();
            appFrame = appRunnable && sinceApp >= kAppStep;
            // Sleep only up to the next frame slot. Without this the loop
            // overshoots the slot by a whole wake interval (18ms frames);
            // the cap still keeps panel input and repaints responsive.
            appWait = std::clamp(kAppStep - sinceApp, 0.0005f, 0.004f);
        }

        // Delta time for animations. Only advance this clock on frames the
        // app actually updates: accumulating the skipped wake-ups is what
        // keeps CSS animations running at wall-clock speed while paced.
        float dt = std::chrono::duration<float>(now - lastFrameTime).count();
        if (dt > 0.1f) dt = 0.1f; // cap to prevent spiral of death

        if (appFrame) {
            lastFrameTime = now;

            // Frame callbacks run before the frame commits, like requestAnimationFrame.
            morph::run_animation_frames();
        }

        // Agent inspection bridge (dev-only by construction): start the
        // loopback listener once and service queued requests on this
        // (UI) thread. The loop polls on a short cadence, and the socket
        // thread also wakes it via the glfwPostEmptyEvent wake hook.
        morph::agent::ensure_started();
        morph::agent::poll();

        // Timer/async work runs on every turn, matching the production loop:
        // a timer that fires while the app is hidden still updates state.
        morph::process_tasks();

        // Run pending reactive effects, then the microtask checkpoint.
        morph::run_pending_effects();
        morph::run_microtasks();

        // Update main-thread animation state (time only; compositor interpolates)
        if (appFrame && rootNode) rootNode->update(dt);

        // Commit frame — layout + paint + flatten + atomic swap
        if (appRunnable) {
            // Track mouse for devtools inspect
            if (devtools.inspecting) {
                double mx, my;
                glfwGetCursorPos(window.handle(), &mx, &my);
                devtools.mouseX = (float)mx;
                devtools.mouseY = (float)my;
                devtools.updateHover(rootNode);
            }
            // Skip idle frames entirely (no layout, paint, flatten, or GL
            // work) unless something changed or DevTools is open. The panel
            // is drawn outside the app tree, so it can't rely on dirty flags
            // to trigger repaints. Keep the main window rendering even while
            // the panel is undocked: inspect hover lives in this window, and
            // the FPS readout must sample the same cadence as docked mode.
            bool debugRender = devtools.open || devtools.wantsFrame() ||
                               window.hasPendingRender();
            // The floating panel clears the main swap interval so a covered
            // main window can never stall the loop; appFrame keeps the
            // manual 60fps pacing.
            if (debugRender && appFrame) {
                window.commitFrame();
                window.renderFrame([&](GLRenderer& r, DirtyStats&) {
                    devtools.render(r, (float)window.width(), (float)window.height(),
                                    window.dirtyStats());
                    if (devtools.m_showDamage) {
                        forge::drawDamageOverlay(window, r);
                    }
                });
                s_lastAppRender = now;
            } else if (debugRender) {
                // Waiting for the next app frame slot; sleep until the slot
                // (bounded above) so pacing does not add a full wake interval.
                napLoop(appWait);
            } else {
                // Visible but nothing to draw — nap briefly instead of
                // busy-spinning a whole core (which starves g++ during hot
                // reloads). Events / socket data wake us within ~4ms.
                napLoop(0.004);
            }
        } else {
            // Hidden window — keep waking for the floating panel so its
            // input, hover, and repaints never wait for an app event, and
            // keep timers/async work alive like the production loop.
            if (floatingPanel) {
                napLoop(0.008);
            } else if (morph::has_pending_tasks() || morph::has_pending_effects() ||
                       morph::has_pending_microtasks() ||
                       morph::next_timer_delay() >= 0.0) {
                double wait = morph::next_timer_delay();
                if (wait < 0.0 || wait > 0.05) wait = 0.05;
                napLoop(std::max(wait, 0.001));
            } else {
                napLoop(-1.0);
            }
        }

        // Paint the undocked panel into its own window, throttled to ~60fps
        // so an idle app doesn't spin the main loop at hundreds of frames.
        if (s_panelWin && devtools.open &&
            devtools.dock() == DevTools::Dock::Window) {
            const auto panelNow = std::chrono::steady_clock::now();
            const float since =
                std::chrono::duration<float>(panelNow - s_lastPanelRender).count();
            if (s_panelNeedsRender || since >= 1.0f / 60.0f) {
                renderPanelWindow(window, devtools);
                s_lastPanelRender = panelNow;
            }
        }
    }

    // Persist the final panel size: the undocked window is resized by the OS,
    // so the dock-resize path may never have written it.
    saveDevtoolsConfig(devtools, window.width(), window.height());
    destroyPanelWindow(window);
    window.stopCompositor();
    // Drop the non-owning registry entry before the stack window is
    // destroyed. `~WindowManager` (static teardown) then only sees empty
    // state and owns the final glfwTerminate, exactly like build mode.
    WindowManager::get().registerWindow(0, nullptr);

    // ~MorphWindow cleans up rootNode — don't double-delete
    // window destroyed here (before glfwTerminate)
    } // ~MorphWindow, ~DevTools

    morph::set_wake_hook(nullptr);
    close_logic();
    return 0;
}

