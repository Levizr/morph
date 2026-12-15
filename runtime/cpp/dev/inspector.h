#pragma once
#include <cstdio>
#include <cmath>
#include <cstring>
#include <algorithm>
#include <filesystem>
#include <fstream>
#include <functional>
#include <string>
#include <chrono>
#include <vector>
#include <unordered_map>
#if defined(__linux__)
#include <sys/resource.h>
#endif
#include "../core/node.h"
#include "../render/gl_renderer.h"
#include "../renderers/renderer.h"
#include "dev_log.h"
#include "dev_net.h"
#include "json_parser.h"

// Uniform corner radii for inspector chrome literals (consumed
// synchronously by the draw call, so the shared buffer is safe).
inline const float* inspRadii(float r)
{
    thread_local float out[4];
    out[0] = out[1] = out[2] = out[3] = r;
    return out;
}

struct DevTools {
    // Browser-style docking. Right and bottom dock into the main window and
    // shrink the app viewport; Window renders the panel into its own GLFW
    // window (the dev driver owns that window).
    enum class Dock { Right, Bottom, Window };
    Dock m_dock = Dock::Right;

    bool open = false;
    bool inspecting = false;
    MorphNode* hoveredNode = nullptr;
    MorphNode* selectedNode = nullptr;
    float mouseX = 0.0f, mouseY = 0.0f;
    int m_activeTab = 0; // 0 = Elements, 1 = Rendering, 2 = Network, 3 = Logs, 4 = Build
    DirtyStats m_lastStats;
    int m_frameCount = 0;

    // Called after a dock change or close from inside the panel, so the dev
    // driver can create/destroy the undocked window and refresh insets.
    std::function<void()> onDockChanged;

    // ── Experimental manual logic builds ──
    // The dev driver reuses the compiled logic library for non-logic edits by
    // default. The floating hammer button requests a rebuild; the Build tab
    // can opt back into compile-on-every-change.
    std::function<void()> onBuildLogic;
    std::function<void(bool)> onSetAutoBuild;
    bool autoBuildLogic = false;
    bool logicStale = false;
    bool logicBuilding = false;
    bool logicFailed = false;

    // ── Floating build control ──
    // A collapsed icon that expands on hover, drags anywhere in the window and
    // remembers its position in `.morph/devtools.json`.
    static constexpr float kBuildSize = 44.0f;
    static constexpr float kBuildExpandedW = 178.0f;
    static constexpr float kBuildMargin = 16.0f;
    float buildX = -1.0f;
    float buildY = -1.0f;
    bool m_buildHover = false;
    float m_buildHoverT = 0.0f;
    bool m_buildDragging = false;
    bool m_buildDragMoved = false;
    float m_buildGrabX = 0.0f;
    float m_buildGrabY = 0.0f;
    float m_buildPressX = 0.0f;
    float m_buildPressY = 0.0f;
    float m_buildSpin = 0.0f;
    float m_buildStarted = 0.0f;
    float m_buildFailTimer = 0.0f;
    std::string m_configPath;

    static constexpr float kMinPanelW = 240.0f;
    static constexpr float kMinPanelH = 200.0f;
    float m_panelW = 320.0f;
    float m_panelH = 380.0f;

    // ── Panel geometry (recomputed for every render/hit test) ──
    float m_panelX = 0.0f, m_panelY = 0.0f;
    float m_panelWActual = 320.0f, m_panelHActual = 0.0f;
    float m_mainWinW = 800.0f, m_mainWinH = 600.0f;
    // Visible slice of the tab strip. Tabs that don't fit are listed in the
    // overflow menu instead of always showing all five there.
    static constexpr int kTabCount = 5;
    int m_tabStart = 0;
    int m_tabCount = kTabCount;
    bool m_tabOverflow = false;
    bool m_tabMenuOpen = false;
    bool m_panelMenuOpen = false;

    // ── Panel resize drag ──
    bool m_resizing = false;
    float m_resizeGrabX = 0.0f;
    float m_resizeGrabY = 0.0f;

    // ── Frame timing (FPS) ──
    std::chrono::steady_clock::time_point m_lastFrameNow;
    float m_lastDt = 0.0f;
    float m_smoothedMs = 0.0f;
    float m_smoothedFps = 0.0f;

    // ── Repaint highlighting ──
    bool m_highlightRepaints = false;
    std::unordered_map<MorphNode*, float> m_repaintTimers;

    // ── Damage overlay (forge damage rects, drawn under the panel) ──
    bool m_showDamage = false;

    // ── Inspect overlays ──
    // Browser-style debug aids: numeric box-model labels around the
    // highlighted element and blue flex/grid flow lines inside containers.
    bool m_showElementTooltip = true;
    bool m_showLayoutOverlay = true;

    // ── Scroll state (Network + Logs tabs) ──
    struct ScrollState {
        float scroll = 0.0f;
        float contentH = 0.0f;
        float viewH = 0.0f;
        bool dragging = false;
        float dragGrabY = 0.0f;
    };
    ScrollState m_logScroll;
    ScrollState m_netScroll;
    // Elements / Rendering / Build use the panel scroll. The inner list tabs
    // (Network, Logs) keep their own scroll state above.
    ScrollState m_tabScroll[5];
    ScrollState* m_dragScroll = nullptr;
    float m_dragTop = 0.0f;
    float m_dragViewH = 0.0f;

    // ── Network detail view ──
    int m_selectedNetId = 0;   // id of the entry shown in the detail view (0 = list)

    // ── Toast ──
    std::string m_toastText;
    float m_toastTimer = 0.0f;
    int m_toastLevel = LOG_INFO;

    // ── Layout geometry (shared by draw + click handling) ──
    static constexpr float kHeaderH = 54.0f;
    static constexpr float kCompactHeaderH = 40.0f;
    static constexpr float kTabY = 56.0f;
    static constexpr float kCompactTabY = 42.0f;
    static constexpr float kTabH = 38.0f;
    static constexpr float kContentY = 100.0f;
    static constexpr float kCompactContentY = 84.0f;
    // Build tab geometry (shared by draw + click handling). Offsets are
    // relative to the scrolled content origin.
    static constexpr float kBuildStatusY = 24.0f;
    static constexpr float kBuildBtnY = 108.0f;
    static constexpr float kBuildAutoY = 158.0f;

    // Rendering tab: the inspector toggles live after the SAVINGS card and
    // scroll with the rest of the content (they used to be pinned to the
    // window bottom, which overlapped cards in short panels).
    static constexpr float kRenderingToggleY = 603.0f;

    static float renderingToggleOffset() { return kRenderingToggleY; }

    void toggle() {
        open = !open;
        if (!open) {
            inspecting = false;
            hoveredNode = nullptr;
            m_tabMenuOpen = false;
            m_panelMenuOpen = false;
        }
        if (onDockChanged) onDockChanged();
    }

    void close() {
        open = false;
        inspecting = false;
        hoveredNode = nullptr;
        m_tabMenuOpen = false;
        m_panelMenuOpen = false;
        if (onDockChanged) onDockChanged();
    }

    void setDock(Dock dock) {
        if (m_dock == dock) return;
        m_dock = dock;
        m_tabMenuOpen = false;
        m_panelMenuOpen = false;
        if (onDockChanged) onDockChanged();
    }

    Dock dock() const { return m_dock; }

    // Effective docked size. The panel yields before the app drops below
    // 120px, so a shrinking window can never draw the panel at a negative x
    // or y (the old right-only code did exactly that).
    float panelWidth(float winW) const {
        if (m_dock != Dock::Right) return winW;
        const float maxW = std::max(120.0f, winW - 120.0f);
        return std::min(m_panelW, maxW);
    }

    float panelHeight(float winH) const {
        if (m_dock != Dock::Bottom) return winH;
        const float maxH = std::max(120.0f, winH - 120.0f);
        return std::min(m_panelH, maxH);
    }

    // Panel rect in the target window's coordinates. Window mode is always
    // the full undocked window; main-window callers get w == 0.
    void panelBounds(float winW, float winH, float& x, float& y, float& w,
                     float& h) const {
        if (m_dock == Dock::Right) {
            w = panelWidth(winW);
            h = winH;
            x = winW - w;
            y = 0.0f;
        } else if (m_dock == Dock::Bottom) {
            w = winW;
            h = panelHeight(winH);
            x = 0.0f;
            y = winH - h;
        } else {
            w = winW;
            h = winH;
            x = 0.0f;
            y = 0.0f;
        }
    }

    void updatePanelRect(float winW, float winH) {
        panelBounds(winW, winH, m_panelX, m_panelY, m_panelWActual, m_panelHActual);
    }

    bool pointInPanel(float mx, float my, float winW, float winH) const {
        if (!open || m_dock == Dock::Window) return false;
        float x, y, w, h;
        panelBounds(winW, winH, x, y, w, h);
        return mx >= x && mx <= x + w && my >= y && my <= y + h;
    }

    // The 8px grab strip on the docked edge (left for right-dock, top for
    // bottom-dock). Undocked windows use the OS resize border instead.
    bool inResizeZone(float mx, float my, float winW, float winH) const {
        if (!open || m_dock == Dock::Window) return false;
        float x, y, w, h;
        panelBounds(winW, winH, x, y, w, h);
        if (m_dock == Dock::Right)
            return mx >= x - 5.0f && mx <= x + 3.0f && my >= y && my <= y + h;
        return my >= y - 5.0f && my <= y + 3.0f && mx >= x && mx <= x + w;
    }

    void beginResize(float mx, float my) {
        if (!open || m_dock == Dock::Window) return;
        m_resizing = true;
        m_resizeGrabX = mx;
        m_resizeGrabY = my;
    }

    // Keep at least 360px of app beside a right-docked panel and 200px
    // above a bottom-docked panel, but never shrink the panel below its
    // own minimum (tiny windows then favor the panel, as before).
    void dragResize(float mx, float my, float winW, float winH) {
        if (!m_resizing) return;
        if (m_dock == Dock::Right) {
            const float maxW = std::max(kMinPanelW, winW - 360.0f);
            m_panelW = std::min(std::max(winW - mx, kMinPanelW), maxW);
        } else if (m_dock == Dock::Bottom) {
            const float maxH = std::max(kMinPanelH, winH - 200.0f);
            m_panelH = std::min(std::max(winH - my, kMinPanelH), maxH);
        }
    }

    // Short bottom-docked or undocked panels trade the subtitle for content
    // room instead of letting the fixed header eat the viewport.
    bool compactHeader() const {
        return m_panelHActual > 0.0f && m_panelHActual < 260.0f;
    }
    float headerH() const { return compactHeader() ? kCompactHeaderH : kHeaderH; }

    float contentY() const {
        return m_panelY + (compactHeader() ? kCompactContentY : kContentY);
    }
    float contentBottom() const { return m_panelY + m_panelHActual - 8.0f; }
    float contentViewH() const {
        const float h = contentBottom() - contentY();
        return h > 0.0f ? h : 0.0f;
    }
    float tabsY() const {
        return m_panelY + (compactHeader() ? kCompactTabY : kTabY);
    }

    bool innerScrollTab() const { return m_activeTab == 2 || m_activeTab == 3; }

    ScrollState& activeScroll() {
        if (m_activeTab == 2) return m_netScroll;
        if (m_activeTab == 3) return m_logScroll;
        return m_tabScroll[m_activeTab];
    }

    float activeScrollTop() const {
        if (m_activeTab == 2 || m_activeTab == 3) return logViewTop();
        return contentY();
    }

    float activeScrollViewH() const {
        if (m_activeTab == 2 || m_activeTab == 3)
            return std::max(0.0f, contentBottom() - logViewTop());
        return contentViewH();
    }

    float contentScroll() const {
        if (innerScrollTab()) return 0.0f;
        return m_tabScroll[m_activeTab].scroll;
    }

    void clampScroll(ScrollState& ss) {
        const float maxScroll = std::max(0.0f, ss.contentH - ss.viewH);
        if (ss.scroll < 0.0f) ss.scroll = 0.0f;
        if (ss.scroll > maxScroll) ss.scroll = maxScroll;
    }

    void toggleInspect() {
        inspecting = !inspecting;
        if (!inspecting) hoveredNode = nullptr;
    }

    void selectHovered() {
        if (hoveredNode) {
            selectedNode = hoveredNode;
            inspecting = false;
        }
    }

    void cancelInspect() {
        inspecting = false;
        hoveredNode = nullptr;
        selectedNode = nullptr;
    }

    void clearSelection() { selectedNode = nullptr; }

    void clearRepaintTimers() { m_repaintTimers.clear(); }

    // Apply a status message from the dev driver. `building` is sent when a
    // compile starts and again (false) when the IR/status settles, so the
    // spinner never depends on a single optimistic click.
    void setLogicStatus(bool stale, bool building) {
        logicStale = stale;
        logicBuilding = building;
        if (!building) {
            m_buildStarted = 0.0f;
            logicFailed = false;
            m_buildFailTimer = 0.0f;
        }
    }

    void logicBuildFailed() {
        logicBuilding = false;
        logicFailed = true;
        m_buildFailTimer = 10.0f;
        m_buildStarted = 0.0f;
    }

    // True while the overlay needs a frame (hover animation, spinner, toast).
    bool wantsFrame() const {
        if (logicBuilding || m_buildDragging || m_toastTimer > 0.0f) return true;
        if (m_buildHover || m_buildHoverT > 0.01f) return true;
        return logicFailed && m_buildFailTimer > 0.0f;
    }

    void requestBuild() {
        if (logicBuilding) return;
        logicBuilding = true;
        logicFailed = false;
        m_buildFailTimer = 0.0f;
        m_buildStarted = 0.0f;
        if (onBuildLogic) onBuildLogic();
    }

    float availableRight(float winW) const {
        if (!open || m_dock == Dock::Window) return winW;
        return m_dock == Dock::Right ? winW - panelWidth(winW) : winW;
    }

    float availableBottom(float winH) const {
        if (!open || m_dock != Dock::Bottom) return winH;
        return winH - panelHeight(winH);
    }

    // Collapsed icon square. Stored positions are clamped so a resized window
    // or an open DevTools panel can never hide the control off-screen.
    void buildIconRect(float winW, float winH, float& x, float& y) const {
        float right = availableRight(winW);
        float bottom = availableBottom(winH);
        float sx = buildX < 0.0f ? right - kBuildSize - kBuildMargin : buildX;
        float sy = buildY < 0.0f ? bottom - kBuildSize - kBuildMargin : buildY;
        float maxX = std::max(8.0f, right - kBuildSize - 8.0f);
        float maxY = std::max(8.0f, bottom - kBuildSize - 8.0f);
        x = std::min(std::max(sx, 8.0f), maxX);
        y = std::min(std::max(sy, 8.0f), maxY);
    }

    bool buildExpandsLeft(float winW, float winH) const {
        float ix, iy;
        buildIconRect(winW, winH, ix, iy);
        return ix + kBuildSize - kBuildExpandedW >= 0.0f;
    }

    // Pill rect for the current hover animation. The icon stays anchored while
    // the label grows toward whichever side has room.
    void buildPillRect(float winW, float winH, float& x, float& y, float& w) const {
        float ix, iy;
        buildIconRect(winW, winH, ix, iy);
        float t = std::min(1.0f, std::max(0.0f, m_buildHoverT));
        w = kBuildSize + (kBuildExpandedW - kBuildSize) * t;
        x = (ix + kBuildSize - w >= 0.0f) ? ix + kBuildSize - w : ix;
        y = iy;
    }

    bool handleBuildButtonMove(float mx, float my, float winW, float winH) {
        mouseX = mx;
        mouseY = my;
        if (m_buildDragging) {
            float nx = mx - m_buildGrabX;
            float ny = my - m_buildGrabY;
            float right = availableRight(winW);
            float bottom = availableBottom(winH);
            float maxX = std::max(8.0f, right - kBuildSize - 8.0f);
            float maxY = std::max(8.0f, bottom - kBuildSize - 8.0f);
            nx = std::min(std::max(nx, 8.0f), maxX);
            ny = std::min(std::max(ny, 8.0f), maxY);
            if (std::fabs(mx - m_buildPressX) > 4.0f ||
                std::fabs(my - m_buildPressY) > 4.0f) {
                m_buildDragMoved = true;
            }
            if (std::fabs(nx - buildX) > 0.01f || std::fabs(ny - buildY) > 0.01f) {
                buildX = nx;
                buildY = ny;
                return true;
            }
            return false;
        }
        float x, y, w;
        buildPillRect(winW, winH, x, y, w);
        bool inside = mx >= x && mx <= x + w && my >= y && my <= y + kBuildSize;
        if (inside != m_buildHover) {
            m_buildHover = inside;
            return true;
        }
        return false;
    }

    bool handleToastClick(float mx, float my, float winW) {
        if (m_toastTimer <= 0.0f || m_toastText.empty()) return false;
        float x, y, w, h;
        toastRect(winW, x, y, w, h);
        float bx = x + w - 34.0f, by = y + 11.0f, bs = 24.0f;
        if (mx >= bx && mx <= bx + bs && my >= by && my <= by + bs) {
            m_toastTimer = 0.0f;
            return true;
        }
        return false;
    }

    bool handleBuildButtonMouse(float mx, float my, float winW, float winH, bool pressed) {
        float x, y, w;
        buildPillRect(winW, winH, x, y, w);
        bool inside = mx >= x && mx <= x + w && my >= y && my <= y + kBuildSize;
        if (pressed) {
            if (!inside) return false;
            float ix, iy;
            buildIconRect(winW, winH, ix, iy);
            bool onIcon = mx >= ix && mx <= ix + kBuildSize &&
                          my >= iy && my <= iy + kBuildSize;
            if (onIcon && !logicBuilding) {
                m_buildDragging = true;
                m_buildDragMoved = false;
                m_buildGrabX = mx - ix;
                m_buildGrabY = my - iy;
                m_buildPressX = mx;
                m_buildPressY = my;
                m_buildHover = true;
            } else if (!onIcon && !logicBuilding) {
                requestBuild();
            }
            return true;
        }
        if (m_buildDragging) {
            m_buildDragging = false;
            if (m_buildDragMoved) {
                saveConfig(winW, winH);
            } else {
                requestBuild();
            }
            return true;
        }
        return inside;
    }

    // ── DevTools config (.morph/devtools.json) ──
    void loadConfig(const std::string& path, float winW, float winH) {
        m_configPath = path;
        std::ifstream f(path);
        if (!f.good()) {
            saveConfig(winW, winH);
            return;
        }
        std::string text, line;
        while (std::getline(f, line)) text += line + "\n";
        try {
            JsonValue root = JsonValue::parse(text);
            if (root.has("auto_build_logic"))
                autoBuildLogic = root["auto_build_logic"].asBool();
            if (root.has("show_element_tooltip"))
                m_showElementTooltip = root["show_element_tooltip"].asBool();
            else if (root.has("show_box_labels"))
                m_showElementTooltip = root["show_box_labels"].asBool();
            if (root.has("show_layout_overlay"))
                m_showLayoutOverlay = root["show_layout_overlay"].asBool();
            if (root.has("dock")) {
                const std::string dock = root["dock"].asString();
                if (dock == "bottom") m_dock = Dock::Bottom;
                else if (dock == "window") m_dock = Dock::Window;
                else m_dock = Dock::Right;
            }
            if (root.has("panel_width")) {
                const float w = root["panel_width"].asFloat();
                if (w >= kMinPanelW) m_panelW = w;
            }
            if (root.has("panel_height")) {
                const float h = root["panel_height"].asFloat();
                if (h >= kMinPanelH) m_panelH = h;
            }
            if (root.has("build_button")) {
                const JsonValue& b = root["build_button"];
                if (b.has("x")) buildX = b["x"].asFloat();
                if (b.has("y")) buildY = b["y"].asFloat();
            }
            if (root.has("window")) {
                const JsonValue& w = root["window"];
                float sw = w.has("width") ? w["width"].asFloat() : winW;
                float sh = w.has("height") ? w["height"].asFloat() : winH;
                if (sw > 1.0f && sh > 1.0f) {
                    buildX *= winW / sw;
                    buildY *= winH / sh;
                }
            }
        } catch (std::exception&) {
            // Corrupt config: keep defaults; the next drag/toggle rewrites it.
        }
    }

