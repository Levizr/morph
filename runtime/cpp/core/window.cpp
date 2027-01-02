#include "window.h"
#include "window_manager.h"
#include <algorithm>
#include "clipboard.h"
#ifdef MORPH_FEATURE_DIALOG
#include "dialog_native.h"
#endif
#ifdef MORPH_FEATURE_MICROTASKS
#include "../reactivity/microtask.h"
#endif
#include "renderers/flash/flash.h"
#include "renderers/forge/forge.h"
#include "renderers/forge/damage.h"
#ifdef MORPH_GFX_SOKOL
// sokol-selected builds only: announces the compiled sokol backend (and,
// for the GLCORE parity backend, sets sokol up). OpenGL-only builds never
// include or call this — no sokol trace in those binaries.
#include "gfx/backend.h"
#endif
#ifdef MORPH_FEATURE_INPUT
#include "../ui/input.h"
#endif
#ifdef MORPH_FEATURE_TEXT_SHADOW
#include "../ui/text.h"
#endif
#ifdef MORPH_FEATURE_SHADOW
#include "../ui/shadow_paint.h"
#endif
#include <GLFW/glfw3.h>
// Pointer grab for scrollbar thumb drags (devtools-style: the drag
// keeps tracking past the window edge with the cursor visible).
// Supports both X11 and Wayland backends.
#if defined(__linux__) && !defined(__ANDROID__)
#define GLFW_EXPOSE_NATIVE_X11
#ifndef MORPH_GLFW_X11_ONLY
#define GLFW_EXPOSE_NATIVE_WAYLAND
#endif
#include <GLFW/glfw3native.h>
#include <X11/Xlib.h>
#ifndef MORPH_GLFW_X11_ONLY
#include <wayland-client.h>
#endif
#endif
// Included after GLFW's native headers so a Wayland-enabled build sees both
// the X11 and Wayland native declarations (glfw3native.h is include-guarded).
#include "clipboard_native.h"
#include <algorithm>
#include <cstdio>
#include <cstdlib>
#include <vector>
// <print> is C++23 but not in libc++ until LLVM 17 (macOS Xcode 16 and
// older lack it), so include it only where the toolchain provides it.
#if __has_include(<print>)
#include <print>
#endif

RepaintHookFn g_repaintHook = nullptr;

#ifdef MORPH_FEATURE_MICROTASKS
namespace {
// Input callbacks are task boundaries: queued microtasks run after the
// handler chain returns, including early-return paths.
struct MicrotaskDrain {
    ~MicrotaskDrain() { morph::run_microtasks(); }
};
} // namespace
#endif

// Double-click detection: threshold in seconds
static double s_lastClickTime = 0.0;
static const double DBL_CLICK_THRESHOLD = 0.3;
// Pressed-button bitmask for e.buttons (bit = GLFW button index).
static int s_buttonsDown = 0;
// Consecutive click count for e.detail.
static int s_clickCount = 0;
// True while an X11 pointer grab for a scrollbar drag is held.
static bool s_pointerGrabActive = false;

// Grab the pointer so a scrollbar thumb drag keeps receiving motion and
// button events past the window edge (cursor stays visible).
// Supports both X11 and Wayland backends.
static void grabPointerForDrag(GLFWwindow* win)
{
#if defined(__linux__) && !defined(__ANDROID__)
    if (s_pointerGrabActive || !win)
    {
        return;
    }
#ifndef MORPH_GLFW_X11_ONLY
    // Try Wayland first (preferred on Wayland sessions)
    struct wl_display* wl_dpy = glfwGetWaylandDisplay();
    struct wl_surface* wl_surf = glfwGetWaylandWindow(win);
    if (wl_dpy && wl_surf)
    {
        // Wayland pointer confinement via relative pointer / pointer constraints
        // For now, we skip the grab on Wayland and rely on node-capture behavior.
        // TODO: Implement proper Wayland pointer confinement via zwp_pointer_constraints_v1
        return;
    }
#endif
    // Fallback to X11
    Display* dpy = glfwGetX11Display();
    ::Window xw = glfwGetX11Window(win);
    if (!dpy || !xw)
    {
        return;
    }
    int rc = XGrabPointer(dpy, xw, True,
        ButtonPressMask | ButtonReleaseMask | PointerMotionMask,
        GrabModeAsync, GrabModeAsync, None, None, CurrentTime);
    if (rc == GrabSuccess)
    {
        s_pointerGrabActive = true;
    }
#else
    (void)win;
#endif
}

static void ungrabPointerForDrag()
{
#if defined(__linux__) && !defined(__ANDROID__)
    if (!s_pointerGrabActive)
    {
        return;
    }
#ifndef MORPH_GLFW_X11_ONLY
    // Try Wayland first
    struct wl_display* wl_dpy = glfwGetWaylandDisplay();
    if (wl_dpy)
    {
        // No explicit ungrab needed for Wayland (we didn't grab)
        s_pointerGrabActive = false;
        return;
    }
#endif
    // Fallback to X11
    Display* dpy = glfwGetX11Display();
    if (dpy)
    {
        XUngrabPointer(dpy, CurrentTime);
        XFlush(dpy);
    }
    s_pointerGrabActive = false;
#endif
}
// Node currently :active (pressed) — cleared on release / tree rebuild
// Used by MorphWindow::render()'s non-dirty path before its (later) definition.
static void clearAllDirty(MorphNode *n);

namespace morph {
void installClipboardBackend() {
    clipboard_native::install();
}
#ifdef MORPH_FEATURE_DIALOG
void installDialogBackend() {
    dialog_native::install();
}
#endif
} // namespace morph

// :hover / :active match a *set*: the pointer node plus every ancestor. These
// helpers only fire onHover/onActive on nodes whose membership in the set
// actually changed, so the pointer sliding from a button into its own label
// does not re-trigger the button's hover/active transition.
static int _chainOf(MorphNode* n, MorphNode* out[64]) {
    int len = 0;
    while (n && len < 64) {
        out[len++] = n;
        n = n->parent;
    }
    return len;
}

static void _fireHoverDelta(MorphNode* oldNode, MorphNode* newNode) {
    MorphNode* oldChain[64];
    MorphNode* newChain[64];
    int ol = _chainOf(oldNode, oldChain);
    int nl = _chainOf(newNode, newChain);
    int common = 0;
    while (common < ol && common < nl && oldChain[ol - 1 - common] == newChain[nl - 1 - common])
        common++;
    for (int i = 0; i < ol - common; ++i)
        oldChain[i]->onHover(false);
    for (int i = 0; i < nl - common; ++i)
        newChain[i]->onHover(true);
}

static void _applyActiveChain(MorphNode* n, bool state) {
    for (MorphNode* a = n; a; a = a->parent)
        a->onActive(state);
}

void MorphWindow::injectMouseButton(int btn, int act, int mods, float mx, float my)
{
#ifdef MORPH_FEATURE_MICROTASKS
    MicrotaskDrain microtask_drain;
#endif
    MorphWindow* self = this;
    // Right press opens the context menu (no press tracking or focus
    // change); the release only updates the button mask and dispatches.
    if (btn == GLFW_MOUSE_BUTTON_2)
    {
        if (!self || !self->m_root)
            return;
        MorphEvent e;
        e.button = btn;
        e.x = (float)mx;
        e.y = (float)my;
        if (act == GLFW_PRESS)
            s_buttonsDown |= (1 << btn);
        else
            s_buttonsDown &= ~(1 << btn);
        e.buttons = s_buttonsDown;
        e.type = (act == GLFW_PRESS) ? EventType::ContextMenu : EventType::MouseUp;
        e.detail = 0;
        self->m_root->dispatchEvent(e, (float)mx, (float)my);
        return;
    }
    if (btn == GLFW_MOUSE_BUTTON_1)
    {
        (void)mods;
        if (!self || !self->m_root)
            return;
        MorphEvent e;
        e.type = (act == GLFW_PRESS) ? EventType::MouseDown : EventType::MouseUp;
        e.button = btn;
        e.x = (float)mx;
        e.y = (float)my;
        if (act == GLFW_PRESS)
            s_buttonsDown |= (1 << btn);
        else
            s_buttonsDown &= ~(1 << btn);
        e.buttons = s_buttonsDown;

        // Press node + click count up front so every dispatched event
        // (down, up, pointer, click) carries the current e.detail.
        MorphNode* pressNodeNow = nullptr;
        if (act == GLFW_PRESS)
        {
            pressNodeNow = self->m_root->hitTest((float)mx, (float)my);
            double now = glfwGetTime();
            if (pressNodeNow == MorphNode::s_lastClickNode && now - s_lastClickTime < DBL_CLICK_THRESHOLD)
                s_clickCount++;
            else
                s_clickCount = 1;
            MorphNode::s_lastClickNode = pressNodeNow;
        }
        e.detail = s_clickCount;
        // End a mouse drag started inside a captured node (e.g. <input>
        // selection, scrollbar thumb) even when the button is released
        // outside its box. Without this a release outside the scrollbar
        // leaves scrollDragging set and the thumb follows the cursor
        // forever, held or not.
        if (act == GLFW_RELEASE && MorphNode::s_mouseCapture)
        {
            MorphNode* cap = MorphNode::s_mouseCapture;
            e.type = EventType::MouseUp;
            cap->onEvent(e);
#ifdef MORPH_FEATURE_SCROLL
            cap->scrollDragging = false;
#endif
            ungrabPointerForDrag();
            MorphNode::s_mouseCapture = nullptr;
            e.type = EventType::MouseUp;   // normal dispatch still runs below
        }
        else if (act == GLFW_RELEASE && s_pointerGrabActive)
        {
            // Captured node died mid-drag (conditional branch swapped):
            // drop the orphaned grab so motion events flow normally again.
            ungrabPointerForDrag();
        }

        self->m_root->dispatchEvent(e, (float)mx, (float)my);
        if (act == GLFW_PRESS)
        {
            e.type = EventType::PointerDown;
            self->m_root->dispatchEvent(e, (float)mx, (float)my);
            e.type = EventType::MouseDown;
        }
        else
        {
            e.type = EventType::PointerUp;
            self->m_root->dispatchEvent(e, (float)mx, (float)my);
            e.type = EventType::MouseUp;
        }

        // :active pseudo-class — apply on press, release on button up
        if (act == GLFW_PRESS)
        {
            if (MorphNode::s_activePressNode)
                _applyActiveChain(MorphNode::s_activePressNode, false);
            MorphNode::s_activePressNode = pressNodeNow;
            if (MorphNode::s_activePressNode)
                _applyActiveChain(MorphNode::s_activePressNode, true);

            // ── Keyboard focus model ────────────────────────────
            // The press node (or its nearest ancestor with a focus
            // target — labels forward to their control) takes focus.
            // Clicking anywhere else releases focus, browser-style.
            MorphNode* target = MorphNode::s_activePressNode;
            while (target && !target->focusTarget())
                target = target->parent;
            if (target && target->focusTarget())
                target->focusTarget()->requestFocus();
            else if (MorphNode::s_focusedNode)
                MorphNode::s_focusedNode->blur();
#ifdef MORPH_FEATURE_SCROLL
            // A thumb press captured the node above: grab the pointer so
            // the drag survives past the window edge. Every press, not
            // just rapid double-presses.
            if (MorphNode::s_mouseCapture && MorphNode::s_mouseCapture->scrollDragging)
            {
                grabPointerForDrag(m_handle);
            }
#endif
        }
        else
        {
            // Click fires on release, only when press and release hit the
            // same node — press-drag-release elsewhere is a drag, not a
            // click. DoubleClick follows the same match on second release.
            MorphNode* pressNode = MorphNode::s_activePressNode;
            if (pressNode)
            {
                MorphNode* releaseNode = self->m_root->hitTest((float)mx, (float)my);
                if (releaseNode == pressNode)
                {
                    double now = glfwGetTime();
                    e.type = EventType::Click;
                    self->m_root->dispatchEvent(e, (float)mx, (float)my);
                    if (now - s_lastClickTime < DBL_CLICK_THRESHOLD)
                    {
                        e.type = EventType::DoubleClick;
                        self->m_root->dispatchEvent(e, (float)mx, (float)my);
                    }
                    s_lastClickTime = now;
                }
                // The handler may have navigated (tree deleted — the node
                // destructor nulled the static). Re-read instead of
                // trusting the local; a deleted press cancels like a drag.
                pressNode = MorphNode::s_activePressNode;
                if (pressNode)
                {
                    _applyActiveChain(pressNode, false);
                }
            }
            MorphNode::s_activePressNode = nullptr;
        }
    }
}
void MorphWindow::mouseButtonCb(GLFWwindow *win, int btn, int act, int mods)
{
    auto *self = (MorphWindow *)glfwGetWindowUserPointer(win);
    if (!self)
        return;
    double mx, my;
    glfwGetCursorPos(win, &mx, &my);
    self->injectMouseButton(btn, act, mods, (float)mx, (float)my);
}

