#pragma once
// <viewport> driver contract — the canonical header (runtime/cpp/viewport/).
// The ui/viewport_driver.h copy forwards here; nothing should include both.
//
// A driver is a user C++ class, one instance per <viewport driver={...}>
// element. The node owns the instance; the instance owns its scene state.
// Events are class methods (the hook set mirrors the node event surface):
// override what you need — every hook defaults to a no-op except onDraw.
// JSX event props on the same element also fire for the same event
// (driver first; set ctx.handled = true to swallow).
//
// Drawing model (record-at-commit): onDraw runs during the node's paint
// record on the commit thread. ctx.fillRect/fillTexture append draw ops
// (like retained canvas commands) — no GL calls, works identically on
// Morph OpenGL and sokol backends. Pixel-producing drivers instead call
// app::viewport::uploadPixels(ctx.texture, ...) and the node composites
// that texture. Raw-GL FBO drawing is not offered in this model (state
// save/restore around a presenter-owned context made it unsound); the
// fill/upload paths are the contract.

#include <cstdint>
#include <string>
#include <vector>

#include "../types/js_value.h"
#include "viewport_texture.h"

struct DrawOp;
class Renderer;

struct ViewportContext
{
    // Node rect in window/layout coordinates (pixels).
    int x = 0, y = 0, w = 0, h = 0;
    // Seconds since the previous tick/record for this viewport.
    float deltaTime = 0.0f;
    // Pointer position: viewport-local (valid during capture, may go
    // negative/outside while dragging) and window coordinates.
    float mouseX = 0.0f, mouseY = 0.0f;
    float windowMouseX = 0.0f, windowMouseY = 0.0f;
    bool hovered = false;   // pointer is over the viewport rect
    bool captured = false;  // implicit pointer capture active (press..release)
    bool focused = false;   // viewport holds keyboard focus
    // Set by a driver event hook to swallow the event: the JSX prop on
    // the same element is then skipped for this event.
    bool handled = false;
    // Read-only JSX props beyond the binding/size props (literal values).
    JsObject params;
    // The driver's own output texture handle (pixel drivers). Created by
    // the node at (w,h); destroyed with the node. Zero for texture-form.
    app::viewport::TextureHandle texture = 0;

    // ── Recording (valid during onDraw) ──────────────────────────────
    // Append a solid rect at viewport-local coords. colorRGBA packs
    // 0xRRGGBBAA.
    void fillRect(float x, float y, float w, float h, uint32_t colorRGBA);
    void fillRect(float x, float y, float w, float h, const float color[4]);
    // Append a textured quad (full texture) at viewport-local coords.
    void fillTexture(app::viewport::TextureHandle tex, float x, float y,
                     float w, float h);
    // Mark the viewport for another tick+record next frame (call from
    // onUpdate to keep animating, from onDraw/onMouseMove after changes).
    void requestRedraw();

    // Node-owned recording state (not driver API).
    std::vector<DrawOp> *recordOps = nullptr;
    Renderer *recordRenderer = nullptr;
    bool *tickFlag = nullptr;
};

class MorphViewportDriver
{
public:
    virtual ~MorphViewportDriver() = default;

    // lifecycle
    virtual void onInit(ViewportContext &ctx) {}              // mount: create resources
    virtual void onResize(int w, int h, ViewportContext &ctx) {}
    virtual void onUpdate(float dt, ViewportContext &ctx) {}  // per-frame tick (physics, sim)
    virtual void onDraw(ViewportContext &ctx) = 0;            // dirty frame: record draws

    // input — mirrors the node event surface; ctx is always last so
    // future arguments can grow in front without breaking overrides.
    virtual void onMouseDown(int btn, ViewportContext &ctx) {}
    virtual void onMouseMove(float localX, float localY, ViewportContext &ctx) {}
    virtual void onMouseUp(int btn, ViewportContext &ctx) {}
    virtual void onMouseEnter(ViewportContext &ctx) {}
    virtual void onMouseLeave(ViewportContext &ctx) {}
    virtual void onScroll(float delta, ViewportContext &ctx) {}
    virtual void onKeyDown(const std::string &key, ViewportContext &ctx) {}
    virtual void onKeyUp(const std::string &key, ViewportContext &ctx) {}
};