    void saveConfig(float winW, float winH) {
        if (m_configPath.empty()) return;
        float ix, iy;
        buildIconRect(winW, winH, ix, iy);
        std::error_code ec;
        std::filesystem::path path(m_configPath);
        if (path.has_parent_path())
            std::filesystem::create_directories(path.parent_path(), ec);
        std::ofstream f(m_configPath, std::ios::trunc);
        if (!f.good()) return;
        const char* dock = m_dock == Dock::Bottom ? "bottom"
                           : m_dock == Dock::Window ? "window"
                                                    : "right";
        f << "{\n"
          << "  \"version\": 2,\n"
          << "  \"auto_build_logic\": " << (autoBuildLogic ? "true" : "false") << ",\n"
          << "  \"show_element_tooltip\": " << (m_showElementTooltip ? "true" : "false")
          << ",\n"
          << "  \"show_layout_overlay\": " << (m_showLayoutOverlay ? "true" : "false") << ",\n"
          << "  \"dock\": \"" << dock << "\",\n"
          << "  \"panel_width\": " << m_panelW << ",\n"
          << "  \"panel_height\": " << m_panelH << ",\n"
          << "  \"build_button\": { \"x\": " << ix << ", \"y\": " << iy << " },\n"
          << "  \"window\": { \"width\": " << winW << ", \"height\": " << winH << " }\n"
          << "}\n";
    }

    void noteRepaint(MorphNode* n) {
        if (n) m_repaintTimers[n] = 0.35f;
    }

    void showToast(int level, const std::string& msg) {
        m_toastLevel = level;
        m_toastText = msg.size() > 96 ? msg.substr(0, 96) + "..." : msg;
        m_toastTimer = 6.0f;
    }

    void addLog(int level, const std::string& msg) {
        devLogAdd(level, msg);
        if (level == LOG_ERROR || level == LOG_WARN)
            showToast(level, msg);
    }

    void scroll(float dy) {
        if (!open) return;
        ScrollState& ss = activeScroll();
        ss.scroll -= dy * 36.0f;
        clampScroll(ss);
    }

    void beginScrollDrag(float mx, float my) {
        ScrollState& ss = activeScroll();
        if (!open || ss.contentH <= ss.viewH) return;
        const float trackX = m_panelX + m_panelWActual - 10.0f;
        const float top = activeScrollTop();
        const float viewH = activeScrollViewH();
        const float thumbH = std::max(24.0f, (viewH / ss.contentH) * viewH);
        const float maxScroll = ss.contentH - viewH;
        const float thumbY = top + (ss.scroll / maxScroll) * (viewH - thumbH);
        if (mx < trackX || mx > trackX + 6.0f || my < top || my > top + viewH) return;
        ss.dragGrabY = (my >= thumbY && my <= thumbY + thumbH)
                           ? my - thumbY
                           : thumbH * 0.5f;
        ss.dragging = true;
        m_dragScroll = &ss;
        m_dragTop = top;
        m_dragViewH = viewH;
        dragScroll(my);
    }

    void dragScroll(float my) {
        if (m_dragScroll == nullptr || !m_dragScroll->dragging) return;
        ScrollState& ss = *m_dragScroll;
        const float viewH = m_dragViewH;
        if (viewH <= 0.0f || ss.contentH <= viewH) return;
        const float thumbH = std::max(24.0f, (viewH / ss.contentH) * viewH);
        const float maxScroll = ss.contentH - viewH;
        float thumbY = my - ss.dragGrabY;
        if (thumbY < m_dragTop) thumbY = m_dragTop;
        if (thumbY > m_dragTop + viewH - thumbH) thumbY = m_dragTop + viewH - thumbH;
        ss.scroll = (thumbY - m_dragTop) / (viewH - thumbH) * maxScroll;
        clampScroll(ss);
    }

    void endLogDrag() {
        for (ScrollState& state : m_tabScroll) state.dragging = false;
        m_logScroll.dragging = false;
        m_netScroll.dragging = false;
        m_dragScroll = nullptr;
    }

    void handleCursorPos(float mx, float my, float winW, float winH) {
        (void)winW;
        (void)winH;
        if (m_dragScroll != nullptr && m_dragScroll->dragging) dragScroll(my);
    }

    void updateHover(MorphNode* root) {
        if (!inspecting || !root) {
            hoveredNode = nullptr;
            return;
        }
        hoveredNode = root->hitTest(mouseX, mouseY);
    }

    // 3-dot button in the header opens the panel/dock menu.
    void headerMenuRect(float& x, float& y, float& s) const {
        s = compactHeader() ? 24.0f : 26.0f;
        x = m_panelX + m_panelWActual - 12.0f - s;
        y = m_panelY + (compactHeader() ? 8.0f : 14.0f);
    }

    // 3-dot button at the right edge of the tab strip opens the tab menu.
    // Only drawn while at least one tab is hidden.
    void tabMenuButtonRect(float& x, float& y, float& w, float& h) const {
        w = 30.0f;
        h = kTabH;
        x = m_panelX + m_panelWActual - 10.0f - w;
        y = tabsY();
    }

    // Visible pill strip. When overflow is active the strip yields room for
    // the 3-dot button; otherwise the pills span the full panel width.
    void tabStripRects(float& stripX, float& stripW, float& menuX) const {
        stripX = m_panelX + 10.0f;
        const float total = m_panelWActual - 20.0f;
        stripW = m_tabOverflow ? total - 34.0f : total;
        menuX = stripX + total - 30.0f;
    }

    void panelMenuLayout(float& x, float& y, float& w, float& h) const {
        w = 214.0f;
        const float itemH = 28.0f;
        h = itemH * 4.0f + 10.0f;
        x = m_panelX + m_panelWActual - 12.0f - w;
        y = m_panelY + headerH() + 6.0f;
        if (y + h > m_panelY + m_panelHActual - 4.0f)
            y = m_panelY + headerH() - h - 6.0f;
        if (y < m_panelY + 4.0f) y = m_panelY + 4.0f;
    }

    void tabMenuLayout(float& x, float& y, float& w, float& h) const {
        w = 168.0f;
        const float itemH = 28.0f;
        const int hidden = 5 - m_tabCount;
        h = itemH * (float)hidden + 8.0f;
        x = m_panelX + m_panelWActual - 10.0f - w;
        y = tabsY() + kTabH + 6.0f;
        if (y + h > m_panelY + m_panelHActual - 4.0f)
            y = tabsY() - h - 6.0f;
        if (y < m_panelY + 4.0f) y = m_panelY + 4.0f;
    }

    bool handleContextMenus(float mx, float my) {
        if (m_panelMenuOpen) {
            float x, y, w, h;
            panelMenuLayout(x, y, w, h);
            if (mx >= x && mx <= x + w && my >= y && my <= y + h) {
                const int idx = (int)((my - y - 5.0f) / 28.0f);
                if (idx >= 0 && idx < 4) {
                    if (idx == 0) setDock(Dock::Right);
                    else if (idx == 1) setDock(Dock::Bottom);
                    else if (idx == 2) setDock(Dock::Window);
                    else close();
                }
                m_panelMenuOpen = false;
                return true;
            }
            m_panelMenuOpen = false;
            return true; // outside click dismisses, never falls through
        }
        if (m_tabMenuOpen) {
            float x, y, w, h;
            tabMenuLayout(x, y, w, h);
            if (mx >= x && mx <= x + w && my >= y && my <= y + h) {
                const int row = (int)((my - y - 4.0f) / 28.0f);
                int seen = 0;
                int target = -1;
                for (int i = 0; i < kTabCount; ++i) {
                    if (i >= m_tabStart && i < m_tabStart + m_tabCount) continue;
                    if (seen == row) target = i;
                    ++seen;
                }
                if (target >= 0) m_activeTab = target;
                m_tabMenuOpen = false;
                return true;
            }
            m_tabMenuOpen = false;
            return true;
        }
        return false;
    }

    bool handleClick(float mx, float my, float winW, float winH) {
        if (!open) return false;
        updatePanelRect(winW, winH);
        if (handleContextMenus(mx, my)) return true;

        // ── Header 3-dot menu ──
        float hx, hy, hs;
        headerMenuRect(hx, hy, hs);
        if (mx >= hx && mx <= hx + hs && my >= hy && my <= hy + hs) {
            m_panelMenuOpen = !m_panelMenuOpen;
            m_tabMenuOpen = false;
            return true;
        }

        // ── Tabs / overflow control ──
        if (my >= tabsY() && my <= tabsY() + kTabH) {
            float stripX, stripW, menuX;
            tabStripRects(stripX, stripW, menuX);
            if (m_tabOverflow) {
                float mx0, my0, mw, mh;
                tabMenuButtonRect(mx0, my0, mw, mh);
                if (mx >= mx0 && mx <= mx0 + mw) {
                    m_tabMenuOpen = !m_tabMenuOpen;
                    m_panelMenuOpen = false;
                    return true;
                }
            }
            if (mx >= stripX && mx <= stripX + stripW && m_tabCount > 0) {
                if (m_tabOverflow && m_tabCount == 1) {
                    m_tabMenuOpen = true;
                } else {
                    const float segW = (stripW - 6.0f) / (float)m_tabCount;
                    int idx = (int)((mx - stripX - 3.0f) / segW);
                    if (idx < 0) idx = 0;
                    if (idx > m_tabCount - 1) idx = m_tabCount - 1;
                    m_activeTab = m_tabStart + idx;
                    m_tabMenuOpen = false;
                }
                return true;
            }
            return false;
        }

        const float pw = m_panelWActual;
        const float px = m_panelX;
        const float top = contentY();
        const float bottom = contentBottom();
        if (my < top || my > bottom) return false;

        const float scroll = contentScroll();
        const float y0 = top - scroll;

        if (m_activeTab == 0) {
            // Inspect button
            float bx = px + 10, by = y0, bw = pw - 20, bh = 34.0f;
            if (mx >= bx && mx <= bx + bw && my >= by && my <= by + bh && my >= top) {
                toggleInspect();
                return true;
            }
            // Clear selection button (badge row of selected node)
            if (selectedNode) {
                float badgeY = y0 + 42.0f + 22.0f;
                float cx = px + pw - 44.0f, cw = 24.0f, ch = 22.0f;
                if (mx >= cx && mx <= cx + cw && my >= badgeY && my <= badgeY + ch &&
                    my >= top) {
                    clearSelection();
                    return true;
                }
            }
        } else if (m_activeTab == 1) {
#ifdef MORPH_FEATURE_DEV_RENDERER_SWITCH
            // Flash | Forge segmented renderer switch
            float segY = y0 + 52.0f;
            float cW = pw - 20, half = (cW - 6.0f) * 0.5f;
            if (my >= segY && my <= segY + 28.0f && mx >= px + 10 &&
                mx <= px + 10 + cW && my >= top) {
                RenderMode m = (mx < px + 10 + 3.0f + half) ? RenderMode::Flash : RenderMode::Forge;
                setRenderMode(m);
                return true;
            }
#endif
            float toggleY = y0 + renderingToggleOffset();
            if (mx >= px + 10 && mx <= px + pw - 10 && my >= toggleY &&
                my <= toggleY + 30.0f && my >= top) {
                m_showDamage = !m_showDamage;
                return true;
            }
            if (mx >= px + 10 && mx <= px + pw - 10 && my >= toggleY + 28.0f &&
                my <= toggleY + 58.0f && my >= top) {
                m_highlightRepaints = !m_highlightRepaints;
                if (!m_highlightRepaints) m_repaintTimers.clear();
                return true;
            }
            if (mx >= px + 10 && mx <= px + pw - 10 && my >= toggleY + 56.0f &&
                my <= toggleY + 86.0f && my >= top) {
                m_showLayoutOverlay = !m_showLayoutOverlay;
                saveConfig(m_mainWinW, m_mainWinH);
                return true;
            }
            if (mx >= px + 10 && mx <= px + pw - 10 && my >= toggleY + 84.0f &&
                my <= toggleY + 114.0f && my >= top) {
                m_showElementTooltip = !m_showElementTooltip;
                saveConfig(m_mainWinW, m_mainWinH);
                return true;
            }
        } else if (m_activeTab == 2) {
            if (netDetailOpen()) {
                // Back button
                if (mx >= px + 10 && mx <= px + 74 && my >= top && my <= top + 22) {
                    m_selectedNetId = 0;
                    m_netScroll.scroll = 0.0f;
                    return true;
                }
                beginScrollDrag(mx, my);
                if (m_netScroll.dragging) return true;
            } else {
                // Clear requests button
                float cbx = px + pw - 78.0f, cw = 66.0f, ch = 22.0f;
                if (mx >= cbx && mx <= cbx + cw && my >= top && my <= top + ch) {
                    devNetClear();
                    m_netScroll.scroll = 0.0f;
                    return true;
                }
                // Row click → open detail view
                float listTop = logViewTop();
                float rowH = 24.0f;
                if (my >= listTop && my <= bottom && mx >= px + 8 &&
                    mx <= px + pw - 14.0f) {
                    auto entries = devNetSnapshot();
                    int idx = (int)((my - listTop + m_netScroll.scroll) / rowH);
                    if (idx >= 0 && idx < (int)entries.size()) {
                        m_selectedNetId = entries[idx].id;
                        m_netScroll.scroll = 0.0f;
                        return true;
                    }
                }
                beginScrollDrag(mx, my);
                if (m_netScroll.dragging) return true;
            }
        } else if (m_activeTab == 3) {
            // Clear logs button
            float cbx = px + pw - 78.0f, cw = 66.0f, ch = 22.0f;
            if (mx >= cbx && mx <= cbx + cw && my >= top && my <= top + ch) {
                devLogClear();
                m_logScroll.scroll = 0.0f;
                return true;
            }
            beginScrollDrag(mx, my);
            if (m_logScroll.dragging) return true;
        } else if (m_activeTab == 4) {
            // Primary "Build logic" button
            if (mx >= px + 10 && mx <= px + pw - 10 && my >= y0 + 108.0f &&
                my <= y0 + 150.0f && my >= top) {
                requestBuild();
                return true;
            }
            // Auto-build switch row
            if (mx >= px + 10 && mx <= px + pw - 10 && my >= y0 + 158.0f &&
                my <= y0 + 222.0f && my >= top) {
                autoBuildLogic = !autoBuildLogic;
                if (onSetAutoBuild) onSetAutoBuild(autoBuildLogic);
                saveConfig(winW, winH);
                return true;
            }
        }

        if (!innerScrollTab()) {
            beginScrollDrag(mx, my);
            if (activeScroll().dragging) return true;
        }
        return false;
    }

    void render(GLRenderer& r, float winW, float winH, DirtyStats& ds) {
        m_frameCount++;
        m_lastStats = ds;
        m_mainWinW = winW;
        m_mainWinH = winH;

        // ── Frame timing ──
        auto now = std::chrono::steady_clock::now();
        if (m_lastFrameNow.time_since_epoch().count() != 0) {
            double t = std::chrono::duration<double>(now - m_lastFrameNow).count();
            if (t > 0.25) t = 0.25;
            m_lastDt = (float)t;
            m_smoothedMs = m_smoothedMs * 0.92f + (float)(t * 1000.0) * 0.08f;
            m_smoothedFps = m_smoothedMs > 0.01f ? 1000.0f / m_smoothedMs : 0.0f;
        }
        m_lastFrameNow = now;

        // ── Decay timers ──
        if (m_lastDt > 0.0f) {
            for (auto it = m_repaintTimers.begin(); it != m_repaintTimers.end();) {
                it->second -= m_lastDt;
                if (it->second <= 0.0f) it = m_repaintTimers.erase(it);
                else ++it;
            }
            if (m_toastTimer > 0.0f) m_toastTimer -= m_lastDt;
            if (m_buildFailTimer > 0.0f) {
                m_buildFailTimer -= m_lastDt;
                if (m_buildFailTimer <= 0.0f) {
                    m_buildFailTimer = 0.0f;
                    logicFailed = false;
                }
            }
        }

        // ── Floating build control animation ──
        float hoverTarget = m_buildHover ? 1.0f : 0.0f;
        if (m_lastDt > 0.0f) {
            float step = std::min(1.0f, m_lastDt * 14.0f);
            m_buildHoverT += (hoverTarget - m_buildHoverT) * step;
            if (std::fabs(hoverTarget - m_buildHoverT) < 0.002f)
                m_buildHoverT = hoverTarget;
        } else if (m_buildHover) {
            m_buildHoverT = 1.0f;
        }
        if (logicBuilding) {
            m_buildSpin += m_lastDt * 2.6f;
            m_buildStarted += m_lastDt;
            // The driver replies after every build; this is only a last-resort
            // guard so a dead socket can never leave the spinner forever.
            if (m_buildStarted > 300.0f) {
                logicBuilding = false;
                logicFailed = true;
                m_buildFailTimer = 10.0f;
                showToast(LOG_ERROR, "Logic build timed out — check the terminal");
            }
        }

        // ── Repaint flash overlays ──
        if (m_highlightRepaints) {
            for (auto& [n, t] : m_repaintTimers) {
                if (n && t > 0.0f) drawFlash(r, n, t);
            }
        }

        // ── Toast (shown even while the panel is closed) ──
        drawToast(r, winW);

        // ── Floating manual-build button (dev-only chrome, always visible) ──
        drawBuildButton(r, winW, winH);

        if (!open) return;

        if (inspecting && hoveredNode && hoveredNode != selectedNode)
            drawOverlay(r, hoveredNode, false);
        if (selectedNode)
            drawOverlay(r, selectedNode, true);

        // Undocked panels render in their own window via renderPanel().
        if (m_dock != Dock::Window) drawPanel(r, winW, winH);
    }

    /// Draw only the panel into its own window (no app overlays, toast, or
    /// floating build control). Called with that window's GL context current.
    void renderPanel(GLRenderer& r, float winW, float winH) {
        if (!open) return;
        drawPanel(r, winW, winH);
    }

private:
    static float screenY(MorphNode* n) {
        float sy = n->y;
        for (auto* p = n->parent; p; p = p->parent) {
            if (p->scrollYEnabled) sy -= p->scrollY;
        }
        return sy;
    }
    static float screenX(MorphNode* n) {
        float sx = n->x;
        for (auto* p = n->parent; p; p = p->parent) {
            if (p->scrollXEnabled) sx -= p->scrollX;
        }
        return sx;
    }

    void drawFlash(GLRenderer& r, MorphNode* n, float t) {
        float a = std::min(1.0f, t * 4.0f) * 0.28f;
        float col[4] = {0.15f, 1.0f, 0.35f, a};
        r.drawRect(n->x, screenY(n), n->w, n->h, col);
    }

    void toastRect(float winW, float& x, float& y, float& w, float& h) const {
        w = std::min(winW - 40.0f, 640.0f);
        x = (winW - w) * 0.5f;
        y = 12.0f;
        h = 46.0f;
    }