// glfwGetKeyName only names printable keys; control keys (arrows, Home,
// End, Delete...) come back NULL, so map the common ones by GLFW code.
static std::string keyEventName(int key, int scancode, int mods)
{
    // Shifted letters report uppercase like browsers ("A", not "a").
    bool shift = (mods & 0x01) != 0;
    if (const char *n = glfwGetKeyName(key, scancode))
    {
        if (shift && n[0] >= 'a' && n[0] <= 'z' && n[1] == '\0')
            return std::string(1, (char)(n[0] - 'a' + 'A'));
        // Shifted symbols likewise ("=" + Shift -> "+"). US layout —
        // GLFW reports physical keys only, so browsers on other layouts
        // may disagree; letters above are layout-independent.
        if (shift && n[1] == '\0') {
            switch (n[0]) {
                case '1': return "!";
                case '2': return "@";
                case '3': return "#";
                case '4': return "$";
                case '5': return "%";
                case '6': return "^";
                case '7': return "&";
                case '8': return "*";
                case '9': return "(";
                case '0': return ")";
                case '-': return "_";
                case '=': return "+";
                case '[': return "{";
                case ']': return "}";
                case '\\': return "|";
                case ';': return ":";
                case '\'': return "\"";
                case ',': return "<";
                case '.': return ">";
                case '/': return "?";
                case '`': return "~";
                default: break;
            }
        }
        return n;
    }
    switch (key) {
        case GLFW_KEY_ESCAPE:     return "Escape";
        case GLFW_KEY_ENTER:      return "Enter";
        case GLFW_KEY_KP_ENTER:   return "Enter";
        case GLFW_KEY_TAB:        return "Tab";
        case GLFW_KEY_BACKSPACE:  return "Backspace";
        case GLFW_KEY_INSERT:     return "Insert";
        case GLFW_KEY_DELETE:     return "Delete";
        case GLFW_KEY_RIGHT:      return "ArrowRight";
        case GLFW_KEY_LEFT:       return "ArrowLeft";
        case GLFW_KEY_DOWN:       return "ArrowDown";
        case GLFW_KEY_UP:         return "ArrowUp";
        case GLFW_KEY_PAGE_UP:    return "PageUp";
        case GLFW_KEY_PAGE_DOWN:  return "PageDown";
        case GLFW_KEY_HOME:       return "Home";
        case GLFW_KEY_END:        return "End";
        default: break;
    }
    if (key >= GLFW_KEY_F1 && key <= GLFW_KEY_F12)
        return "F" + std::to_string(key - GLFW_KEY_F1 + 1);
    if (key == GLFW_KEY_SPACE) return " ";
    if (key == GLFW_KEY_LEFT_SHIFT || key == GLFW_KEY_RIGHT_SHIFT) return "Shift";
    if (key == GLFW_KEY_LEFT_CONTROL || key == GLFW_KEY_RIGHT_CONTROL) return "Control";
    if (key == GLFW_KEY_LEFT_ALT || key == GLFW_KEY_RIGHT_ALT) return "Alt";
    if (key == GLFW_KEY_LEFT_SUPER || key == GLFW_KEY_RIGHT_SUPER) return "Meta";
    return "";
}

// Physical key code (KeyA, Digit1, Escape, …) for e.code.
static std::string keyCodeName(int key)
{
    if (key >= GLFW_KEY_A && key <= GLFW_KEY_Z)
        return std::string("Key") + (char)('A' + key - GLFW_KEY_A);
    if (key >= GLFW_KEY_0 && key <= GLFW_KEY_9)
        return std::string("Digit") + (char)('0' + key - GLFW_KEY_0);
    if (key >= GLFW_KEY_F1 && key <= GLFW_KEY_F12)
        return "F" + std::to_string(key - GLFW_KEY_F1 + 1);
    switch (key) {
        case GLFW_KEY_ESCAPE: return "Escape";
        case GLFW_KEY_ENTER: case GLFW_KEY_KP_ENTER: return "Enter";
        case GLFW_KEY_TAB: return "Tab";
        case GLFW_KEY_BACKSPACE: return "Backspace";
        case GLFW_KEY_INSERT: return "Insert";
        case GLFW_KEY_DELETE: return "Delete";
        case GLFW_KEY_RIGHT: return "ArrowRight";
        case GLFW_KEY_LEFT: return "ArrowLeft";
        case GLFW_KEY_DOWN: return "ArrowDown";
        case GLFW_KEY_UP: return "ArrowUp";
        case GLFW_KEY_PAGE_UP: return "PageUp";
        case GLFW_KEY_PAGE_DOWN: return "PageDown";
        case GLFW_KEY_HOME: return "Home";
        case GLFW_KEY_END: return "End";
        case GLFW_KEY_SPACE: return "Space";
        case GLFW_KEY_LEFT_SHIFT: return "ShiftLeft";
        case GLFW_KEY_RIGHT_SHIFT: return "ShiftRight";
        case GLFW_KEY_LEFT_CONTROL: return "ControlLeft";
        case GLFW_KEY_RIGHT_CONTROL: return "ControlRight";
        case GLFW_KEY_LEFT_ALT: return "AltLeft";
        case GLFW_KEY_RIGHT_ALT: return "AltRight";
        case GLFW_KEY_LEFT_SUPER: return "MetaLeft";
        case GLFW_KEY_RIGHT_SUPER: return "MetaRight";
        case GLFW_KEY_EQUAL: return "Equal";
        case GLFW_KEY_MINUS: return "Minus";
        case GLFW_KEY_SLASH: return "Slash";
        case GLFW_KEY_PERIOD: return "Period";
        case GLFW_KEY_COMMA: return "Comma";
        case GLFW_KEY_LEFT_BRACKET: return "BracketLeft";
        case GLFW_KEY_RIGHT_BRACKET: return "BracketRight";
        case GLFW_KEY_SEMICOLON: return "Semicolon";
        case GLFW_KEY_APOSTROPHE: return "Quote";
        case GLFW_KEY_BACKSLASH: return "Backslash";
        case GLFW_KEY_GRAVE_ACCENT: return "Backquote";
        case GLFW_KEY_KP_0: return "Numpad0";
        case GLFW_KEY_KP_1: return "Numpad1";
        case GLFW_KEY_KP_2: return "Numpad2";
        case GLFW_KEY_KP_3: return "Numpad3";
        case GLFW_KEY_KP_4: return "Numpad4";
        case GLFW_KEY_KP_5: return "Numpad5";
        case GLFW_KEY_KP_6: return "Numpad6";
        case GLFW_KEY_KP_7: return "Numpad7";
        case GLFW_KEY_KP_8: return "Numpad8";
        case GLFW_KEY_KP_9: return "Numpad9";
        case GLFW_KEY_KP_ADD: return "NumpadAdd";
        case GLFW_KEY_KP_SUBTRACT: return "NumpadSubtract";
        case GLFW_KEY_KP_MULTIPLY: return "NumpadMultiply";
        case GLFW_KEY_KP_DIVIDE: return "NumpadDivide";
        case GLFW_KEY_KP_DECIMAL: return "NumpadDecimal";
        default: break;
    }
    return "";
}

void MorphWindow::injectKey(int key, int scancode, int act, int mods, float mx, float my)
{
#ifdef MORPH_FEATURE_MICROTASKS
    MicrotaskDrain microtask_drain;
#endif
    MorphWindow* self = this;
    if (!self || !self->m_root)
        return;
    MorphEvent e;
    e.type = (act == GLFW_PRESS || act == GLFW_REPEAT) ? EventType::KeyDown : EventType::KeyUp;
    e.key = keyEventName(key, scancode, mods);
    e.code = keyCodeName(key);
    e.x = (float)mx;
    e.y = (float)my;
    e.mods = mods;
    // GLFW does not report a modifier as active on its own press event,
    // and X11 still reports it as active on its release event; browsers
    // set the bit on press and clear it on release, so do both here.
    if (act == GLFW_PRESS || act == GLFW_REPEAT) {
        if (key == GLFW_KEY_LEFT_SHIFT || key == GLFW_KEY_RIGHT_SHIFT) e.mods |= 0x01;
        else if (key == GLFW_KEY_LEFT_CONTROL || key == GLFW_KEY_RIGHT_CONTROL) e.mods |= 0x02;
        else if (key == GLFW_KEY_LEFT_ALT || key == GLFW_KEY_RIGHT_ALT) e.mods |= 0x04;
        else if (key == GLFW_KEY_LEFT_SUPER || key == GLFW_KEY_RIGHT_SUPER) e.mods |= 0x08;
    } else {
        if (key == GLFW_KEY_LEFT_SHIFT || key == GLFW_KEY_RIGHT_SHIFT) e.mods &= ~0x01;
        else if (key == GLFW_KEY_LEFT_CONTROL || key == GLFW_KEY_RIGHT_CONTROL) e.mods &= ~0x02;
        else if (key == GLFW_KEY_LEFT_ALT || key == GLFW_KEY_RIGHT_ALT) e.mods &= ~0x04;
        else if (key == GLFW_KEY_LEFT_SUPER || key == GLFW_KEY_RIGHT_SUPER) e.mods &= ~0x08;
    }
    e.repeat = (act == GLFW_REPEAT);
    e.buttons = s_buttonsDown;

    // ── Focus routing ───────────────────────────────────────
    // A focused node (e.g. an <input>) gets keys first; consuming the
    // event stops it from also reaching whatever is under the cursor.
    if ((act == GLFW_PRESS || act == GLFW_REPEAT) && MorphNode::s_focusedNode) {
        if (MorphNode::s_focusedNode->onKeyEvent(e))
            return;
    }
    MorphNode* keyHit = self->m_root->hitTest((float)mx, (float)my);
    bool keyHandled = self->m_root->dispatchEvent(e, (float)mx, (float)my);
    // ── Window-level key listeners (no bubbling) ────────────────────
    // Key events the cursor dispatch did not handle fall through to the
    // root (the <body> node), so a window-level onKeyDown/onKeyUp works
    // wherever the pointer is. Skipped when the root already saw the
    // event (cursor over empty body) to avoid double delivery.
    if (!keyHandled
        && (e.type == EventType::KeyDown || e.type == EventType::KeyUp)
        && keyHit != self->m_root) {
        self->m_root->onEvent(e);
    }
}
void MorphWindow::KeyCb(GLFWwindow *win, int key, int scancode, int act, int mods)
{
    auto *self = (MorphWindow *)glfwGetWindowUserPointer(win);
    if (!self)
        return;
    double mx, my;
    glfwGetCursorPos(win, &mx, &my);
    self->injectKey(key, scancode, act, mods, (float)mx, (float)my);
}

void MorphWindow::CharCb(GLFWwindow *win, unsigned int codepoint)
{
#ifdef MORPH_FEATURE_MICROTASKS
    MicrotaskDrain microtask_drain;
#endif
    auto *self = (MorphWindow *)glfwGetWindowUserPointer(win);
    if (!self || !self->m_root)
        return;
    // Text input goes to the focused node only (browser semantics).
    if (MorphNode::s_focusedNode)
        MorphNode::s_focusedNode->onTextChar(codepoint);
}

void MorphWindow::injectChar(unsigned int codepoint) { CharCb(m_handle, codepoint); }

void MorphWindow::injectMouseMove(float x, float y) { cursorPosCb(m_handle, x, y); }

void MorphWindow::clearHoverState() { MorphNode::s_lastHoveredNode = nullptr; }

void MorphWindow::clearActiveState() { MorphNode::s_activePressNode = nullptr; }

void MorphWindow::cursorPosCb(GLFWwindow *win, double mx, double my)
{
#ifdef MORPH_FEATURE_MICROTASKS
    MicrotaskDrain microtask_drain;
#endif
    auto *self = (MorphWindow *)glfwGetWindowUserPointer(win);
    if (!self || !self->m_root)
        return;

    auto *newHover = self->m_root->hitTest((float)mx, (float)my);
    auto*& hovered = MorphNode::s_lastHoveredNode;
    if (newHover != hovered)
    {
        _fireHoverDelta(hovered, newHover);
        if (hovered)
        {
            if (hovered->onMouseLeave)
            {
                MorphEvent he;
                he.type = EventType::MouseLeave;
                he.x = (float)mx;
                he.y = (float)my;
                he.buttons = s_buttonsDown;
                JsObject evt = hovered->buildEventJs(he);
                if (newHover) evt.set("relatedTarget", newHover->targetJs());
                hovered->onMouseLeave(evt);
            }
        }
        if (newHover)
        {
            if (newHover->onMouseEnter)
            {
                MorphEvent he;
                he.type = EventType::MouseEnter;
                he.x = (float)mx;
                he.y = (float)my;
                he.buttons = s_buttonsDown;
                JsObject evt = newHover->buildEventJs(he);
                if (hovered) evt.set("relatedTarget", hovered->targetJs());
                newHover->onMouseEnter(evt);
            }
        }
        hovered = newHover;
    }

    MorphEvent e;
    e.type = EventType::MouseMove;
    e.x = (float)mx;
    e.y = (float)my;
    e.buttons = s_buttonsDown;

    // Mouse-drag capture: a node that started a drag (e.g. <input> drag
    // selection, scrollbar thumb) keeps receiving moves even when the
    // cursor leaves its box.
    if (MorphNode::s_mouseCapture)
    {
        e.type = EventType::MouseMove;
        MorphNode* cap = MorphNode::s_mouseCapture;
        cap->onEvent(e);
#ifdef MORPH_FEATURE_SCROLL
        if (cap->scrollDragging)
        {
            cap->scrollDragTo((float)mx, (float)my);
        }
#endif
    }

    self->m_root->dispatchEvent(e, (float)mx, (float)my);
    e.type = EventType::PointerMove;
    self->m_root->dispatchEvent(e, (float)mx, (float)my);

#ifdef MORPH_FEATURE_CURSOR
    auto *target = newHover;
    const CSS::Cursor *cur = nullptr;
    for (auto *n = target; n; n = n->parent)
    {
        // Exact parity: garbage values stop the walk like any non-default
        // (they resolve to nullptr below), matching today's string check.
        if (std::string_view(CSS::toString(n->style.cursor)) != "default")
        {
            cur = &n->style.cursor;
            break;
        }
    }
    if (cur && *cur == CSS::Cursor::Pointer)
        glfwSetCursor(win, self->m_handCursor);
    else if (cur && *cur == CSS::Cursor::Text)
        glfwSetCursor(win, self->m_textCursor);
    else
        glfwSetCursor(win, nullptr);
#endif
}

void MorphWindow::windowSizeCb(GLFWwindow *win, int width, int height)
{
    auto *self = (MorphWindow *)glfwGetWindowUserPointer(win);
    if (!self)
        return;
    self->m_width = width;
    self->m_height = height;
#ifdef MORPH_SOKOL_PRESENT
    // Native swapchains are recreated at the new size. Drain the
    // presenter first (it may be mid-frame on the old surface), then
    // recreate on this (main) thread.
    if (morph::gfx::backendIsNative() && self->m_sokolSurfaceLive)
    {
        self->drainPresenter();
        self->ensureSokolSurface(width, height);
    }
#endif
    self->requestRepaint();
}

