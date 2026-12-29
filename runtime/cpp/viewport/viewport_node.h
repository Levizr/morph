#pragma once
// <viewport> runtime node. Two forms (exactly one binding):
//   driver={MyDriver}  — node owns one driver instance; the driver records
//                        draw ops (ctx.fillRect/fillTexture) or uploads
//                        pixels into ctx.texture at paint-record time.
//   texture={handle}   — passive display of an app::viewport texture.
//
// Recording happens in recordDisplayList() on the commit thread (GL-free);
// the presenter rasters the ops on Morph OpenGL or a sokol backend — the
// same user driver code runs unchanged on both. Input: driver hooks run
// first (full ViewportContext), then JSX event props unless the driver
// sets ctx.handled. Pointer capture is implicit (existing mouse-capture
// machinery): press inside, moves/release keep arriving until MouseUp.

#include "../core/node.h"
#include "viewport_driver.h"

class ViewportNode : public MorphNode
{
public:
    ViewportNode() = default;
    explicit ViewportNode(MorphViewportDriver *driver) : m_driver(driver) {}

    ~ViewportNode() override
    {
        if (m_ownTexture)
            app::viewport::destroyTexture(m_ownTexture);
        delete m_driver;
    }

    // Texture form binding (also used for reactive handle changes).
    void setTextureHandle(app::viewport::TextureHandle h)
    {
        if (h != m_handle)
        {
            m_handle = h;
            markDirty(PaintDirty);
        }
    }
    app::viewport::TextureHandle textureHandle() const { return m_handle; }

    // Texture-form letterboxing: "stretch" (default) | "contain" | "cover".
    void setFit(const char *fit)
    {
        m_fit = fit ? fit : "";
        markDirty(PaintDirty);
    }

    // Driver params (read-only from the driver's side).
    void setParam(const char *key, JsValue value) { m_params.set(key, value); }
    JsObject &params() { return m_params; }

    // app::viewport::setVisible target.
    void setViewportVisible(bool v)
    {
        if (v != m_vpVisible)
        {
            m_vpVisible = v;
            markDirty(PaintDirty);
        }
    }
    void onViewportSetVisible(bool v) override { setViewportVisible(v); }
    bool viewportVisible() const { return m_vpVisible; }

    void recordDisplayList(Renderer &r) override;
    void draw(Renderer &r) override;
    bool onEvent(MorphEvent &e) override;
    void onHover(bool state) override;
    void update(float dt) override;
    bool localTickWork() const override
    {
        return m_wantTick || MorphNode::localTickWork();
    }
    // Clicking a viewport focuses it (keyboard hooks follow focus).
    MorphNode *focusTarget() override { return this; }

private:
    ViewportContext makeContext(Renderer *recordRenderer,
                                std::vector<DrawOp> *ops, float dt);
    void ensureDriverTexture(int w, int h);

    MorphViewportDriver *m_driver = nullptr;
    app::viewport::TextureHandle m_handle = 0;      // texture form
    app::viewport::TextureHandle m_ownTexture = 0;  // driver ctx.texture
    JsObject m_params;
    bool m_initialized = false;
    int m_texW = 0, m_texH = 0;
    double m_lastRecordSec = -1.0;
    bool m_wantTick = false; // ctx.requestRedraw latch (drives localTickWork)
    bool m_vpVisible = true;
    std::string m_fit;
    float m_mouseLocalX = 0.0f, m_mouseLocalY = 0.0f;
    float m_windowMouseX = 0.0f, m_windowMouseY = 0.0f;
    bool m_haveMouse = false;
};
