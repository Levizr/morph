#include "../node.h"
#include "../renderer.h"
#ifdef MORPH_FEATURE_REF
#include "../node_handle.h"
#endif
#include <cmath>
#include <cstring>
#include <chrono>

#ifdef MORPH_FEATURE_REF
namespace morph
{
void releaseNodeHandle(MorphNode* node) { NodeHandle::releaseNode(node); }
} // namespace morph
#endif

MorphNode* MorphNode::s_lastHoveredNode = nullptr;
MorphNode* MorphNode::s_focusedNode = nullptr;
MorphNode* MorphNode::s_mouseCapture = nullptr;
MorphNode* MorphNode::s_activePressNode = nullptr;
MorphNode* MorphNode::s_lastClickNode = nullptr;

// ── Font-relative unit support ─────────────────────────────────────
// Element font for `em/ex/ch`: the parent's computed size (16 at the
// root). Chains resolve on demand so pre-layout readers (intrinsic
// sizing, paint before first layout) agree with layout.
float MorphNode::parentFontSize() const {
    if (!parent) return 16.0f;
    if (parent->m_computedFontSize >= 0.0f) return parent->m_computedFontSize;
    return parent->computeFontSize(nullptr);
}

// Root font for `rem`: the outermost node's computed size (html/body
// `font-size` sets it); 16 until the root itself resolves.
float MorphNode::rootFontSize() const {
    const MorphNode* top = this;
    while (top->parent) top = top->parent;
    if (top != this && top->m_computedFontSize >= 0.0f) return top->m_computedFontSize;
    return 16.0f;
}

float MorphNode::computeFontSize(Renderer* r) const {
    float parentF = parentFontSize();
    // Unspecified font inherits the parent's computed size (the codegen
    // bakes this in for static trees; dynamic/hand-built trees need it
    // at resolve time). Mirrors the old _effFontSize rule exactly.
    if (style.fontSize == pxLen(16.0f) && parentF != 16.0f) {
        m_computedFontSize = parentF;
        return parentF;
    }
    UnitEnv e;
    e.pctBase = parentF; // `%` font-size resolves against the parent font
    e.fontSize = parentF;
    e.rootFont = rootFontSize();
#ifdef MORPH_FEATURE_POSITION
    e.vw = m_winW;
    e.vh = m_winH;
#endif
    if (r && parentF > 0.0f) {
        e.chW = r->measureTextWidth("0", parentF, resolvedFontWeight());
        e.exW = r->measureTextWidth("x", parentF, resolvedFontWeight());
    }
    m_computedFontSize = resolveUnits(style.fontSize, e);
    return m_computedFontSize;
}

UnitEnv MorphNode::unitEnv(float pctBase, Renderer* r) const {
    if (m_computedFontSize < 0.0f) computeFontSize(r);
    UnitEnv e;
    e.pctBase = pctBase;
    e.fontSize = m_computedFontSize < 0.0f ? 16.0f : m_computedFontSize;
    e.rootFont = rootFontSize();
#ifdef MORPH_FEATURE_POSITION
    e.vw = m_winW;
    e.vh = m_winH;
#endif
    if (r && e.fontSize > 0.0f) {
        e.chW = r->measureTextWidth("0", e.fontSize, resolvedFontWeight());
        e.exW = r->measureTextWidth("x", e.fontSize, resolvedFontWeight());
    }
    return e;
}

#ifdef MORPH_FEATURE_BORDER
float MorphNode::resolvedBorderWidth() const {
    return resolveUnits(style.borderWidth, unitEnv(0.0f, nullptr));
}
#endif

void MorphNode::resolvedRadii(float out[4], bool snap) const {
    resolveBorderRadii(style, unitEnv(w, nullptr), snap, out);
}

void MorphNode::resolvedControlRadii(float out[4], bool snap) const {
    resolveControlRadii(style, unitEnv(w, nullptr), snap, out);
}