// Refresh is the canonical GLFW hook for "your pixels may have been
// discarded" (window uncovered, restored from minimize, X11 expose after a
// child window closes). Mark the tree dirty so the next frame repaints
// instead of swapping the stale backbuffer back to the screen.
void MorphWindow::windowRefreshCb(GLFWwindow *win)
{
    auto *self = (MorphWindow *)glfwGetWindowUserPointer(win);
    if (!self)
        return;
    self->m_pendingRender = true;
    if (self->m_root)
    {
        self->m_root->markDirty(SubtreeDirty);
    }
}

// Modal follow: a moved window re-locks its followers (and a moved
// follower re-locks onto its parent) via the registry. Corrective
// moves re-fire this callback and are skipped there by guard.
void MorphWindow::windowPosCb(GLFWwindow *win, int x, int y)
{
    (void)x;
    (void)y;
    WindowManager::get().noteMoved(win);
}

void MorphWindow::injectScroll(float mx, float my, float dx, float dy, int mods)
{
#ifdef MORPH_FEATURE_MICROTASKS
    MicrotaskDrain microtask_drain;
#endif
    MorphWindow* self = this;
    if (!self || !self->m_root)
        return;
    MorphEvent e;
    e.type = EventType::Scroll;
    e.scroll = (float)dy;
    e.scrollX = (float)dx;
    e.x = (float)mx;
    e.y = (float)my;
    e.buttons = s_buttonsDown;
    // GLFW's scroll callback carries no modifiers: poll shift directly
    // (bit values match GLFW_MOD_* as used across the event layer).
    e.mods = mods;
    self->m_root->dispatchEvent(e, (float)mx, (float)my);
}
void MorphWindow::scrollCb(GLFWwindow *win, double dx, double dy)
{
    auto *self = (MorphWindow *)glfwGetWindowUserPointer(win);
    if (!self)
        return;
    double mx, my;
    glfwGetCursorPos(win, &mx, &my);
    int mods = 0;
    if (glfwGetKey(win, GLFW_KEY_LEFT_SHIFT) == GLFW_PRESS ||
        glfwGetKey(win, GLFW_KEY_RIGHT_SHIFT) == GLFW_PRESS)
        mods |= 0x01;
    self->injectScroll((float)mx, (float)my, (float)dx, (float)dy, mods);
}

// Browser-style: losing window focus ends any in-progress mouse drag and
// drops keyboard focus from <input> fields (selection highlight clears too).
void MorphWindow::windowFocusCb(GLFWwindow *win, int focused)
{
    if (focused == GLFW_TRUE)
    {
        WindowManager::get().noteFocus(win);
        return;
    }
    // Losing focus ends any in-progress drag: Alt-Tab mid-thumb-drag
    // would otherwise lose the release and stick the scrollbar.
    if (MorphNode::s_mouseCapture)
    {
#ifdef MORPH_FEATURE_SCROLL
        MorphNode::s_mouseCapture->scrollDragging = false;
#endif
        MorphNode::s_mouseCapture = nullptr;
    }
    ungrabPointerForDrag();
#ifdef MORPH_FEATURE_INPUT
    if (MorphNode::s_focusedNode)
        MorphNode::s_focusedNode->blur();
#endif
}

MorphWindow::MorphWindow(const std::string &title, int width, int height, bool visible)
    : m_title(title), m_width(width), m_height(height), m_visible(visible)
{
#ifdef MORPH_SOKOL_PRESENT
    // Native sokol backends (Metal/D3D11/Vulkan): GLFW creates a plain
    // window (no GL context); the platform glue builds the swapchain.
    // GLCORE keeps the GL hints below (shared context).
    if (morph::gfx::backendIsNative())
        glfwWindowHint(GLFW_CLIENT_API, GLFW_NO_API);
    else
#endif
    {
        glfwWindowHint(GLFW_CONTEXT_VERSION_MAJOR, 3);
        glfwWindowHint(GLFW_CONTEXT_VERSION_MINOR, 3);
        glfwWindowHint(GLFW_OPENGL_PROFILE, GLFW_OPENGL_CORE_PROFILE);
    }
    // Created-but-hidden windows (WindowManager::open shows them later):
    // the hint must be set before glfwCreateWindow — hiding after the
    // fact flashes a visible frame.
    glfwWindowHint(GLFW_VISIBLE, visible ? GLFW_TRUE : GLFW_FALSE);
#ifdef GLFW_WAYLAND_APP_ID
    // Wayland: the compositor labels the window (e.g. GNOME dash) from
    // app_id — without it the dock shows "Unknown". Older GLFW headers
    // simply lack the hint, so this stays conditional.
    if (!title.empty())
        glfwWindowHintString(GLFW_WAYLAND_APP_ID, title.c_str());
#endif
    m_handle = glfwCreateWindow(width, height, title.c_str(), nullptr, nullptr);
    glfwWindowHint(GLFW_VISIBLE, GLFW_TRUE);
    // Creating a window must not disturb the calling thread: a dynamic
    // window can be born inside an effect handler or event dispatch while
    // another window's context is current (its atlas uploads would land
    // in the wrong context and paint black). Save and restore.
    GLFWwindow* prevContext = glfwGetCurrentContext();
    if (m_handle)
    {
#ifdef MORPH_SOKOL_PRESENT
        const bool nativeBackend = morph::gfx::backendIsNative();
#else
        const bool nativeBackend = false;
#endif
        if (!nativeBackend)
        {
            glfwMakeContextCurrent(m_handle);
            gladLoadGLLoader(reinterpret_cast<GLADloadproc>(glfwGetProcAddress));
        }
        // (Native backends have no GL context on this thread; the block
        // below is callback registration only, plus GL calls gated on
        // !nativeBackend where a context is required.)
        // No vsync blocking on the UI thread: glfwSwapBuffers with
        // interval 1 parks the caller until the next refresh, which
        // stalls input processing behind every present (slider drags
        // lag the cursor, hover queues behind swaps — the classic
        // main-thread-present judder Qt avoids with its render
        // thread). Dirty rendering already presents only on change,
        // the pump paces iterations via glfwWaitEventsTimeout, and
        // the compositor vsyncs the final image — so interval 0
        // cannot spin, and input is never queued behind a swap.
        if (!nativeBackend)
            glfwSwapInterval(0);
        glfwSetWindowUserPointer(m_handle, this);
        // Input callbacks register only for features that need them —
        // unregistered handlers GC-drop with the callbacks that reference
        // them (TEXT_INPUT for fields, CLICK for any onClick/link, HOVER
        // for hover styles/cursor shapes, SCROLL for scrollables).
        glfwSetMouseButtonCallback(m_handle, mouseButtonCb);
#if defined(MORPH_FEATURE_INPUT) || defined(MORPH_FEATURE_EVENT)
        glfwSetKeyCallback(m_handle, KeyCb);
#endif
#ifdef MORPH_FEATURE_INPUT
        glfwSetCharCallback(m_handle, CharCb);
#endif
#ifdef MORPH_FEATURE_HOVER
        glfwSetCursorPosCallback(m_handle, cursorPosCb);
#endif
#ifdef MORPH_FEATURE_SCROLL
        glfwSetScrollCallback(m_handle, scrollCb);
#endif
        glfwSetWindowSizeCallback(m_handle, windowSizeCb);
        glfwSetWindowRefreshCallback(m_handle, windowRefreshCb);
        // Modal follow needs position events; unowned apps never
        // register the callback, so the follow chain GC-drops.
#ifdef MORPH_FEATURE_OWNERSHIP
        glfwSetWindowPosCallback(m_handle, windowPosCb);
#endif
        glfwSetWindowFocusCallback(m_handle, windowFocusCb);
        morph::installClipboardBackend();
#ifdef MORPH_FEATURE_DIALOG
        morph::installDialogBackend();
#endif
        if (!nativeBackend)
            glPixelStorei(GL_UNPACK_ALIGNMENT, 1);
#ifdef MORPH_GFX_SOKOL
        // GLCORE: context is current here (sg_setup binds to it).
        // Native backends: device creation needs no context.
        morph::gfx::logCompiledBackend();
#endif
#ifdef MORPH_SOKOL_PRESENT
        if (nativeBackend)
        {
            initSokolPresent();
            if (m_sokolReady)
                ensureSokolSurface(width, height);
        }
#endif
#ifdef MORPH_FEATURE_CURSOR
        m_handCursor = glfwCreateStandardCursor(GLFW_HAND_CURSOR);
        m_textCursor = glfwCreateStandardCursor(GLFW_IBEAM_CURSOR);
#endif
        // Keep context current on main thread; compositor does CPU-only work
    }
    if (prevContext != m_handle)
        glfwMakeContextCurrent(prevContext);
    if (const char* shot = std::getenv("MORPH_SCREENSHOT"))
    {
        m_shotPath = shot;
    }
    if (const char* frames = std::getenv("MORPH_SCREENSHOT_FRAMES"))
    {
        int n = std::atoi(frames);
        m_shotFrames = n > 0 ? n : 1;
    }
}

void MorphWindow::setTitle(const std::string &title)
{
    m_title = title;
    if (m_handle)
        glfwSetWindowTitle(m_handle, title.c_str());
}

void MorphWindow::show()
{
    m_visible = true;
    m_pendingRender = true;
    if (m_handle)
    {
        // Pair for `hide()`: leaving the dock (iconified) needs an
        // explicit de-iconify before the window can be mapped again.
        // On X11, `glfwRestoreWindow` can block indefinitely when
        // called during rapid iconify/de-iconify cycling (observed
        // frozen main thread inside it after rapid hide/show
        // toggles); mapping the window de-iconifies it just the
        // same. Wayland has no map-deiconifies equivalent, so it
        // still goes through the restore request there.
        if (glfwGetWindowAttrib(m_handle, GLFW_ICONIFIED)
            && glfwGetPlatform() == GLFW_PLATFORM_WAYLAND)
            glfwRestoreWindow(m_handle);
        glfwShowWindow(m_handle);
    }
}

void MorphWindow::hide()
{
    // Morph's `win.hide()` is dock-preserving: instead of unmapping
    // the window entirely (which removes its taskbar/dock entry and
    // strands it — nothing left for the user to click to get it
    // back), it iconifies like `minimize()`. The window stays in the
    // dock/taskbar and `show()` de-iconifies it. A window created
    // hidden (`visible: false`) is already withdrawn and stays so.
    // `m_visible` intentionally stays true while iconified: the
    // window is shown, just minimized (`isMinimized()` distinguishes).
    if (!m_visible)
        return;
    if (m_handle && glfwGetWindowAttrib(m_handle, GLFW_ICONIFIED))
        return;
    if (m_handle)
        glfwIconifyWindow(m_handle);
}

// Electron-style placement controls. All are handle-guarded no-ops for
// headless windows (no GLFW handle yet); state queries then read false.
void MorphWindow::maximize()
{
    if (m_handle)
        glfwMaximizeWindow(m_handle);
}

void MorphWindow::unmaximize()
{
    // GLFW has no separate un-maximize: restore exits maximized (and
    // minimized) the same way, which is what callers want here.
    if (m_handle)
        glfwRestoreWindow(m_handle);
}

void MorphWindow::minimize()
{
    if (m_handle)
        glfwIconifyWindow(m_handle);
}

void MorphWindow::restore()
{
    if (m_handle)
    {
        // Exiting the maximized state needs the restore request on
        // every platform; de-iconifying shares `show()`'s path (see
        // the X11 note there — a bare restore request during rapid
        // iconify cycling can block the main thread).
        if (glfwGetWindowAttrib(m_handle, GLFW_MAXIMIZED)
            || glfwGetPlatform() == GLFW_PLATFORM_WAYLAND)
            glfwRestoreWindow(m_handle);
        show();
    }
}

void MorphWindow::focus()
{
    if (m_handle)
        glfwFocusWindow(m_handle);
}

bool MorphWindow::isMaximized() const
{
    return m_handle && glfwGetWindowAttrib(m_handle, GLFW_MAXIMIZED);
}

bool MorphWindow::isMinimized() const
{
    return m_handle && glfwGetWindowAttrib(m_handle, GLFW_ICONIFIED);
}

bool MorphWindow::isFocused() const
{
    return m_handle && glfwGetWindowAttrib(m_handle, GLFW_FOCUSED);
}

void MorphWindow::setFullScreen(bool fullScreen)
{
    if (!m_handle)
    {
        m_fullScreen = fullScreen;
        return;
    }
    if (fullScreen == m_fullScreen)
        return;
    if (fullScreen)
    {
        int x = 0, y = 0;
        position(x, y);
        m_savedX = x;
        m_savedY = y;
        m_savedW = m_width;
        m_savedH = m_height;
        GLFWmonitor *monitor = glfwGetWindowMonitor(m_handle);
        if (!monitor)
            monitor = glfwGetPrimaryMonitor();
        const GLFWvidmode *mode = monitor ? glfwGetVideoMode(monitor) : nullptr;
        if (mode)
            glfwSetWindowMonitor(m_handle, monitor, 0, 0, mode->width, mode->height,
                                 mode->refreshRate);
        m_fullScreen = true;
    }
    else
    {
        glfwSetWindowMonitor(m_handle, nullptr, m_savedX, m_savedY,
                             m_savedW > 0 ? m_savedW : m_width,
                             m_savedH > 0 ? m_savedH : m_height, 0);
        m_fullScreen = false;
    }
}

// Dirty-tree helpers are declared in window.h and shared with the flash renderer.

void MorphWindow::setSize(int width, int height)
{
    m_width = width;
    m_height = height;
    if (m_handle)
        glfwSetWindowSize(m_handle, width, height);
}

void MorphWindow::setPosition(int x, int y)
{
    if (m_handle)
        glfwSetWindowPos(m_handle, x, y);
}

void MorphWindow::position(int& x, int& y) const
{
    x = 0;
    y = 0;
    if (m_handle)
        glfwGetWindowPos(m_handle, &x, &y);
}