    void drawToast(GLRenderer& r, float winW) {
        if (m_toastTimer <= 0.0f || m_toastText.empty()) return;
        float x, y, w, h;
        toastRect(winW, x, y, w, h);
        float bg[4] = {0.086f, 0.094f, 0.122f, 0.97f};
        r.drawRoundedRect(x, y, w, h, inspRadii(10), bg);
        float border[4] = {0.16f, 0.18f, 0.24f, 1.0f};
        r.drawBorderRing(x, y, w, h, inspRadii(10), 1.0f, border);

        float edge[4] = {0.486f, 0.416f, 0.961f, 1.0f};
        switch (m_toastLevel) {
            case LOG_ERROR: edge[0] = 0.95f; edge[1] = 0.32f; edge[2] = 0.22f; break;
            case LOG_WARN:  edge[0] = 0.95f; edge[1] = 0.70f; edge[2] = 0.20f; break;
            case LOG_OK:    edge[0] = 0.12f; edge[1] = 0.79f; edge[2] = 0.54f; break;
            default: break;
        }
        r.drawRoundedRect(x + 8, y + 9, 4, h - 18, inspRadii(2), edge);

        // Close affordance. The toast is the only chrome that overlays app
        // content, so it must be dismissible without waiting for the timer.
        float bx = x + w - 34.0f, by = y + 11.0f, bs = 24.0f;
        bool closeHover = mouseX >= bx && mouseX <= bx + bs &&
                          mouseY >= by && mouseY <= by + bs;
        if (closeHover) {
            float hover[4] = {1.0f, 1.0f, 1.0f, 0.08f};
            r.drawRoundedRect(bx, by, bs, bs, inspRadii(6), hover);
        }
        float xc[4] = {0.60f, 0.63f, 0.72f, 1.0f};
        if (closeHover) { xc[0] = 0.95f; xc[1] = 0.96f; xc[2] = 1.0f; }
        drawTextAt(r, "\xC3\x97", bx + 6.5f, by + 2.0f, xc, 15.0f,
                   CSS::FontWeight::Bold);

        // Keep the message clear of the close button on narrow windows.
        std::string text = m_toastText;
        float maxW = w - 64.0f;
        while (!text.empty() &&
               r.measureTextWidth(text, 12.0f, CSS::FontWeight::Normal) > maxW) {
            text.pop_back();
        }
        if (text.size() != m_toastText.size()) text += "...";
        float tc[4] = {0.90f, 0.91f, 0.95f, 1.0f};
        drawTextAt(r, text, x + 20, y + 13.0f, tc, 12.0f, CSS::FontWeight::Normal);
        float hint[4] = {0.50f, 0.52f, 0.62f, 1.0f};
        drawTextAt(r, "Press F12 for details", x + 20, y + 29.0f, hint, 10.0f,
                   CSS::FontWeight::Normal);
    }

    // ── Inspect overlay geometry ──
    // Local-space box metrics from the latest layout pass (auto margins and
    // resolved percentages included — the values users actually see).
    struct BoxMetrics
    {
        float ml = 0, mr = 0, mt = 0, mb = 0;
        float pl = 0, pr = 0, pt = 0, pb = 0;
        float bw = 0;
        float w = 0, h = 0;
        float pdx = 0, pdy = 0, pdw = 0, pdh = 0;
        float cx = 0, cy = 0, cw = 0, ch = 0;
        float mx = 0, my = 0, mw = 0, mh = 0;
    };

    static BoxMetrics measureBox(MorphNode* n)
    {
        BoxMetrics b;
        b.ml = n->m_computedMargin[3];
        b.mr = n->m_computedMargin[1];
        b.mt = n->m_computedMargin[0];
        b.mb = n->m_computedMargin[2];
        b.pl = n->m_computedPadding[3];
        b.pr = n->m_computedPadding[1];
        b.pt = n->m_computedPadding[0];
        b.pb = n->m_computedPadding[2];
        b.w = n->w;
        b.h = n->h;
#ifdef MORPH_FEATURE_BORDER
        b.bw = n->resolvedBorderWidth();
#endif
        b.pdx = b.bw;
        b.pdy = b.bw;
        b.pdw = std::max(0.0f, b.w - b.bw * 2.0f);
        b.pdh = std::max(0.0f, b.h - b.bw * 2.0f);
        b.cx = b.pdx + b.pl;
        b.cy = b.pdy + b.pt;
        b.cw = std::max(0.0f, b.pdw - b.pl - b.pr);
        b.ch = std::max(0.0f, b.pdh - b.pt - b.pb);
        b.mx = -b.ml;
        b.my = -b.mt;
        b.mw = b.w + b.ml + b.mr;
        b.mh = b.h + b.mt + b.mb;
        return b;
    }

    /// Accumulated local-to-screen matrix, matching flatten.cpp:
    /// A(node) = A(parent) × S(parent scroll) × T(rel) × T(origin) × M × T(-origin).
    /// The selection overlay must use this or a rotated element is outlined
    /// at its untransformed layout box (the old behavior).
    static void worldMatrix(MorphNode* n, float out[16])
    {
#ifdef MORPH_FEATURE_TRANSFORM
        // Layout resolves % transforms, but a flex/grid parent can stretch
        // the item after its own pass. Same safety net flatten.cpp uses, so
        // the overlay never reads a matrix resolved for the old box size.
        morph::resolveCssTransform(n->style, n->w, n->h);
#endif
        float parentAcc[16];
        if (n->parent)
        {
            worldMatrix(n->parent, parentAcc);
            float sx = n->parent->effScrollX(n->parent->w);
            float sy = n->parent->effScrollY(n->parent->h);
            float scroll[16];
            morph::mat4Identity(scroll);
            scroll[12] = -sx;
            scroll[13] = -sy;
            float tmp[16];
            morph::mat4Multiply(tmp, parentAcc, scroll);
            memcpy(parentAcc, tmp, sizeof(float) * 16);
        }
        else
        {
            morph::mat4Identity(parentAcc);
        }

        float rel[16];
        morph::mat4Identity(rel);
        rel[12] = n->x - (n->parent ? n->parent->x : 0.0f);
        rel[13] = n->y - (n->parent ? n->parent->y : 0.0f);
        float acc[16];
        morph::mat4Multiply(acc, parentAcc, rel);
#ifdef MORPH_FEATURE_TRANSFORM
        if (n->style.transformSet)
        {
            float ox = n->style.originX * n->w;
            float oy = n->style.originY * n->h;
            float t0[16], t1[16], t2[16];
            morph::mat4Identity(t0);
            t0[12] = ox;
            t0[13] = oy;
            morph::mat4Identity(t1);
            t1[12] = -ox;
            t1[13] = -oy;
            morph::mat4Multiply(t2, acc, t0);
            morph::mat4Multiply(t0, t2, n->style.matrix);
            morph::mat4Multiply(acc, t0, t1);
        }
#endif
        memcpy(out, acc, sizeof(float) * 16);
    }

    static void mapPoint(const float m[16], float x, float y, float& sx, float& sy)
    {
        float sz = 0.0f;
        if (!morph::mat4TransformPoint(m, x, y, 0.0f, sx, sy, sz))
        {
            sx = x;
            sy = y;
        }
    }

    static void boundsOf(const float m[16], float x, float y, float w, float h,
                         float& minX, float& minY, float& maxX, float& maxY)
    {
        minX = minY = 1.0e30f;
        maxX = maxY = -1.0e30f;
        const float pts[4][2] = {{x, y}, {x + w, y}, {x, y + h}, {x + w, y + h}};
        for (const auto& p : pts)
        {
            float px, py;
            mapPoint(m, p[0], p[1], px, py);
            minX = std::min(minX, px);
            minY = std::min(minY, py);
            maxX = std::max(maxX, px);
            maxY = std::max(maxY, py);
        }
    }

    static void fmtPx(char* out, size_t n, float v)
    {
        float rounded = std::round(v);
        if (std::fabs(v - rounded) < 0.05f)
            snprintf(out, n, "%.0f", rounded);
        else
            snprintf(out, n, "%.1f", v);
    }

    /// CSS shorthand for four side values, exactly how browsers surface
    /// margin/padding in computed styles: one, two, three, or four numbers.
    static void fmtSides(char* out, size_t n, float top, float right, float bottom, float left)
    {
        char t[16], r[16], b[16], l[16];
        fmtPx(t, sizeof(t), top);
        fmtPx(r, sizeof(r), right);
        fmtPx(b, sizeof(b), bottom);
        fmtPx(l, sizeof(l), left);
        if (!strcmp(t, r) && !strcmp(t, b) && !strcmp(t, l))
            snprintf(out, n, "%s", t);
        else if (!strcmp(t, b) && !strcmp(r, l))
            snprintf(out, n, "%s %s", t, r);
        else if (!strcmp(r, l))
            snprintf(out, n, "%s %s %s", t, r, b);
        else
            snprintf(out, n, "%s %s %s %s", t, r, b, l);
    }

    static void drawOutline(GLRenderer& r, float x, float y, float w, float h, float t,
                            float color[4])
    {
        if (w <= 0.0f || h <= 0.0f) return;
        float th = std::max(0.5f, t);
        r.drawRect(x, y, w, th, color);
        r.drawRect(x, y + h - th, w, th, color);
        r.drawRect(x, y, th, h, color);
        r.drawRect(x + w - th, y, th, h, color);
    }

    static void drawDashedH(GLRenderer& r, float x, float y, float len, float t, float dash,
                            float gap, float color[4])
    {
        for (float p = 0.0f; p < len; p += dash + gap)
            r.drawRect(x + p, y, std::min(dash, len - p), t, color);
    }

    static void drawDashedV(GLRenderer& r, float x, float y, float len, float t, float dash,
                            float gap, float color[4])
    {
        for (float p = 0.0f; p < len; p += dash + gap)
            r.drawRect(x, y + p, t, std::min(dash, len - p), color);
    }

    static void drawDashedOutline(GLRenderer& r, float x, float y, float w, float h, float t,
                                  float dash, float gap, float color[4])
    {
        if (w <= 0.0f || h <= 0.0f) return;
        float th = std::max(0.5f, t);
        drawDashedH(r, x, y, w, th, dash, gap, color);
        drawDashedH(r, x, y + h - th, w, th, dash, gap, color);
        drawDashedV(r, x, y, h, th, dash, gap, color);
        drawDashedV(r, x + w - th, y, h, th, dash, gap, color);
    }

    /// Dark halo under the accent line. A single blue edge disappears on
    /// blue/dark app surfaces; the near-black under-stroke keeps the same
    /// browser-style blue readable on light and dark backgrounds alike.
    static void drawHaloOutline(GLRenderer& r, float x, float y, float w, float h, float t,
                                float color[4])
    {
        float halo[4] = {0.0f, 0.0f, 0.0f, 0.55f};
        drawOutline(r, x - 1.0f, y - 1.0f, w + 2.0f, h + 2.0f, t + 2.0f, halo);
        drawOutline(r, x, y, w, h, t, color);
    }

    static void drawHaloDashedOutline(GLRenderer& r, float x, float y, float w, float h, float t,
                                      float dash, float gap, float color[4])
    {
        float halo[4] = {0.0f, 0.0f, 0.0f, 0.50f};
        drawDashedOutline(r, x - 1.0f, y - 1.0f, w + 2.0f, h + 2.0f, t + 2.0f, dash, gap, halo);
        drawDashedOutline(r, x, y, w, h, t, dash, gap, color);
    }

    static void drawHaloDashedH(GLRenderer& r, float x, float y, float len, float t, float dash,
                                float gap, float color[4])
    {
        float halo[4] = {0.0f, 0.0f, 0.0f, 0.50f};
        drawDashedH(r, x, y - 1.0f, len, t + 2.0f, dash, gap, halo);
        drawDashedH(r, x, y, len, t, dash, gap, color);
    }

    static void drawHaloDashedV(GLRenderer& r, float x, float y, float len, float t, float dash,
                                float gap, float color[4])
    {
        float halo[4] = {0.0f, 0.0f, 0.0f, 0.50f};
        drawDashedV(r, x - 1.0f, y, len, t + 2.0f, dash, gap, halo);
        drawDashedV(r, x, y, len, t, dash, gap, color);
    }

    /// Keep overlay chrome inside the app viewport and clear of a docked
    /// panel, so labels never disappear under the DevTools chrome.
    void overlayLimits(float& maxX, float& maxY) const
    {
        maxX = m_mainWinW - 6.0f;
        maxY = m_mainWinH - 6.0f;
        if (open && dock() == Dock::Right && m_panelWActual > 0.0f)
            maxX = std::min(maxX, m_panelX - 6.0f);
        if (open && dock() == Dock::Bottom && m_panelHActual > 0.0f)
            maxY = std::min(maxY, m_panelY - 6.0f);
    }

    void clampOverlayRect(float w, float h, float& x, float& y) const
    {
        float limX, limY;
        overlayLimits(limX, limY);
        float hiX = std::max(4.0f, limX - w);
        float hiY = std::max(4.0f, limY - h);
        x = std::min(std::max(x, 4.0f), hiX);
        y = std::min(std::max(y, 4.0f), hiY);
    }

    struct FlowItem
    {
        float x = 0, y = 0, w = 0, h = 0;
    };

    static void collectFlowItems(MorphNode* parent, float originX, float originY,
                                 std::vector<FlowItem>& out)
    {
        for (auto* c : parent->children)
        {
            if (c->style.display == CSS::Display::None) continue;
            if (c->isLayoutTransparent())
            {
                collectFlowItems(c, originX, originY, out);
                continue;
            }
            out.push_back({c->x - originX, c->y - originY, c->w, c->h});
        }
    }

    /// Blue browser-style layout flow overlay: content box, item boxes,
    /// flex main/cross axes with spacing bands, or inferred grid tracks.
    /// Returns the chip label (empty for plain block/inline containers).
    std::string drawLayoutFlow(GLRenderer& r, MorphNode* n, float ox, float oy,
                               const BoxMetrics& b)
    {
        std::vector<FlowItem> items;
        collectFlowItems(n, n->x, n->y, items);

        float blue[4] = {0.38f, 0.74f, 1.0f, 0.98f};
        float blueSoft[4] = {0.38f, 0.74f, 1.0f, 0.70f};
        float tint[4] = {0.38f, 0.74f, 1.0f, 0.07f};
        float childFill[4] = {0.38f, 0.74f, 1.0f, 0.09f};
        float gapCol[4] = {0.65f, 0.45f, 1.0f, 0.28f};
        float gapEdge[4] = {0.65f, 0.45f, 1.0f, 0.75f};
        float cbx = ox + b.cx, cby = oy + b.cy;

        bool flex = false;
        bool grid = false;
#ifdef MORPH_FEATURE_FLEX
        flex = n->style.display == CSS::Display::Flex;
#endif
#ifdef MORPH_FEATURE_GRID
        grid = n->style.display == CSS::Display::Grid;
#endif

        std::string label;
        char buf[220];

#ifdef MORPH_FEATURE_GRID
        if (grid)
        {
            // Track lines inferred from item edges: every aligned edge is a
            // boundary, so minmax()/fr templates are visible even though the
            // resolved track list is not persisted on the node.
            //
            // collectFlowItems() reports boxes relative to the container's
            // border box, but the track grid is measured against the content
            // box. Shift by the border+padding offset first; otherwise every
            // line lands one inset too far and invents phantom tracks.
            auto trackX = [&](float v) {
                return std::max(0.0f, std::min(b.cw, v - b.cx));
            };
            auto trackY = [&](float v) {
                return std::max(0.0f, std::min(b.ch, v - b.cy));
            };
            std::vector<float> xs, ys;
            for (auto& it : items)
            {
                xs.push_back(trackX(it.x));
                xs.push_back(trackX(it.x + it.w));
                ys.push_back(trackY(it.y));
                ys.push_back(trackY(it.y + it.h));
            }
            xs.push_back(0.0f);
            xs.push_back(b.cw);
            ys.push_back(0.0f);
            ys.push_back(b.ch);
            auto uniqueSorted = [](std::vector<float>& v) {
                std::sort(v.begin(), v.end());
                v.erase(std::unique(v.begin(), v.end(),
                                    [](float a, float c) { return std::fabs(a - c) < 1.0f; }),
                        v.end());
            };
            uniqueSorted(xs);
            uniqueSorted(ys);
            for (size_t i = 0; i + 1 < xs.size(); i++)
                if (i % 2 == 0)
                    r.drawRect(cbx + xs[i], cby, xs[i + 1] - xs[i], b.ch, tint);
            for (size_t i = 0; i + 1 < ys.size(); i++)
                if (i % 2 == 0)
                    r.drawRect(cbx, cby + ys[i], b.cw, ys[i + 1] - ys[i], tint);
            for (float x : xs)
                drawDashedV(r, cbx + x, cby, b.ch, 1.0f, 4.0f, 4.0f, blueSoft);
            for (float y : ys)
                drawDashedH(r, cbx, cby + y, b.cw, 1.0f, 4.0f, 4.0f, blueSoft);

            UnitEnv colEnv = n->unitEnv(b.cw, &r);
            UnitEnv rowEnv = n->unitEnv(b.ch, &r);
            const CssLength& cg = n->style.columnGapSet ? n->style.columnGap : n->style.gap;
            const CssLength& rg = n->style.rowGapSet ? n->style.rowGap : n->style.gap;
            char cgs[16], rgs[16];
            fmtPx(cgs, sizeof(cgs), resolveUnits(cg, colEnv));
            fmtPx(rgs, sizeof(rgs), resolveUnits(rg, rowEnv));
            // Boundaries alternate track-start / track-end, so the boundary
            // count is twice the track count (with a possible extra content
            // edge). Do not count edges directly: left+right+gap edges made
            // a 2-column grid read as 3 or 4 tracks.
            int cols = std::max(1, (int)(xs.size() / 2));
            int rows = std::max(1, (int)(ys.size() / 2));
            snprintf(buf, sizeof(buf), "grid \xC2\xB7 %d \xC3\x97 %d \xC2\xB7 gap %s / %s",
                     cols, rows, cgs, rgs);
            label = buf;
        }
#endif

#ifdef MORPH_FEATURE_FLEX
        if (flex)
        {
            CSS::FlexDirection dir = n->style.flexDirection;
            bool row = dir == CSS::FlexDirection::Row || dir == CSS::FlexDirection::RowReverse;
            bool reverse =
                dir == CSS::FlexDirection::RowReverse || dir == CSS::FlexDirection::ColumnReverse;
            bool wrap = n->style.flexWrap != CSS::FlexWrap::Nowrap;
            float mcx = cbx + b.cw * 0.5f;
            float mcy = cby + b.ch * 0.5f;

            if (row)
            {
                drawHaloDashedH(r, cbx, mcy, b.cw, 1.5f, 7.0f, 4.0f, blue);
                drawDashedV(r, mcx, cby, b.ch, 1.0f, 4.0f, 5.0f, blueSoft);
                r.drawRect(cbx + 1.0f, mcy - 4.0f, 1.0f, 8.0f, blue);
                r.drawRect(cbx + b.cw - 2.0f, mcy - 4.0f, 1.0f, 8.0f, blue);
            }
            else
            {
                drawHaloDashedV(r, mcx, cby, b.ch, 1.5f, 7.0f, 4.0f, blue);
                drawDashedH(r, cbx, mcy, b.cw, 1.0f, 4.0f, 5.0f, blueSoft);
                r.drawRect(mcx - 4.0f, cby + 1.0f, 8.0f, 1.0f, blue);
                r.drawRect(mcx - 4.0f, cby + b.ch - 2.0f, 8.0f, 1.0f, blue);
            }

            // Actual spacing between adjacent items: explicit gap plus
            // distributed free space, which is what the user sees on screen.
            std::sort(items.begin(), items.end(), [row](const FlowItem& a, const FlowItem& c) {
                return row ? a.x < c.x : a.y < c.y;
            });
            for (size_t i = 1; i < items.size(); i++)
            {
                const FlowItem& a = items[i - 1];
                const FlowItem& c = items[i];
                float aEnd = row ? a.x + a.w : a.y + a.h;
                float cStart = row ? c.x : c.y;
                float gap = cStart - aEnd;
                if (gap <= 0.5f) continue;
                float a0 = row ? a.y : a.x;
                float a1 = a0 + (row ? a.h : a.w);
                float c0 = row ? c.y : c.x;
                float c1 = c0 + (row ? c.h : c.w);
                float lo = std::max(a0, c0);
                float hi = std::min(a1, c1);
                if (hi <= lo) continue;
                if (row)
                {
                    r.drawRect(ox + aEnd, oy + lo, gap, hi - lo, gapCol);
                    r.drawRect(ox + aEnd, oy + lo, 1.0f, hi - lo, gapEdge);
                    r.drawRect(ox + cStart - 1.0f, oy + lo, 1.0f, hi - lo, gapEdge);
                }
                else
                {
                    r.drawRect(ox + lo, oy + aEnd, hi - lo, gap, gapCol);
                    r.drawRect(ox + lo, oy + aEnd, hi - lo, 1.0f, gapEdge);
                    r.drawRect(ox + lo, oy + cStart - 1.0f, hi - lo, 1.0f, gapEdge);
                }
            }

            UnitEnv env = n->unitEnv(row ? b.cw : b.ch, &r);
            char gs[16];
            fmtPx(gs, sizeof(gs), resolveUnits(n->style.gap, env));
            snprintf(buf, sizeof(buf), "flex %s%s \xC2\xB7 gap %s \xC2\xB7 %s / %s",
                     row ? (reverse ? "row-reverse" : "row")
                         : (reverse ? "column-reverse" : "column"),
                     wrap ? " wrap" : "", gs, CSS::toString(n->style.justifyContent),
                     CSS::toString(n->style.alignItems));
            label = buf;
        }
#endif

        // Item border boxes are useful for every container type, not only
        // flex/grid, so plain block and inline flow get them too.
        for (auto& it : items)
        {
            r.drawRect(ox + it.x, oy + it.y, it.w, it.h, childFill);
            drawHaloOutline(r, ox + it.x, oy + it.y, it.w, it.h, 1.0f, blueSoft);
        }
        drawHaloDashedOutline(r, cbx, cby, b.cw, b.ch, 1.0f, 5.0f, 4.0f, blue);
        return label;
    }