long long g_morphLayoutCalls = 0;
long long g_morphMeasureHits = 0;
long long g_morphMeasureMisses = 0;
long long g_morphMissVersion = 0;
long long g_morphMissFont = 0;
long long g_morphMissConstraint = 0;
long long g_morphSkipHits = 0;
long long g_morphSkipFailNoStamp = 0;
long long g_morphSkipFailGeom = 0;
long long g_morphSkipFailPin = 0;
long long g_morphSkipFailSig = 0;

void MorphNode::bumpPaintVersionChain() {
    for (MorphNode* p = this; p; p = p->parent)
        p->m_paintVersion++;
}

void MorphNode::bumpGeomVersionChain() {
    for (MorphNode* p = this; p; p = p->parent)
        p->m_geomVersion++;
}

void MorphNode::noteSizeChangedSince(const SizeSnapshot& s) {
    if (w != s.w || h != s.h || contentW != s.cw || contentH != s.ch)
        m_sizeVersion++;
}

void MorphNode::adjustSubtreeSize(int delta) {
    for (MorphNode* p = this; p; p = p->parent)
        p->m_subtreeSize += delta;
}

void MorphNode::markDirty(DirtyFlag f) {
    if (f == Clean) return;
    m_dirtyFlags |= f;
    // Committer-walk pruning: paint/scroll/style dirtiness in this
    // subtree must be visible O(1) at every ancestor (see node.h).
    if (f == PaintDirty || f == ScrollDirty || f == StyleDirty)
        bumpPaintVersionChain();
    if (f != PaintDirty) {
        // Intrinsic sizes on this chain are stale from here on.
        m_cachedContentW = -1.0f;
        for (MorphNode* p = parent; p; p = p->parent)
            p->m_cachedContentW = -1.0f;
    }
    if (f == LayoutDirty || f == StyleDirty) {
        // Measure-cache invalidation: bump this subtree's version and
        // every ancestor's (their measured sizes may depend on us).
        m_layoutVersion++;
        for (MorphNode* p = parent; p; p = p->parent)
            p->m_layoutVersion++;
    }
    // Layout/subtree dirtiness genuinely affects ancestors (flex sizing,
    // auto-height, margin collapse), so propagate a SubtreeDirty marker up.
    // PaintDirty does NOT propagate: display lists are recorded in absolute
    // coordinates and a node's own ops never depend on its descendants, so a
    // child repaint must not force every ancestor to re-record its display list.
    if ((f == LayoutDirty || f == SubtreeDirty) && parent) {
#ifdef MORPH_FEATURE_ZINDEX
        // A child that flips display:none → visible (a conditional branch, a
        // route mount, a modal) must re-enter its parent's cached paint order;
        // otherwise the parent keeps painting the snapshot taken while the
        // child was hidden and the new subtree never appears.
        parent->invalidatePaintOrder();
#endif
        if (!parent->isDirty(SubtreeDirty)) {
            parent->markDirty(SubtreeDirty);
        }
    }
}