void MorphWindow::setFloating(bool floating)
{
    if (m_handle)
        glfwSetWindowAttrib(m_handle, GLFW_FLOATING, floating ? GLFW_TRUE : GLFW_FALSE);
}

void MorphWindow::setConstraints(int minWidth, int minHeight, int maxWidth, int maxHeight)
{
    if (m_handle)
        glfwSetWindowSizeLimits(m_handle, minWidth, minHeight, maxWidth, maxHeight);
}

MorphWindow::~MorphWindow()
{
    // Join the presenter before anything GL/renderer-related below:
    // it may be mid-present using members being destroyed here.
    stopPresenter();
    stopCompositor();
#ifdef MORPH_SOKOL_PRESENT
    if (m_sokolSurfaceLive)
    {
        if (auto *dev = morph::gfx::nativeDevice())
            morph::gfx::destroyNativeSurface(*dev, m_sokolSurface);
        m_sokolSurfaceLive = false;
    }
#endif
    if (m_handle)
    {
        // The renderer's GL names live in this window's context only —
        // release them here, while it is current. Deleting them later
        // (member destruction) or on a foreign context would free the
        // surviving windows' same-numbered objects.
#ifdef MORPH_SOKOL_PRESENT
        // Native backends have no GL context on this window.
        if (!morph::gfx::backendIsNative())
            glfwMakeContextCurrent(m_handle);
        m_sokolRenderer.shutdown();
#else
        glfwMakeContextCurrent(m_handle);
#endif
        m_renderer.shutdown();
#ifdef MORPH_RENDERER_FORGE
        forge::forgetWindow(*this);
#endif
    }
    delete m_root;
    m_root = nullptr;
#ifdef MORPH_FEATURE_CURSOR
    if (m_handCursor)
        glfwDestroyCursor(m_handCursor);
    if (m_textCursor)
        glfwDestroyCursor(m_textCursor);
#endif
    if (m_handle)
        glfwDestroyWindow(m_handle);
    // Never leave a deleted context current — pump rebinds per window.
    // (Headless windows skip everything above: null handle, no GL.)
    if (m_handle)
    {
        m_handle = nullptr;
        glfwMakeContextCurrent(nullptr);
    }
}

void MorphWindow::startCompositor(bool vsync)
{
    if (m_compositor)
        return;
    m_vsync = vsync;
    m_compositor = new Compositor(m_handle, m_width, m_height, &m_frameChannel);
    m_compositor->setVSync(vsync);
    m_compositor->start();
}

void MorphWindow::stopCompositor()
{
    if (m_compositor)
    {
        m_compositor->stop();
        delete m_compositor;
        m_compositor = nullptr;
    }
}

static int s_shotSaved = 0;

void MorphWindow::requestCapture(int x, int y, int w, int h,
                                 const std::shared_ptr<CaptureResult>& out)
{
    std::lock_guard<std::mutex> lock(m_captureMutex);
    m_pendingCapture = out;
    m_captureX = x;
    m_captureY = y;
    m_captureW = w;
    m_captureH = h;
}

// Runs on the presenting thread (GL context current) pre-swap, beside
// maybeScreenshot() at every GL present site. Native sokol presents
// never reach here (their present path skips the GL screenshot hook) —
// the agent bridge refuses capture on those backends up front.
void MorphWindow::serviceCapture()
{
    std::shared_ptr<CaptureResult> cap;
    int x, y, w, h;
    {
        std::lock_guard<std::mutex> lock(m_captureMutex);
        cap = m_pendingCapture;
        if (!cap)
            return;
        m_pendingCapture = nullptr;
        x = m_captureX;
        y = m_captureY;
        w = m_captureW;
        h = m_captureH;
    }
    int fbW = 0, fbH = 0;
    if (m_handle)
        glfwGetFramebufferSize(m_handle, &fbW, &fbH);
    bool ok = false;
    int x0 = std::max(0, x), y0 = std::max(0, y);
    int x1 = std::min(fbW, x + w), y1 = std::min(fbH, y + h);
    if (fbW > 0 && fbH > 0 && x1 > x0 && y1 > y0)
    {
        int cw = x1 - x0, ch = y1 - y0;
        glReadBuffer(GL_BACK);
        glPixelStorei(GL_PACK_ALIGNMENT, 1);
        std::vector<unsigned char> tmp((size_t)cw * (size_t)ch * 4);
        glReadPixels(x0, fbH - y1, cw, ch, GL_RGBA, GL_UNSIGNED_BYTE, tmp.data());
        cap->rgba.resize(tmp.size());
        // GL rows are bottom-up; flip to top-down and force opaque alpha
        // (drawable alpha is not meaningful for window captures).
        for (int r = 0; r < ch; r++)
        {
            const unsigned char* srcRow = &tmp[(size_t)(ch - 1 - r) * (size_t)cw * 4];
            unsigned char* dstRow = &cap->rgba[(size_t)r * (size_t)cw * 4];
            std::memcpy(dstRow, srcRow, (size_t)cw * 4);
            for (int px = 0; px < cw; px++)
                dstRow[(size_t)px * 4 + 3] = 255;
        }
        cap->x = x0;
        cap->y = y0;
        cap->w = cw;
        cap->h = ch;
        ok = true;
    }
    {
        std::lock_guard<std::mutex> lock(cap->m);
        cap->fbW = fbW;
        cap->fbH = fbH;
        cap->ok = ok;
        cap->done = true;
    }
    cap->cv.notify_all();
}

void MorphWindow::maybeScreenshot()
{
    serviceCapture();
    if (m_shotPath.empty() || m_shotDone || !m_handle)
    {
        return;
    }
    if (++m_shotTaken < m_shotFrames)
    {
        return;
    }
    m_shotDone = true;
    // Initialized to 0 (glfwGetFramebufferSize overwrites): this can
    // run on the presenter thread, which must not read m_width.
    int fbW = 0;
    int fbH = 0;
    glfwGetFramebufferSize(m_handle, &fbW, &fbH);
    if (fbW <= 0 || fbH <= 0)
    {
        return;
    }
    glReadBuffer(GL_BACK);
    glPixelStorei(GL_PACK_ALIGNMENT, 1);
    std::vector<unsigned char> px((size_t)fbW * (size_t)fbH * 3);
    glReadPixels(0, 0, fbW, fbH, GL_RGB, GL_UNSIGNED_BYTE, px.data());
    std::string out = m_shotPath;
    if (s_shotSaved > 0)
    {
        out += "." + std::to_string(s_shotSaved);
    }
    FILE* f = std::fopen(out.c_str(), "wb");
    if (!f)
    {
        return;
    }
    std::fprintf(f, "P6\n%d %d\n255\n", fbW, fbH);
    for (int y = fbH - 1; y >= 0; --y)
    {
        std::fwrite(&px[(size_t)y * (size_t)fbW * 3], 1, (size_t)fbW * 3, f);
    }
    std::fclose(f);
    s_shotSaved++;
}

void MorphWindow::commitFrame()
{
    if (!m_root)
    {
        return;
    }
#ifdef MORPH_SOKOL_PRESENT
    if (forgeModeActive())
    {
#ifdef MORPH_FEATURE_DEV_RENDERER_SWITCH
        // Mirror the non-sokol dev-switch flip handling below: entering
        // forge invalidates retained surfaces on every window.
        static RenderMode s_lastSokolMode = RenderMode::Flash;
        RenderMode curMode = activeRenderMode();
        if (curMode == RenderMode::Forge && s_lastSokolMode != RenderMode::Forge)
        {
            forge::forceFullscreen();
        }
        s_lastSokolMode = curMode;
#endif
        // Forge-on-sokol: commit is GL-free planning (damage/layers are
        // snapshotted into the frame plan; present executes on sokol).
        forge::forgeCommit(*this);
        return;
    }
    {
        static bool s_sokolLogged = false;
        if (!s_sokolLogged)
        {
            s_sokolLogged = true;
            std::fprintf(stderr,
                         "[morph-gfx] sokol present active: flash-style full redraw\n");
        }
        flash::flashCommit(*this);
        return;
    }
#endif
#ifdef MORPH_FEATURE_DEV_RENDERER_SWITCH
    static RenderMode s_lastMode = RenderMode::Flash;
    RenderMode curMode = activeRenderMode();
    if (curMode == RenderMode::Forge && s_lastMode != RenderMode::Forge)
    {
        forge::forceFullscreen();
    }
    s_lastMode = curMode;
    if (curMode == RenderMode::Forge)
    {
        // Synchronous forge commits need the context on this thread;
        // threaded forge commits are GL-free (plan snapshot only) and
        // must NOT acquire — per-commit acquire/release churn raced
        // the presenter for context ownership (BadAccess crashes).
        if (!forgeThreadingEligible())
        {
            acquireMainGlContext();
            forge::forgeCommit(*this);
            releaseMainGlContext();
        }
        else
        {
            forge::forgeCommit(*this);
        }
    }
    else
    {
        flash::flashCommit(*this);
    }
#else
#ifdef MORPH_RENDERER_FORGE
    if (!forgeThreadingEligible())
    {
        acquireMainGlContext();
        forge::forgeCommit(*this);
        releaseMainGlContext();
    }
    else
    {
        forge::forgeCommit(*this);
    }
#else
    flash::flashCommit(*this);
#endif
#endif
}

void MorphWindow::drawOpsForNode(Renderer &r, const RenderFrame *frame, int nodeIdx,
                                 float ox, float oy)
{
    const auto &node = frame->nodes[nodeIdx];
    for (int i = node.dlOffset; i < node.dlOffset + node.dlCount; i++)
    {
        const auto &op = frame->drawOps[i];
        float px = op.x + ox;
        float py = op.y + oy;
        switch (op.type)
        {
        case DrawOp::Rect:
#ifdef MORPH_FEATURE_SHADOW
            if (node.boxShadowSet && node.boxShadowCount > 0)
                shadow_paint::paintOutset(r, px, py, op.w, op.h, kSharpRadii, node.boxShadows, node.boxShadowCount);
#endif
#ifdef MORPH_FEATURE_GRADIENT
            if (node.grad.enabled)
            {
                r.drawGradRect(px, py, op.w, op.h, kSharpRadii, (float *)&op.r,
                               &node.grad, 0.0f, nullptr, nullptr);
                #ifdef MORPH_FEATURE_SHADOW
                            if (node.boxShadowSet && node.boxShadowCount > 0)
                                shadow_paint::paintInset(r, px, py, op.w, op.h, kSharpRadii, node.boxShadows, node.boxShadowCount);
                #endif
                break;
            }
#endif
            r.drawRect(px, py, op.w, op.h, (float *)&op.r);
            #ifdef MORPH_FEATURE_SHADOW
                        if (node.boxShadowSet && node.boxShadowCount > 0)
                            shadow_paint::paintInset(r, px, py, op.w, op.h, kSharpRadii, node.boxShadows, node.boxShadowCount);
            #endif
            break;
        case DrawOp::RoundedRect:
#ifdef MORPH_FEATURE_SHADOW
            if (node.boxShadowSet && node.boxShadowCount > 0)
                shadow_paint::paintOutset(r, px, py, op.w, op.h, op.radii, node.boxShadows, node.boxShadowCount);
#endif
#ifdef MORPH_FEATURE_GRADIENT
            if (node.grad.enabled)
            {
                r.drawGradRect(px, py, op.w, op.h, op.radii, (float *)&op.r,
                               &node.grad, 0.0f, nullptr, nullptr);
                #ifdef MORPH_FEATURE_SHADOW
                            if (node.boxShadowSet && node.boxShadowCount > 0)
                                shadow_paint::paintInset(r, px, py, op.w, op.h, op.radii, node.boxShadows, node.boxShadowCount);
                #endif
                break;
            }
#endif
            r.drawRoundedRect(px, py, op.w, op.h, op.radii, (float *)&op.r);
            #ifdef MORPH_FEATURE_SHADOW
                        if (node.boxShadowSet && node.boxShadowCount > 0)
                            shadow_paint::paintInset(r, px, py, op.w, op.h, op.radii, node.boxShadows, node.boxShadowCount);
            #endif
            break;
        case DrawOp::BorderedRect:
#ifdef MORPH_FEATURE_SHADOW
            if (node.boxShadowSet && node.boxShadowCount > 0)
                shadow_paint::paintOutset(r, px, py, op.w, op.h, op.radii, node.boxShadows, node.boxShadowCount);
#endif
#ifdef MORPH_FEATURE_GRADIENT
            if (node.grad.enabled)
            {
                r.drawGradRect(px, py, op.w, op.h, op.radii, (float *)&op.r,
                               &node.grad, op.data[1], (float *)&op.br, nullptr);
                #ifdef MORPH_FEATURE_SHADOW
                            if (node.boxShadowSet && node.boxShadowCount > 0)
                            {
                                float shBw = op.data[1];
                                float shR[4] = {
                                    op.radii[0] > shBw ? op.radii[0] - shBw : 0.0f,
                                    op.radii[1] > shBw ? op.radii[1] - shBw : 0.0f,
                                    op.radii[2] > shBw ? op.radii[2] - shBw : 0.0f,
                                    op.radii[3] > shBw ? op.radii[3] - shBw : 0.0f,
                                };
                                shadow_paint::paintInset(r, px + shBw, py + shBw,
                                                         op.w - 2.0f * shBw, op.h - 2.0f * shBw, shR,
                                                         node.boxShadows, node.boxShadowCount);
                            }
                #endif
                break;
            }
#endif
            r.drawBorderedRect(px, py, op.w, op.h, (float *)&op.r, op.data[1], (float *)&op.br);
            #ifdef MORPH_FEATURE_SHADOW
                        if (node.boxShadowSet && node.boxShadowCount > 0)
                        {
                            float shBw = op.data[1];
                            float shR[4] = {
                                op.radii[0] > shBw ? op.radii[0] - shBw : 0.0f,
                                op.radii[1] > shBw ? op.radii[1] - shBw : 0.0f,
                                op.radii[2] > shBw ? op.radii[2] - shBw : 0.0f,
                                op.radii[3] > shBw ? op.radii[3] - shBw : 0.0f,
                            };
                            shadow_paint::paintInset(r, px + shBw, py + shBw,
                                                     op.w - 2.0f * shBw, op.h - 2.0f * shBw, shR,
                                                     node.boxShadows, node.boxShadowCount);
                        }
            #endif
            break;
        case DrawOp::BorderedRoundedRect:
#ifdef MORPH_FEATURE_SHADOW
            if (node.boxShadowSet && node.boxShadowCount > 0)
                shadow_paint::paintOutset(r, px, py, op.w, op.h, op.radii, node.boxShadows, node.boxShadowCount);
#endif
#ifdef MORPH_FEATURE_GRADIENT
            if (node.grad.enabled)
            {
                r.drawGradRect(px, py, op.w, op.h, op.radii, (float *)&op.r,
                               &node.grad, op.data[1], (float *)&op.br, nullptr);
                #ifdef MORPH_FEATURE_SHADOW
                            if (node.boxShadowSet && node.boxShadowCount > 0)
                            {
                                float shBw = op.data[1];
                                float shR[4] = {
                                    op.radii[0] > shBw ? op.radii[0] - shBw : 0.0f,
                                    op.radii[1] > shBw ? op.radii[1] - shBw : 0.0f,
                                    op.radii[2] > shBw ? op.radii[2] - shBw : 0.0f,
                                    op.radii[3] > shBw ? op.radii[3] - shBw : 0.0f,
                                };
                                shadow_paint::paintInset(r, px + shBw, py + shBw,
                                                         op.w - 2.0f * shBw, op.h - 2.0f * shBw, shR,
                                                         node.boxShadows, node.boxShadowCount);
                            }
                #endif
                break;
            }
#endif
            r.drawBorderedRoundedRect(px, py, op.w, op.h, op.radii, (float *)&op.r,
                                      op.data[1], (float *)&op.br);
            #ifdef MORPH_FEATURE_SHADOW
                        if (node.boxShadowSet && node.boxShadowCount > 0)
                        {
                            float shBw = op.data[1];
                            float shR[4] = {
                                op.radii[0] > shBw ? op.radii[0] - shBw : 0.0f,
                                op.radii[1] > shBw ? op.radii[1] - shBw : 0.0f,
                                op.radii[2] > shBw ? op.radii[2] - shBw : 0.0f,
                                op.radii[3] > shBw ? op.radii[3] - shBw : 0.0f,
                            };
                            shadow_paint::paintInset(r, px + shBw, py + shBw,
                                                     op.w - 2.0f * shBw, op.h - 2.0f * shBw, shR,
                                                     node.boxShadows, node.boxShadowCount);
                        }
            #endif
            break;
        case DrawOp::BorderRing:
#ifdef MORPH_FEATURE_GRADIENT
            if (op.data[5] == 0.0f && node.borderGrad.enabled && node.borderGrad.stopCount >= 2)
            {
                float clear[4] = {0.0f, 0.0f, 0.0f, 0.0f};
                r.drawGradRect(px, py, op.w, op.h, op.radii, clear, nullptr,
                               op.data[1], nullptr, &node.borderGrad);
                break;
            }
#endif
            r.drawBorderRing(px, py, op.w, op.h, op.radii, op.data[1], (float *)&op.br, op.data[2], op.data[3], op.data[4]);
            break;
        case DrawOp::BeginClip:
            r.beginClip(px, py, op.w, op.h);
            break;
        case DrawOp::EndClip:
            r.endClip();
            break;
        case DrawOp::BeginRoundedClip:
            r.beginRoundedClip(px, py, op.w, op.h, op.radii);
            break;
        case DrawOp::EndRoundedClip:
            r.endRoundedClip();
            break;
        case DrawOp::PushScroll:
            r.pushScrollOffset(0, op.r);
            break;
        case DrawOp::PopScroll:
            r.popScrollOffset(0, op.r);
            break;
        case DrawOp::Scrollbar:
            break; // handled in renderNode
        case DrawOp::TextureQuad:
            r.drawTexture(op.texId, px, py, op.w, op.h, &op.r);
            break;
        case DrawOp::TextureBordered:
            r.drawTexture(op.texId, px, py, op.w, op.h, &op.r);
            break;
        }
    }
}