    static void drawOverlayValue(GLRenderer& r, const float m[16], float lx, float ly,
                                 const char* text)
    {
        float sx, sy;
        mapPoint(m, lx, ly, sx, sy);
        float tw = r.measureTextWidth(text, 9.0f, CSS::FontWeight::Bold);
        float x = sx - tw * 0.5f;
        float y = sy - 5.5f;
        float shadow[4] = {0.0f, 0.0f, 0.0f, 0.55f};
        drawTextAt(r, text, x + 1.0f, y + 1.0f, shadow, 9.0f, CSS::FontWeight::Bold);
        float fg[4] = {1.0f, 1.0f, 1.0f, 0.96f};
        drawTextAt(r, text, x, y, fg, 9.0f, CSS::FontWeight::Bold);
    }

    void drawContentSize(GLRenderer& r, const BoxMetrics& b, const float m[16])
    {
        char ws[16], hs[16], text[48];
        fmtPx(ws, sizeof(ws), b.cw);
        fmtPx(hs, sizeof(hs), b.ch);
        snprintf(text, sizeof(text), "%s \xC3\x97 %s", ws, hs);
        float sx, sy;
        mapPoint(m, b.cx + b.cw * 0.5f, b.cy + b.ch * 0.5f, sx, sy);
        float tw = r.measureTextWidth(text, 9.5f, CSS::FontWeight::Bold);
        float pw = tw + 14.0f, ph = 20.0f;
        float x = sx - pw * 0.5f, y = sy - ph * 0.5f;
        clampOverlayRect(pw, ph, x, y);
        float bg[4] = {0.055f, 0.061f, 0.082f, 0.80f};
        float border[4] = {0.30f, 0.60f, 1.0f, 0.60f};
        float fg[4] = {0.92f, 0.95f, 1.0f, 1.0f};
        r.drawBorderedRoundedRect(x, y, pw, ph, inspRadii(5.0f), bg, 1.0f, border);
        drawTextAt(r, text, x + 7.0f, y + 4.0f, fg, 9.5f, CSS::FontWeight::Bold);
    }

    void drawBandLabels(GLRenderer& r, const BoxMetrics& b, const float m[16])
    {
        char buf[24];
        bool wide = b.w >= 22.0f;
        bool tall = b.h >= 22.0f;
        auto label = [&](float lx, float ly, float value) {
            fmtPx(buf, sizeof(buf), value);
            drawOverlayValue(r, m, lx, ly, buf);
        };
        if (wide && b.mt >= 9.0f) label(b.w * 0.5f, -b.mt * 0.5f, b.mt);
        if (wide && b.mb >= 9.0f) label(b.w * 0.5f, b.h + b.mb * 0.5f, b.mb);
        if (tall && b.ml >= 12.0f) label(-b.ml * 0.5f, b.h * 0.5f, b.ml);
        if (tall && b.mr >= 12.0f) label(b.w + b.mr * 0.5f, b.h * 0.5f, b.mr);
        if (wide && b.bw >= 9.0f) label(b.w * 0.5f, b.bw * 0.5f, b.bw);
        if (wide && b.pt >= 9.0f) label(b.w * 0.5f, b.bw + b.pt * 0.5f, b.pt);
        if (wide && b.pb >= 9.0f) label(b.w * 0.5f, b.h - b.bw - b.pb * 0.5f, b.pb);
        if (tall && b.pl >= 12.0f) label(b.bw + b.pl * 0.5f, b.h * 0.5f, b.pl);
        if (tall && b.pr >= 12.0f) label(b.w - b.bw - b.pr * 0.5f, b.h * 0.5f, b.pr);
        if (b.cw >= 54.0f && b.ch >= 22.0f) drawContentSize(r, b, m);
    }

    static std::string nodeSelector(MorphNode* n)
    {
        std::string tag = n->type == NodeType::Text ? "text" : ::toString(n->type);
        if (!n->nodeId.empty()) tag += "#" + n->nodeId;
        if (!n->className.empty()) tag += "." + n->className;
        return tag;
    }

    /// Compact browser-style tooltip for the highlighted element: selector
    /// (tag/id/classes), border-box size, and the live layout/transform
    /// styles. Numeric box-model values live in the DevTools panel instead.
    void drawElementTooltip(GLRenderer& r, MorphNode* n, const BoxMetrics& b, const float m[16],
                            const std::string& flow)
    {
        if (!m_showElementTooltip) return;
        std::vector<std::string> lines;
        lines.push_back(nodeSelector(n));
        char sizeBuf[48];
        snprintf(sizeBuf, sizeof(sizeBuf), "%.0f \xC3\x97 %.0f", b.w, b.h);
        lines.push_back(sizeBuf);

        if (!flow.empty())
        {
            lines.push_back(flow);
        }
        else
        {
            std::string disp = "display: ";
            disp += CSS::toString(n->style.display);
#ifdef MORPH_FEATURE_POSITION
            if (n->style.position != CSS::Position::Static)
            {
                disp += "  position: ";
                disp += CSS::toString(n->style.position);
            }
#endif
            lines.push_back(disp);
            char sides[64];
            fmtSides(sides, sizeof(sides), b.mt, b.mr, b.mb, b.ml);
            if (strcmp(sides, "0") != 0)
                lines.push_back("margin: " + std::string(sides));
            fmtSides(sides, sizeof(sides), b.pt, b.pr, b.pb, b.pl);
            if (strcmp(sides, "0") != 0)
                lines.push_back("padding: " + std::string(sides));
        }
#ifdef MORPH_FEATURE_TRANSFORM
        if (n->style.transformSet && !n->style.cssValue.empty())
            lines.push_back("transform: " + n->style.cssValue);
#endif

        float w = 0.0f;
        for (size_t i = 0; i < lines.size(); i++)
        {
            float tw = i == 0 ? r.measureTextWidth(lines[i], 10.0f, CSS::FontWeight::Bold)
                              : r.measureTextWidth(lines[i], 9.0f, CSS::FontWeight::Normal);
            w = std::max(w, tw);
        }
        w += 18.0f;
        float h = 11.0f + (float)lines.size() * 13.0f;

        float minX, minY, maxX, maxY;
        boundsOf(m, b.mx, b.my, b.mw, b.mh, minX, minY, maxX, maxY);
        float x = minX + 2.0f;
        float y = minY - h - 8.0f;
        if (y < 4.0f) y = maxY + 8.0f;
        clampOverlayRect(w, h, x, y);

        float bg[4] = {0.055f, 0.061f, 0.082f, 0.96f};
        float border[4] = {0.38f, 0.74f, 1.0f, 0.60f};
        r.drawBorderedRoundedRect(x, y, w, h, inspRadii(6.0f), bg, 1.0f, border);

        float ty = y + 5.0f;
        for (size_t i = 0; i < lines.size(); i++)
        {
            if (i == 0)
            {
                float col[4] = {0.95f, 0.96f, 1.0f, 1.0f};
                drawTextAt(r, lines[i], x + 9.0f, ty, col, 10.0f, CSS::FontWeight::Bold);
            }
            else if (i == 1)
            {
                float col[4] = {0.62f, 0.65f, 0.74f, 1.0f};
                drawTextAt(r, lines[i], x + 9.0f, ty, col, 9.0f, CSS::FontWeight::Normal);
            }
            else
            {
                float col[4] = {0.72f, 0.84f, 1.0f, 1.0f};
                drawTextAt(r, lines[i], x + 9.0f, ty, col, 9.0f, CSS::FontWeight::Normal);
            }
            ty += 13.0f;
        }
    }

    static void drawSideValue(GLRenderer& r, float cx, float y, const char* text,
                              float color[4], float size, CSS::FontWeight weight)
    {
        float tw = r.measureTextWidth(text, size, weight);
        drawTextAt(r, text, cx - tw * 0.5f, y, color, size, weight);
    }

    /// Browser-style box-model diagram: nested margin, border, padding and
    /// content boxes with the resolved value on each side. Drawn inside the
    /// Elements panel on a fixed square canvas that stays centered, so the
    /// bands keep their proportions as the panel resizes.
    static void drawBoxDiagram(GLRenderer& r, float dx, float dy, float dw, float dh,
                               const BoxMetrics& b)
    {
        char mt[16], mr[16], mb[16], ml[16];
        char pt[16], pr[16], pb[16], pl[16];
        char bws[16], cws[16], chs[16];
        fmtPx(mt, sizeof(mt), b.mt);
        fmtPx(mr, sizeof(mr), b.mr);
        fmtPx(mb, sizeof(mb), b.mb);
        fmtPx(ml, sizeof(ml), b.ml);
        fmtPx(pt, sizeof(pt), b.pt);
        fmtPx(pr, sizeof(pr), b.pr);
        fmtPx(pb, sizeof(pb), b.pb);
        fmtPx(pl, sizeof(pl), b.pl);
        fmtPx(bws, sizeof(bws), b.bw);
        fmtPx(cws, sizeof(cws), b.cw);
        fmtPx(chs, sizeof(chs), b.ch);

        char content[40];
        snprintf(content, sizeof(content), "%s \xC3\x97 %s", cws, chs);

        const float side = std::min(dw, dh);
        const float fs = std::max(8.0f, std::min(12.0f, side * 0.042f));
        const float band = std::max(16.0f, side * 0.13f);
        const float inner = band * 0.72f;

        const float bx = dx + band;
        const float by = dy + band;
        const float bw = side - band * 2.0f;
        const float bh = bw;
        const float px = bx + inner;
        const float py = by + inner;
        const float pw = bw - inner * 2.0f;
        const float ph = pw;
        const float cx = px + inner;
        const float cy = py + inner;
        const float cw = pw - inner * 2.0f;
        const float ch = cw;

        float marginFill[4] = {1.0f, 0.62f, 0.18f, 0.10f};
        float marginEdge[4] = {1.0f, 0.62f, 0.18f, 0.45f};
        float borderFill[4] = {1.0f, 0.84f, 0.20f, 0.10f};
        float borderEdge[4] = {1.0f, 0.84f, 0.20f, 0.45f};
        float padFill[4] = {0.10f, 0.84f, 0.42f, 0.10f};
        float padEdge[4] = {0.10f, 0.84f, 0.42f, 0.45f};
        float contentFill[4] = {0.25f, 0.55f, 1.0f, 0.18f};
        float contentEdge[4] = {0.40f, 0.70f, 1.0f, 0.55f};
        float valueCol[4] = {0.90f, 0.92f, 0.97f, 1.0f};
        float marginLbl[4] = {1.0f, 0.70f, 0.30f, 1.0f};
        float borderLbl[4] = {1.0f, 0.88f, 0.38f, 1.0f};
        float padLbl[4] = {0.30f, 0.90f, 0.55f, 1.0f};
        float contentLbl[4] = {0.55f, 0.75f, 1.0f, 1.0f};

        r.drawBorderedRoundedRect(dx, dy, side, side, inspRadii(4.0f), marginFill, 1.0f,
                                  marginEdge);
        r.drawBorderedRoundedRect(bx, by, bw, bh, inspRadii(3.0f), borderFill, 1.0f,
                                  borderEdge);
        r.drawBorderedRoundedRect(px, py, pw, ph, inspRadii(3.0f), padFill, 1.0f, padEdge);
        r.drawBorderedRoundedRect(cx, cy, cw, ch, inspRadii(2.0f), contentFill, 1.0f,
                                  contentEdge);

        // Top-left band caption; the values sit centered in their bands.
        drawTextAt(r, "margin", dx + 5.0f, dy + 2.0f, marginLbl, fs * 0.72f,
                   CSS::FontWeight::Bold);
        drawTextAt(r, "border", bx + 4.0f, by + 1.0f, borderLbl, fs * 0.72f,
                   CSS::FontWeight::Bold);
        drawTextAt(r, "padding", px + 4.0f, py + 1.0f, padLbl, fs * 0.72f,
                   CSS::FontWeight::Bold);

        // Values sit dead-center in their band. Shrink a value if it would
        // otherwise run over the band lines (long margin/padding values on
        // narrow panels), and keep the content size inside its box.
        auto valueLabel = [&](float cx, float cy, const char* text, float maxW) {
            float size = fs;
            float tw = r.measureTextWidth(text, size, CSS::FontWeight::Normal);
            if (tw > maxW - 4.0f && tw > 0.0f)
                size = std::max(6.5f, size * (maxW - 4.0f) / tw);
            drawSideValue(r, cx, cy - size * 0.5f, text, valueCol, size,
                          CSS::FontWeight::Normal);
        };

        valueLabel(dx + side * 0.5f, dy + band * 0.5f, mt, bw);
        valueLabel(dx + side * 0.5f, dy + side - band * 0.5f, mb, bw);
        valueLabel(dx + band * 0.5f, dy + side * 0.5f, ml, band);
        valueLabel(dx + side - band * 0.5f, dy + side * 0.5f, mr, band);

        valueLabel(bx + bw * 0.5f, by + inner * 0.5f, bws, bw);
        valueLabel(bx + bw * 0.5f, by + bh - inner * 0.5f, bws, bw);
        valueLabel(bx + inner * 0.5f, by + bh * 0.5f, bws, inner);
        valueLabel(bx + bw - inner * 0.5f, by + bh * 0.5f, bws, inner);

        valueLabel(px + pw * 0.5f, py + inner * 0.5f, pt, pw);
        valueLabel(px + pw * 0.5f, py + ph - inner * 0.5f, pb, pw);
        valueLabel(px + inner * 0.5f, py + ph * 0.5f, pl, inner);
        valueLabel(px + pw - inner * 0.5f, py + ph * 0.5f, pr, inner);

        float contentFs = fs + 1.5f;
        float contentW = r.measureTextWidth(content, contentFs, CSS::FontWeight::Bold);
        if (contentW > cw - 8.0f && contentW > 0.0f)
            contentFs = std::max(7.0f, contentFs * (cw - 8.0f) / contentW);
        drawSideValue(r, cx + cw * 0.5f, cy + 3.0f, "content", contentLbl, fs * 0.68f,
                      CSS::FontWeight::Bold);
        drawSideValue(r, cx + cw * 0.5f, cy + ch * 0.5f - contentFs * 0.5f, content,
                      valueCol, contentFs, CSS::FontWeight::Bold);
    }

    void drawOverlay(GLRenderer& r, MorphNode* n, bool locked)
    {
        if (!n) return;
        BoxMetrics b = measureBox(n);

        float m[16];
        worldMatrix(n, m);

        // Push the node's real world transform so every ring, layout line,
        // and selection edge rotates/scales exactly like the element. The
        // old overlay used the untransformed layout box, which put the
        // highlight in the wrong place for rotated elements.
        bool pushed = false;
#ifdef MORPH_FEATURE_TRANSFORM
        r.pushTransform(m, 0.0f, 0.0f);
        pushed = true;
#endif
        float ox = 0.0f, oy = 0.0f;
#ifndef MORPH_FEATURE_TRANSFORM
        ox = screenX(n);
        oy = screenY(n);
#endif

        float colMargin[4] = {1.0f, 0.62f, 0.18f, 0.34f};
        float colBorder[4] = {1.0f, 0.84f, 0.20f, 0.40f};
        float colPadding[4] = {0.10f, 0.84f, 0.42f, 0.32f};
        float colContent[4] = {0.25f, 0.55f, 1.0f, 0.30f};

        auto drawRing = [&](float rx, float ry, float rw, float rh, float top, float right,
                            float bottom, float left, float col[4]) {
            if (rw < 0.01f || rh < 0.01f) return;
            if (top > 0.0f) r.drawRect(rx, ry, rw, top, col);
            if (bottom > 0.0f) r.drawRect(rx, ry + rh - bottom, rw, bottom, col);
            float innerH = rh - top - bottom;
            if (innerH > 0.0f && left > 0.0f)
                r.drawRect(rx, ry + top, left, innerH, col);
            if (innerH > 0.0f && right > 0.0f)
                r.drawRect(rx + rw - right, ry + top, right, innerH, col);
        };

        // Browser-style selection wash first: the box-model rings and the
        // layout overlay then stay crisp instead of being tinted blue.
        float wash[4] = {0.35f, 0.68f, 1.0f, locked ? 0.14f : 0.085f};
        r.drawRect(ox, oy, b.w, b.h, wash);

        // Non-overlapping box-model rings, drawn in node-local space.
        drawRing(ox + b.mx, oy + b.my, b.mw, b.mh, b.mt, b.mr, b.mb, b.ml, colMargin);
        drawRing(ox, oy, b.w, b.h, b.bw, b.bw, b.bw, b.bw, colBorder);
        drawRing(ox + b.pdx, oy + b.pdy, b.pdw, b.pdh, b.pt, b.pr, b.pb, b.pl, colPadding);
        if (b.cw > 0.01f && b.ch > 0.01f)
            r.drawRect(ox + b.cx, oy + b.cy, b.cw, b.ch, colContent);

        std::string flow;
        if (m_showLayoutOverlay)
            flow = drawLayoutFlow(r, n, ox, oy, b);

        float edge[4] = {0.55f, 0.80f, 1.0f, locked ? 1.0f : 0.90f};
        drawHaloOutline(r, ox, oy, b.w, b.h, locked ? 1.5f : 1.0f, edge);

        if (pushed) r.popTransform();
        if (m_showElementTooltip) drawBandLabels(r, b, m);
        drawElementTooltip(r, n, b, m, flow);
    }

    // drawText treats y as "top of text area" — baseline = y + fontSize.
    // The visible glyphs sit ~2-3px below y (due to baseline offset).
    static void drawTextAt(GLRenderer& r, const std::string& text,
                           float x, float y, float color[4],
                           float fontSize, CSS::FontWeight fontWeight) {
        r.drawText(text, x, y, color, TextAlign::Left, fontSize, fontWeight);
    }

    static void drawCard(GLRenderer& r, float x, float y, float w, float h) {
        float bg[4] = {0.055f, 0.061f, 0.082f, 0.96f};
        float border[4] = {0.125f, 0.14f, 0.19f, 1.0f};
        r.drawBorderedRoundedRect(x, y, w, h, inspRadii(8.0), bg, 1.0f, border);
    }