void MorphNode::layoutIfNeeded(float px, float py, float parentW, float parentH,
                                Renderer* r, DirtyStats* stats, bool force) {
    // Pins as presented at entry (parent loop sets them just before
    // recursing). The engine-skip stamp records THESE, not the
    // exit-time values: gathers reset pins to -1 during layout and
    // placement only restores them on grow/shrink, so exit-time pins
    // are not comparable across frames.
    const float entryPinW = m_flexUsedWidth;
    const float entryPinH = m_flexUsedHeight;
    bool selfDirty = isDirty(LayoutDirty) || isDirty(StyleDirty);
    bool subtreeDirty = isDirty(SubtreeDirty);
    bool needsLayout = selfDirty || subtreeDirty || force;

    // Clean-subtree prune: no layout/style mark in this subtree since
    // the last walk (m_layoutVersion bumps propagate up from every
    // marked descendant), the caller is not forcing, and this node
    // needs no layout itself — nothing below can require work. The
    // walk is top-down, so a dirty ancestor has already laid this
    // subtree out (clearing its flags) before we are reached; without
    // the prune every commit visited every node in the tree.
    if (!force && !needsLayout && m_layoutVersion == m_seenLayoutVersion) {
        if (stats) stats->skippedCount++;
        return;
    }

    if (!needsLayout && stats) stats->skippedCount++;

    auto runChildren = [&]() {
        for (auto* c : children) {
        // layout() re-applies the child's own margins to px/py, so pass the
        // parent-assigned PRE-margin position and a margin-inclusive parent
        // width; otherwise re-layout double-applies the margins (frame 1).
        // Relative offsets double-apply the same way, so back out the
        // stored offset and pass the flow slot instead.
        //
        // Only propagate force when this node did NOT just lay out its
        // subtree itself: layout() lays out every child directly, clearing
        // their flags. Forcing them to re-run would redundantly recompute —
        // and a child's own layout() resets auto sizes (h = 0 with no
        // explicit height), wiping parent-assigned flex grow/stretch sizes
        // that the re-layout cannot reconstruct (own height ignores the
        // passed parentH). Children that are genuinely dirty still run via
        // their own flags.
        bool propagateForce = (force || subtreeDirty) && !needsLayout;
        // Margins resolve through the child's own environment (`%` against
        // the width passed down, like layout's own base).
        UnitEnv cEnv = c->unitEnv(parentW, r);
        float cml = resolveUnits(c->style.margin[3], cEnv);
        float cmt = resolveUnits(c->style.margin[0], cEnv);
        float cpx = c->x - cml;
        float cpy = c->y - cmt;
#ifdef MORPH_FEATURE_POSITION
        if (c->style.position == CSS::Position::Relative) {
            cpx -= c->m_relOffX;
            cpy -= c->m_relOffY;
        }
#endif
        float cw, ch = c->h > 0 ? c->h : (parentH - c->y + py);
        bool inFlow = true;
#ifdef MORPH_FEATURE_POSITION
        inFlow = c->style.position != CSS::Position::Absolute
              && c->style.position != CSS::Position::Fixed;
#endif
        // A layout-transparent wrapper has no box; its children's containing
        // block is the nearest real ancestor's content box.
        MorphNode* cbNode = isLayoutTransparent() ? parent : this;
        while (cbNode && cbNode->isLayoutTransparent()) cbNode = cbNode->parent;
        if (cbNode && cbNode->style.display == CSS::Display::Flex && inFlow) {
            // A flex item's containing block is the container's content box,
            // not the item's own flex-resolved size. Passing the item width
            // back made `max-width: 78%` resolve against itself and shrink
            // once per layout pass. Pin the used flex size instead so a
            // genuine re-layout keeps the size flex assigned.
            UnitEnv cbEnv = cbNode->unitEnv(cbNode->w, r);
            float cpl = resolveUnits(cbNode->style.padding[3], cbEnv);
            float cpr = resolveUnits(cbNode->style.padding[1], cbEnv);
#ifdef MORPH_FEATURE_BORDER
            float cbl = getBorderWidth(cbNode->style, 3, cbEnv);
            float cbr = getBorderWidth(cbNode->style, 1, cbEnv);
#else
            float cbl = 0.0f, cbr = 0.0f;
#endif
            cw = cbNode->w - cpl - cpr - cbl - cbr;
            if (cw < 0.0f) cw = 0.0f;
            c->m_flexUsedWidth = c->w;
#ifdef MORPH_FEATURE_FLEX
            if (cbNode->style.flexDirection == CSS::FlexDirection::Column
                || cbNode->style.flexDirection == CSS::FlexDirection::ColumnReverse) {
                c->m_flexUsedHeight = c->h;
            }
#endif
        } else if (isLayoutTransparent()) {
            cw = parentW;
        } else {
            // Containing-block content size, NOT the child's current
            // w/h: deriving constraints from c->w made transient
            // provisional widths self-perpetuating (the constraint
            // reproduced the wrong width every pass, and skip stamps
            // then matched it forever — a panel header stuck at
            // window width after a resize, its right-aligned child
            // flung off-panel and clipped away).
            UnitEnv cbEnv = cbNode->unitEnv(cbNode->w, r);
            float cpl = resolveUnits(cbNode->style.padding[3], cbEnv);
            float cpr = resolveUnits(cbNode->style.padding[1], cbEnv);
            float cpt = resolveUnits(cbNode->style.padding[0], cbEnv);
            float cpb = resolveUnits(cbNode->style.padding[2], cbEnv);
#ifdef MORPH_FEATURE_BORDER
            float cbl = getBorderWidth(cbNode->style, 3, cbEnv);
            float cbr = getBorderWidth(cbNode->style, 1, cbEnv);
            float cbt = getBorderWidth(cbNode->style, 0, cbEnv);
            float cbb = getBorderWidth(cbNode->style, 2, cbEnv);
#else
            float cbl = 0.0f, cbr = 0.0f, cbt = 0.0f, cbb = 0.0f;
#endif
            cw = cbNode->w - cpl - cpr - cbl - cbr + cml
                 + resolveUnits(c->style.margin[1], cEnv);
            if (cw < 0.0f) cw = 0.0f;
            ch = cbNode->h - cpt - cpb - cbt - cbb + cmt
                 + resolveUnits(c->style.margin[2], cEnv);
            if (ch < 0.0f) ch = 0.0f;
        }
        c->layoutIfNeeded(cpx, cpy, cw, ch, r, stats, propagateForce);
        }
    };

    // Engine-skip path: only a descendant is dirty (no self
    // layout/style mark) and constraints/pins/children-signature
    // match the last completed pass. Recurse first — the dirty
    // leaf relayouts itself; run this node's engine only if a
    // direct child's size/position changed during recursion
    // (siblings may then need re-placing). A same-size label text
    // edit thus never re-runs ancestor engines.
    bool lifSkipOk = false;
    if (!force && !selfDirty && subtreeDirty)
    {
        if (!m_lifStampValid)
            g_morphSkipFailNoStamp++;
        else if (px != m_lifPx || py != m_lifPy || parentW != m_lifPw || parentH != m_lifPh)
            g_morphSkipFailGeom++;
        else if (m_flexUsedWidth != m_lifPinW || m_flexUsedHeight != m_lifPinH)
            g_morphSkipFailPin++;
        else if (childSizeSig() != m_lifChildSizeSig)
            g_morphSkipFailSig++;
        else
            lifSkipOk = true;
    }
    if (lifSkipOk)
    {
        g_morphSkipHits++;
        uint64_t sigBefore = m_lifChildSizeSig;
        runChildren();
        if (childSizeSig() == sigBefore)
        {
            m_seenLayoutVersion = m_layoutVersion;
            clearDirty(SubtreeDirty);
            return;
        }
        // Size/position changed below: fall through to the engine.
    }

    if (needsLayout) {
        if (stats) stats->layoutCount++;
        SizeSnapshot preLayoutSize = sizeSnapshot();
        layout(px, py, parentW, parentH, r);
        noteSizeChangedSince(preLayoutSize);
        clearDirty(LayoutDirty);
        clearDirty(StyleDirty);
        // Self-dirty nodes may have changed paint inputs (content,
        // colors) without a geometry change: always re-record them.
        // Nodes laid out only because an ancestor/subtree changed are
        // decided by the geometry+color diff that runs after the pass
        // (syncPaintDirtyTree in the committers), so clean subtrees that
        // merely re-ran layout are not repainted.
        if (selfDirty)
            markDirty(PaintDirty);
    }

    runChildren();
    m_lifPx = px; m_lifPy = py; m_lifPw = parentW; m_lifPh = parentH;
    m_lifPinW = entryPinW; m_lifPinH = entryPinH;
    m_lifChildSizeSig = childSizeSig();
    m_lifStampValid = true;
    m_seenLayoutVersion = m_layoutVersion;
    if (needsLayout) clearDirty(SubtreeDirty);
}

