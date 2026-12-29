// ViewportNode implementation + app::viewport::* window control.
// Feature-gated TU (MORPH_FEATURE_VIEWPORT — see morph-build).

#include "viewport_node.h"

#include "../core/window.h"
#include "../core/window_manager.h"

#include <chrono>
#include <cmath>

namespace {

double nowSec()
{
    auto t = std::chrono::steady_clock::now().time_since_epoch();
    return std::chrono::duration<double>(t).count();
}

MorphNode *findByNodeId(MorphNode *n, const char *id)
{
    if (!n)
        return nullptr;
    if (n->nodeId == id)
        return n;
    for (auto *c : n->children)
    {
        if (auto *hit = findByNodeId(c, id))
            return hit;
    }
    return nullptr;
}

MorphNode *nodeInWindow(int wid, const char *id)
{
    if (!id)
        return nullptr;
    auto win = WindowManager::get().get(wid);
    if (!win)
        return nullptr;
    return findByNodeId(win->root(), id);
}

} // namespace

namespace app::viewport {

void invalidate(int wid, const char *id)
{
    if (auto *n = nodeInWindow(wid, id))
        n->markDirty(PaintDirty);
}

void setVisible(int wid, const char *id, bool visible)
{
    if (auto *n = nodeInWindow(wid, id))
        n->onViewportSetVisible(visible);
}

} // namespace app::viewport

// ── ViewportNode ───────────────────────────────────────────────────────

ViewportContext ViewportNode::makeContext(Renderer *recordRenderer,
                                          std::vector<DrawOp> *ops, float dt)
{
    ViewportContext ctx;
    ctx.x = (int)std::round(x);
    ctx.y = (int)std::round(y);
    ctx.w = (int)std::round(w);
    ctx.h = (int)std::round(h);
    ctx.deltaTime = dt;
    ctx.mouseX = m_mouseLocalX;
    ctx.mouseY = m_mouseLocalY;
    ctx.windowMouseX = m_windowMouseX;
    ctx.windowMouseY = m_windowMouseY;
    ctx.hovered = m_hoverState;
    ctx.captured = (s_mouseCapture == this);
    ctx.focused = (s_focusedNode == this);
    ctx.params = m_params;
    ctx.texture = m_ownTexture;
    ctx.recordOps = ops;
    ctx.recordRenderer = recordRenderer;
    ctx.tickFlag = &m_wantTick;
    return ctx;
}

void ViewportNode::ensureDriverTexture(int tw, int th)
{
    if (tw <= 0 || th <= 0)
        return;
    if (m_ownTexture && m_texW == tw && m_texH == th)
        return;
    if (m_ownTexture)
        app::viewport::destroyTexture(m_ownTexture);
    m_ownTexture = app::viewport::createTexture(tw, th);
    m_texW = tw;
    m_texH = th;
    if (m_initialized && m_driver)
    {
        ViewportContext ctx = makeContext(nullptr, nullptr, 0.0f);
        m_driver->onResize(tw, th, ctx);
    }
}

