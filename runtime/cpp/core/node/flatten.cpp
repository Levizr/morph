#include "../node.h"
#include "../renderer.h"
#include <cstdio>
#include <cstring>
#include <chrono>

void MorphNode::recordDisplayList(Renderer& r) {
}

void MorphNode::executeDisplayList(Renderer& r) {
    draw(r);
}

int MorphNode::flattenExtra(RenderFrame& frame, FlatRenderNode& fn) {
    (void)frame; (void)fn;
    return 0;
}

static bool mat4IsPureTranslation(const float m[16])
{
    return m[0] == 1.0f && m[5] == 1.0f && m[10] == 1.0f && m[15] == 1.0f && m[1] == 0.0f
           && m[2] == 0.0f && m[3] == 0.0f && m[4] == 0.0f && m[6] == 0.0f && m[7] == 0.0f
           && m[8] == 0.0f && m[9] == 0.0f && m[11] == 0.0f && m[14] == 0.0f;
}

bool MorphNode::subtreeMayMove() const {
    if (m_mayMoveCacheVer == m_paintVersion)
        return m_mayMoveCacheVal;
    bool r = false;
    if (m_isTransitioning || m_hasLayoutTransition)
        r = true;
    if (!r)
    {
        for (const auto& a : m_animations)
            if (a.running && !a.finished)
            {
                r = true;
                break;
            }
    }
    if (!r)
    {
        for (auto* c : children)
            if (c->subtreeMayMove())
            {
                r = true;
                break;
            }
    }
    m_mayMoveCacheVer = m_paintVersion;
    m_mayMoveCacheVal = r;
    return r;
}

// Frame timestamp sampled once per flatten() (compositor anims read
// it): a steady_clock call per node per frame made flatten O(tree)
// in syscalls on huge trees, which is exactly the wrong scaling.
static double s_flattenNowSec = 0.0;

int MorphNode::flatten(RenderFrame& frame, int parentId, float scrollOffset, float scrollOffsetX) {
    s_flattenNowSec =
        std::chrono::duration<double>(std::chrono::steady_clock::now().time_since_epoch())
            .count();
    float identity[16];
#ifdef MORPH_FEATURE_TRANSFORM
    morph::mat4Identity(identity);
#endif
    return flattenImpl(frame, parentId, scrollOffset, identity, 1.0f, scrollOffsetX);
}