void MorphWindow::drawScrollbar(Renderer &r, const FlatRenderNode &node,
                                float sx, float sy, float sw, float sh)
{
    float sbw = node.scrollbarWidth;
    float radius = node.scrollbarBorderRadius;
    float sbRadii[4];
    bool vBar = node.scrollYEnabled && node.contentH > sh;
    bool hBar = node.scrollXEnabled && node.contentW > sw;
    // Overlay style like modern browsers: the track paints only when the
    // user set a track color (default is fully transparent) — otherwise
    // just the thumb floats over content.
    bool showTrack = node.scrollbarTrackColor[3] > 0.01f;
    if (vBar)
    {
        float trackX = sx + sw - sbw;
        if (showTrack)
            r.drawRect(trackX, sy, sbw, sh, (float *)node.scrollbarTrackColor);
        float thumbH = (node.contentH > 0.0f) ? (sh / node.contentH) * sh : sh;
        if (thumbH > sh) thumbH = sh;
        float thumbY = sy;
        if (node.contentH > sh)
            thumbY = sy + (node.scrollY / (node.contentH - sh)) * (sh - thumbH);
        if (thumbY < sy)
            thumbY = sy;
        if (thumbY + thumbH > sy + sh)
            thumbY = sy + sh - thumbH;
        float tr = radius;
        if (tr > thumbH * 0.5f)
            tr = thumbH * 0.5f;
        if (tr < 0.5f)
            tr = 0.5f;
        fillRadii(sbRadii, tr);
        r.drawRoundedRect(trackX, thumbY, sbw, thumbH, sbRadii, (float *)node.scrollbarThumbColor);
    }
    if (hBar)
    {
        // The corner square belongs to the vertical bar; the horizontal
        // track stops short of it, like browsers.
        float trackW = sw - (vBar ? sbw : 0.0f);
        float trackY = sy + sh - sbw;
        if (showTrack)
            r.drawRect(sx, trackY, trackW, sbw, (float *)node.scrollbarTrackColor);
        float thumbW = (node.contentW > 0.0f) ? (trackW / node.contentW) * trackW : trackW;
        if (thumbW > trackW) thumbW = trackW;
        float thumbX = sx;
        if (node.contentW > sw)
            thumbX = sx + (node.scrollX / (node.contentW - sw)) * (trackW - thumbW);
        if (thumbX < sx)
            thumbX = sx;
        if (thumbX + thumbW > sx + trackW)
            thumbX = sx + trackW - thumbW;
        float tr = radius;
        if (tr > thumbW * 0.5f)
            tr = thumbW * 0.5f;
        if (tr < 0.5f)
            tr = 0.5f;
        fillRadii(sbRadii, tr);
        r.drawRoundedRect(thumbX, trackY, thumbW, sbw, sbRadii, (float *)node.scrollbarThumbColor);
    }
}

// True when every descendant box lies inside (x,y,w,h): the clip rect the
// caller would otherwise enforce. Skipping a no-op clip is pixel-identical
// (nothing is removed) and sidesteps clip-path failures swallowing content
// that already fits — e.g. button labels vanishing inside their own box.
static bool subtreeFitsBox(const RenderFrame *frame, int nodeIdx,
                           float x, float y, float w, float h)
{
    for (int childIdx : frame->nodes[nodeIdx].children)
    {
        const auto &c = frame->nodes[childIdx];
        if (c.x < x || c.y < y || c.x + c.w > x + w || c.y + c.h > y + h)
            return false;
        if (!subtreeFitsBox(frame, childIdx, x, y, w, h))
            return false;
    }
    return true;
}

// True when a transformed ancestor sits above the frame node: fixed
// descendants stay in the transformed frame (and keep scrolling with its
// content), so scroll/clip exemption stays off for them. Only transforms
// reframe fixed positioning (no filter/perspective in the engine).
static bool frameHasTransformedAncestor(const RenderFrame *frame, int nodeIdx)
{
#ifdef MORPH_FEATURE_TRANSFORM
    int id = frame->nodes[nodeIdx].parentId;
    while (id >= 0 && id < (int)frame->nodes.size())
    {
        if (frame->nodes[id].transformSet) return true;
        id = frame->nodes[id].parentId;
    }
#else
    (void)frame;
    (void)nodeIdx;
#endif
    return false;
}