    static void drawSectionLabel(GLRenderer& r, float x, float y,
                                 const std::string& label) {
        float accent[4] = {0.486f, 0.416f, 0.961f, 1.0f};
        r.drawRoundedRect(x, y + 2, 3, 12, inspRadii(1.5), accent);
        float lbl[4] = {0.55f, 0.58f, 0.68f, 1.0f};
        drawTextAt(r, label, x + 9, y, lbl, 9.0f, CSS::FontWeight::Bold);
    }

    static void drawRow(GLRenderer& r, float x, float y, const char* label,
                        const char* val, float valCol[4]) {
        float lbl[4] = {0.55f, 0.57f, 0.66f, 1.0f};
        drawTextAt(r, label, x, y, lbl, 11.0f, CSS::FontWeight::Normal);
        drawTextAt(r, val, x + 90.0f, y, valCol, 11.0f, CSS::FontWeight::Normal);
    }

    // Peak RSS in MB (Linux getrusage; ru_maxrss is KiB). -1 when unknown.
    static float residentMB() {
#if defined(__linux__)
        struct rusage usage;
        if (getrusage(RUSAGE_SELF, &usage) == 0) {
            return (float)usage.ru_maxrss / 1024.0f;
        }
#endif
        return -1.0f;
    }

    static void formatColor(char* buf, size_t n, float c[4]) {
        int r = (int)(c[0] * 255.0f + 0.5f);
        int g = (int)(c[1] * 255.0f + 0.5f);
        int b = (int)(c[2] * 255.0f + 0.5f);
        if (c[3] > 0.999f)
            snprintf(buf, n, "#%02X%02X%02X", r, g, b);
        else
            snprintf(buf, n, "rgba(%d,%d,%d,%.1g)", r, g, b, c[3]);
    }

    static void drawSwatch(GLRenderer& r, float x, float y, float color[4]) {
        float border[4] = {0.14f, 0.16f, 0.21f, 1.0f};
        r.drawRoundedRect(x, y, 12, 12, inspRadii(3), border);
        r.drawRoundedRect(x + 1, y + 1, 10, 10, inspRadii(2), color);
    }

    static void drawSwitch(GLRenderer& r, float x, float y, bool on) {
        float trackW = 36.0f, trackH = 18.0f;
        if (on) {
            float onCol[4] = {0.486f, 0.416f, 0.961f, 1.0f};
            r.drawRoundedRect(x, y, trackW, trackH, inspRadii(9.0), onCol);
            float knob[4] = {1.0f, 1.0f, 1.0f, 1.0f};
            r.drawRoundedRect(x + trackW - 16.0f, y + 2.0f, 14.0f, 14.0f, inspRadii(7.0), knob);
        } else {
            float offCol[4] = {0.13f, 0.14f, 0.17f, 1.0f};
            r.drawRoundedRect(x, y, trackW, trackH, inspRadii(9.0), offCol);
            float knob[4] = {0.5f, 0.52f, 0.6f, 1.0f};
            r.drawRoundedRect(x + 2.0f, y + 2.0f, 14.0f, 14.0f, inspRadii(7.0), knob);
        }
    }

    void drawPanelScrollbar(GLRenderer& r, ScrollState& ss) {
        const float top = contentY();
        const float viewH = contentViewH();
        if (ss.contentH <= viewH || viewH <= 0.0f) return;
        const float trackX = m_panelX + m_panelWActual - 10.0f;
        float trackBg[4] = {0.055f, 0.061f, 0.082f, 1.0f};
        float thumbCol[4] = {0.35f, 0.37f, 0.45f, 1.0f};
        r.drawRect(trackX, top, 6.0f, viewH, trackBg);
        const float thumbH = std::max(24.0f, (viewH / ss.contentH) * viewH);
        const float maxScroll = ss.contentH - viewH;
        const float thumbY =
            top + (maxScroll > 0.0f ? (ss.scroll / maxScroll) * (viewH - thumbH) : 0.0f);
        r.drawRoundedRect(trackX, thumbY, 6.0f, thumbH, inspRadii(3.0), thumbCol);
    }

    void drawPanel(GLRenderer& r, float winW, float winH) {
        updatePanelRect(winW, winH);
        const float px = m_panelX;
        const float py = m_panelY;
        const float pw = m_panelWActual;
        const float ph = m_panelHActual;

        // ── Panel background (opaque — the docked panel covers the app strip) ──
        float panelBg[4] = {0.055f, 0.059f, 0.076f, 1.0f};
        r.drawRect(px, py, pw, ph, panelBg);
        float divider[4] = {0.13f, 0.14f, 0.18f, 1.0f};
        if (m_dock == Dock::Bottom) {
            r.drawRect(px, py, pw, 1.0f, divider);
        } else {
            r.drawRect(px, py, 1.0f, ph, divider);
        }

        // ── Resize handle (left edge when right-docked, top edge when
        // bottom-docked). Undocked windows resize through the OS chrome.
        if (m_dock != Dock::Window) {
            float handleCol[4];
            float handleLine[4] = {0.486f, 0.416f, 0.961f, 1.0f};
            if (m_resizing) {
                handleCol[0] = 0.486f; handleCol[1] = 0.416f;
                handleCol[2] = 0.961f; handleCol[3] = 1.0f;
            } else {
                handleCol[0] = 0.19f; handleCol[1] = 0.21f;
                handleCol[2] = 0.28f; handleCol[3] = 1.0f;
            }
            if (m_dock == Dock::Right) {
                r.drawRect(px - 3, py, 3, ph, handleCol);
                r.drawRect(px - 3, py, 1, ph, handleLine);
            } else {
                r.drawRect(px, py - 3, pw, 3, handleCol);
                r.drawRect(px, py - 3, pw, 1, handleLine);
            }
        }

        drawHeader(r, px, pw);
        drawTabs(r, px, pw);

        const float top = contentY();
        const float bottom = contentBottom();
        const float listBottom = py + ph;

        if (innerScrollTab()) {
            if (m_activeTab == 2)
                drawNetworkTab(r, px, top, pw, listBottom);
            else
                drawLogsTab(r, px, top, pw, listBottom);
        } else {
            ScrollState& ss = m_tabScroll[m_activeTab];
            ss.viewH = contentViewH();
            const float y0 = top - ss.scroll;
            r.beginClip(px, top, pw, ss.viewH);
            float contentH = 0.0f;
            if (m_activeTab == 0)
                contentH = drawElementsTab(r, px, y0, pw);
            else if (m_activeTab == 1)
                contentH = drawRenderingTab(r, px, y0, pw);
            else
                contentH = drawBuildTab(r, px, y0, pw);
            r.endClip();
            ss.contentH = contentH;
            if (ss.contentH <= ss.viewH) ss.scroll = 0.0f;
            clampScroll(ss);
            drawPanelScrollbar(r, ss);
        }

        // Menus paint above content, in this order so the header menu wins.
        if (m_tabMenuOpen && m_tabOverflow) drawTabMenu(r);
        if (m_panelMenuOpen) drawPanelMenu(r);
        (void)bottom;
    }

    void drawDots(GLRenderer& r, float cx, float cy, float color[4], bool vertical) {
        for (int i = -1; i <= 1; ++i) {
            const float x = vertical ? cx - 1.5f : cx + (float)i * 5.0f - 1.5f;
            const float y = vertical ? cy + (float)i * 5.0f - 1.5f : cy - 1.5f;
            r.drawRoundedRect(x, y, 3.0f, 3.0f, inspRadii(1.5f), color);
        }
    }

    // ── Branded header: logo mark + morph wordmark + panel menu ──
    void drawHeader(GLRenderer& r, float px, float pw) {
        const float py = m_panelY;
        const bool compact = compactHeader();
        const float hh = headerH();
        // Accent stripe along the top
        float stripe[4] = {0.486f, 0.416f, 0.961f, 1.0f};
        r.drawRect(px, py, pw, 3, stripe);

        float headerBg[4] = {0.086f, 0.094f, 0.122f, 1.0f};
        r.drawRect(px, py + 3, pw, hh - 3, headerBg);

        float white[4] = {1.0f, 1.0f, 1.0f, 1.0f};
        if (compact) {
            // Short panel: compact mark and single-line wordmark.
            float logoBg[4] = {0.486f, 0.416f, 0.961f, 1.0f};
            r.drawRoundedRect(px + 12, py + 9, 22, 22, inspRadii(6), logoBg);
            float mw = r.measureTextWidth("m", 14.0f, CSS::FontWeight::Bold);
            drawTextAt(r, "m", px + 12 + (22.0f - mw) * 0.5f, py + 14.0f, white,
                       14.0f, CSS::FontWeight::Bold);
            if (pw >= 220.0f) {
                float word[4] = {0.94f, 0.95f, 0.98f, 1.0f};
                drawTextAt(r, "morph", px + 42, py + 11.0f, word, 15.0f,
                           CSS::FontWeight::Bold);
            }
        } else {
            // Logo mark
            float logoBg[4] = {0.486f, 0.416f, 0.961f, 1.0f};
            r.drawRoundedRect(px + 12, py + 11, 28, 28, inspRadii(8), logoBg);
            float mw = r.measureTextWidth("m", 17.0f, CSS::FontWeight::Bold);
            drawTextAt(r, "m", px + 12 + (28.0f - mw) * 0.5f, py + 15.0f, white,
                       17.0f, CSS::FontWeight::Bold);

            // Wordmark needs room; below ~300px the logo and controls are enough.
            if (pw >= 300.0f) {
                float word[4] = {0.94f, 0.95f, 0.98f, 1.0f};
                drawTextAt(r, "morph", px + 50, py + 9.0f, word, 17.0f,
                           CSS::FontWeight::Bold);
                float sub[4] = {0.49f, 0.52f, 0.62f, 1.0f};
                drawTextAt(r, "DEVELOPER TOOLS", px + 51, py + 31.0f, sub, 9.0f,
                           CSS::FontWeight::Bold);
            }
        }

        // Panel / dock menu button.
        float hx, hy, hs;
        headerMenuRect(hx, hy, hs);
        bool hover = mouseX >= hx && mouseX <= hx + hs && mouseY >= hy && mouseY <= hy + hs;
        if (m_panelMenuOpen || hover) {
            float bg[4] = {1.0f, 1.0f, 1.0f, m_panelMenuOpen ? 0.11f : 0.06f};
            r.drawRoundedRect(hx, hy, hs, hs, inspRadii(6), bg);
        }
        float dots[4] = {0.68f, 0.70f, 0.78f, 1.0f};
        drawDots(r, hx + hs * 0.5f, hy + hs * 0.5f, dots, true);
    }

    // Self-drawn 14x14 icons — no image assets. The caller passes the
    // top-left of the icon box and the color; strokes are built from the
    // same rounded-rect primitives as the rest of the panel.
    static void drawTabIcon(GLRenderer& r, int idx, float x, float y,
                            float col[4]) {
        switch (idx) {
            case 0: // Elements — selection box with corner handles.
                r.drawRect(x + 3.0f, y + 3.0f, 8.0f, 1.2f, col);
                r.drawRect(x + 3.0f, y + 10.4f, 8.0f, 1.2f, col);
                r.drawRect(x + 3.0f, y + 3.0f, 1.2f, 8.6f, col);
                r.drawRect(x + 9.8f, y + 3.0f, 1.2f, 8.6f, col);
                r.drawRoundedRect(x + 1.4f, y + 1.4f, 3.0f, 3.0f, inspRadii(1.0f), col);
                r.drawRoundedRect(x + 9.6f, y + 1.4f, 3.0f, 3.0f, inspRadii(1.0f), col);
                r.drawRoundedRect(x + 1.4f, y + 9.6f, 3.0f, 3.0f, inspRadii(1.0f), col);
                r.drawRoundedRect(x + 9.6f, y + 9.6f, 3.0f, 3.0f, inspRadii(1.0f), col);
                break;
            case 1: // Rendering — stepped play glyph.
                r.drawRoundedRect(x + 3.0f, y + 2.4f, 2.6f, 9.2f, inspRadii(1.0f), col);
                r.drawRoundedRect(x + 5.7f, y + 4.1f, 2.6f, 5.8f, inspRadii(1.0f), col);
                r.drawRoundedRect(x + 8.4f, y + 5.7f, 2.4f, 2.6f, inspRadii(1.0f), col);
                break;
            case 2: // Network — traffic bars.
                r.drawRoundedRect(x + 2.4f, y + 8.0f, 2.6f, 4.0f, inspRadii(1.0f), col);
                r.drawRoundedRect(x + 5.9f, y + 5.2f, 2.6f, 6.8f, inspRadii(1.0f), col);
                r.drawRoundedRect(x + 9.4f, y + 2.4f, 2.6f, 9.6f, inspRadii(1.0f), col);
                break;
            case 3: // Logs — bulleted lines.
                for (int i = 0; i < 3; ++i) {
                    r.drawRoundedRect(x + 2.0f, y + 2.6f + (float)i * 4.0f, 2.4f,
                                      2.4f, inspRadii(1.2f), col);
                    r.drawRoundedRect(x + 6.2f, y + 3.1f + (float)i * 4.0f,
                                      7.0f - (float)i * 1.6f, 1.4f,
                                      inspRadii(0.7f), col);
                }
                break;
            case 4: // Build — compact hammer.
                r.drawRoundedRect(x + 2.0f, y + 2.2f, 10.0f, 4.2f,
                                  inspRadii(1.4f), col);
                r.drawRoundedRect(x + 5.8f, y + 6.4f, 2.8f, 7.0f,
                                  inspRadii(1.2f), col);
                break;
            case 5: // Dock right.
            {
                float none[4] = {0.0f, 0.0f, 0.0f, 0.0f};
                r.drawBorderedRoundedRect(x + 2.0f, y + 2.0f, 10.0f, 10.0f,
                                          inspRadii(2.0f), none, 1.1f, col);
                r.drawRoundedRect(x + 8.0f, y + 3.0f, 3.0f, 8.0f,
                                  inspRadii(1.0f), col);
                break;
            }
            case 6: // Dock bottom.
            {
                float none[4] = {0.0f, 0.0f, 0.0f, 0.0f};
                r.drawBorderedRoundedRect(x + 2.0f, y + 2.0f, 10.0f, 10.0f,
                                          inspRadii(2.0f), none, 1.1f, col);
                r.drawRoundedRect(x + 3.0f, y + 8.0f, 8.0f, 3.0f,
                                  inspRadii(1.0f), col);
                break;
            }
            case 7: // Undock to window.
            {
                float none[4] = {0.0f, 0.0f, 0.0f, 0.0f};
                r.drawBorderedRoundedRect(x + 1.5f, y + 1.5f, 8.0f, 8.0f,
                                          inspRadii(1.6f), none, 1.1f, col);
                r.drawRoundedRect(x + 5.0f, y + 5.0f, 7.5f, 7.5f,
                                  inspRadii(1.6f), col);
                break;
            }
            case 8: // Close — stop square.
                r.drawRoundedRect(x + 2.5f, y + 2.5f, 9.0f, 9.0f,
                                  inspRadii(2.0f), col);
                break;
        }
    }

    // ── Segmented pill tabs with browser-style overflow ──
    void drawTabs(GLRenderer& r, float px, float pw) {
        const float py = tabsY();
        const float containerW = pw - 20.0f;
        float containerBg[4] = {0.043f, 0.047f, 0.063f, 1.0f};
        r.drawRoundedRect(px + 10, py, containerW, kTabH, inspRadii(9), containerBg);

        const char* labels[5] = {"Elements", "Render", "Network", "Logs", "Build"};
        float textW[5];
        float maxNatural = 0.0f;
        for (int i = 0; i < kTabCount; ++i) {
            textW[i] = r.measureTextWidth(labels[i], 10.0f, CSS::FontWeight::Bold);
            maxNatural = std::max(maxNatural, std::max(textW[i], 14.0f) + 10.0f);
        }

        // Keep every tab while even the tight icon-over-label slices fit;
        // otherwise show a window of tabs around the active one and put the
        // rest in the 3-dot menu.
        const float needAll = maxNatural * (float)kTabCount + 6.0f;
        int start = 0;
        int count = kTabCount;
        bool overflow = false;
        if (needAll > containerW) {
            overflow = true;
            const float tabSpace = containerW - 34.0f;
            for (int k = kTabCount; k >= 1; --k) {
                const int st = std::clamp(m_activeTab - k / 2, 0, kTabCount - k);
                float maxVisible = 0.0f;
                for (int v = 0; v < k; ++v) {
                    const int i = st + v;
                    maxVisible = std::max(maxVisible,
                                          std::max(textW[i], 14.0f) + 10.0f);
                }
                const float segW = (tabSpace - 6.0f) / (float)k;
                if (segW >= maxVisible || k == 1) {
                    start = st;
                    count = k;
                    break;
                }
            }
        }
        m_tabStart = start;
        m_tabCount = count;
        m_tabOverflow = overflow;
        if (!overflow) m_tabMenuOpen = false;

        float stripX, stripW, menuX;
        tabStripRects(stripX, stripW, menuX);
        const float segW = (stripW - 6.0f) / (float)m_tabCount;
        for (int v = 0; v < m_tabCount; ++v) {
            const int i = m_tabStart + v;
            const float pillX = stripX + 3.0f + segW * (float)v;
            if (m_activeTab == i) {
                float pill[4] = {0.486f, 0.416f, 0.961f, 1.0f};
                r.drawRoundedRect(pillX, py + 3, segW, kTabH - 6, inspRadii(6), pill);
            }
            float col[4];
            if (m_activeTab == i) {
                col[0] = 1.0f; col[1] = 1.0f; col[2] = 1.0f; col[3] = 1.0f;
            } else {
                col[0] = 0.50f; col[1] = 0.53f; col[2] = 0.64f; col[3] = 1.0f;
            }
            const float tw = textW[i];
            const bool sideBySide = segW >= tw + 22.0f;
            if (sideBySide) {
                const float contentW = 14.0f + 4.0f + tw;
                const float iconX = pillX + (segW - contentW) * 0.5f;
                drawTabIcon(r, i, iconX, py + (kTabH - 14.0f) * 0.5f, col);
                drawTextAt(r, labels[i], iconX + 18.0f, py + (kTabH - 12.0f) * 0.5f,
                           col, 10.0f, CSS::FontWeight::Bold);
            } else {
                drawTabIcon(r, i, pillX + (segW - 14.0f) * 0.5f, py + 6.0f, col);
                drawTextAt(r, labels[i], pillX + (segW - tw) * 0.5f, py + 22.0f,
                           col, 10.0f, CSS::FontWeight::Bold);
            }
        }

        if (!m_tabOverflow) return;

        // Overflow button: only present while at least one tab is hidden.
        float bx, by, bw, bh;
        tabMenuButtonRect(bx, by, bw, bh);
        bool hover = mouseX >= bx && mouseX <= bx + bw && mouseY >= by && mouseY <= by + bh;
        if (m_tabMenuOpen || hover) {
            float bg[4] = {1.0f, 1.0f, 1.0f, m_tabMenuOpen ? 0.12f : 0.06f};
            r.drawRoundedRect(bx + 3.0f, by + 5.0f, bw - 6.0f, bh - 10.0f, inspRadii(6), bg);
        }
        float dots[4] = {0.66f, 0.69f, 0.78f, 1.0f};
        drawDots(r, bx + bw * 0.5f, by + bh * 0.5f, dots, true);
    }

    void drawMenuShell(GLRenderer& r, float x, float y, float w, float h) {
        float shadow[4] = {0.0f, 0.0f, 0.0f, 0.30f};
        r.drawRoundedRect(x + 1.0f, y + 4.0f, w, h, inspRadii(9), shadow);
        float bg[4] = {0.075f, 0.082f, 0.108f, 0.99f};
        float border[4] = {0.18f, 0.20f, 0.26f, 1.0f};
        r.drawBorderedRoundedRect(x, y, w, h, inspRadii(9), bg, 1.0f, border);
    }