int MorphNode::flattenImpl(RenderFrame& frame, int parentId, float scrollOffset,
                           const float* parentAcc, float parentOpacity, float scrollOffsetX) {
#ifdef MORPH_FEATURE_TRANSFORM
    // Final safety net: layout normally resolves percentage transforms, but
    // a parent can stretch a flex/grid item after its own layout pass.
    morph::resolveCssTransform(style, w, h);
    // Accumulated model transform of this node, matching the renderer's push
    // order in renderNode():
    //   A(node) = A(parent) × T(rel) × M(node)
    // where T(rel) = T(x - parent.x, y - parent.y) and the ancestor scroll
    // translate is already baked into parentAcc (see passAcc below). The
    // screen-space AABB of A(node) × (0,0,w,h) is the exact cull box.
    float acc[16];
    bool hasOwnTransform = style.transformSet;
    bool parentIsIdentity = morph::mat4IsIdentity(parentAcc);
    {
        float parentX = 0.0f, parentY = 0.0f;
        if (parentId >= 0 && parentId < (int)frame.nodes.size())
        {
            parentX = frame.nodes[parentId].x;
            parentY = frame.nodes[parentId].y;
        }
        float relX = x - parentX;
        float relY = y - parentY;
        // Fast paths (bit-exact): most nodes have no own transform and
        // an identity/pure-translation accumulated parent, where the
        // full multiply chain collapses to a translation copy/add.
        if (!hasOwnTransform && parentIsIdentity)
        {
            morph::mat4Identity(acc);
            acc[12] = relX;
            acc[13] = relY;
            goto accDone;
        }
        if (!hasOwnTransform && mat4IsPureTranslation(parentAcc))
        {
            memcpy(acc, parentAcc, sizeof(acc));
            acc[12] += relX;
            acc[13] += relY;
            goto accDone;
        }
        {
        float rel[16], own[16], tmp[16];
        morph::mat4Identity(rel);
        rel[12] = relX;
        rel[13] = relY;
        morph::mat4Multiply(acc, parentAcc, rel);
        // A(node) = A(parent) × T(rel) × T(origin) × M(node) × T(-origin):
        // the transform-origin is baked around the node's own matrix, so the
        // box rotates about originX/originY of its own size (browser default:
        // center).  An identity node stays exactly at its layout position.
        if (hasOwnTransform)
        {
            float ox = style.originX * w, oy = style.originY * h;
            float t0[16], t1[16], t2[16];
            morph::mat4Identity(t0);
            t0[12] = ox; t0[13] = oy;
            morph::mat4Identity(t1);
            t1[12] = -ox; t1[13] = -oy;
            morph::mat4Multiply(t2, acc, t0);      // A×T(rel)×T(o)
            morph::mat4Multiply(t0, t2, style.matrix);  // ×M
            morph::mat4Multiply(tmp, t0, t1);      // ×T(-o)
        }
        else
        {
            morph::mat4Identity(own);
            morph::mat4Multiply(tmp, acc, own);
        }
        memcpy(acc, tmp, sizeof(float) * 16);
        }
    }
accDone:;
    bool hasTransform = hasOwnTransform || !parentIsIdentity;

    // Accumulated transform passed to children: A(child) = A(node) ×
    // S(node) × T(rel_child) × M(child) — the node's own scroll translate
    // composes between the node and its children, exactly like the
    // renderer's pushScrollOffset(-scrollX, -scrollY) under the model path.
    float passAcc[16];
    {
        float nodeScroll = (scrollYEnabled && contentH > h) ? scrollY : 0.0f;
        float nodeScrollX = (scrollXEnabled && contentW > w) ? scrollX : 0.0f;
        if (nodeScroll == 0.0f && nodeScrollX == 0.0f)
        {
            // Identity scroll: multiply-by-identity is a copy.
            memcpy(passAcc, acc, sizeof(passAcc));
        }
        else
        {
            float s[16];
            morph::mat4Identity(s);
            s[12] = -nodeScrollX;
            s[13] = -nodeScroll;
            morph::mat4Multiply(passAcc, acc, s);
        }
    }
#else
    (void)parentAcc;
    float acc[16] = {0};
    const float* passAcc = parentAcc;
    bool hasTransform = false;
#endif

    // Off-screen culling: skip anything whose box is fully outside the scene
    // viewport. Node coords are absolute root-space but do NOT include scroll:
    // a scrolling ancestor shifts the whole subtree at draw time via
    // pushScrollOffset(-scrollX, -scrollY). So the effective screen position
    // is (x - scrollOffsetX, y - scrollOffset), where the offsets accumulate
    // the scroll of every scrolling ancestor on the path (set per-child
    // below).  When a transform is involved, the test uses the screen-space
    // AABB of the transformed corners instead.
    float sx = x - scrollOffsetX;
    float sy = y - scrollOffset;
    bool offscreen = frame.viewW > 0.0f && frame.viewH > 0.0f &&
                     (sx + w <= 0.0f || sx >= frame.viewW ||
                      sy + h <= 0.0f || sy >= frame.viewH);
#ifdef MORPH_FEATURE_TRANSFORM
    float cullX = 0, cullY = 0, cullW = 0, cullH = 0;
    if (hasTransform) {
        float minX = 1e30f, minY = 1e30f, maxX = -1e30f, maxY = -1e30f;
        bool ok = true;
        const float corners[4][2] = {{0, 0}, {w, 0}, {0, h}, {w, h}};
        for (int i = 0; i < 4 && ok; i++) {
            float ox, oy, oz;
            if (!morph::mat4TransformPoint(acc, corners[i][0], corners[i][1],
                                           0.0f, ox, oy, oz))
                ok = false;
            else {
                if (ox < minX) minX = ox;
                if (oy < minY) minY = oy;
                if (ox > maxX) maxX = ox;
                if (oy > maxY) maxY = oy;
            }
        }
        if (ok) {
            cullX = minX; cullY = minY;
            cullW = maxX - minX; cullH = maxY - minY;
            offscreen = frame.viewW > 0.0f && frame.viewH > 0.0f &&
                        (maxX <= 0.0f || minX >= frame.viewW ||
                         maxY <= 0.0f || minY >= frame.viewH);
        }
    }
#endif
    if (offscreen)
    {
        bool clips = CSS::clipsOverflow(style.overflowX) || CSS::clipsOverflow(style.overflowY) ||
                     !style.borderRadius.isZero() ||
                     style.borderTopLeftRadius.isSet() || style.borderTopRightRadius.isSet() ||
                     style.borderBottomRightRadius.isSet() || style.borderBottomLeftRadius.isSet();
        // Clipping nodes fully contain their descendants. If nothing in the
        // subtree can move (running animation/transition), it can never
        // become visible — drop the whole subtree. Non-clipping nodes still
        // emit an empty shell below so overflowed descendants keep their
        // parent structure (and their own cull test).
        if (clips && !subtreeMayMove())
        {
            frame.culledCount++;
            return -1;
        }
    }

    int idx = (int)frame.nodes.size();
    static const bool s_geomDebug = getenv("MORPH_GEOM_DEBUG") != nullptr;
    if (s_geomDebug) {
        fprintf(stderr, "[geom] type=%d x=%.1f y=%.1f w=%.1f h=%.1f offscreen=%d kids=%zu paintDirty=%d dlSize=%zu\n",
                (int)type, x, y, w, h, (int)offscreen, children.size(),
                (int)isDirty(PaintDirty), m_displayList.size());
    }
    FlatRenderNode fn;
    fn.id = idx;
    fn.parentId = parentId;
    fn.x = x; fn.y = y; fn.w = w; fn.h = h;
    fn.isTransitioning = m_isTransitioning;
    fn.hasLayoutTransition = m_hasLayoutTransition;

    memcpy(fn.bgColor, style.bgColor, sizeof(float)*4);
    memcpy(fn.color, style.color, sizeof(float)*4);
    // Radii/borders resolve here (flatten runs post-layout): `%` radii
    // against the own box width, font units against the computed font.
    // Cached per node (see node.h m_flatCache*): a hit means every
    // input the resolves depend on is unchanged since the last flatten.
    float effFont = resolvedFontSize(nullptr);
    float rootFont = rootFontSize();
    bool flatHit = m_flatCacheValid && w == m_flatCacheW && h == m_flatCacheH
        && m_layoutVersion == m_flatCacheLayVer && m_paintVersion == m_flatCachePaintVer
        && effFont == m_flatCacheFont && rootFont == m_flatCacheRootFont
#ifdef MORPH_FEATURE_POSITION
        && m_winW == m_flatCacheWinW && m_winH == m_flatCacheWinH;
#else
        ;
#endif
    UnitEnv flatEnv;
    if (!flatHit)
        flatEnv = unitEnv(w, nullptr);
    if (flatHit)
    {
        memcpy(fn.cornerRadii, m_flatRadii, sizeof(fn.cornerRadii));
        fn.borderRadius = m_flatBorderRadius;
        memcpy(fn.borderWidths, m_flatBorderWidths, sizeof(fn.borderWidths));
    }
    else
    {
        resolveBorderRadii(style, flatEnv, false, fn.cornerRadii);
        fn.borderRadius = resolveUnits(style.borderRadius, flatEnv);
    }
    UnitEnv bwEnv = flatEnv;
    bwEnv.pctBase = 0.0f;
    fn.borderWidth = 0.0f;
    fn.borderColor[0] = fn.borderColor[1] = fn.borderColor[2] = 0.0f; fn.borderColor[3] = 1.0f;
    fn.borderStyle = CSS::BorderStyle::None;
#ifdef MORPH_FEATURE_BORDER
    fn.borderWidth = flatHit ? m_flatBorderWidth : resolveUnits(style.borderWidth, bwEnv);
    if (!flatHit)
    {
        float sideWidths[4];
        const float* sideColors[4];
        float sideModes[4];
        resolveBorderSides(style, bwEnv, sideWidths, sideColors, sideModes);
        memcpy(fn.borderWidths, sideWidths, sizeof(fn.borderWidths));
    }
    memcpy(fn.borderColor, style.borderColor, sizeof(float)*4);
    fn.borderStyle = style.borderStyle;
#endif
#ifdef MORPH_FEATURE_GRADIENT
    fn.grad = style.bgGradient;
#ifdef MORPH_FEATURE_BORDER
    if (style.borderImageEnabled && style.borderImageIsGradient &&
        style.borderGradientSet)
    {
        fn.borderGrad = style.borderGradient;
    }
#endif
#endif
#ifdef MORPH_FEATURE_SHADOW
    if (flatHit)
    {
        fn.boxShadowSet = m_flatShadowSet;
        fn.boxShadowCount = m_flatShadowCount;
        memcpy(fn.boxShadows, m_flatShadows,
               sizeof(BoxShadow) * (size_t)m_flatShadowCount);
    }
    else
    {
        fn.boxShadowSet = style.boxShadowSet;
        fn.boxShadowCount = morph::resolveBoxShadows(style, flatEnv, fn.boxShadows);
    }
#endif
    if (!flatHit)
    {
        memcpy(m_flatRadii, fn.cornerRadii, sizeof(m_flatRadii));
        m_flatBorderRadius = fn.borderRadius;
        m_flatBorderWidth = fn.borderWidth;
        memcpy(m_flatBorderWidths, fn.borderWidths, sizeof(m_flatBorderWidths));
#ifdef MORPH_FEATURE_SHADOW
        m_flatShadowSet = fn.boxShadowSet;
        m_flatShadowCount = fn.boxShadowCount;
        memcpy(m_flatShadows, fn.boxShadows,
               sizeof(BoxShadow) * (size_t)fn.boxShadowCount);
#endif
        m_flatCacheW = w;
        m_flatCacheH = h;
        m_flatCacheFont = effFont;
        m_flatCacheRootFont = rootFont;
#ifdef MORPH_FEATURE_POSITION
        m_flatCacheWinW = m_winW;
        m_flatCacheWinH = m_winH;
#endif
        m_flatCacheLayVer = m_layoutVersion;
        m_flatCachePaintVer = m_paintVersion;
        m_flatCacheValid = true;
    }

    // ── Opacity: multiply every paint color by the accumulated opacity ──
    // (this node's opacity × each ancestor's). This is the lightweight
    // approximation of CSS group opacity: colors are pre-multiplied per node
    // instead of compositing the subtree into an offscreen surface.
#ifdef MORPH_FEATURE_OPACITY
    float opac = parentOpacity * style.opacity;
    if (opac < 0.0f) opac = 0.0f;
    if (opac > 1.0f) opac = 1.0f;
#else
    float opac = parentOpacity;
#endif
    fn.opacity = opac;
    if (opac < 1.0f)
    {
        fn.bgColor[3] *= opac;
        fn.color[3] *= opac;
        fn.borderColor[3] *= opac;
#ifdef MORPH_FEATURE_GRADIENT
        for (int i = 0; i < fn.grad.stopCount; i++)
        {
            fn.grad.stops[i].color[3] *= opac;
        }
        for (int i = 0; i < fn.borderGrad.stopCount; i++)
        {
            fn.borderGrad.stops[i].color[3] *= opac;
        }
#endif
#ifdef MORPH_FEATURE_SHADOW
        for (int i = 0; i < fn.boxShadowCount; i++)
        {
            fn.boxShadows[i].color[3] *= opac;
        }
#endif
    }

    fn.overflowX = style.overflowX;
    fn.overflowY = style.overflowY;
    fn.boxSizing = style.boxSizing;
    fn.display = style.display;
    fn.position = style.position;
    fn.hasFixedSubtree = style.position == CSS::Position::Fixed;

    fn.fontSize = resolvedFontSize(nullptr);
    fn.textAlign = style.textAlign;
    fn.fontWeight = style.fontWeight;

    fn.scrollX = scrollX;
    fn.scrollY = scrollY;
    fn.contentW = contentW;
    fn.contentH = contentH;
    fn.scrollXEnabled = scrollXEnabled;
    fn.scrollYEnabled = scrollYEnabled;
    fn.scrollbarWidth = 8.0f;
    { float c[4] = {0.85f,0.85f,0.85f,0.0f}; memcpy(fn.scrollbarTrackColor, c, sizeof(float)*4); }
    { float c[4] = {0.5f,0.5f,0.5f,0.6f}; memcpy(fn.scrollbarThumbColor, c, sizeof(float)*4); }
    fn.scrollbarBorderRadius = 4.0f;
#ifdef MORPH_FEATURE_SCROLL
    fn.scrollbarWidth = style.scrollbarWidth;
    memcpy(fn.scrollbarTrackColor, style.scrollbarTrackColor, sizeof(float)*4);
    memcpy(fn.scrollbarThumbColor, style.scrollbarThumbColor, sizeof(float)*4);
    fn.scrollbarBorderRadius = style.scrollbarBorderRadius;
#endif
    if (opac < 1.0f)
    {
        fn.scrollbarTrackColor[3] *= opac;
        fn.scrollbarThumbColor[3] *= opac;
    }

#ifdef MORPH_FEATURE_TRANSFORM
    fn.transformSet = hasOwnTransform;
    if (hasOwnTransform)
        memcpy(fn.matrix, style.matrix, sizeof(float) * 16);
    fn.originX = style.originX;
    fn.originY = style.originY;
    fn.cullX = cullX; fn.cullY = cullY;
    fn.cullW = cullW; fn.cullH = cullH;
#endif

    int dlStart = (int)frame.drawOps.size();
    if (offscreen)
    {
        // Shell node: keep the tree structure but skip the draw payload.
        frame.culledCount++;
    }
    else
    {
        frame.drawOps.insert(frame.drawOps.end(), m_displayList.begin(), m_displayList.end());
        // Pre-multiply the accumulated opacity into this node's own paint
        // colors. Children append their ops AFTER these indices, so mutating
        // by index is safe even if the vector reallocates during recursion.
        if (opac < 1.0f)
        {
            for (int i = dlStart; i < dlStart + (int)m_displayList.size(); i++)
            {
                DrawOp& op = frame.drawOps[i];
                switch (op.type)
                {
                case DrawOp::Rect:
                case DrawOp::RoundedRect:
                    op.a *= opac;
                    break;
                case DrawOp::BorderedRect:
                case DrawOp::BorderedRoundedRect:
                    op.a *= opac;   // fill
                    op.ba *= opac;  // border
                    break;
                case DrawOp::BorderRing:
                    op.ba *= opac;
                    break;
                case DrawOp::TextureQuad:
                case DrawOp::TextureBordered:
                    // Image tint alpha (recorded as 1,1,1,1; multiplied by the
                    // shader as texel * tint).
                    op.a *= opac;
                    break;
                default:
                    break;
                }
            }
        }
    }
    fn.dlOffset = dlStart;
    fn.dlCount = (int)frame.drawOps.size() - dlStart;

    fn.textOpOffset = (int)frame.textOps.size();
    if (!offscreen)
        fn.textOpCount = flattenExtra(frame, fn);

    double nowSec = s_flattenNowSec;
    for (auto& a : m_animations) {
        if (!a.running || a.finished) continue;
        CompositorAnimProperty cap;
        switch (a.property) {
            case AnimProperty::X: cap = CompositorAnimProperty::X; break;
            case AnimProperty::Y: cap = CompositorAnimProperty::Y; break;
            case AnimProperty::BgColorR: cap = CompositorAnimProperty::BgColorR; break;
            case AnimProperty::BgColorG: cap = CompositorAnimProperty::BgColorG; break;
            case AnimProperty::BgColorB: cap = CompositorAnimProperty::BgColorB; break;
            case AnimProperty::BgColorA: cap = CompositorAnimProperty::BgColorA; break;
            case AnimProperty::ColorR: cap = CompositorAnimProperty::ColorR; break;
            case AnimProperty::ColorG: cap = CompositorAnimProperty::ColorG; break;
            case AnimProperty::ColorB: cap = CompositorAnimProperty::ColorB; break;
            case AnimProperty::ColorA: cap = CompositorAnimProperty::ColorA; break;
            case AnimProperty::BorderRadius: cap = CompositorAnimProperty::BorderRadius; break;
            default: continue;
        }
        double startTime = nowSec - (double)a.elapsed;
        frame.animations.push_back({idx, cap, a.from, a.to,
                                    startTime, a.duration, (uint8_t)a.easing, true});
    }

    frame.nodes.push_back(fn);

    // Accumulate this node's scroll for descendants: matches the renderer's
    // pushScrollOffset, which offsets only when the content overflows
    // (scrollXEnabled && contentW > w, scrollYEnabled && contentH > h).
    float childScroll = scrollOffset +
                        (scrollYEnabled && contentH > h ? scrollY : 0.0f);
    float childScrollX = scrollOffsetX +
                         (scrollXEnabled && contentW > w ? scrollX : 0.0f);

    bool subtreeFits = true;
    for (auto* child : paintOrder()) {
        float cs = childScroll;
        float csx = childScrollX;
        const float* childAcc = passAcc;
        bool exemptChild = false;
#ifdef MORPH_FEATURE_POSITION
        // Viewport-locked fixed subtrees skip every ancestor scroll above
        // them (unless a transformed ancestor reframes them — then they
        // keep scrolling with its content, like today). Both the scalar
        // cull coordinates and the matrix path (which bakes this level's
        // scroll translate into passAcc) shed this level's contribution.
        exemptChild = child->m_subtreeHasFixed && !child->hasTransformedAncestor();
        if (exemptChild) {
            cs -= (scrollYEnabled && contentH > h ? scrollY : 0.0f);
            csx -= (scrollXEnabled && contentW > w ? scrollX : 0.0f);
        }
#endif
#ifdef MORPH_FEATURE_TRANSFORM
        float childAccBuf[16];
        if (exemptChild) {
            float inv[16];
            morph::mat4Identity(inv);
            inv[12] = (scrollXEnabled && contentW > w ? scrollX : 0.0f);
            inv[13] = (scrollYEnabled && contentH > h ? scrollY : 0.0f);
            morph::mat4Multiply(childAccBuf, passAcc, inv);
            childAcc = childAccBuf;
        }
#endif
        int childIdx = child->flattenImpl(frame, idx, cs, childAcc, opac, csx);
        if (childIdx >= 0) {
            frame.nodes[idx].children.push_back(childIdx);
            if (frame.nodes[childIdx].hasFixedSubtree)
                frame.nodes[idx].hasFixedSubtree = true;
            // Bottom-up fits: child box inside this box and child's
            // own subtree inside the child box implies the whole
            // subtree inside this box (raw root-space boxes, matching
            // renderNode's subtreeFitsBox semantics).
            const auto& cf = frame.nodes[childIdx];
            if (cf.x < x || cf.y < y || cf.x + cf.w > x + w ||
                cf.y + cf.h > y + h || !cf.subtreeFits)
                subtreeFits = false;
        }
    }
    frame.nodes[idx].subtreeFits = subtreeFits;

    return idx;
}