void MorphWindow::renderNode(Renderer &r, const RenderFrame *frame, int nodeIdx,
                             const DamageSet *damageClip, float scrollOffset,
                             int skipIdx, float scrollOffsetX)
{
    if (nodeIdx == skipIdx)
    {
        return;
    }
    const auto &node = frame->nodes[nodeIdx];

    auto sc = [&](float v)
    { return node.hasLayoutTransition ? v : std::round(v); };
    float sx = sc(node.x + node.animOffsetX);
    float sy = sc(node.y + node.animOffsetY);
    float sw = sc(node.w);
    float sh = sc(node.h);

    bool overflowClipped = (node.overflowX != CSS::Overflow::Visible) ||
                             (node.overflowY != CSS::Overflow::Visible);
    float nodeRadii[4];
    resolveNodeRadii(node, nodeRadii);
    bool radiusClip = maxRadius4(nodeRadii) > 0.0f;
    // Padding box (border box inset by resolved border widths) with
    // inner radii: CSS clips overflow descendants to the padding
    // box, so a child background can't paint over the border arc
    // intruding into the content-box corners (the preview panel's
    // bottom corners lost their border diagonal to its footer bar).
    float padX = sx + node.borderWidths[3];
    float padY = sy + node.borderWidths[0];
    float padW = std::max(sw - node.borderWidths[3] - node.borderWidths[1], 0.0f);
    float padH = std::max(sh - node.borderWidths[0] - node.borderWidths[2], 0.0f);
    float innerRadii[4];
    {
        const float adjMin[4] = {
            std::min(node.borderWidths[0], node.borderWidths[3]),
            std::min(node.borderWidths[0], node.borderWidths[1]),
            std::min(node.borderWidths[2], node.borderWidths[1]),
            std::min(node.borderWidths[2], node.borderWidths[3])};
        for (int i = 0; i < 4; i++)
            innerRadii[i] = std::max(nodeRadii[i] - adjMin[i], 0.0f);
    }
    // Rounded-only clips (buttons, cards) with fully-fitting content enforce
    // nothing — skip them. Scroll/overflow-hidden clips are untouched.
    // Flatten precomputed the raw-box fits bottom-up; use it when the
    // present-time box is identical (no rounding/anim offset shift),
    // else fall back to the walk against the shifted box.
    if (radiusClip && !overflowClipped)
    {
        bool fits = (node.animOffsetX == 0.0f && node.animOffsetY == 0.0f &&
                     sx == node.x && sy == node.y && sw == node.w && sh == node.h)
                        ? node.subtreeFits
                        : subtreeFitsBox(frame, nodeIdx, sx, sy, sw, sh);
        if (fits)
            radiusClip = false;
    }
    bool scrolling = (node.scrollYEnabled && node.contentH > sh) ||
                       (node.scrollXEnabled && node.contentW > sw);

    // A viewport-locked fixed descendant can be visible even when this
    // node's own box is culled: never cull the subtree away from under
    // it (rendering then proceeds normally and each child culls itself).
    bool visitFixed = node.hasFixedSubtree && !frameHasTransformedAncestor(frame, nodeIdx);

    // Effective screen position: node coords are absolute root-space but do
    // NOT include scroll — a scrolling ancestor shifts the whole subtree via
    // pushScrollOffset(-scrollX, -scrollY), accumulated in the offsets.
    float screenX = sx - scrollOffsetX;
    float screenY = sy - scrollOffset;

#ifdef MORPH_FEATURE_TRANSFORM
    // Transform model path: once any ancestor (or this node) has a transform,
    // the whole subtree renders through the accumulated model matrix. The
    // flatten pass computed a screen-space AABB (cullX/Y/W/H) that already
    // accounts for every ancestor transform and scroll, so cull against that
    // instead of the untransformed box.
    bool underTransform = r.transformStackActive();
    bool transformed = underTransform || node.transformSet;
#else
    bool transformed = false;
#endif

    // Viewport cull (flash + forge): skip anything fully outside the scene —
    // its pixels can't be seen and the GPU never needs to touch them.
    // sx/sy already include the interpolated animOffset, so nodes animating
    // into view are never culled.
    float cw = contentWidth();
    float ch = contentHeight();
#ifdef MORPH_FEATURE_TRANSFORM
    if (transformed)
    {
        // Skip the cull entirely while a layout transition is interpolating:
        // the AABB was computed from the non-interpolated layout position.
        if (!node.hasLayoutTransition &&
            (node.cullX + node.cullW <= 0.0f || node.cullX >= cw ||
             node.cullY + node.cullH <= 0.0f || node.cullY >= ch))
        {
            if ((overflowClipped || radiusClip) && !visitFixed)
                return;
            for (int childIdx : node.children)
                renderNode(r, frame, childIdx, damageClip, scrollOffset, skipIdx, scrollOffsetX);
            return;
        }
    }
    else
#endif
    if (screenX + sw <= 0.0f || screenX >= cw || screenY + sh <= 0.0f || screenY >= ch)
    {
        // Clipping nodes fully contain their descendants, so skipping the
        // whole subtree is safe — except for a viewport-locked fixed
        // descendant, which can reach the view from anywhere. Unclipped
        // nodes can have overflowed children that DO reach the view —
        // recurse them without touching this node's pixels.
        if ((overflowClipped || radiusClip) && !visitFixed)
            return;
        for (int childIdx : node.children)
            renderNode(r, frame, childIdx, damageClip, scrollOffset, skipIdx);
        return;
    }

    // Damage-limited re-raster: skip anything whose drawn (screen-space)
    // box can't touch the repaint region — its pixels are already correct
    // in the retained surface. Commit records damage in screen space
    // (see screenYOf in forge.cpp), so the cull must compare screen
    // boxes: raw boxes miss for scrolled content.
    if (damageClip)
    {
        DamageRect box{(int)screenX, (int)screenY, (int)sw, (int)sh};
#ifdef MORPH_FEATURE_TRANSFORM
        if (transformed)
        {
            if (!node.hasLayoutTransition)
                box = DamageRect{(int)node.cullX, (int)node.cullY,
                                 (int)node.cullW, (int)node.cullH};
        }
#endif
        if (!damageClip->intersects(box))
        {
            // Clipping nodes fully contain their descendants, so skipping the
            // whole subtree is safe. Unclipped nodes can have overflowed
            // children that DO reach the damage — recurse them without
            // touching this node's pixels.
            if ((overflowClipped || radiusClip) && !visitFixed)
                return;
            for (int childIdx : node.children)
                renderNode(r, frame, childIdx, damageClip, scrollOffset, skipIdx, scrollOffsetX);
            return;
        }
    }

#ifdef MORPH_FEATURE_TRANSFORM
    // Model-path push: the stack telescopes accumulated absolute transforms,
    // so rel (this node's position delta from its parent) × own matrix.
    // The anchor is this node's (interpolated) layout position, which every
    // draw call on the model path cancels against.
    bool pushedTransform = false;
    if (transformed)
    {
        float parentX = 0.0f, parentY = 0.0f;
        if (node.parentId >= 0)
        {
            const auto &p = frame->nodes[node.parentId];
            parentX = sc(p.x + p.animOffsetX);
            parentY = sc(p.y + p.animOffsetY);
        }
        float rel[16], m[16], tmp[16];
        morph::mat4Identity(rel);
        // The anchor cancellation maps baked absolute instance coords through
        // m_model × T(-anchor).  m_model telescopes the absolute transform of
        // every transformed ancestor, so a node entering the transform path
        // (stack inactive) must bake its ABSOLUTE position; only nodes
        // already under the stack bake the parent-relative delta.
        rel[12] = underTransform ? (sx - parentX) : sx;
        rel[13] = underTransform ? (sy - parentY) : sy;
        if (node.transformSet)
        {
            // T(rel) × T(o) × M × T(-o) — the transform-origin is baked in so
            // the box rotates about its own origin point (default center);
            // the anchor stays the node's position, which every instance's
            // model cancels against.
            float ox = node.originX * node.w, oy = node.originY * node.h;
            float t0[16], t1[16];
            morph::mat4Identity(t0);
            t0[12] = ox; t0[13] = oy;
            morph::mat4Identity(t1);
            t1[12] = -ox; t1[13] = -oy;
            morph::mat4Multiply(m, rel, t0);          // T(rel)×T(o)
            morph::mat4Multiply(t0, m, node.matrix);  // ×M
            morph::mat4Multiply(tmp, t0, t1);         // ×T(-o)
        }
        else
        {
            morph::mat4Identity(m);
            morph::mat4Multiply(tmp, rel, m);
        }
        r.pushTransform(tmp, sx, sy);
        pushedTransform = true;
    }
#endif

    // 1. Draw self (background from display list)
    drawOpsForNode(r, frame, nodeIdx, node.animOffsetX, node.animOffsetY);

    // 1b. Input edit overlay: selection highlight + caret, then the field's
    // text — all clipped to the content box so nothing paints outside the
    // field (browser behavior). Text ops ride the same clip.
    bool inputClip = node.clipText;
    if (inputClip)
        r.beginClip(sx + node.textClipPadX, sy,
                             sw - 2.0f * node.textClipPadX, sh);
    if (!node.selRects.empty())
    {
        float sc[4] = {node.selColor[0], node.selColor[1],
                       node.selColor[2], node.selColor[3]};
        for (const auto &sr : node.selRects)
        {
            float left = std::min(sr.x0, sr.x1);
            float right = std::max(sr.x0, sr.x1);
            r.drawRect(left + node.animOffsetX,
                                sr.y + node.animOffsetY,
                                right - left, sr.h, sc);
        }
    }
    if (!std::isnan(node.selX0) && node.selX1 != node.selX0)
    {
        float left = std::min(node.selX0, node.selX1);
        float right = std::max(node.selX0, node.selX1);
        float sc[4] = {node.selColor[0], node.selColor[1],
                       node.selColor[2], node.selColor[3]};
        r.drawRect(left + node.animOffsetX,
                            node.caretY + node.animOffsetY,
                            right - left, node.caretH, sc);
    }
    if (!std::isnan(node.caretX))
    {
        float cc[4] = {node.caretColor[0], node.caretColor[1],
                       node.caretColor[2], node.caretColor[3]};
        r.drawRect(node.caretX + node.animOffsetX,
                            node.caretY + node.animOffsetY,
                            2.0f, node.caretH, cc);
    }

    // Text rendering
    for (int i = node.textOpOffset; i < node.textOpOffset + node.textOpCount; i++)
    {
        if (i >= (int)frame->textOps.size())
            break;
        const auto &to = frame->textOps[i];
        float tx = to.x + node.animOffsetX;
        float ty = to.y + node.animOffsetY;
        // Renderer alignment has no Justify (behaves as left, per CSS docs).
        TextAlign align = TextAlign::Left;
        if (to.align == CSS::TextAlign::Center)
            align = TextAlign::Center;
        else if (to.align == CSS::TextAlign::Right)
            align = TextAlign::Right;
#ifdef MORPH_FEATURE_TEXT_SHADOW
        paintTextShadows(r, to.shadows, to.text, tx, ty, to.color,
                         align, to.fontSize, to.fontWeight, to.centerInk != 0,
                         to.letterSpacing);
#endif
        r.drawText(to.text, tx, ty, const_cast<float *>(to.color),
                            align, to.fontSize,
                            to.fontWeight,
                            to.centerInk != 0, to.letterSpacing);
    }
    if (inputClip)
        r.endClip();

    // 2. Clip setup
    if (overflowClipped || radiusClip)
    {
        // Under a transform the scissor rect would be axis-aligned in root
        // space while the content is transformed, so fall back to the stencil
        // clip (draws the node's box through the model path, masking the
        // transformed shape exactly).
        if (overflowClipped)
        {
            if (transformed)
                r.beginRoundedClip(padX, padY, padW, padH, kSharpRadii);
            else
                r.beginClip(padX, padY, padW, padH);
        }
        if (radiusClip)
        {
            if (overflowClipped)
                r.beginRoundedClip(padX, padY, padW, padH, innerRadii);
            else
                r.beginRoundedClip(sx, sy, sw, sh, nodeRadii);
        }
    }

    // 3. Scroll push + children
    float nodeScrollX = (node.scrollXEnabled && node.contentW > sw) ? node.scrollX : 0.0f;
    float nodeScrollY = (node.scrollYEnabled && node.contentH > sh) ? node.scrollY : 0.0f;
    if (scrolling)
        r.pushScrollOffset(-nodeScrollX, -nodeScrollY);
    float childScroll = scrollOffset + (scrolling ? nodeScrollY : 0.0f);
    float childScrollX = scrollOffsetX + (scrolling ? nodeScrollX : 0.0f);
    for (int childIdx : node.children)
    {
        const auto &child = frame->nodes[childIdx];
        // A viewport-locked fixed subtree renders without this level's
        // scroll offset and clips, so its viewport-based boxes land
        // unshifted and unclipped: unwind both around it, then re-wind
        // in the original order. Locked by a transformed ancestor (which
        // reframes fixed positioning) → keep today's path.
        bool exempt = child.hasFixedSubtree && !frameHasTransformedAncestor(frame, childIdx);
        float cs = childScroll;
        float csx = childScrollX;
        if (exempt && scrolling)
        {
            r.popScrollOffset(-nodeScrollX, -nodeScrollY);
            cs -= nodeScrollY;
            csx -= nodeScrollX;
        }
        if (exempt)
        {
            if (radiusClip)
                r.endRoundedClip();
            if (overflowClipped)
                r.endClip();
        }
        if (scrolling && !transformed)
        {
            // Screen-space visibility: the child's drawn position minus
            // the full accumulated scroll (ancestors included) against the
            // node's screen box. Single-level scrolling reduces to the old
            // test; nested scrolling was previously culled wrong.
            float childVisX = child.x + child.animOffsetX - csx;
            float childVisY = child.y + child.animOffsetY - cs;
            float nodeLeft = sx - scrollOffsetX;
            float nodeTop = sy - scrollOffset;
            if (childVisX + child.w > nodeLeft && childVisX < nodeLeft + sw &&
                childVisY + child.h > nodeTop && childVisY < nodeTop + sh)
            {
                renderNode(r, frame, childIdx, damageClip, cs, skipIdx, csx);
            }
        }
        else
        {
            renderNode(r, frame, childIdx, damageClip, cs, skipIdx, csx);
        }
        if (exempt)
        {
            if (overflowClipped)
                r.beginClip(padX, padY, padW, padH);
            if (radiusClip)
            {
                if (overflowClipped)
                    r.beginRoundedClip(padX, padY, padW, padH, innerRadii);
                else
                    r.beginRoundedClip(sx, sy, sw, sh, nodeRadii);
            }
        }
        if (exempt && scrolling)
            r.pushScrollOffset(-nodeScrollX, -nodeScrollY);
    }
    if (scrolling)
        r.popScrollOffset(-nodeScrollX, -nodeScrollY);

    // 4. Clip teardown
    if (overflowClipped || radiusClip)
    {
        if (radiusClip)
            r.endRoundedClip();
        if (overflowClipped)
            r.endClip();
    }

    // 5. Scrollbar
    if (scrolling)
    {
        drawScrollbar(r, node, sx, sy, sw, sh);
    }

#ifdef MORPH_FEATURE_TRANSFORM
    if (pushedTransform)
        r.popTransform();
#endif
}

#ifdef MORPH_SOKOL_PRESENT
// One-time sokol setup on the main thread (window context current there
// for GLCORE; irrelevant for native backends), before the presenter
// takes over. Tried-once latch: setup failure leaves m_sokolReady false
// and every present falls through to the Morph GL path (threaded flash)
// instead.
void MorphWindow::initSokolPresent()
{
    if (m_sokolTried)
        return;
    m_sokolTried = true;
    // Native backends probe the surface format from this window before
    // pipelines are built (sg_setup inside init()).
    m_sokolRenderer.setProbeWindow(m_handle);
    m_sokolReady = m_sokolRenderer.init();
    std::fprintf(stderr,
                 "[morph-gfx] sokol present %s — %s\n",
                 m_sokolReady ? "active" : "unavailable",
                 m_sokolReady ? morph::gfx::compiledBackendName()
                              : "falling back to Morph OpenGL path");
}

// (Re)create the native swapchain surface at (w,h). Main thread only
// (constructor + resize callback); the presenter must be drained first
// by callers when a surface is already live.
void MorphWindow::ensureSokolSurface(int w, int h)
{
    if (!morph::gfx::backendIsNative() || !m_sokolReady || !m_handle)
        return;
    auto *dev = morph::gfx::nativeDevice();
    if (!dev)
        return;
    if (m_sokolSurfaceLive)
    {
        morph::gfx::destroyNativeSurface(*dev, m_sokolSurface);
        m_sokolSurfaceLive = false;
    }
    m_sokolSurfaceLive = morph::gfx::makeNativeSurface(m_handle, *dev, w, h,
                                                       m_sokolSurface);
    if (!m_sokolSurfaceLive)
        std::fprintf(stderr, "[morph-gfx] native surface creation failed\n");
}

// Presenter-thread sokol present (job kind 3). GLCORE: context current
// on this thread; wrapped GL textures are flushed before wrapping.
// Native backends: no context — acquire the swapchain image, render
// into it, present via the glue.
void MorphWindow::presentSokolFrame(RenderFrame *frame, int w, int h,
                                    const float clear[4])
{
    // Interpolation wait mirrors presentFlashFrame.
    if (frame && !frame->animations.empty())
        m_frameChannel.waitForInterpolation();
    else if (!frame)
        m_frameChannel.waitForInterpolation();

    const bool nativeBackend = morph::gfx::backendIsNative();
    sg_pass pass{};
    if (nativeBackend)
    {
        auto *dev = morph::gfx::nativeDevice();
        if (!dev || !m_sokolSurfaceLive)
            return;
        if (m_sokolSurface.width != w || m_sokolSurface.height != h)
        {
            // Size changed under us (resize raced the presenter):
            // skip this frame; the resize callback recreates.
            return;
        }
        if (!morph::gfx::acquireNextImage(*dev, m_sokolSurface))
            return; // OUT_OF_DATE: recreation happens on resize cb
        pass.swapchain = m_sokolSurface.swapchain;
        // Native present adopts GL records by value (no GL context to
        // flush/wrap through).
        m_sokolRenderer.setGlTextureSource(&m_renderer);
    }
    else
    {
        sg_swapchain sc{};
        sc.invalid = false;
        sc.width = w;
        sc.height = h;
        sc.sample_count = 1;
        sc.color_format = SG_PIXELFORMAT_RGBA8;
        sc.depth_format = SG_PIXELFORMAT_DEPTH_STENCIL;
        sc.gl.framebuffer = 0;
        pass.swapchain = sc;
        // Wrapped GL textures (viewport registry + img nodes, recorded
        // as deferred GLRenderer handles during commit) must exist as
        // real GL textures before sokol wraps them.
        m_sokolRenderer.setGlTextureSource(&m_renderer);
        m_renderer.flushPendingTextures();
    }

    m_sokolRenderer.setClearColor(clear[0], clear[1], clear[2], clear[3]);
    m_sokolRenderer.setFBHeight(h);

    // Rootless window: present() with no draws is a clear-only frame.
    if (frame)
    {
        for (size_t i = 0; i < frame->nodes.size(); i++)
        {
            if (frame->nodes[i].parentId == -1)
                renderNode(m_sokolRenderer, frame, (int)i);
        }
    }
    m_sokolRenderer.present(pass, w, h);
    if (nativeBackend)
    {
        auto *dev = morph::gfx::nativeDevice();
        // Screenshot hook is GL-readback based; native backends skip it
        // (no GL context on this thread).
        if (dev)
            morph::gfx::presentNativeSurface(*dev, m_sokolSurface);
    }
    else
    {
        maybeScreenshot();
        glfwSwapBuffers(m_handle);
    }
}
#endif