bool MorphNode::syncPaintDirtyAfterLayout() {
    // First pass (or freshly (re)attached node): never recorded this box, so
    // force a fresh display list and snapshot the geometry.
    if (!m_hasPaintedOnce) {
        markDirty(PaintDirty);
        m_hasPaintedOnce = true;
        m_lastPaintX = x; m_lastPaintY = y;
        m_lastPaintW = w; m_lastPaintH = h;
        m_lastPaintContentH = contentH;
        m_lastPaintContentW = contentW;
        m_lastPaintScrollX = scrollX;
        m_lastPaintScrollY = scrollY;
        m_lastPaintScrollXEnabled = scrollXEnabled;
        m_lastPaintScrollYEnabled = scrollYEnabled;
        memcpy(m_lastPaintEffColor, effectiveColor(), sizeof(float) * 4);
        return true;
    }
    // A node whose absolute box (or scrollport) moved during layout must
    // re-record its display list — flatten() bakes absolute coordinates into
    // its ops, so a stale list would render at the old position. Geometry that
    // didn't change needs no repaint even though it may have re-run layout.
    // The effective-color fingerprint covers currentColor-derived ops when
    // an ancestor's color changed under a geometrically stable subtree.
    const float* effColor = effectiveColor();
    bool colorChanged = memcmp(effColor, m_lastPaintEffColor, sizeof(float) * 4) != 0;
    if (x != m_lastPaintX || y != m_lastPaintY ||
        w != m_lastPaintW || h != m_lastPaintH ||
        contentH != m_lastPaintContentH ||
        contentW != m_lastPaintContentW ||
        scrollXEnabled != m_lastPaintScrollXEnabled ||
        scrollYEnabled != m_lastPaintScrollYEnabled ||
        scrollX != m_lastPaintScrollX ||
        scrollY != m_lastPaintScrollY || colorChanged) {
        markDirty(PaintDirty);
        m_lastPaintX = x; m_lastPaintY = y;
        m_lastPaintW = w; m_lastPaintH = h;
        m_lastPaintContentH = contentH;
        m_lastPaintContentW = contentW;
        m_lastPaintScrollX = scrollX;
        m_lastPaintScrollY = scrollY;
        m_lastPaintScrollXEnabled = scrollXEnabled;
        m_lastPaintScrollYEnabled = scrollYEnabled;
        memcpy(m_lastPaintEffColor, effColor, sizeof(float) * 4);
        return true;
    }
    return false;
}