    void drawMenuRow(GLRenderer& r, float x, float y, float w, float h,
                     const char* label, bool active, bool danger = false,
                     int icon = -1) {
        bool hover = mouseX >= x && mouseX <= x + w && mouseY >= y && mouseY <= y + h;
        if (hover) {
            float bg[4] = {1.0f, 1.0f, 1.0f, 0.07f};
            r.drawRoundedRect(x + 4.0f, y + 2.0f, w - 8.0f, h - 4.0f, inspRadii(5), bg);
        }
        float col[4] = {0.80f, 0.82f, 0.89f, 1.0f};
        if (danger) { col[0] = 0.95f; col[1] = 0.42f; col[2] = 0.36f; }
        else if (active) { col[0] = 0.78f; col[1] = 0.74f; col[2] = 1.0f; }
        if (icon >= 0) {
            // Center the 14px glyph in the 28px row.
            drawTabIcon(r, icon, x + 12.0f, y + (h - 14.0f) * 0.5f, col);
        }
        drawTextAt(r, label, x + (icon >= 0 ? 34.0f : 14.0f), y + 7.0f, col, 11.0f,
                   active ? CSS::FontWeight::Bold : CSS::FontWeight::Normal);
        if (active) {
            float mark[4] = {0.486f, 0.416f, 0.961f, 1.0f};
            r.drawRoundedRect(x + w - 20.0f, y + h * 0.5f - 2.0f, 8.0f, 4.0f,
                              inspRadii(2.0f), mark);
        }
    }

    void drawTabMenu(GLRenderer& r) {
        if (!m_tabOverflow) return;
        float x, y, w, h;
        tabMenuLayout(x, y, w, h);
        drawMenuShell(r, x, y, w, h);
        const char* labels[5] = {"Elements", "Render", "Network", "Logs", "Build"};
        int row = 0;
        for (int i = 0; i < kTabCount; ++i) {
            if (i >= m_tabStart && i < m_tabStart + m_tabCount) continue;
            drawMenuRow(r, x, y + 4.0f + 28.0f * (float)row, w, 28.0f, labels[i],
                        m_activeTab == i, false, i);
            ++row;
        }
    }

    void drawPanelMenu(GLRenderer& r) {
        float x, y, w, h;
        panelMenuLayout(x, y, w, h);
        drawMenuShell(r, x, y, w, h);
        const char* labels[4] = {"Dock right", "Dock bottom", "Undock to window",
                                 "Close DevTools"};
        for (int i = 0; i < 4; ++i) {
            bool active = (i == 0 && m_dock == Dock::Right) ||
                          (i == 1 && m_dock == Dock::Bottom) ||
                          (i == 2 && m_dock == Dock::Window);
            drawMenuRow(r, x, y + 5.0f + 28.0f * i, w, 28.0f, labels[i], active,
                        i == 3, 5 + i);
        }
    }

    // ── Experimental logic build tab ──
    float drawBuildTab(GLRenderer& r, float px, float y0, float pw) {
        float cardX = px + 10, cardW = pw - 20;
        drawSectionLabel(r, px + 22, y0, "LOGIC BUILD");

        // Experimental badge
        const char* tag = "EXPERIMENTAL";
        float tagSize = 8.5f;
        float tagW = r.measureTextWidth(tag, tagSize, CSS::FontWeight::Bold) + 14.0f;
        float tagX = px + pw - 22.0f - tagW;
        float tagBg[4] = {0.20f, 0.16f, 0.34f, 1.0f};
        r.drawRoundedRect(tagX, y0 - 2.0f, tagW, 16.0f, inspRadii(8), tagBg);
        float tagCol[4] = {0.69f, 0.62f, 1.0f, 1.0f};
        drawTextAt(r, tag, tagX + 7.0f, y0 - 3.0f, tagCol, tagSize, CSS::FontWeight::Bold);

        // Status card
        drawCard(r, cardX, y0 + kBuildStatusY, cardW, 76);
        float green[4] = {0.12f, 0.79f, 0.54f, 1.0f};
        float amber[4] = {0.95f, 0.70f, 0.20f, 1.0f};
        float red[4] = {0.95f, 0.36f, 0.30f, 1.0f};
        float accent[4] = {0.69f, 0.62f, 1.0f, 1.0f};
        float dim[4] = {0.48f, 0.51f, 0.61f, 1.0f};
        const char* status = logicBuilding ? "Building..."
                              : logicFailed ? "Build failed"
                              : logicStale ? "Changes pending"
                                           : "Up to date";
        float* statusCol = logicBuilding ? accent
                           : logicFailed ? red
                           : logicStale ? amber
                                        : green;
        drawRow(r, px + 22, y0 + kBuildStatusY + 10, "Status", status, statusCol);
        drawRow(r, px + 22, y0 + kBuildStatusY + 29, "Mode",
                autoBuildLogic ? "auto" : "manual", dim);
        drawTextAt(r, "CSS and layout reload instantly.", px + 22,
                   y0 + kBuildStatusY + 50, dim, 9.5f, CSS::FontWeight::Normal);

        // Primary build button
        float by = y0 + kBuildBtnY;
        float btnBg[4];
        float btnBorder[4];
        if (logicBuilding) {
            btnBg[0] = 0.10f; btnBg[1] = 0.11f; btnBg[2] = 0.15f; btnBg[3] = 1.0f;
            btnBorder[0] = 0.20f; btnBorder[1] = 0.22f; btnBorder[2] = 0.29f; btnBorder[3] = 1.0f;
        } else if (logicFailed) {
            btnBg[0] = 0.32f; btnBg[1] = 0.12f; btnBg[2] = 0.10f; btnBg[3] = 1.0f;
            btnBorder[0] = 0.72f; btnBorder[1] = 0.30f; btnBorder[2] = 0.24f; btnBorder[3] = 1.0f;
        } else if (logicStale) {
            btnBg[0] = 0.40f; btnBg[1] = 0.29f; btnBg[2] = 0.06f; btnBg[3] = 1.0f;
            btnBorder[0] = 0.72f; btnBorder[1] = 0.52f; btnBorder[2] = 0.14f; btnBorder[3] = 1.0f;
        } else {
            btnBg[0] = 0.486f; btnBg[1] = 0.416f; btnBg[2] = 0.961f; btnBg[3] = 1.0f;
            btnBorder[0] = 0.58f; btnBorder[1] = 0.52f; btnBorder[2] = 1.0f; btnBorder[3] = 1.0f;
        }
        r.drawBorderedRoundedRect(cardX, by, cardW, 42, inspRadii(8), btnBg, 1.0f, btnBorder);
        float white[4] = {1.0f, 1.0f, 1.0f, 1.0f};
        if (logicBuilding)
            drawSpinner(r, px + 31.0f, by + 21.0f, m_buildSpin, white);
        else
            drawHammer(r, px + 24, by + 12, white);
        const char* buildLabel = logicBuilding ? "Building logic..."
                                  : logicFailed ? "Retry build"
                                                     : "Build logic";
        drawTextAt(r, buildLabel, px + 52, by + 12, white, 12.0f,
                   CSS::FontWeight::Bold);
        if (!logicBuilding) {
            float hint[4] = {0.86f, 0.87f, 0.95f, 0.8f};
            const char* action = logicFailed ? "retry" : "compile now";
            float sw = r.measureTextWidth(action, 9.0f, CSS::FontWeight::Normal);
            drawTextAt(r, action, px + pw - 22.0f - sw, by + 16, hint, 9.0f,
                       CSS::FontWeight::Normal);
        }

        // Auto-build card
        float ay = y0 + kBuildAutoY;
        drawCard(r, cardX, ay, cardW, 64);
        float lbl[4] = {0.85f, 0.87f, 0.92f, 1.0f};
        drawTextAt(r, "Auto-build logic", px + 22, ay + 9, lbl, 11.0f, CSS::FontWeight::Bold);
        drawSwitch(r, px + pw - 58.0f, ay + 8.0f, autoBuildLogic);
        drawTextAt(r, autoBuildLogic ? "Compile on every file change"
                                     : "Reuse library until you build",
                   px + 22, ay + 31, dim, 9.5f, CSS::FontWeight::Normal);
        if (autoBuildLogic) {
            float warn[4] = {0.95f, 0.70f, 0.20f, 1.0f};
            drawTextAt(r, "Slower reloads while iterating", px + 22, ay + 44,
                       warn, 9.0f, CSS::FontWeight::Normal);
        }

        // Explainer + persistence note
        float ny = ay + 76.0f;
        const std::string note =
            "Manual mode skips the C++ logic compile for CSS and layout edits. "
            "Logic and markup changes apply after a build.";
        auto lines = wrapLogText(r, note, cardW - 24.0f, 9.5f);
        float body[4] = {0.46f, 0.49f, 0.59f, 1.0f};
        const size_t shown = std::min<size_t>(lines.size(), 6);
        for (size_t i = 0; i < shown; i++) {
            drawTextAt(r, lines[i], px + 22, ny + (float)i * 13.0f, body, 9.5f,
                       CSS::FontWeight::Normal);
        }
        const float savedY = ny + (float)std::max<size_t>(shown, 1) * 13.0f + 4.0f;
        float saved[4] = {0.38f, 0.41f, 0.50f, 1.0f};
        drawTextAt(r, "Settings persist in .morph/devtools.json", px + 22, savedY,
                   saved, 8.5f, CSS::FontWeight::Normal);
        return savedY + 16.0f - y0;
    }

    // Floating manual-build control (drawn even with the panel closed).
    // Collapsed: 44px hammer. Hover: expands into a status pill. Draggable,
    // with the position persisted by `saveConfig`.
    void drawBuildButton(GLRenderer& r, float winW, float winH) {
        float ix, iy;
        buildIconRect(winW, winH, ix, iy);
        float x, y, w;
        buildPillRect(winW, winH, x, y, w);
        float h = kBuildSize;
        float t = std::min(1.0f, std::max(0.0f, m_buildHoverT));
        bool failed = logicFailed && m_buildFailTimer > 0.0f;
        bool stale = logicStale && !logicBuilding;
        float lift = m_buildHover ? 1.0f : 0.0f;

        // Two soft shadow layers for depth over arbitrary app content.
        float shadow2[4] = {0.0f, 0.0f, 0.0f, 0.10f + 0.04f * lift};
        float shadow1[4] = {0.0f, 0.0f, 0.0f, 0.17f + 0.05f * lift};
        r.drawRoundedRect(x + 1.0f, y + 5.0f, w, h, inspRadii(13.0f), shadow2);
        r.drawRoundedRect(x, y + 2.0f, w, h, inspRadii(12.0f), shadow1);

        float bg[4];
        float border[4];
        float icon[4];
        if (logicBuilding) {
            bg[0] = 0.075f; bg[1] = 0.082f; bg[2] = 0.110f; bg[3] = 0.98f;
            border[0] = 0.30f; border[1] = 0.33f; border[2] = 0.44f; border[3] = 1.0f;
            icon[0] = 0.58f; icon[1] = 0.51f; icon[2] = 0.99f; icon[3] = 1.0f;
        } else if (failed) {
            bg[0] = 0.18f; bg[1] = 0.07f; bg[2] = 0.06f; bg[3] = 0.98f;
            border[0] = 0.76f; border[1] = 0.28f; border[2] = 0.22f; border[3] = 1.0f;
            icon[0] = 0.97f; icon[1] = 0.42f; icon[2] = 0.34f; icon[3] = 1.0f;
        } else if (stale) {
            bg[0] = 0.18f; bg[1] = 0.14f; bg[2] = 0.05f; bg[3] = 0.98f;
            border[0] = 0.73f; border[1] = 0.55f; border[2] = 0.16f; border[3] = 1.0f;
            icon[0] = 0.96f; icon[1] = 0.73f; icon[2] = 0.24f; icon[3] = 1.0f;
        } else {
            bg[0] = 0.075f; bg[1] = 0.082f; bg[2] = 0.110f; bg[3] = 0.96f;
            border[0] = 0.20f; border[1] = 0.22f; border[2] = 0.29f; border[3] = 1.0f;
            icon[0] = 0.68f; icon[1] = 0.64f; icon[2] = 1.0f; icon[3] = 1.0f;
        }
        if (m_buildHover || m_buildDragging) {
            bg[0] += 0.025f; bg[1] += 0.025f; bg[2] += 0.035f;
            border[0] += 0.08f; border[1] += 0.08f; border[2] += 0.10f;
        }
        if (m_buildDragging) {
            border[0] = 0.49f; border[1] = 0.42f; border[2] = 0.96f; border[3] = 1.0f;
        }
        r.drawBorderedRoundedRect(x, y, w, h, inspRadii(12.0f), bg, 1.0f, border);

        if (logicBuilding) {
            drawSpinner(r, ix + kBuildSize * 0.5f, iy + kBuildSize * 0.5f,
                        m_buildSpin, icon);
        } else {
            drawHammer(r, ix + 14.0f, iy + 12.0f, icon);
        }

        // Status dot stays on the icon while collapsed.
        if ((stale || failed) && !logicBuilding) {
            float dot[4] = {icon[0], icon[1], icon[2], 1.0f};
            r.drawRoundedRect(ix + kBuildSize - 13.0f, iy + 8.0f, 6.0f, 6.0f,
                              inspRadii(3.0f), dot);
        }

        // Hover-only label. Nothing is drawn in the collapsed state.
        if (t > 0.01f) {
            bool left = buildExpandsLeft(winW, winH);
            float labelX = left ? x + 15.0f : ix + kBuildSize + 11.0f;
            float titleCol[4] = {0.94f, 0.95f, 0.99f, t};
            float subCol[4] = {0.52f, 0.55f, 0.65f, 0.92f * t};
            const char* title = "Build logic";
            const char* sub = "Up to date";
            if (logicBuilding) {
                title = "Building logic";
                sub = "Compiling C++...";
            } else if (failed) {
                title = "Build failed";
                sub = "Click to retry";
            } else if (stale) {
                title = "Build logic";
                sub = "Changes pending";
            }
            drawTextAt(r, title, labelX, iy + 8.0f, titleCol, 11.5f,
                       CSS::FontWeight::Bold);
            drawTextAt(r, sub, labelX, iy + 25.0f, subCol, 9.0f,
                       CSS::FontWeight::Normal);
        }
    }

    // Eight-dot ring spinner. The alpha trail is fixed per index while the
    // ring rotates, which reads as a smooth loader at 60fps.
    static void drawSpinner(GLRenderer& r, float cx, float cy, float phase,
                            float color[4]) {
        constexpr int kDots = 8;
        constexpr float kPi = 3.14159265358979323846f;
        for (int i = 0; i < kDots; ++i) {
            float a = phase + (float)i * (2.0f * kPi / (float)kDots);
            float px = cx + std::cos(a) * 8.0f - 1.6f;
            float py = cy + std::sin(a) * 8.0f - 1.6f;
            float fade = 0.18f + 0.82f * ((float)i / (float)(kDots - 1));
            float c[4] = {color[0], color[1], color[2], color[3] * fade};
            r.drawRoundedRect(px, py, 3.2f, 3.2f, inspRadii(1.6f), c);
        }
    }

    static void drawHammer(GLRenderer& r, float x, float y, float color[4]) {
        float head[4] = {color[0], color[1], color[2], color[3]};
        float handle[4] = {color[0], color[1], color[2], color[3] * 0.82f};
        r.drawRoundedRect(x, y + 1, 15, 7, inspRadii(2.5f), head);
        r.drawRoundedRect(x + 5.5f, y + 7, 4, 12, inspRadii(2.0f), handle);
    }

    float drawElementsTab(GLRenderer& r, float px, float y0, float pw) {
        // ── Primary inspect button ──
        float btnBg[4], btnCol[4];
        if (inspecting) {
            btnBg[0] = 0.486f; btnBg[1] = 0.416f; btnBg[2] = 0.961f; btnBg[3] = 1.0f;
            btnCol[0] = 1.0f; btnCol[1] = 1.0f; btnCol[2] = 1.0f; btnCol[3] = 1.0f;
        } else {
            btnBg[0] = 0.086f; btnBg[1] = 0.094f; btnBg[2] = 0.122f; btnBg[3] = 1.0f;
            btnCol[0] = 0.85f; btnCol[1] = 0.87f; btnCol[2] = 0.92f; btnCol[3] = 1.0f;
        }
        float btnBorder[4] = {0.17f, 0.19f, 0.24f, 1.0f};
        r.drawBorderedRoundedRect(px + 10, y0, pw - 20, 34, inspRadii(8), btnBg, 1.0f, btnBorder);
        drawTextAt(r, inspecting ? "Inspecting  \xC2\xB7  Esc to stop" : "Inspect Element  \xC2\xB7  F2",
                   px + 18, y0 + 9.0f, btnCol, 12.0f, CSS::FontWeight::Bold);

        float cy = y0 + 42.0f;
        float infoH = 76.0f;
        if (selectedNode) {
            infoH = drawNodeInfo(r, px, cy, pw, selectedNode);
        } else if (hoveredNode) {
            infoH = drawNodeInfo(r, px, cy, pw, hoveredNode);
        } else {
            drawCard(r, px + 10, cy, pw - 20, 76);
            float hintCol[4] = {0.46f, 0.49f, 0.59f, 1.0f};
            drawTextAt(r, "Hover over an element", px + 22, cy + 14, hintCol, 11.0f, CSS::FontWeight::Normal);
            drawTextAt(r, "to inspect it live", px + 22, cy + 31, hintCol, 11.0f, CSS::FontWeight::Normal);
            drawTextAt(r, "Click to lock the selection", px + 22, cy + 48, hintCol, 11.0f, CSS::FontWeight::Normal);
        }
        return 42.0f + infoH + 8.0f;
    }