// ── Render-thread presenter (flash mode) ──────────────────────────
// The presenter executes whole presents (interpolation wait, frame
// walk, flush, screenshot, swap) on its own thread with the window's
// GL context current there. Main-thread commit (layout/record/
// flatten) is GL-free: atlas/image uploads defer to flush, and
// ensureReady is atomic single-execution (first commit creates the
// GL objects while main still owns the context; rootless first
// presents create them on the presenter via flush).

bool MorphWindow::flashThreadingEligible()
{
#ifdef MORPH_SOKOL_PRESENT
    // Sokol presents ride the same presenter thread (job kind 3) once
    // sokol setup succeeded; before that (or on failure) the threaded
    // flash present below is the fallback — also on the presenter.
    return true;
#else
#ifdef MORPH_FEATURE_DEV_RENDERER_SWITCH
    return activeRenderMode() == RenderMode::Flash;
#elif defined(MORPH_RENDERER_FORGE)
    return false;
#else
    return true;
#endif
#endif
}

bool MorphWindow::forgeThreadingEligible()
{
#ifndef MORPH_SOKOL_PRESENT
#ifdef MORPH_FEATURE_DEV_RENDERER_SWITCH
    return activeRenderMode() == RenderMode::Forge;
#else
    // Compile-time forge builds (the only ones reaching the forge
    // routing without the dev switch). Flash builds never consult
    // this (forge routing is compiled out).
    return true;
#endif
#else
    // Forge-on-sokol: threaded forge commits are GL-free planning, so
    // the presenter (job kind 2) owns them exactly like flash kind 3.
    return forgeModeActive();
#endif
}

void MorphWindow::ensurePresenterStarted()
{
    if (m_presenterStarted.load(std::memory_order_acquire))
        return;
    // Clean handoff: release main's current context first so the
    // presenter never steals a live context (undefined on some
    // drivers). Main is GL-free from here until an explicit
    // acquireMainGlContext().
    glfwMakeContextCurrent(nullptr);
    {
        std::lock_guard<std::mutex> lock(m_presentMutex);
        m_presentStop = false;
        m_presentSuspended = false;
    }
    m_presenter = std::thread(&MorphWindow::presenterLoop, this);
    m_presenterStarted.store(true, std::memory_order_release);
}

void MorphWindow::postPresentJob(int kind)
{
    {
        std::lock_guard<std::mutex> lock(m_presentMutex);
        m_presentW = m_width;
        m_presentH = m_height;
        m_presentKind = kind;
        if (kind == 0
#ifdef MORPH_SOKOL_PRESENT
            || kind == 3
#endif
        )
        {
            // Snapshot on main: the presenter may outlive tree edits
            // (clearRoot) that bodyClearColor would otherwise race.
            // (Forge snapshots its clear color into its plan at
            // commit time; blank presents clear white.)
            float c[4];
            bodyClearColor(c);
            memcpy(m_presentClear, c, sizeof(m_presentClear));
        }
        m_presentRequested = true;
    }
    m_presentCv.notify_one();
    if (kind == 1)
        clearPendingRender();
}

void MorphWindow::stopPresenter()
{
    if (!m_presenterStarted.load(std::memory_order_acquire))
        return;
    // Release a possible interpolation park first: the presenter may
    // be inside waitForInterpolation (50ms recheck loop that only
    // exits on the flag), and joining it before this would hang.
    {
        std::lock_guard<std::mutex> lock(m_frameChannel.wakeMutex);
        m_frameChannel.frameInterpolated.store(true, std::memory_order_release);
    }
    m_frameChannel.interpolatedCv.notify_all();
    {
        std::lock_guard<std::mutex> lock(m_presentMutex);
        m_presentStop = true;
    }
    m_presentCv.notify_all();
    if (m_presenter.joinable())
        m_presenter.join();
    m_presenterStarted.store(false, std::memory_order_release);
}

void MorphWindow::drainPresenter()
{
    if (!m_presenterStarted.load(std::memory_order_acquire))
        return;
    std::unique_lock<std::mutex> lock(m_presentMutex);
    m_presentDoneCv.wait(lock, [this] { return !m_presentBusy; });
}

void MorphWindow::acquireMainGlContext()
{
    if (!presenterActive())
        return;
    // Suspend first (presenter parks between jobs and cannot start
    // a new present), then drain the in-flight one. Without the
    // suspension the presenter could make the context current while
    // main presents synchronously — two threads, one context →
    // X_GLXMakeCurrent BadAccess (fatal default X error handler).
    {
        std::lock_guard<std::mutex> lock(m_presentMutex);
        m_presentSuspended = true;
    }
    drainPresenter();
#ifdef MORPH_SOKOL_PRESENT
    if (!morph::gfx::backendIsNative())
#endif
        glfwMakeContextCurrent(m_handle);
}

void MorphWindow::releaseMainGlContext()
{
    if (!presenterActive())
        return;
    glfwMakeContextCurrent(nullptr);
    {
        std::lock_guard<std::mutex> lock(m_presentMutex);
        m_presentSuspended = false;
    }
    m_presentCv.notify_all();
}

void MorphWindow::suspendPresenter()
{
    if (!presenterActive())
        return;
    {
        std::lock_guard<std::mutex> lock(m_presentMutex);
        m_presentSuspended = true;
    }
    drainPresenter();
}

void MorphWindow::resumePresenter()
{
    if (!presenterActive())
        return;
    {
        std::lock_guard<std::mutex> lock(m_presentMutex);
        m_presentSuspended = false;
    }
    m_presentCv.notify_all();
}

void MorphWindow::waitFrameBufferFree(RenderFrame *target)
{
    if (!presenterActive())
        return;
    std::unique_lock<std::mutex> lock(m_presentMutex);
    m_presentDoneCv.wait(lock, [this, target] {
        return !m_presentBusy || m_presentingFrame != target;
    });
}

void MorphWindow::presenterLoop()
{
    while (true)
    {
        RenderFrame *frame = nullptr;
        int kind = 0;
        int w = 0, h = 0;
        float clear[4] = {1.0f, 1.0f, 1.0f, 1.0f};
        {
            std::unique_lock<std::mutex> lock(m_presentMutex);
            m_presentCv.wait(lock, [this] {
                return m_presentStop ||
                       (m_presentRequested && !m_presentSuspended);
            });
            if (m_presentStop)
                break;
            // Consume the coalesced request: load the NEWEST front
            // frame (intermediate commits may be skipped wholesale).
            m_presentRequested = false;
            kind = m_presentKind;
            w = m_presentW;
            h = m_presentH;
            memcpy(clear, m_presentClear, sizeof(clear));
            frame = m_frameChannel.frontFrame.load(std::memory_order_acquire);
            m_presentBusy = true;
            m_presentingFrame = frame;
        }

        bool presentIt = (kind != 0) || (frame && !(frame == m_presentedFrame &&
                                                    frame->frameId == m_presentedGen));
        if (presentIt)
        {
            if (kind == 2)
            {
                // Forge: interpolation wait happens here (mirrors the
                // synchronous wrapper), and a frame published during
                // the wait supersedes the one loaded above.
                if (!frame || !frame->animations.empty())
                    m_frameChannel.waitForInterpolation();
                if (RenderFrame *freshFrame =
                        m_frameChannel.frontFrame.load(std::memory_order_acquire))
                {
                    frame = freshFrame;
                    std::lock_guard<std::mutex> lock(m_presentMutex);
                    m_presentingFrame = frame;
                }
            }
#ifdef MORPH_SOKOL_PRESENT
            // Native backends have no GL context to make current.
            // (Kind 2 reaches here only as forge-on-sokol when ready.)
            const bool sokolNative =
                (kind == 3 || kind == 2) && m_sokolReady &&
                morph::gfx::backendIsNative();
#else
            const bool sokolNative = false;
#endif
            if (!sokolNative)
                glfwMakeContextCurrent(m_handle);
            if (kind == 1)
                presentBlankFlash(w, h);
            else if (kind == 2)
            {
#if defined(MORPH_FEATURE_DEV_RENDERER_SWITCH) || defined(MORPH_RENDERER_FORGE)
                forge::forgePresentFrame(*this, frame);
#else
                // Unreachable: kind 2 is only posted under the same
                // defines (forge sources are not linked otherwise).
                presentBlankFlash(w, h);
#endif
            }
#ifdef MORPH_SOKOL_PRESENT
            else if (kind == 3)
                presentSokolFrame(frame, w, h, clear);
#endif
            else
                presentFlashFrame(frame, {}, w, h, clear);
            if (!sokolNative)
                glfwMakeContextCurrent(nullptr);
        }

        {
            std::lock_guard<std::mutex> lock(m_presentMutex);
            m_presentBusy = false;
            m_presentingFrame = nullptr;
            if (presentIt && frame)
            {
                m_presentedFrame = frame;
                m_presentedGen = frame->frameId;
            }
        }
        m_presentDoneCv.notify_all();
    }
}

void MorphWindow::presentBlankFlash(int w, int h)
{
    glViewport(0, 0, w, h);
    m_renderer.setFBHeight(h);
    float proj[16];
    ortho(proj, 0.0f, (float)w, (float)h, 0.0f, -1.0f, 1.0f);
    m_renderer.setClearColor(1.0f, 1.0f, 1.0f, 1.0f);
    m_renderer.clear();
    m_renderer.setProjection(proj);
    m_renderer.flush(proj);
    glfwSwapBuffers(m_handle);
}

void MorphWindow::presentFlashFrame(
    RenderFrame *frame,
    const std::function<void(GLRenderer &, DirtyStats &)> &overlayFn,
    int w, int h, const float clear[4])
{
    // Wait for the compositor to finish interpolation — only when the
    // frame actually carries compositor animations. Animation-free
    // frames (the overwhelming majority: drags, hovers, typing)
    // skip the cross-thread wakeup round-trip entirely.
    if (frame && !frame->animations.empty())
        m_frameChannel.waitForInterpolation();
    else if (!frame)
        m_frameChannel.waitForInterpolation();

    if (!frame)
        return;

    glViewport(0, 0, w, h);
    m_renderer.setFBHeight(h);

    float proj[16];
    ortho(proj, 0.0f, (float)w, (float)h, 0.0f, -1.0f, 1.0f);

    m_renderer.setClearColor(clear[0], clear[1], clear[2], clear[3]);
    m_renderer.clear();
    m_renderer.setProjection(proj);

    // Render the flat node tree (compositor has already interpolated animations)
    const bool perfPresent = morphPerfEnabled();
    auto tPresent0 = std::chrono::steady_clock::now();
    for (size_t i = 0; i < frame->nodes.size(); i++)
    {
        if (frame->nodes[i].parentId == -1)
        {
            renderNode(m_renderer, frame, (int)i);
        }
    }

    m_renderer.flush(proj);
    if (perfPresent)
    {
        double ms = std::chrono::duration<double, std::milli>(
                        std::chrono::steady_clock::now() - tPresent0)
                        .count();
        std::fprintf(stderr,
                     "[perf-present] %.2fms draws=%d quad=%d text=%d img=%d "
                     "grad=%d shadow=%d clip=%d flush=%d\n",
                     ms, m_renderer.drawCallCount(), m_renderer.quadDrawCount(),
                     m_renderer.textDrawCount(), m_renderer.imageDrawCount(),
                     m_renderer.gradDrawCount(), m_renderer.shadowDrawCount(),
                     m_renderer.clipDrawCount(), m_renderer.flushCallCount());
    }
    if (overlayFn)
    {
        overlayFn(m_renderer, m_dirtyStats);
        m_renderer.flush(proj);
    }
    maybeScreenshot();
    glfwSwapBuffers(m_handle);
}

void MorphWindow::renderFrame(std::function<void(GLRenderer &, DirtyStats &)> overlayFn)
{
    if (!m_handle)
        return;

#ifdef MORPH_SOKOL_PRESENT
    // Sokol chain head (GLCORE parity): present through SokolRenderer on
    // the shared GL context via the render-thread presenter (job kind
    // 3), exactly like flash. Setup runs once here while main still owns
    // the context; failure falls through to the threaded flash present
    // below. Any GL-only overlay (devtools) opts out to the GL path.
    if (!overlayFn)
    {
        initSokolPresent();
        if (m_sokolReady)
        {
            ensurePresenterStarted();
            // Forge frames ride job kind 2 (presenter branches to the
            // sokol forge present); everything else is flash kind 3.
            postPresentJob(forgeModeActive() ? 2 : 3);
            return;
        }
    }
    // Synchronous forge on a ready sokol window (dev overlay path):
    // forgePresent branches to the sokol impl; never acquire a GL
    // context for it (native backends have none to acquire).
    if (m_sokolReady && forgeModeActive())
    {
        forge::forgePresent(*this, overlayFn);
        return;
    }
#endif

    if (!m_root)
    {
        // Rootless window (created but no route mounted yet): present a
        // blank frame. Spinning on the compositor handshake instead would
        // hang forever — no commit can complete without a tree — and a
        // stuck main thread starves every window.
        if (!overlayFn && (flashThreadingEligible() || forgeThreadingEligible()))
        {
            ensurePresenterStarted();
            postPresentJob(1);
            return;
        }
        acquireMainGlContext();
        presentBlankFlash(m_width, m_height);
        releaseMainGlContext();
        clearPendingRender();
        return;
    }

#ifdef MORPH_FEATURE_DEV_RENDERER_SWITCH
    if (activeRenderMode() == RenderMode::Forge)
    {
        if (!overlayFn && forgeThreadingEligible())
        {
            ensurePresenterStarted();
            postPresentJob(2);
            return;
        }
        acquireMainGlContext();
        forge::forgePresent(*this, overlayFn);
        releaseMainGlContext();
        return;
    }
#else
#ifdef MORPH_RENDERER_FORGE
    if (!overlayFn && forgeThreadingEligible())
    {
        ensurePresenterStarted();
        postPresentJob(2);
        return;
    }
    acquireMainGlContext();
    forge::forgePresent(*this, overlayFn);
    releaseMainGlContext();
    return;
#endif
#endif

    // Flash present: hand off to the render thread when eligible
    // (no GL overlay). The overlay/synchronous fallback below drains
    // the presenter and re-acquires the context on this thread.
    if (!overlayFn && flashThreadingEligible())
    {
        ensurePresenterStarted();
        postPresentJob(0);
        return;
    }

    acquireMainGlContext();
    auto *frame = m_frameChannel.frontFrame.load(std::memory_order_acquire);
    float clear[4];
    bodyClearColor(clear);
    presentFlashFrame(frame, overlayFn, m_width, m_height, clear);
    releaseMainGlContext();
}