float MorphNode::contentWidth(Renderer* r) {
    if (m_cachedContentW >= 0.0f)
        return m_cachedContentW;
    float v = computeContentWidth(r);
    if (v >= 0.0f)
        m_cachedContentW = v;
    return v;
}

float MorphNode::computeContentWidth(Renderer* r) {
    // Intrinsic sizing has no containing block yet: `%` has no base and
    // resolves to 0 here (final layout re-resolves with the real base);
    // every other unit is exact. Font units use this node's own font.
    UnitEnv env = unitEnv(0.0f, r);
    float pl = resolveUnits(style.padding[3], env);
    float pr = resolveUnits(style.padding[1], env);
#ifdef MORPH_FEATURE_BORDER
    float bwH = borderOuterH(style, env);
#else
    float bwH = 0.0f;
#endif

    // Out-of-flow children never contribute to an auto/intrinsic width, just
    // as in the browser. A conditional mount point whose only branch is an
    // absolutely positioned popup (a menu anchored to the viewport) must
    // measure 0 wide, not adopt the popup's fixed width and steal space from
    // its in-flow flex siblings.
    auto outOfFlow = [](MorphNode* c) {
#ifdef MORPH_FEATURE_POSITION
        return c->style.position == CSS::Position::Absolute
            || c->style.position == CSS::Position::Fixed;
#else
        (void)c;
        return false;
#endif
    };

    if (style.explicitWidth.isSet() && !style.explicitWidth.isPercent()) {
#ifdef MORPH_FEATURE_BORDER_BOX
        if (style.boxSizing == CSS::BoxSizing::BorderBox) {
            return resolveUnits(style.explicitWidth, env);
        }
#endif
        return resolveUnits(style.explicitWidth, env) + pl + pr + bwH;
    }

#ifdef MORPH_FEATURE_FLEX
    if (style.display == CSS::Display::Flex && style.flexDirection == CSS::FlexDirection::Row) {
        float total = 0.0f;
        int count = 0;
        for (auto* c : children) {
            if (outOfFlow(c)) continue;
            float cw = c->contentWidth(r);
            if (cw < 0.0f) return -1.0f;
            UnitEnv cEnv = c->unitEnv(0.0f, r);
            float cml = resolveUnits(c->style.margin[3], cEnv);
            float cmr = resolveUnits(c->style.margin[1], cEnv);
            total += cw + cml + cmr;
            count++;
        }
        if (count > 1) total += (count - 1) * resolveUnits(style.gap, env);
        return total + pl + pr + bwH;
    }
#endif

    // Flex and grid blockify their items: inline-block children are separate
    // items stacked on the cross axis, not an inline run. Summing them (the
    // block-container path below) made a shrink-to-fit flex column as wide as
    // all its buttons together instead of as wide as the widest one.
    bool itemContainer = false;
#ifdef MORPH_FEATURE_FLEX
    if (style.display == CSS::Display::Flex) itemContainer = true;
#endif
#ifdef MORPH_FEATURE_GRID
    if (style.display == CSS::Display::Grid) itemContainer = true;
#endif

    float maxCW = -1.0f;
#ifdef MORPH_FEATURE_INLINE
    // Inline runs form an anonymous block whose width is their sum, but they
    // must not hide wider block siblings. JSX indentation leaves whitespace
    // text nodes around every block child; returning the whitespace sum here
    // made containers with block children measure a few pixels wide.
    if (!itemContainer) {
        float totalInline = 0.0f;
        for (auto* c : children) {
            if (outOfFlow(c)) continue;
            if (c->style.display == CSS::Display::Inline || c->style.display == CSS::Display::InlineBlock
                || c->type == NodeType::Text || c->type == NodeType::Expr) {
                float cw = c->contentWidth(r);
                if (cw > 0.0f) {
                    UnitEnv cEnv = c->unitEnv(0.0f, r);
                    totalInline += cw + resolveUnits(c->style.margin[3], cEnv)
                        + resolveUnits(c->style.margin[1], cEnv);
                }
            }
        }
        if (totalInline > maxCW) maxCW = totalInline;
    }
#endif

    for (auto* c : children) {
#ifdef MORPH_FEATURE_DISPLAY_NONE
        if (c->style.display == CSS::Display::None) continue;
#endif
        if (outOfFlow(c)) continue;
        float cw = c->contentWidth(r);
        if (cw > 0.0f && itemContainer) {
            UnitEnv cEnv = c->unitEnv(0.0f, r);
            cw += resolveUnits(c->style.margin[3], cEnv)
                + resolveUnits(c->style.margin[1], cEnv);
        }
        if (cw > maxCW) maxCW = cw;
    }
    if (maxCW > -0.5f) {
        return maxCW + pl + pr + bwH;
    }
    return -1.0f;
}