    float drawRenderingTab(GLRenderer& r, float px, float y0, float pw) {
        auto& ds = m_lastStats;
        char buf[160];
        float cardX = px + 10, cardW = pw - 20;
        float valCol[4] = {0.83f, 0.85f, 0.91f, 1.0f};
        float green[4] = {0.12f, 0.79f, 0.54f, 1.0f};
        float red[4] = {0.95f, 0.32f, 0.22f, 1.0f};
        float y = y0;

        // ── RENDERER card (status + toggle) ──
        drawRendererCard(r, px, y, pw);
        y += 96.0f + 8.0f;

        // ── FRAME card ──
        float cardH = 34.0f + 5 * 17.0f;
        drawCard(r, cardX, y, cardW, cardH);
        drawSectionLabel(r, px + 22, y + 6, "FRAME");
        float ry = y + 26.0f;
        snprintf(buf, sizeof(buf), "%.0f", m_smoothedFps);
        drawRow(r, px + 22, ry, "FPS", buf, valCol); ry += 17.0f;
        snprintf(buf, sizeof(buf), "%.2f ms", m_smoothedMs);
        drawRow(r, px + 22, ry, "Frame time", buf, valCol); ry += 17.0f;
        snprintf(buf, sizeof(buf), "%d", m_frameCount);
        drawRow(r, px + 22, ry, "Frame #", buf, valCol); ry += 17.0f;
        snprintf(buf, sizeof(buf), "%d", ds.fullTreeCount);
        drawRow(r, px + 22, ry, "Total nodes", buf, valCol); ry += 17.0f;
        float rss = residentMB();
        if (rss >= 0.0f) {
            snprintf(buf, sizeof(buf), "%.1f MB", rss);
        } else {
            snprintf(buf, sizeof(buf), "n/a");
        }
        drawRow(r, px + 22, ry, "RSS (peak)", buf, valCol);
        y += cardH + 8.0f;

        // ── LAYOUT card ──
        cardH = 34.0f + 3 * 17.0f;
        drawCard(r, cardX, y, cardW, cardH);
        drawSectionLabel(r, px + 22, y + 6, "LAYOUT");
        ry = y + 26.0f;
        snprintf(buf, sizeof(buf), "%d", ds.layoutCount);
        drawRow(r, px + 22, ry, "Laid out", buf, ds.layoutCount > 0 ? red : green); ry += 17.0f;
        snprintf(buf, sizeof(buf), "%d", ds.skippedCount);
        drawRow(r, px + 22, ry, "Skipped", buf, green); ry += 17.0f;
        float pct = ds.fullTreeCount > 0 ? (ds.layoutCount * 100.0f / ds.fullTreeCount) : 0;
        snprintf(buf, sizeof(buf), "%.1f%%", pct);
        drawRow(r, px + 22, ry, "Layout %", buf, valCol);
        y += cardH + 8.0f;

        // ── PAINT card ──
        cardH = 34.0f + 3 * 17.0f;
        drawCard(r, cardX, y, cardW, cardH);
        drawSectionLabel(r, px + 22, y + 6, "PAINT");
        ry = y + 26.0f;
        snprintf(buf, sizeof(buf), "%d", ds.paintCount);
        drawRow(r, px + 22, ry, "Repainted", buf, ds.paintCount > 0 ? red : green); ry += 17.0f;
        float saved = ds.fullTreeCount - ds.paintCount;
        snprintf(buf, sizeof(buf), "%d (%.0f%%)", (int)(saved > 0 ? saved : 0),
                 ds.fullTreeCount > 0 ? (saved * 100.0f / ds.fullTreeCount) : 0);
        drawRow(r, px + 22, ry, "Cache hit", buf, green); ry += 17.0f;
        snprintf(buf, sizeof(buf), "%d", ds.culledCount);
        drawRow(r, px + 22, ry, "Culled", buf, ds.culledCount > 0 ? green : valCol);
        y += cardH + 8.0f;

        // ── FORGE card (retained-renderer counters; zero under flash) ──
        cardH = 34.0f + 4 * 17.0f;
        drawCard(r, cardX, y, cardW, cardH);
        drawSectionLabel(r, px + 22, y + 6, "FORGE");
        ry = y + 26.0f;
        const float winArea = m_mainWinW * m_mainWinH;
        float dmgPct = winArea > 0.0f ? (ds.damageArea * 100.0f / winArea) : 0.0f;
        snprintf(buf, sizeof(buf), "%d px (%.1f%%)", ds.damageArea, dmgPct);
        drawRow(r, px + 22, ry, "Damage", buf, ds.damageArea > 0 ? red : green); ry += 17.0f;
        if (ds.presentBytes > 0) {
            snprintf(buf, sizeof(buf), "%.1f MB", ds.presentBytes / 1048576.0f);
        } else {
            snprintf(buf, sizeof(buf), "skipped");
        }
        drawRow(r, px + 22, ry, "Present", buf, valCol); ry += 17.0f;
        snprintf(buf, sizeof(buf), "%d (%d KB)", ds.tileCount, ds.tileBytes / 1024);
        drawRow(r, px + 22, ry, "Tiles", buf, valCol); ry += 17.0f;
        snprintf(buf, sizeof(buf), "%d (%d KB)", ds.layerCount, ds.layerBytes / 1024);
        drawRow(r, px + 22, ry, "Layers", buf, valCol);
        y += cardH + 8.0f;

        // ── SAVINGS card ──
        cardH = 34.0f + 2 * 17.0f;
        drawCard(r, cardX, y, cardW, cardH);
        drawSectionLabel(r, px + 22, y + 6, "SAVINGS");
        ry = y + 26.0f;
        int savedLayout = ds.fullTreeCount - ds.layoutCount;
        int savedPaint = ds.fullTreeCount - ds.paintCount;
        float layoutSavings = ds.fullTreeCount > 0 ? (savedLayout * 100.0f / ds.fullTreeCount) : 0;
        float paintSavings = ds.fullTreeCount > 0 ? (savedPaint * 100.0f / ds.fullTreeCount) : 0;
        snprintf(buf, sizeof(buf), "%.0f%%", layoutSavings);
        drawRow(r, px + 22, ry, "Layout saved", buf, layoutSavings > 50 ? green : red); ry += 17.0f;
        snprintf(buf, sizeof(buf), "%.0f%%", paintSavings);
        drawRow(r, px + 22, ry, "Paint saved", buf, paintSavings > 50 ? green : red);

        y += cardH + 8.0f;

        // ── Inspector toggles (scroll with the content; previously pinned
        // to the window bottom and overlapping the cards above) ──
        const float ty = y;
        drawCard(r, cardX, ty, cardW, 118);
        float lbl[4] = {0.80f, 0.82f, 0.89f, 1.0f};
        drawTextAt(r, "Show damage", px + 22, ty + 8.0f, lbl, 11.0f, CSS::FontWeight::Normal);
        drawSwitch(r, px + pw - 58.0f, ty + 6.0f, m_showDamage);
        drawTextAt(r, "Highlight repaints", px + 22, ty + 36.0f, lbl, 11.0f, CSS::FontWeight::Normal);
        drawSwitch(r, px + pw - 58.0f, ty + 34.0f, m_highlightRepaints);
        drawTextAt(r, "Layout overlay", px + 22, ty + 64.0f, lbl, 11.0f, CSS::FontWeight::Normal);
        drawSwitch(r, px + pw - 58.0f, ty + 62.0f, m_showLayoutOverlay);
        drawTextAt(r, "Element tooltip", px + 22, ty + 92.0f, lbl, 11.0f,
                   CSS::FontWeight::Normal);
        drawSwitch(r, px + pw - 58.0f, ty + 90.0f, m_showElementTooltip);
        return ty + 118.0f + 8.0f - y0;
    }

    void drawRendererCard(GLRenderer& r, float px, float y0, float pw) {
        bool isForge = activeRenderMode() == RenderMode::Forge;
        drawCard(r, px + 10, y0, pw - 20, 96);

        drawSectionLabel(r, px + 22, y0 + 6, "RENDERER");

        // Active renderer label
        float lbl[4] = {0.55f, 0.57f, 0.66f, 1.0f};
        drawTextAt(r, "Active renderer", px + 22, y0 + 28, lbl, 11.0f, CSS::FontWeight::Normal);

        // Status pill
        const char* name = isForge ? "Forge" : "Flash";
        float tw = r.measureTextWidth(name, 11.0f, CSS::FontWeight::Bold);
        float pillW = tw + 20.0f;
        float pillX = px + pw - 22.0f - pillW;
        float pillBg[4];
        if (isForge) {
            pillBg[0] = 0.486f; pillBg[1] = 0.416f; pillBg[2] = 0.961f; pillBg[3] = 1.0f;
        } else {
            pillBg[0] = 0.10f; pillBg[1] = 0.42f; pillBg[2] = 0.42f; pillBg[3] = 1.0f;
        }
        r.drawRoundedRect(pillX, y0 + 27, pillW, 20, inspRadii(10), pillBg);
        float pillText[4] = {1.0f, 1.0f, 1.0f, 1.0f};
        drawTextAt(r, name, pillX + 10, y0 + 30, pillText, 11.0f, CSS::FontWeight::Bold);

#ifdef MORPH_FEATURE_DEV_RENDERER_SWITCH
        // Segmented Flash | Forge control
        float segY = y0 + 52.0f;
        drawRendererSegmented(r, px, segY, pw, isForge);
        const char* desc = isForge ? "Damage-limited retained-FBO" : "Full-frame rasterizer";
        float descCol[4] = {0.46f, 0.49f, 0.59f, 1.0f};
        drawTextAt(r, desc, px + 22, segY + 34.0f, descCol, 9.5f, CSS::FontWeight::Normal);
#else
        const char* fixed = isForge ? "Forge  (compile-time)" : "Flash  (compile-time)";
        float descCol[4] = {0.46f, 0.49f, 0.59f, 1.0f};
        drawTextAt(r, fixed, px + 22, y0 + 60.0f, descCol, 10.0f, CSS::FontWeight::Normal);
#endif
    }

    void drawRendererSegmented(GLRenderer& r, float px, float y, float pw, bool isForge) {
        float cW = pw - 20, h = 28.0f;
        float cBg[4] = {0.035f, 0.039f, 0.055f, 1.0f};
        r.drawRoundedRect(px + 10, y, cW, h, inspRadii(7), cBg);

        float half = (cW - 6.0f) * 0.5f;
        const char* labels[2] = {"Flash", "Forge"};
        for (int i = 0; i < 2; i++) {
            bool sel = (i == 0) ? !isForge : isForge;
            float bx = px + 10 + 3.0f + half * i;
            if (sel) {
                float pill[4];
                if (i == 0) {
                    pill[0] = 0.10f; pill[1] = 0.42f; pill[2] = 0.42f; pill[3] = 1.0f;
                } else {
                    pill[0] = 0.486f; pill[1] = 0.416f; pill[2] = 0.961f; pill[3] = 1.0f;
                }
                r.drawRoundedRect(bx, y + 3, half, h - 6, inspRadii(5), pill);
            }
            float tw = r.measureTextWidth(labels[i], 11.0f, CSS::FontWeight::Bold);
            float tc[4];
            if (sel) {
                tc[0] = 1.0f; tc[1] = 1.0f; tc[2] = 1.0f; tc[3] = 1.0f;
            } else {
                tc[0] = 0.45f; tc[1] = 0.48f; tc[2] = 0.58f; tc[3] = 1.0f;
            }
            drawTextAt(r, labels[i], bx + (half - tw) * 0.5f, y + 6.0f, tc, 11.0f, CSS::FontWeight::Bold);
        }
    }

    float logViewTop() const {
        // Panel-relative: contentY() already accounts for bottom docking and
        // the undocked window origin.
        if (m_activeTab == 2) {
            // Network list starts below toolbar+summary card; detail view
            // starts below its toolbar row.
            return netDetailOpen() ? (contentY() + 30.0f) : (contentY() + 56.0f);
        }
        return contentY() + 30.0f;
    }

    bool netDetailOpen() const { return m_selectedNetId != 0; }

    bool netDetailEntry(int id, DevNetEntry& out) const {
        if (id == 0) return false;
        auto snap = devNetSnapshot();
        for (auto& e : snap) {
            if (e.id == id) {
                out = e;
                return true;
            }
        }
        return false;
    }

    static std::string logTimestamp(double t) {
        char buf[32];
        if (t >= 60.0) snprintf(buf, sizeof(buf), "%02dm%02.0fs", (int)(t / 60.0), (double)((int)t % 60));
        else snprintf(buf, sizeof(buf), "%5.1fs", t);
        return buf;
    }

    static std::vector<std::string> wrapLogText(GLRenderer& r, const std::string& text,
                                                float maxWidth, float fontSize) {
        std::vector<std::string> lines;
        if (text.empty()) {
            lines.push_back("");
            return lines;
        }
        std::string cur;
        float curW = 0.0f;
        size_t i = 0;
        while (i < text.size()) {
            size_t j = text.find(' ', i);
            if (j == std::string::npos) j = text.size();
            std::string word = text.substr(i, j - i);
            float wordW = r.measureTextWidth(word, fontSize, CSS::FontWeight::Normal);

            if (wordW > maxWidth && cur.empty()) {
                for (char c : word) {
                    float cw = r.measureTextWidth(std::string(1, c), fontSize, CSS::FontWeight::Normal);
                    if (curW + cw > maxWidth && !cur.empty()) {
                        lines.push_back(cur);
                        cur.clear();
                        curW = 0.0f;
                    }
                    cur += c;
                    curW += cw;
                }
            } else {
                float spaceW = cur.empty() ? 0.0f : r.measureTextWidth(" ", fontSize, CSS::FontWeight::Normal);
                if (!cur.empty() && curW + spaceW + wordW > maxWidth) {
                    lines.push_back(cur);
                    cur = word;
                    curW = wordW;
                } else {
                    if (!cur.empty()) { cur += ' '; curW += spaceW; }
                    cur += word;
                    curW += wordW;
                }
            }
            i = j + 1;
        }
        if (!cur.empty()) lines.push_back(cur);
        if (lines.empty()) lines.push_back("");
        return lines;
    }

    void drawLogsTab(GLRenderer& r, float px, float y0, float pw, float winH) {
        // ── Toolbar: title + Clear button ──
        drawSectionLabel(r, px + 22, y0, "MESSAGES");
        float clearBg[4] = {0.10f, 0.11f, 0.14f, 1.0f};
        float clearBorder[4] = {0.17f, 0.19f, 0.24f, 1.0f};
        r.drawBorderedRoundedRect(px + pw - 78.0f, y0, 66.0f, 22.0f, inspRadii(6), clearBg, 1.0f, clearBorder);
        float clearCol[4] = {0.72f, 0.74f, 0.82f, 1.0f};
        drawTextAt(r, "Clear", px + pw - 64.0f, y0 + 5.0f, clearCol, 10.0f, CSS::FontWeight::Bold);

        float top = y0 + 30.0f;
        float bottom = winH - 8.0f;
        float viewH = bottom - top;
        auto entries = devLogSnapshot();

        float textX = px + 66.0f;
        float textMaxW = px + pw - 16.0f - textX;
        std::vector<std::vector<std::string>> wrapped;
        wrapped.reserve(entries.size());
        float contentH = 4.0f;
        for (auto& e : entries) {
            auto lines = wrapLogText(r, e.msg, textMaxW, 10.0f);
            contentH += lines.size() * 16.0f;
            wrapped.push_back(std::move(lines));
        }
        m_logScroll.contentH = contentH;
        m_logScroll.viewH = viewH;
        if (contentH > viewH && m_logScroll.scroll > contentH - viewH)
            m_logScroll.scroll = contentH - viewH;
        if (m_logScroll.scroll < 0.0f) m_logScroll.scroll = 0.0f;

        // ── Scrollable content ──
        r.beginClip(px, top, pw, viewH);

        float colInfo[4]  = {0.62f, 0.64f, 0.72f, 1.0f};
        float colOk[4]    = {0.20f, 0.80f, 0.55f, 1.0f};
        float colWarn[4]  = {0.95f, 0.72f, 0.24f, 1.0f};
        float colErr[4]   = {0.95f, 0.34f, 0.26f, 1.0f};
        float colTime[4]  = {0.44f, 0.46f, 0.55f, 1.0f};
        float rowBg[4]    = {0.05f, 0.055f, 0.075f, 0.6f};

        float lineY = top - m_logScroll.scroll + 2.0f;
        for (size_t k = 0; k < entries.size(); k++) {
            auto& e = entries[k];
            auto& lines = wrapped[k];
            float entryH = lines.size() * 16.0f;
            if (lineY > bottom) break;
            if (lineY + entryH < top) { lineY += entryH; continue; }

            float* col = colInfo;
            switch (e.level) {
                case LOG_OK:    col = colOk; break;
                case LOG_WARN:  col = colWarn; break;
                case LOG_ERROR: col = colErr; break;
            }

            // Row background + level bar
            r.drawRect(px + 8, lineY, pw - 26, entryH, rowBg);
            r.drawRect(px + 8, lineY, 2.5f, entryH, col);

            for (size_t li = 0; li < lines.size(); li++) {
                if (li == 0)
                    drawTextAt(r, logTimestamp(e.time), px + 16, lineY, colTime, 10.0f, CSS::FontWeight::Normal);
                drawTextAt(r, lines[li], textX, lineY, col, 10.0f, CSS::FontWeight::Normal);
                lineY += 16.0f;
            }
        }

        r.endClip();

        // ── Scrollbar ──
        if (contentH > viewH) {
            float trackBg[4] = {0.055f, 0.061f, 0.082f, 1.0f};
            float thumbCol[4] = {0.35f, 0.37f, 0.45f, 1.0f};
            float trackX = px + pw - 10.0f;
            r.drawRect(trackX, top, 6.0f, viewH, trackBg);
            float thumbH = std::max(24.0f, (viewH / contentH) * viewH);
            float maxScroll = contentH - viewH;
            float thumbY = top + (m_logScroll.scroll / maxScroll) * (viewH - thumbH);
            r.drawRoundedRect(trackX, thumbY, 6.0f, thumbH, inspRadii(3.0), thumbCol);
        }
    }

    // ── Network tab ──
    static std::string fmtBytes(size_t b) {
        char buf[32];
        if (b >= 1048576)
            snprintf(buf, sizeof(buf), "%.1fMB", (double)b / 1048576.0);
        else if (b >= 1024)
            snprintf(buf, sizeof(buf), "%.1fKB", (double)b / 1024.0);
        else
            snprintf(buf, sizeof(buf), "%zuB", b);
        return buf;
    }

    static std::string fmtMs(double s) {
        char buf[32];
        if (s <= 0.0)
            snprintf(buf, sizeof(buf), "--");
        else if (s < 1.0)
            snprintf(buf, sizeof(buf), "%.0fms", s * 1000.0);
        else
            snprintf(buf, sizeof(buf), "%.1fs", s);
        return buf;
    }

    static std::string truncateText(GLRenderer& r, const std::string& s,
                                    float maxW, float fontSize) {
        if (r.measureTextWidth(s, fontSize, CSS::FontWeight::Normal) <= maxW) return s;
        std::string t = s;
        const std::string ell = "\xE2\x80\xA6";
        while (t.size() > 1) {
            t.pop_back();
            if (r.measureTextWidth(t + ell, fontSize, CSS::FontWeight::Normal) <= maxW) break;
        }
        return t + ell;
    }