void MorphWindow::drawFrameNodes(const DamageSet *damageClip)
{
    auto *frame = m_frameChannel.frontFrame.load(std::memory_order_acquire);
    if (!frame)
        return;
    const bool perf = morphPerfEnabled();
    auto t0 = std::chrono::steady_clock::now();

    glViewport(0, 0, m_width, m_height);
    m_renderer.setFBHeight(m_height);

    float proj[16];
    ortho(proj, 0.0f, (float)m_width, (float)m_height, 0.0f, -1.0f, 1.0f);
    m_renderer.setProjection(proj);

    // Stencil-mask a damage-limited raster to the damage set: paint
    // outside damage becomes impossible by construction (a repainted
    // container can no longer destroy retained pixels of culled rows).
    // Culling stays as pure optimization; the mask is the guarantee.
    std::vector<int> maskRects;
    if (damageClip && !damageClip->empty())
    {
        maskRects.reserve(damageClip->rects.size() * 4);
        for (const auto& dmg : damageClip->rects)
        {
            maskRects.push_back(dmg.x);
            maskRects.push_back(dmg.y);
            maskRects.push_back(dmg.w);
            maskRects.push_back(dmg.h);
        }
        m_renderer.stencilDamageMask(maskRects.data(), (int)damageClip->rects.size(),
                                     proj);
    }

    for (size_t i = 0; i < frame->nodes.size(); i++)
    {
        if (frame->nodes[i].parentId == -1)
            renderNode(m_renderer, frame, (int)i, damageClip);
    }
    m_renderer.flush(proj);
    if (damageClip && !damageClip->empty())
    {
        m_renderer.endDamageStencil();
    }
    if (perf)
    {
        double ms = std::chrono::duration<double, std::milli>(
                        std::chrono::steady_clock::now() - t0)
                        .count();
        std::fprintf(stderr, "[perf-present] %.2fms draws=%d\n", ms,
                     m_renderer.drawCallCount());
    }
}

void MorphWindow::drawFrameNodesExcluding(int skipIdx, const DamageSet *damageClip)
{
    auto *frame = m_frameChannel.frontFrame.load(std::memory_order_acquire);
    if (!frame)
        return;

    glViewport(0, 0, m_width, m_height);
    m_renderer.setFBHeight(m_height);

    float proj[16];
    ortho(proj, 0.0f, (float)m_width, (float)m_height, 0.0f, -1.0f, 1.0f);
    m_renderer.setProjection(proj);

    std::vector<int> maskRects;
    if (damageClip && !damageClip->empty())
    {
        maskRects.reserve(damageClip->rects.size() * 4);
        for (const auto& dmg : damageClip->rects)
        {
            maskRects.push_back(dmg.x);
            maskRects.push_back(dmg.y);
            maskRects.push_back(dmg.w);
            maskRects.push_back(dmg.h);
        }
        m_renderer.stencilDamageMask(maskRects.data(), (int)damageClip->rects.size(),
                                     proj);
    }

    for (size_t i = 0; i < frame->nodes.size(); i++)
    {
        if (frame->nodes[i].parentId == -1)
            renderNode(m_renderer, frame, (int)i, damageClip, 0.0f, skipIdx);
    }
    m_renderer.flush(proj);
    if (damageClip && !damageClip->empty())
    {
        m_renderer.endDamageStencil();
    }
}

#ifdef MORPH_SOKOL_PRESENT
void MorphWindow::drawFrameNodesSokol(const DamageSet *damageClip, int skipIdx)
{
    auto *frame = m_frameChannel.frontFrame.load(std::memory_order_acquire);
    if (!frame)
        return;
    for (size_t i = 0; i < frame->nodes.size(); i++)
    {
        if (frame->nodes[i].parentId == -1)
            renderNode(m_sokolRenderer, frame, (int)i, damageClip, 0.0f, skipIdx);
    }
}
#endif

bool MorphWindow::captureNodeLayer(int nodeIdx, unsigned int fbo, int w, int h)
{
    auto *frame = m_frameChannel.frontFrame.load(std::memory_order_acquire);
    if (!frame || nodeIdx < 0 || nodeIdx >= (int)frame->nodes.size() || w <= 0 || h <= 0)
    {
        return false;
    }
    const auto& node = frame->nodes[(size_t)nodeIdx];
    if (!node.children.empty() || node.textOpCount != 0)
    {
        return false;
    }
    glBindFramebuffer(GL_FRAMEBUFFER, (GLuint)fbo);
    glViewport(0, 0, w, h);
    m_renderer.setFBHeight(h);
    glDisable(GL_SCISSOR_TEST);
    glDisable(GL_STENCIL_TEST);
    // Raw capture, no blending: the stored texel must hold the unmixed
    // source color + coverage alpha so the later textured-quad composite
    // blends exactly once (like a fresh raster). Capturing blended over
    // transparent would premultiply the color and darken every AA edge
    // a second time at composite.
    glDisable(GL_BLEND);
    glClearColor(0.0f, 0.0f, 0.0f, 0.0f);
    glClear(GL_COLOR_BUFFER_BIT | GL_DEPTH_BUFFER_BIT | GL_STENCIL_BUFFER_BIT);
    float proj[16];
    ortho(proj, 0.0f, (float)w, (float)h, 0.0f, -1.0f, 1.0f);
    m_renderer.setProjection(proj);
    // 1px padding origin: the caller sizes the FBO (w+2)x(h+2) so no
    // rect edge touches the FBO boundary — derivatives at edge/corner
    // fragments match a fresh interior raster exactly.
    drawOpsForNode(m_renderer, frame, nodeIdx, -node.x + 1.0f, -node.y + 1.0f);
    m_renderer.flush(proj);
    glEnable(GL_BLEND);
    glBlendFunc(GL_SRC_ALPHA, GL_ONE_MINUS_SRC_ALPHA);
    return true;
}

// ── Legacy single-threaded render path ──
void MorphWindow::render(std::function<void(GLRenderer &, DirtyStats &)> overlayFn)
{
    if (!m_handle)
        return;
#ifdef MORPH_SOKOL_PRESENT
    // Native sokol backends have no GL context: the legacy GL path
    // (incl. dev overlays drawn through GLRenderer) cannot run here.
    // Redirect to the threaded sokol present; overlays are a later
    // phase for native backends.
    if (morph::gfx::backendIsNative())
    {
        initSokolPresent();
        if (m_sokolReady)
        {
            ensurePresenterStarted();
            postPresentJob(3);
            return;
        }
    }
#endif
    // Legacy single-threaded path: suspend+drain the presenter and
    // bind the context here (released at the tail via
    // releaseMainGlContext below).
    acquireMainGlContext();
#ifdef MORPH_SOKOL_PRESENT
    if (!presenterActive() && !morph::gfx::backendIsNative())
#else
    if (!presenterActive())
#endif
        glfwMakeContextCurrent(m_handle);
    glViewport(0, 0, m_width, m_height);
    m_renderer.setFBHeight(m_height);
    float proj[16];
    ortho(proj, 0.0f, (float)m_width, (float)m_height, 0.0f, -1.0f, 1.0f);

    m_dirtyStats.reset();

    if (m_root)
    {
        {
            float clear[4];
            bodyClearColor(clear);
            m_renderer.setClearColor(clear[0], clear[1], clear[2], clear[3]);
        }

#ifdef MORPH_FEATURE_DIRTY_RENDERING
        m_renderer.ensureReady();
        m_root->layoutIfNeeded(0.0f, 0.0f, contentWidth(), contentHeight(),
                               &m_renderer, &m_dirtyStats);
        m_dirtyStats.fullTreeCount = m_root->subtreeSize();
        syncPaintDirtyTree(m_root);
        recordPaintTree(m_root, m_renderer, m_dirtyStats);
        m_renderer.clear();
        m_renderer.setProjection(proj);
        m_root->executeDisplayList(m_renderer);
#else
        m_renderer.ensureReady();
        m_root->layout(0.0f, 0.0f, contentWidth(), contentHeight(), &m_renderer);
        m_renderer.clear();
        m_renderer.setProjection(proj);
        m_root->draw(m_renderer);
        // Full relayout + redraw already happened, so nothing stays dirty.
        clearAllDirty(m_root);
#endif
    }

    m_renderer.flush(proj);
    if (overlayFn)
    {
        overlayFn(m_renderer, m_dirtyStats);
        m_renderer.flush(proj);
    }
    maybeScreenshot();
    glfwSwapBuffers(m_handle);

#ifdef MORPH_FEATURE_DIRTY_RENDERING
    m_prevHadDirty = !m_root || !m_root->isFullyClean();
#endif
    m_pendingRender = false;
    // Hand the context back to "nobody" so a presenter job never
    // steals it from main (presenter re-acquires per job).
    releaseMainGlContext();
}

void MorphWindow::bodyClearColor(float out[4]) const
{
    // The clear color follows the app body's background (black body =
    // black clear). m_root is the window container, so the body is its
    // first child. Prefer the committed frame (matches what the
    // compositor / forge paths draw), fall back to the live tree, then
    // opaque white.
    auto *frame = m_frameChannel.frontFrame.load(std::memory_order_acquire);
    if (frame)
    {
        // The body's own background paints the canvas, so an opaque body
        // wins outright. (Scanning children first misfires on the first
        // opaque child — e.g. an absolute group — painting the clear
        // color below short content. A transparent body must NOT inherit
        // a child color either: Chrome shows the default canvas there.)
        for (const auto &n : frame->nodes)
        {
            if (n.parentId == -1 && n.bgColor[3] > 0.0f)
            {
                out[0] = n.bgColor[0]; out[1] = n.bgColor[1];
                out[2] = n.bgColor[2]; out[3] = n.bgColor[3];
                return;
            }
        }
    }
    if (m_root)
    {
        const MorphNode* body = m_root->children.empty() ? m_root : m_root->children[0];
        auto &bg = body->style.bgColor;
        if (bg[3] > 0.0f)
        {
            out[0] = bg[0]; out[1] = bg[1]; out[2] = bg[2]; out[3] = bg[3];
            return;
        }
        auto &wbg = m_root->style.bgColor;
        if (wbg[3] > 0.0f)
        {
            out[0] = wbg[0]; out[1] = wbg[1]; out[2] = wbg[2]; out[3] = wbg[3];
            return;
        }
    }
    out[0] = 1.0f; out[1] = 1.0f; out[2] = 1.0f; out[3] = 1.0f;
}

int countNodes(MorphNode *n)
{
    int c = 1;
    for (auto *child : n->children)
        c += countNodes(child);
    return c;
}

static void clearAllDirty(MorphNode *n)
{
    n->clearDirty(StyleDirty);
    n->clearDirty(LayoutDirty);
    n->clearDirty(PaintDirty);
    n->clearDirty(ScrollDirty);
    n->clearDirty(SubtreeDirty);
    for (auto *c : n->children)
        clearAllDirty(c);
}

static void syncPaintDirtyTreeImpl(MorphNode *n, bool forceDescend)
{
    // Prune subtrees whose geometry and paint inputs are provably
    // unchanged since this node's last sync: no dirty flags of its
    // own, geom version stamp current (any layout/touch below bumps
    // it via the ancestor chain), and paint version stamp current
    // (any paint-affecting mark below bumps it the same way). A
    // snapshot change at this node (moved box, ancestor color change
    // reaching effectiveColor) force-descends so descendants
    // re-check their own snapshots.
    bool selfFlags = n->isDirty(PaintDirty) || n->isDirty(ScrollDirty) ||
                     n->isDirty(StyleDirty) || n->isDirty(LayoutDirty) ||
                     n->isDirty(SubtreeDirty);
    if (!forceDescend && !selfFlags && n->m_hasPaintedOnce &&
        n->m_geomVersion == n->m_seenGeomVersion &&
        n->m_paintVersion == n->m_seenSyncPaintVersion)
    {
        return;
    }
    bool changed = n->syncPaintDirtyAfterLayout();
    n->m_seenGeomVersion = n->m_geomVersion;
    n->m_seenSyncPaintVersion = n->m_paintVersion;
    for (auto *c : n->children)
        syncPaintDirtyTreeImpl(c, forceDescend || changed);
}

void syncPaintDirtyTree(MorphNode *n)
{
    syncPaintDirtyTreeImpl(n, false);
}

void recordPaintTree(MorphNode *n, Renderer &r, DirtyStats &stats)
{
    bool selfDirty = n->isDirty(PaintDirty) || n->isDirty(ScrollDirty) ||
                     n->isDirty(StyleDirty);
    // Prune: paint-version stamp current means no paint-affecting
    // mark happened in this subtree since the last record walk.
    if (!selfDirty && n->m_paintVersion == n->m_seenPaintVersion)
        return;
    if (selfDirty)
    {
        stats.paintCount++;
        n->recordDisplayList(r);
        n->clearDirty(PaintDirty);
        n->clearDirty(ScrollDirty);
        if (g_repaintHook)
            g_repaintHook(n);
    }
    for (auto *child : n->children)
        recordPaintTree(child, r, stats);
    n->m_seenPaintVersion = n->m_paintVersion;
}