// Min-content width: like computeContentWidth but explicit sizes are
// ignored (the automatic minimum size of CSS Flexbox §4.5 is based on
// content, capped at the specified size by the caller). Empty boxes
// measure padding+border only. Inline runs contribute their widest
// item (soft breaks can fall between inline-level boxes and inside
// text runs — the text override measures the longest word).
float MorphNode::minContentWidth(Renderer* r)
{
    UnitEnv env = unitEnv(0.0f, r);
    float pl = resolveUnits(style.padding[3], env);
    float pr = resolveUnits(style.padding[1], env);
#ifdef MORPH_FEATURE_BORDER
    float bwH = borderOuterH(style, env);
#else
    float bwH = 0.0f;
#endif
    auto outOfFlow = [](MorphNode* c) {
#ifdef MORPH_FEATURE_POSITION
        return c->style.position == CSS::Position::Absolute
               || c->style.position == CSS::Position::Fixed;
#else
        (void)c;
        return false;
#endif
    };
    auto childMarginW = [&](MorphNode* c) {
        UnitEnv cEnv = c->unitEnv(0.0f, r);
        return resolveUnits(c->style.margin[3], cEnv)
               + resolveUnits(c->style.margin[1], cEnv);
    };
    // CSS Flexbox §4.5: the automatic minimum size is the smaller of
    // the content-based minimum and the specified (definite) size.
    // (Leaf replaced-ish nodes report a real intrinsic size from
    // their own minContentWidth overrides — see SvgNode — so their
    // content-based minimum is genuine, not padding-only.)
    float definiteOuter = -1.0f;
    if (style.explicitWidth.isSet() && !style.explicitWidth.isPercent())
    {
        float spec = resolveUnits(style.explicitWidth, env);
        definiteOuter = style.boxSizing == CSS::BoxSizing::BorderBox
                              ? spec
                              : spec + pl + pr + bwH;
    }
    auto clampDefinite = [&](float contentMin) {
        if (definiteOuter < 0.0f)
            return contentMin;
        return std::min(contentMin, definiteOuter);
    };

#ifdef MORPH_FEATURE_FLEX
    if (style.display == CSS::Display::Flex && style.flexDirection == CSS::FlexDirection::Row)
    {
        float total = 0.0f;
        int count = 0;
        for (auto* c : children)
        {
            if (outOfFlow(c)) continue;
#ifdef MORPH_FEATURE_DISPLAY_NONE
            if (c->style.display == CSS::Display::None) continue;
#endif
            float cw = c->minContentWidth(r);
            if (cw < 0.0f) cw = 0.0f;
            total += cw + childMarginW(c);
            count++;
        }
#ifdef MORPH_FEATURE_GAP
        if (count > 1) total += (count - 1) * resolveUnits(style.gap, env);
#endif
        return clampDefinite(total + pl + pr + bwH);
    }
#endif

    float maxCW = 0.0f;
    for (auto* c : children)
    {
#ifdef MORPH_FEATURE_DISPLAY_NONE
        if (c->style.display == CSS::Display::None) continue;
#endif
        if (outOfFlow(c)) continue;
        float cw = c->minContentWidth(r);
        if (cw < 0.0f) cw = 0.0f;
        cw += childMarginW(c);
        if (cw > maxCW) maxCW = cw;
    }
    return clampDefinite(maxCW + pl + pr + bwH);
}