void ViewportNode::recordDisplayList(Renderer &r)
{
    m_displayList.clear();
    if (!m_vpVisible)
        return;

    auto sc = [&](float v) { return m_hasLayoutTransition ? v : std::round(v); };
    float sx = sc(x), sy = sc(y);
    float sw = sc(w), sh = sc(h);
    if (sw <= 0.0f || sh <= 0.0f)
        return;

    if (m_driver)
    {
        ensureDriverTexture((int)sw, (int)sh);
        double now = nowSec();
        float dt = (m_lastRecordSec < 0.0) ? 0.0f : (float)(now - m_lastRecordSec);
        m_lastRecordSec = now;
        if (!m_initialized)
        {
            m_initialized = true;
            ViewportContext ictx = makeContext(nullptr, nullptr, 0.0f);
            m_driver->onInit(ictx);
        }
        uint64_t genBefore = app::viewport::textureGeneration(m_ownTexture);
        // The viewport is a hard surface boundary: driver-recorded ops
        // must never paint outside the node's rect, even when a scene
        // entity is dragged partly/fully beyond an edge.
        {
            DrawOp clip;
            float sharp[4] = {0.0f, 0.0f, 0.0f, 0.0f};
            clip.setClip(sx, sy, sw, sh, false, sharp);
            m_displayList.push_back(clip);
        }
        ViewportContext ctx = makeContext(&r, &m_displayList, dt);
        // ctx ops are node-local in fillRect calls but recorded absolute:
        size_t opsBefore = m_displayList.size(); // includes the clip op
        m_driver->onDraw(ctx);
        // Pixel drivers record no ops (they upload bytes instead): the
        // composite quad below is how those bytes reach the screen.
        if (m_displayList.size() == opsBefore && m_ownTexture)
        {
            // Pixel driver: composite its texture when it changed (or
            // always — resolve is a hash lookup when unchanged, and the
            // texture quad is how uploads reach the screen).
            (void)genBefore;
            unsigned int tex =
                app::viewport::resolveForRenderer(r, m_ownTexture);
            if (tex)
            {
                DrawOp op;
                op.type = DrawOp::TextureQuad;
                op.x = sx;
                op.y = sy;
                op.w = sw;
                op.h = sh;
                op.texId = tex;
                op.r = op.g = op.b = op.a = 1.0f;
                for (int i = 0; i < 6; i++)
                    op.data[i] = 0.0f;
                op.br = op.bg = op.bb = op.ba = 0.0f;
                for (int i = 0; i < 4; i++)
                    op.radii[i] = 0.0f;
                m_displayList.push_back(op);
            }
        }
        {
            DrawOp endClip;
            endClip.setEndClip(false);
            m_displayList.push_back(endClip);
        }
        return;
    }

    // Texture form: passive display of the bound handle.
    if (!m_handle)
        return;
    unsigned int tex = app::viewport::resolveForRenderer(r, m_handle);
    if (!tex)
        return;
    // Cover-fit can mathematically extend beyond the box; clip as well.
    {
        DrawOp clip;
        float sharp[4] = {0.0f, 0.0f, 0.0f, 0.0f};
        clip.setClip(sx, sy, sw, sh, false, sharp);
        m_displayList.push_back(clip);
    }
    // fit: stretch (default) fills the box; contain/cover letterbox by
    // the texture aspect (needs the registry size; stretch otherwise).
    float dx = sx, dy = sy, dw = sw, dh = sh;
    int tw = 0, th = 0;
    if ((m_fit == "contain" || m_fit == "cover") &&
        app::viewport::textureSize(m_handle, tw, th) && tw > 0 && th > 0)
    {
        float boxA = sw / sh;
        float texA = (float)tw / (float)th;
        float scale = (m_fit == "contain")
                          ? std::min(sw / (float)tw, sh / (float)th)
                          : std::max(sw / (float)tw, sh / (float)th);
        dw = (float)tw * scale;
        dh = (float)th * scale;
        dx = sx + (sw - dw) * 0.5f;
        dy = sy + (sh - dh) * 0.5f;
        (void)boxA;
        (void)texA;
    }
    DrawOp op;
    op.type = DrawOp::TextureQuad;
    op.x = dx;
    op.y = dy;
    op.w = dw;
    op.h = dh;
    op.texId = tex;
    op.r = op.g = op.b = op.a = 1.0f;
    for (int i = 0; i < 6; i++)
        op.data[i] = 0.0f;
    op.br = op.bg = op.bb = op.ba = 0.0f;
    for (int i = 0; i < 4; i++)
        op.radii[i] = 0.0f;
    m_displayList.push_back(op);
    {
        DrawOp endClip;
        endClip.setEndClip(false);
        m_displayList.push_back(endClip);
    }
}