    void drawNetworkTab(GLRenderer& r, float px, float y0, float pw, float winH) {
        if (netDetailOpen()) {
            DevNetEntry e;
            if (netDetailEntry(m_selectedNetId, e)) {
                drawNetDetails(r, px, y0, pw, winH, e);
                return;
            }
            m_selectedNetId = 0; // entry evicted from the ring buffer
        }

        // ── Toolbar ──
        drawSectionLabel(r, px + 22, y0, "REQUESTS");
        float clearBg[4] = {0.10f, 0.11f, 0.14f, 1.0f};
        float clearBorder[4] = {0.17f, 0.19f, 0.24f, 1.0f};
        r.drawBorderedRoundedRect(px + pw - 78.0f, y0, 66.0f, 22.0f, inspRadii(6), clearBg, 1.0f, clearBorder);
        float clearCol[4] = {0.72f, 0.74f, 0.82f, 1.0f};
        drawTextAt(r, "Clear", px + pw - 64.0f, y0 + 5.0f, clearCol, 10.0f, CSS::FontWeight::Bold);

        // ── Summary card ──
        auto entries = devNetSnapshot();
        int total = (int)entries.size();
        int failed = 0;
        size_t bytes = 0;
        for (auto& e : entries) {
            if (e.error.size() || (e.done && e.status == 0)) failed++;
            if (e.done) bytes += e.bytes;
        }
        int ok = total - failed;

        char buf[128];
        drawCard(r, px + 10, y0 + 26, pw - 20, 26);
        float sumVal[4] = {0.80f, 0.82f, 0.89f, 1.0f};
        float sumErr[4] = {0.95f, 0.34f, 0.26f, 1.0f};
        snprintf(buf, sizeof(buf), "%d req", total);
        drawTextAt(r, buf, px + 20, y0 + 32, sumVal, 10.0f, CSS::FontWeight::Bold);
        snprintf(buf, sizeof(buf), "%d ok", ok);
        drawTextAt(r, buf, px + 84, y0 + 32, sumVal, 10.0f, CSS::FontWeight::Bold);
        snprintf(buf, sizeof(buf), "%d err", failed);
        drawTextAt(r, buf, px + 142, y0 + 32, failed ? sumErr : sumVal, 10.0f, CSS::FontWeight::Bold);
        std::string tot = fmtBytes(bytes);
        float totW = r.measureTextWidth(tot, 10.0f, CSS::FontWeight::Bold);
        drawTextAt(r, tot, px + pw - 20.0f - totW, y0 + 32, sumVal, 10.0f, CSS::FontWeight::Bold);

        // ── Request list ──
        float top = logViewTop();
        float listBottom = winH - 8.0f;
        float listH = listBottom - top;
        float rowH = 24.0f;
        float contentH = total * rowH;

        m_netScroll.contentH = contentH;
        m_netScroll.viewH = listH;
        if (contentH > listH && m_netScroll.scroll > contentH - listH)
            m_netScroll.scroll = contentH - listH;
        if (m_netScroll.scroll < 0.0f) m_netScroll.scroll = 0.0f;

        r.beginClip(px, top, pw, listH);

        if (total == 0) {
            float hintCol[4] = {0.46f, 0.49f, 0.59f, 1.0f};
            drawTextAt(r, "No network requests yet", px + 22, top + 16, hintCol, 11.0f, CSS::FontWeight::Normal);
            drawTextAt(r, "Requests made with fetch()", px + 22, top + 33, hintCol, 10.0f, CSS::FontWeight::Normal);
            drawTextAt(r, "will appear here", px + 22, top + 50, hintCol, 10.0f, CSS::FontWeight::Normal);
        } else {
            float colStatus[4]  = {0.75f, 0.78f, 0.85f, 1.0f};
            float colPending[4] = {0.44f, 0.46f, 0.55f, 1.0f};
            float colErr[4]     = {0.95f, 0.34f, 0.26f, 1.0f};
            float colGreen[4]   = {0.12f, 0.79f, 0.54f, 1.0f};
            float colBlue[4]    = {0.30f, 0.65f, 1.0f, 1.0f};
            float colOrange[4]  = {0.95f, 0.60f, 0.20f, 1.0f};
            float colMethod[4]  = {0.49f, 0.71f, 0.96f, 1.0f};
            float colUrl[4]     = {0.83f, 0.85f, 0.91f, 1.0f};
            float colDim[4]     = {0.44f, 0.46f, 0.55f, 1.0f};
            float rowBg[4]      = {0.05f, 0.055f, 0.075f, 0.5f};

            float contentX = px + 56.0f;
            float rightEnd = px + pw - 84.0f;
            float rowY = top - m_netScroll.scroll;

            for (auto& e : entries) {
                if (rowY > listBottom) break;
                if (rowY + rowH < top) { rowY += rowH; continue; }

                r.drawRect(px + 8, rowY, pw - 26, rowH - 2.0f, rowBg);

                // Status dot
                float* sCol = colPending;
                bool bad = (e.error.size() || (e.done && e.status == 0));
                if (bad) sCol = colErr;
                else if (!e.done) sCol = colPending;
                else if (e.status >= 200 && e.status < 300) sCol = colGreen;
                else if (e.status >= 300 && e.status < 400) sCol = colBlue;
                else if (e.status >= 400 && e.status < 500) sCol = colOrange;
                else if (e.status >= 500) sCol = colErr;
                r.drawRoundedRect(px + 14, rowY + 8, 8, 8, inspRadii(4), sCol);

                // Status code
                float* codeCol = bad ? colErr : (e.status == 0 ? colPending : colStatus);
                std::string code = e.status ? std::to_string(e.status) : (e.done ? "--" : "...");
                drawTextAt(r, code, px + 28, rowY + 6.0f, codeCol, 10.0f, CSS::FontWeight::Bold);

                // Method + URL (flow together so they can't overlap)
                float methodW = r.measureTextWidth(e.method, 10.0f, CSS::FontWeight::Bold);
                float urlX = contentX + methodW + 6.0f;
                float urlMaxW = rightEnd - urlX - 2.0f;
                drawTextAt(r, e.method, contentX, rowY + 6.0f, colMethod, 10.0f, CSS::FontWeight::Bold);
                std::string url = truncateText(r, e.url, urlMaxW, 10.0f);
                drawTextAt(r, url, urlX, rowY + 6.0f, colUrl, 10.0f, CSS::FontWeight::Normal);

                // Duration + size (right-aligned)
                std::string dur = fmtMs(e.done ? e.duration : 0.0);
                std::string sz = e.done ? fmtBytes(e.bytes) : "--";
                float durW = r.measureTextWidth(dur, 9.0f, CSS::FontWeight::Normal);
                float szW = r.measureTextWidth(sz, 9.0f, CSS::FontWeight::Normal);
                drawTextAt(r, dur, px + pw - 14.0f - durW, rowY + 7.0f, colDim, 9.0f, CSS::FontWeight::Normal);
                drawTextAt(r, sz, px + pw - 20.0f - durW - szW, rowY + 7.0f, colDim, 9.0f, CSS::FontWeight::Normal);

                rowY += rowH;
            }
        }

        r.endClip();

        // ── Scrollbar ──
        if (contentH > listH) {
            float trackBg[4] = {0.055f, 0.061f, 0.082f, 1.0f};
            float thumbCol[4] = {0.35f, 0.37f, 0.45f, 1.0f};
            float trackX = px + pw - 10.0f;
            r.drawRect(trackX, top, 6.0f, listH, trackBg);
            float thumbH = std::max(24.0f, (listH / contentH) * listH);
            float maxScroll = contentH - listH;
            float thumbY = top + (m_netScroll.scroll / maxScroll) * (listH - thumbH);
            r.drawRoundedRect(trackX, thumbY, 6.0f, thumbH, inspRadii(3.0), thumbCol);
        }
    }

    void drawNetDetails(GLRenderer& r, float px, float y0, float pw, float winH,
                        const DevNetEntry& e) {
        // ── Toolbar: Back button + status ──
        float bbBg[4] = {0.10f, 0.11f, 0.14f, 1.0f};
        float bbBorder[4] = {0.17f, 0.19f, 0.24f, 1.0f};
        r.drawBorderedRoundedRect(px + 10, y0, 64.0f, 22.0f, inspRadii(6), bbBg, 1.0f, bbBorder);
        float bbCol[4] = {0.72f, 0.74f, 0.82f, 1.0f};
        drawTextAt(r, "\xC2\xAB Back", px + 20, y0 + 5.0f, bbCol, 10.0f, CSS::FontWeight::Bold);

        float* stCol;
        bool bad = (e.error.size() || (e.done && e.status == 0));
        float stRed[4]   = {0.95f, 0.34f, 0.26f, 1.0f};
        float stGreen[4] = {0.12f, 0.79f, 0.54f, 1.0f};
        float stGrey[4]  = {0.62f, 0.64f, 0.72f, 1.0f};
        stCol = bad ? stRed : (e.status == 0 ? stGrey : stGreen);
        std::string status = e.error.empty()
            ? std::to_string(e.status)
            : "ERR";
        drawTextAt(r, status, px + 86, y0 + 5.0f, stCol, 10.0f, CSS::FontWeight::Bold);

        float top = logViewTop();
        float bottom = winH - 8.0f;
        float viewH = bottom - top;

        // ── Build display content ──
        float cardX = px + 10, cardW = pw - 20;
        float textX = px + 22, textMaxW = px + pw - 12.0f - textX;
        float valCol[4] = {0.83f, 0.85f, 0.91f, 1.0f};
        float dim[4]    = {0.55f, 0.57f, 0.66f, 1.0f};

        char buf[160];
        std::vector<std::vector<std::string>> generalLines;
        {
            snprintf(buf, sizeof(buf), "URL   %s", e.url.c_str());
            generalLines.push_back(wrapLogText(r, buf, textMaxW, 10.0f));
            if (e.error.empty())
                snprintf(buf, sizeof(buf), "Status   %d", e.status);
            else
                snprintf(buf, sizeof(buf), "Status   %s", e.error.c_str());
            generalLines.push_back(wrapLogText(r, buf, textMaxW, 10.0f));
            snprintf(buf, sizeof(buf), "Method   %s", e.method.c_str());
            generalLines.push_back(wrapLogText(r, buf, textMaxW, 10.0f));
            snprintf(buf, sizeof(buf), "Size     %s", fmtBytes(e.bytes).c_str());
            generalLines.push_back(wrapLogText(r, buf, textMaxW, 10.0f));
            snprintf(buf, sizeof(buf), "Time     %s", fmtMs(e.duration).c_str());
            generalLines.push_back(wrapLogText(r, buf, textMaxW, 10.0f));
        }

        // Response + request headers as wrapped line blocks.
        auto headerLines = [&](const std::string& head) {
            std::vector<std::string> out;
            if (head.empty()) {
                out.push_back("(none captured)");
                return out;
            }
            std::string cur;
            for (char c : head) {
                if (c == '\n') {
                    if (!cur.empty() && cur.back() == '\r') cur.pop_back();
                    auto w = wrapLogText(r, cur, textMaxW, 10.0f);
                    for (auto& l : w) out.push_back(l);
                    cur.clear();
                } else {
                    cur += c;
                }
            }
            if (!cur.empty()) {
                auto w = wrapLogText(r, cur, textMaxW, 10.0f);
                for (auto& l : w) out.push_back(l);
            }
            return out;
        };
        auto respLines = headerLines(e.responseHeaders);
        auto reqLines = headerLines(e.requestHeaders);

        std::vector<std::string> bodyLines;
        if (e.bodyPreview.empty())
            bodyLines.push_back("(no body)");
        else
            bodyLines = wrapLogText(r, e.bodyPreview, textMaxW, 10.0f);

        // ── Measure content height ──
        auto countH = [](const std::vector<std::vector<std::string>>& g) {
            float h = 0.0f;
            for (auto& l : g) h += l.size() * 16.0f;
            return h;
        };
        float generalH = 26.0f + countH(generalLines);
        float respH    = 26.0f + respLines.size() * 16.0f;
        float reqH     = 26.0f + reqLines.size() * 16.0f;
        float bodyH    = 26.0f + bodyLines.size() * 16.0f;
        float contentH = 4.0f + generalH + 8.0f + respH + 8.0f + reqH + 8.0f + bodyH + 8.0f;

        m_netScroll.contentH = contentH;
        m_netScroll.viewH = viewH;
        if (contentH > viewH && m_netScroll.scroll > contentH - viewH)
            m_netScroll.scroll = contentH - viewH;
        if (m_netScroll.scroll < 0.0f) m_netScroll.scroll = 0.0f;

        // ── Draw ──
        r.beginClip(px, top, pw, viewH);
        float y = top - m_netScroll.scroll + 4.0f;

        drawCard(r, cardX, y, cardW, generalH);
        drawSectionLabel(r, px + 22, y + 6, "GENERAL");
        float ry = y + 26.0f;
        for (auto& lines : generalLines) {
            bool first = true;
            for (auto& l : lines) {
                float* c = first ? valCol : dim;
                drawTextAt(r, l, textX, ry, c, 10.0f, CSS::FontWeight::Normal);
                first = false;
                ry += 16.0f;
            }
        }
        y += generalH + 8.0f;

        drawCard(r, cardX, y, cardW, respH);
        drawSectionLabel(r, px + 22, y + 6, "RESPONSE HEADERS");
        ry = y + 26.0f;
        for (auto& l : respLines) {
            drawTextAt(r, l, textX, ry, valCol, 10.0f, CSS::FontWeight::Normal);
            ry += 16.0f;
        }
        y += respH + 8.0f;

        drawCard(r, cardX, y, cardW, reqH);
        drawSectionLabel(r, px + 22, y + 6, "REQUEST HEADERS");
        ry = y + 26.0f;
        for (auto& l : reqLines) {
            drawTextAt(r, l, textX, ry, valCol, 10.0f, CSS::FontWeight::Normal);
            ry += 16.0f;
        }
        y += reqH + 8.0f;

        drawCard(r, cardX, y, cardW, bodyH);
        drawSectionLabel(r, px + 22, y + 6, "BODY");
        ry = y + 26.0f;
        for (auto& l : bodyLines) {
            drawTextAt(r, l, textX, ry, valCol, 10.0f, CSS::FontWeight::Normal);
            ry += 16.0f;
        }
        y += bodyH + 8.0f;

        r.endClip();

        // ── Scrollbar ──
        if (contentH > viewH) {
            float trackBg[4] = {0.055f, 0.061f, 0.082f, 1.0f};
            float thumbCol[4] = {0.35f, 0.37f, 0.45f, 1.0f};
            float trackX = px + pw - 10.0f;
            r.drawRect(trackX, top, 6.0f, viewH, trackBg);
            float thumbH = std::max(24.0f, (viewH / contentH) * viewH);
            float maxScroll = contentH - viewH;
            float thumbY = top + (m_netScroll.scroll / maxScroll) * (viewH - thumbH);
            r.drawRoundedRect(trackX, thumbY, 6.0f, thumbH, inspRadii(3.0), thumbCol);
        }
    }

    float drawNodeInfo(GLRenderer& r, float px, float y0, float pw, MorphNode* n) {
        if (!n) return 0.0f;
        auto& s = n->style;

        float cardX = px + 10, cardW = pw - 20;
        float valCol[4] = {0.83f, 0.85f, 0.91f, 1.0f};
        float white[4] = {0.95f, 0.95f, 0.98f, 1.0f};
        float y = y0;
        char buf[160];
        BoxMetrics bm = measureBox(n);

        // ── ELEMENT card ──
        float cardH = 88.0f;
        drawCard(r, cardX, y, cardW, cardH);
        drawSectionLabel(r, px + 22, y + 6, "ELEMENT");

        std::string tag;
        if (n->type == NodeType::Text) {
            tag = "text";
        } else {
            tag = ::toString(n->type);
        }
        float badgeW = r.measureTextWidth("<" + tag + ">", 11.0f, CSS::FontWeight::Bold) + 16.0f;
        float badgeBg[4] = {0.19f, 0.17f, 0.36f, 1.0f};
        float badgeBorder[4] = {0.486f, 0.416f, 0.961f, 0.55f};
        r.drawBorderedRoundedRect(px + 22, y + 22, badgeW, 22, inspRadii(6), badgeBg, 1.0f, badgeBorder);
        drawTextAt(r, "<" + tag + ">", px + 30, y + 26, white, 11.0f, CSS::FontWeight::Bold);

        // Clear selection button
        if (n == selectedNode) {
            float cbBg[4] = {0.11f, 0.12f, 0.15f, 1.0f};
            r.drawRoundedRect(px + pw - 44.0f, y + 22, 24, 22, inspRadii(6), cbBg);
            float cbCol[4] = {0.75f, 0.45f, 0.45f, 1.0f};
            drawTextAt(r, "\xC3\x97", px + pw - 36.0f, y + 25, cbCol, 14.0f, CSS::FontWeight::Bold);
        }

        // Breadcrumb — parent chain
        std::string trail;
        for (auto* p = n; p; p = p->parent) {
            std::string t = ::toString(p->type);
            if (t == "__text__") t = "text";
            if (!trail.empty()) trail = t + " / " + trail;
            else trail = t;
            if (trail.size() > 48) break;
        }
        if (trail.size() > 60) trail = trail.substr(trail.size() - 60);
        float trailCol[4] = {0.62f, 0.64f, 0.72f, 1.0f};
        drawTextAt(r, trail, px + 22, y + 52, trailCol, 9.0f, CSS::FontWeight::Normal);

        std::string idc;
        if (!n->nodeId.empty()) idc += "#" + n->nodeId;
        if (!n->className.empty()) idc += "." + n->className;
        float idCol[4] = {0.55f, 0.57f, 0.66f, 1.0f};
        drawTextAt(r, idc.empty() ? "div" : idc, px + 22, y + 68, idCol, 10.0f, CSS::FontWeight::Normal);
        y += cardH + 8.0f;

        // ── BOX MODEL card ──
        // Fixed-size square diagram, centered in the card. It keeps its
        // proportions and does not stretch or grow when the panel resizes.
        float boxSide = std::min(cardW - 28.0f, 272.0f);
        float boxX = cardX + (cardW - boxSide) * 0.5f;
        cardH = 26.0f + boxSide + 14.0f;
        drawCard(r, cardX, y, cardW, cardH);
        drawSectionLabel(r, px + 22, y + 6, "BOX MODEL");
        drawBoxDiagram(r, boxX, y + 26.0f, boxSide, boxSide, bm);
        y += cardH + 8.0f;

        // ── LAYOUT card ──
#ifdef MORPH_FEATURE_BORDER
        int layoutRows = 6;
#else
        int layoutRows = 5;
#endif
        cardH = 34.0f + layoutRows * 17.0f;
        drawCard(r, cardX, y, cardW, cardH);
        drawSectionLabel(r, px + 22, y + 6, "LAYOUT");
        float ry = y + 26.0f;
        snprintf(buf, sizeof(buf), "%.0f \xC3\x97 %.0f", bm.w, bm.h);
        drawRow(r, px + 22, ry, "Size", buf, valCol); ry += 17.0f;
        snprintf(buf, sizeof(buf), "%.0f \xC3\x97 %.0f", bm.cw, bm.ch);
        drawRow(r, px + 22, ry, "Content", buf, valCol); ry += 17.0f;
        snprintf(buf, sizeof(buf), "(%.0f, %.0f)", n->x, n->y);
        drawRow(r, px + 22, ry, "Position", buf, valCol); ry += 17.0f;
        char marginS[64], padS[64];
        fmtSides(marginS, sizeof(marginS), bm.mt, bm.mr, bm.mb, bm.ml);
        drawRow(r, px + 22, ry, "Margin", marginS, valCol); ry += 17.0f;
#ifdef MORPH_FEATURE_BORDER
        char bwS[16];
        fmtPx(bwS, sizeof(bwS), bm.bw);
        drawRow(r, px + 22, ry, "Border", bwS, valCol); ry += 17.0f;
#endif
        fmtSides(padS, sizeof(padS), bm.pt, bm.pr, bm.pb, bm.pl);
        drawRow(r, px + 22, ry, "Padding", padS, valCol);
        y += cardH + 8.0f;

        // ── DISPLAY card ──
        cardH = 34.0f + 4 * 17.0f;
        drawCard(r, cardX, y, cardW, cardH);
        drawSectionLabel(r, px + 22, y + 6, "DISPLAY");
        ry = y + 26.0f;
        drawRow(r, px + 22, ry, "Display", CSS::toString(s.display), valCol); ry += 17.0f;
        drawRow(r, px + 22, ry, "Overflow X", CSS::toString(s.overflowX), valCol); ry += 17.0f;
        drawRow(r, px + 22, ry, "Overflow Y", CSS::toString(s.overflowY), valCol); ry += 17.0f;
        drawRow(r, px + 22, ry, "Box Sizing", CSS::toString(s.boxSizing), valCol);
        y += cardH + 8.0f;

        // ── STYLE card ──
        cardH = 34.0f + 5 * 17.0f;
        drawCard(r, cardX, y, cardW, cardH);
        drawSectionLabel(r, px + 22, y + 6, "STYLE");
        ry = y + 26.0f;

        float lbl[4] = {0.55f, 0.57f, 0.66f, 1.0f};
        float swatchX = px + pw - 34.0f;

        drawTextAt(r, "Color", px + 22, ry, lbl, 11.0f, CSS::FontWeight::Normal);
        drawSwatch(r, swatchX, ry + 1, s.color);
        formatColor(buf, sizeof(buf), s.color);
        drawTextAt(r, buf, px + 112, ry, valCol, 11.0f, CSS::FontWeight::Normal);
        ry += 17.0f;

        drawTextAt(r, "Background", px + 22, ry, lbl, 11.0f, CSS::FontWeight::Normal);
        drawSwatch(r, swatchX, ry + 1, s.bgColor);
        formatColor(buf, sizeof(buf), s.bgColor);
        drawTextAt(r, buf, px + 112, ry, valCol, 11.0f, CSS::FontWeight::Normal);
        ry += 17.0f;

        snprintf(buf, sizeof(buf), "%.0fpx", n->resolvedFontSize(nullptr));
        drawRow(r, px + 22, ry, "Font Size", buf, valCol); ry += 17.0f;
        drawRow(r, px + 22, ry, "Weight", CSS::toString(s.fontWeight), valCol); ry += 17.0f;
        drawRow(r, px + 22, ry, "Align", CSS::toString(s.textAlign), valCol);
        return y + cardH - y0;
    }
};