// Min-content height: explicit heights ignored. Block/flex-column
// stack children (sum), flex-row/grid take the tallest item.
float MorphNode::minContentHeight()
{
    UnitEnv env = unitEnv(0.0f, nullptr);
    float pt = resolveUnits(style.padding[0], env);
    float pb = resolveUnits(style.padding[2], env);
#ifdef MORPH_FEATURE_BORDER
    float bwV = borderOuterV(style, env);
#else
    float bwV = 0.0f;
#endif
    auto outOfFlow = [](MorphNode* c) {
#ifdef MORPH_FEATURE_POSITION
        return c->style.position == CSS::Position::Absolute
               || c->style.position == CSS::Position::Fixed;
#else
        (void)c;
        return false;
#endif
    };
    auto childMarginH = [&](MorphNode* c) {
        UnitEnv cEnv = c->unitEnv(0.0f, nullptr);
        return resolveUnits(c->style.margin[0], cEnv)
               + resolveUnits(c->style.margin[2], cEnv);
    };

    bool rowLike = false;
#ifdef MORPH_FEATURE_FLEX
    if (style.display == CSS::Display::Flex && style.flexDirection == CSS::FlexDirection::Row)
        rowLike = true;
#endif
#ifdef MORPH_FEATURE_GRID
    if (style.display == CSS::Display::Grid)
        rowLike = true;
#endif

    float acc = 0.0f;
    for (auto* c : children)
    {
#ifdef MORPH_FEATURE_DISPLAY_NONE
        if (c->style.display == CSS::Display::None) continue;
#endif
        if (outOfFlow(c)) continue;
        float ch = c->minContentHeight() + childMarginH(c);
        if (rowLike)
            acc = std::max(acc, ch);
        else
            acc += ch;
    }
    float result = acc + pt + pb + bwV;
    // §4.5 definite-size clamp (see minContentWidth).
    if (style.explicitHeight.isSet() && !style.explicitHeight.isPercent())
    {
        float spec = resolveUnits(style.explicitHeight, env);
        float definiteOuter = style.boxSizing == CSS::BoxSizing::BorderBox
                                    ? spec
                                    : spec + pt + pb + bwV;
        result = std::min(result, definiteOuter);
    }
    return result;
}