void ViewportNode::draw(Renderer &r)
{
    // Legacy single-threaded present path (flash/forge flat walks use
    // recordDisplayList + frame ops instead). Record then execute.
    recordDisplayList(r);
#ifdef MORPH_FEATURE_TRANSFORM
    auto sc = [&](float v) { return m_hasLayoutTransition ? v : std::round(v); };
    bool pushedSelf = pushSelfTransform(r, sc(x), sc(y));
#endif
    for (auto &op : m_displayList)
    {
        switch (op.type)
        {
            case DrawOp::Rect:
                r.drawRect(op.x, op.y, op.w, op.h, (float *)&op.r);
                break;
            case DrawOp::RoundedRect:
                r.drawRoundedRect(op.x, op.y, op.w, op.h, op.radii, (float *)&op.r);
                break;
            case DrawOp::TextureQuad:
            case DrawOp::TextureBordered:
                r.drawTexture(op.texId, op.x, op.y, op.w, op.h, (float *)&op.r);
                break;
            case DrawOp::BeginClip:
                r.beginClip(op.x, op.y, op.w, op.h);
                break;
            case DrawOp::EndClip:
                r.endClip();
                break;
            case DrawOp::BeginRoundedClip:
                r.beginRoundedClip(op.x, op.y, op.w, op.h, op.radii);
                break;
            case DrawOp::EndRoundedClip:
                r.endRoundedClip();
                break;
            default:
                break;
        }
    }
    for (auto *c : paintOrder())
        c->draw(r);
#ifdef MORPH_FEATURE_TRANSFORM
    if (pushedSelf)
        r.popTransform();
#endif
}

bool ViewportNode::onEvent(MorphEvent &e)
{
    m_windowMouseX = e.x;
    m_windowMouseY = e.y;
    m_mouseLocalX = e.x - x;
    m_mouseLocalY = e.y - y;
    m_haveMouse = true;

    if (!m_driver)
        return MorphNode::onEvent(e); // texture form: normal node events

    ViewportContext ctx = makeContext(nullptr, nullptr, 0.0f);
    switch (e.type)
    {
        case EventType::MouseDown:
            ctx.mouseX = m_mouseLocalX;
            ctx.mouseY = m_mouseLocalY;
            m_driver->onMouseDown(e.button, ctx);
            // Implicit capture: moves + release keep arriving here even
            // outside the rect (existing s_mouseCapture machinery).
            if (e.x >= x && e.x <= x + w && e.y >= y && e.y <= y + h)
                s_mouseCapture = this;
            break;
        case EventType::MouseMove:
            m_driver->onMouseMove(m_mouseLocalX, m_mouseLocalY, ctx);
            break;
        case EventType::MouseUp:
            m_driver->onMouseUp(e.button, ctx);
            break;
        case EventType::Scroll:
            m_driver->onScroll(e.scroll, ctx);
            break;
        case EventType::KeyDown:
            m_driver->onKeyDown(e.key, ctx);
            break;
        case EventType::KeyUp:
            m_driver->onKeyUp(e.key, ctx);
            break;
        default:
            break;
    }
    // Driver may have mutated scene state through the hook: schedule a
    // re-record next commit regardless of swallow state.
    markDirty(PaintDirty);
    if (ctx.handled)
        return true; // swallow: JSX prop skipped for this event
    return MorphNode::onEvent(e);
}

void ViewportNode::onHover(bool state)
{
    MorphNode::onHover(state);
    if (m_driver)
    {
        ViewportContext ctx = makeContext(nullptr, nullptr, 0.0f);
        if (state)
            m_driver->onMouseEnter(ctx);
        else
            m_driver->onMouseLeave(ctx);
    }
}

void ViewportNode::update(float dt)
{
    if (m_driver && m_wantTick)
    {
        ViewportContext ctx = makeContext(nullptr, nullptr, dt);
        m_wantTick = false;
        m_driver->onUpdate(dt, ctx);
        // onUpdate may have called ctx.requestRedraw() (re-arms the tick
        // latch) or mutated state directly — either way, re-record.
        markDirty(PaintDirty);
    }
    MorphNode::update(dt);
}
