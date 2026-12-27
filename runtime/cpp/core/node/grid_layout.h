#pragma once
// CSS Grid container layout (display:grid). Called from MorphNode::layout
// for grid containers; positions every in-flow child and reports the
// content extent via maxBottom/maxRight (container auto-sizing flows from
// those exactly like the flex/block branches).
//
// Covers: explicit tracks (px/fr/%/auto/minmax/content/fit-content),
// repeat() incl. auto-fill/fit, line placement (numbers, -1, spans,
// named lines), template areas, auto-flow row/column/dense, implicit
// tracks (grid-auto-*), gaps, content distribution and item alignment.
// Out of scope (documented): subgrid (rejected at parse), baseline
// alignment (maps to start), `order` (DOM order, like flex here).

// Translate-placement helpers live outside the GRID guard: the flex
// branch uses them too, and flex-only builds must still compile.
#include <algorithm>
#include <cmath>
#include <functional>
#include <string>
#include <vector>

namespace grid_layout
{

// ── Translate placement (perf) ───────────────────────────────────
// Measure passes lay items out at (0,0); placing them used to lay the
// whole subtree out again at the final origin — container nesting
// multiplied that into ~100x redundant layout calls per frame.
// When the measured size already equals the placed size, shifting
// the subtree rects is equivalent and far cheaper. Only used when
// the subtree's layout cannot depend on the containing block beyond
// a uniform shift: no %-lengths (base differs measure vs place), no
// out-of-flow or sticky boxes (anchored elsewhere), no transforms or
// transitions (own-box/animation state).
static bool subtreeFreelyTranslatable(MorphNode* n)
{
    std::vector<MorphNode*> stack{n};
    while (!stack.empty())
    {
        MorphNode* c = stack.back();
        stack.pop_back();
        auto pct = [](const CssLength& l) { return l.isSet() && l.isPercent(); };
        if (pct(c->style.explicitWidth) || pct(c->style.explicitHeight)
            || pct(c->style.minWidth) || pct(c->style.minHeight)
            || pct(c->style.maxWidth) || pct(c->style.maxHeight))
            return false;
        for (int i = 0; i < 4; i++)
            if (pct(c->style.margin[i]) || pct(c->style.padding[i]))
                return false;
#ifdef MORPH_FEATURE_POSITION
        if (c->style.position == CSS::Position::Absolute
            || c->style.position == CSS::Position::Fixed
            || c->style.position == CSS::Position::Sticky)
            return false;
#endif
#ifdef MORPH_FEATURE_TRANSFORM
        if (c->style.transformSet)
            return false;
#endif
        if (c->m_isTransitioning || c->m_hasLayoutTransition)
            return false;
        for (auto* ch : c->children)
            stack.push_back(ch);
    }
    return true;
}

static void translateSubtree(MorphNode* n, float dx, float dy)
{
    std::vector<MorphNode*> stack{n};
    while (!stack.empty())
    {
        MorphNode* c = stack.back();
        stack.pop_back();
        c->x += dx;
        c->y += dy;
        // Self-stamp: the subtree root's ancestors were stamped by the
        // placement funnel; every moved descendant stamps itself so
        // the sync walk reaches it (see node.h version chains).
        c->m_geomVersion++;
#ifdef MORPH_FEATURE_POSITION
        c->m_flowX += dx;
        c->m_flowY += dy;
        c->m_staticX += dx;
        c->m_staticY += dy;
#endif
        for (auto& frag : c->m_frags)
        {
            frag.x += dx;
            frag.y += dy;
        }
        for (auto* ch : c->children)
            stack.push_back(ch);
    }
}

// True when no node in the subtree carries layout/style dirtiness
// (paint-only dirtiness ignored: it never changes sizes).
static bool subtreeLayoutClean(MorphNode* n)
{
    std::vector<MorphNode*> stack{n};
    while (!stack.empty())
    {
        MorphNode* c = stack.back();
        stack.pop_back();
        if (c->isDirty(LayoutDirty) || c->isDirty(StyleDirty) || c->isDirty(SubtreeDirty))
            return false;
        for (auto* ch : c->children)
            stack.push_back(ch);
    }
    return true;
}

// Provisional-measure depth: >0 while a gather's origin layout()
// runs. Sizes produced there are discarded at final placement
// (layoutChildPlaced replays at the real slot), so gathers inside a
// provisional layout may reuse a size-version-valid final size even
// at mismatched provisional widths — never at final placement,
// where distribution must use exact-constraint measures. This
// breaks the cascade where each ancestor's provisional measure
// re-lays-out the whole subtree at yet another width.
inline thread_local int s_provisionalDepth = 0;
struct ProvisionalScope
{
    ProvisionalScope() { s_provisionalDepth++; }
    ~ProvisionalScope() { s_provisionalDepth--; }
};

// A clean subtree last measured at identical constraints (available
// size + viewport size, which drive vw/vh units) keeps its rects;
// re-measuring it would only reproduce them.
static bool measureReusable(MorphNode* c, float w, float h, Renderer* r = nullptr)
{
    // Inherited-font guard for version-based reuse, as a signature
    // compare: fresh effective font resolves (ancestors are
    // mid-layout here, so their computed fonts are current) must
    // equal the signature stored with the slot. The previous
    // ancestor-dirty-flag scan failed every item of a mid-layout
    // container (its LayoutDirty clears only at layout end), even
    // when fonts were unchanged. The definite-size path below is
    // immune (parent-assigned size).
    bool fontComputed = false;
    float curFont = -1.0f, curLS = -1.0f;
    int curWeight = -1;
    auto fontOk = [&](int slot) {
        if (!fontComputed)
        {
            fontComputed = true;
            if (c->m_computedFontSize >= 0.0f)
            {
                curFont = c->computeFontSize(r);
                curLS = c->resolvedLetterSpacing(r);
                curWeight = (int)c->resolvedFontWeight();
            }
        }
        if (curFont < 0.0f)
            return false;
        return curFont == c->m_measureFontSize[slot]
               && curLS == c->m_measureLetterSpacing[slot]
               && curWeight == c->m_measureFontWeight[slot];
    };
    bool versionOkAny = false;
    bool fontOkAny = false;
    for (int slot = 0; slot < 2; slot++)
    {
        float sW = slot == 0 ? c->m_lastMeasureW : c->m_lastMeasureW2;
        float sH = slot == 0 ? c->m_lastMeasureH : c->m_lastMeasureH2;
        float sResW = slot == 0 ? c->m_lastMeasureResW : c->m_lastMeasureResW2;
        float sResH = slot == 0 ? c->m_lastMeasureResH : c->m_lastMeasureResH2;
        // Slot 1 is an older measure: the node's live w/h (and text
        // lines) belong to whichever layout ran last, so a slot-1 hit
        // is only valid when it produced the identical box.
        if (slot == 1 && !(sResW == c->w && sResH == c->h))
            continue;
        uint32_t sVer = slot == 0 ? c->m_measureVersion : c->m_measureVersion2;
        // Size-feedback validity: a descendant mark bumps
        // m_layoutVersion (and SubtreeDirty) even when this node's
        // outer size cannot change (fixed tracks, definite sizes).
        // If the size version and child count still match the store,
        // the stored measure is the size a fresh measure would
        // produce — reuse it and let placement layout the dirty
        // subtree once at its final slot (see node.h m_sizeVersion).
        bool verOk = sVer == c->m_layoutVersion;
        bool sizeOk =
            (slot == 0 ? c->m_measureSizeVersion[0] : c->m_measureSizeVersion[1])
                    == c->m_sizeVersion
            && (slot == 0 ? c->m_measureChildCount[0] : c->m_measureChildCount[1])
                   == (int)c->children.size();
        if (!verOk && !sizeOk)
            continue;
#ifdef MORPH_FEATURE_POSITION
        float sWinW = slot == 0 ? c->m_lastMeasureWinW : c->m_lastMeasureWinW2;
        float sWinH = slot == 0 ? c->m_lastMeasureWinH : c->m_lastMeasureWinH2;
        if (!(std::fabs(sWinW - c->m_winW) < 0.01f
              && std::fabs(sWinH - c->m_winH) < 0.01f))
            continue;
#endif
        versionOkAny = true;
        if (!fontOk(slot))
            continue;
        fontOkAny = true;
        // Provisional-only size-version reuse: inside a gather's
        // origin layout the result is discarded at final placement,
        // so a size-valid slot whose stored height matches the live
        // height may stand in at any provisional width (see
        // s_provisionalDepth). Final-placement gathers (depth 0)
        // never take this path.
        if (s_provisionalDepth > 0 && sizeOk && sResH == c->h)
        {
            g_morphMeasureHits++;
            return true;
        }
        bool exactW = std::fabs(sW - w) < 0.01f;
        bool exactH = std::fabs(sH - h) < 0.01f;
        if (exactW && exactH)
        {
            g_morphMeasureHits++;
            return true;
        }
        // Relaxed reuse: neither the stored nor the requested width
        // constrained the stored result (stored width strictly above
        // the produced width = unwrapped/unclamped then; requested
        // width at/above the produced width = unconstrained now),
        // with no %-lengths in the subtree that could re-resolve
        // differently. Height here is the unconstrained (0) axis at
        // the gather sites.
        if (h == 0.0f && sH == 0.0f && sW > sResW + 0.01f
            && w >= sResW - 0.01f && subtreeFreelyTranslatable(c))
        {
            g_morphMeasureHits++;
            return true;
        }
    }
    // Definite outer size (flex pin or grid stretch assigned by the
    // parent): the measured size cannot depend on dirty content, so
    // re-measuring a dirty-path subtree would only reproduce it. This
    // is what stops ancestor gathers from re-laying-out the whole
    // subtree at (0,0) on every interaction frame.
    bool defW = c->m_flexUsedWidth >= 0.0f || c->m_gridStretchW;
    bool defH = c->m_flexUsedHeight >= 0.0f || c->m_gridStretchH;
    bool definite = defW && defH;
    if (definite)
        g_morphMeasureHits++;
    else
    {
        g_morphMeasureMisses++;
        if (!versionOkAny)
            g_morphMissVersion++;
        else if (!fontOkAny)
            g_morphMissFont++;
        else
            g_morphMissConstraint++;
    }
    return definite;
}

static void storeMeasure(MorphNode* c, float w, float h, Renderer* r = nullptr)
{
    // Shift slot 0 into slot 1 (multi-site measures at different
    // constraints within a pass keep both results resident).
    c->m_measureVersion2 = c->m_measureVersion;
    c->m_lastMeasureW2 = c->m_lastMeasureW;
    c->m_lastMeasureH2 = c->m_lastMeasureH;
    c->m_lastMeasureResW2 = c->m_lastMeasureResW;
    c->m_lastMeasureResH2 = c->m_lastMeasureResH;
    c->m_measureFontSize[1] = c->m_measureFontSize[0];
    c->m_measureLetterSpacing[1] = c->m_measureLetterSpacing[0];
    c->m_measureFontWeight[1] = c->m_measureFontWeight[0];
    c->m_measureSizeVersion[1] = c->m_measureSizeVersion[0];
    c->m_measureChildCount[1] = c->m_measureChildCount[0];
#ifdef MORPH_FEATURE_POSITION
    c->m_lastMeasureWinW2 = c->m_lastMeasureWinW;
    c->m_lastMeasureWinH2 = c->m_lastMeasureWinH;
    c->m_lastMeasureWinW = c->m_winW;
    c->m_lastMeasureWinH = c->m_winH;
#endif
    c->m_measureVersion = c->m_layoutVersion;
    c->m_lastMeasureW = w;
    c->m_lastMeasureH = h;
    c->m_lastMeasureResW = c->w;
    c->m_lastMeasureResH = c->h;
    // Font signature of this measure (post-layout resolves are the
    // values the rects were produced under).
    c->m_measureFontSize[0] = c->resolvedFontSize(r);
    c->m_measureLetterSpacing[0] = c->resolvedLetterSpacing(r);
    c->m_measureFontWeight[0] = (int)c->resolvedFontWeight();
    c->m_measureSizeVersion[0] = c->m_sizeVersion;
    c->m_measureChildCount[0] = (int)c->children.size();
}

} // namespace grid_layout

#ifdef MORPH_FEATURE_GRID
#include <algorithm>
#include <cmath>
#include <functional>
#include <string>
#include <vector>

#include "../style/features/grid.h"

namespace grid_layout
{

// ── Resolved tracks ──────────────────────────────────────────────

struct ResolvedTracks
{
    // Final px size per track (explicit + implicit).
    std::vector<float> sizes;
    // Start edge (content-box relative) per track.
    std::vector<float> starts;
    // Explicit line names (tracks.size()+1 entries, implicit lines empty).
    std::vector<std::vector<std::string>> lineNames;
    int explicitCount = 0;
};

// Resolve one track's base size (before fr distribution / content).
// Returns -1 when content measurement is required.
static float trackBaseSize(const GridTrackSize& t, const UnitEnv& env, float containerInner,
                           bool definite)
{
    using K = GridTrackSize::Kind;
    switch (t.kind)
    {
    case K::Fixed:
        if (t.len.unit == LengthUnit::Pct && !definite)
        {
            return -1.0f;
        }
        return resolveUnits(t.len, env);
    case K::Flex:
        return 0.0f;
    case K::Auto:
    case K::MinContent:
    case K::MaxContent:
        return -1.0f;
    case K::FitContent:
        return -1.0f; // min(max-content, max(min-content, limit)): needs content
    case K::MinMax:
        // Base = the minimum (floors fr distribution later).
        switch (t.minKind)
        {
        case K::Fixed:
            if (t.minLen.unit == LengthUnit::Pct && !definite)
            {
                return -1.0f;
            }
            return resolveUnits(t.minLen, env);
        case K::Auto:
        case K::MinContent:
        case K::MaxContent:
            return -1.0f;
        default:
            return 0.0f;
        }
    }
    return 0.0f;
}

// ── Items ─────────────────────────────────────────────────────────

struct GridItem
{
    MorphNode* node = nullptr;
    // Resolved placement: inclusive start / exclusive end, 0-based.
    // -1 = auto (to place).
    int c0 = -1, c1 = -1, r0 = -1, r1 = -1;
    bool colPlaced = false, rowPlaced = false;
    // Margins in px.
    float ml = 0, mr = 0, mt = 0, mb = 0;
    bool mlAuto = false, mrAuto = false, mtAuto = false, mbAuto = false;
    // Measured content sizes (max-content approximations).
    float contentW = 0, contentH = 0;
};

static int resolveLineNumber(int n, int explicitLines)
{
    // CSS grid §8.3: negative lines count back from the explicit end.
    if (n < 0)
    {
        return explicitLines + 1 + n;
    }
    return n;
}

// Named line lookup: index of the line carrying `name` (`occurrence`
// picks the nth; CSS `name 2` counts occurrences — v1 takes the first).
static int findNamedLine(const std::vector<std::vector<std::string>>& lines,
                         const std::string& name)
{
    for (size_t i = 0; i < lines.size(); i++)
    {
        for (auto& n : lines[i])
        {
            if (n == name)
            {
                return (int)i + 1;
            }
        }
    }
    return -1;
}

// ── Definite placement ───────────────────────────────────────────
// Resolve one axis (start/end GridLines + optional area span) to
// 0-based [s, e). Returns false when any axis stays auto.
static bool resolveAxis(const GridLine& start, const GridLine& end,
                        int areaS, int areaE, // -1 when no area
                        const std::vector<std::vector<std::string>>& lineNames,
                        int explicitLines, int& s, int& e)
{
    bool hasS = false, hasE = false;
    int vs = 0, ve = 0, span = 1;
    bool spanS = false, spanE = false;
    auto lineValue = [&](const GridLine& l, int& v, bool& isSpan, int& sp) -> bool {
        switch (l.kind)
        {
        case GridLine::Auto:
            return false;
        case GridLine::Line:
            v = resolveLineNumber(l.line, explicitLines);
            return true;
        case GridLine::Span:
            isSpan = true;
            sp = l.span > 0 ? l.span : 1;
            return true;
        case GridLine::Named:
        {
            int f = findNamedLine(lineNames, l.name);
            if (f < 0)
            {
                return false;
            }
            v = f;
            return true;
        }
        case GridLine::SpanNamed:
        {
            int f = findNamedLine(lineNames, l.name);
            if (f < 0)
            {
                return false;
            }
            isSpan = true;
            sp = 1;
            v = f;
            return true;
        }
        }
        return false;
    };
    hasS = lineValue(start, vs, spanS, span);
    hasE = lineValue(end, ve, spanE, span);
    if (!hasS && !hasE)
    {
        if (areaS >= 0)
        {
            s = areaS;
            e = areaE;
            return true;
        }
        return false;
    }
    if (hasS && !hasE)
    {
        if (spanS)
        {
            // `span n` alone: auto-placement with span (caller handles).
            return false;
        }
        if (areaS >= 0)
        {
            s = areaS;
            e = areaE;
            return true;
        }
        s = vs - 1;
        e = s + 1;
        return true;
    }
    if (!hasS && hasE)
    {
        if (spanE)
        {
            return false;
        }
        if (areaS >= 0)
        {
            s = areaS;
            e = areaE;
            return true;
        }
        e = ve - 1;
        s = e - 1;
        return true;
    }
    // Both present (values or spans).
    if (spanS && spanE)
    {
        return false; // span/span → auto (verified vs Chrome in tests)
    }
    if (spanS)
    {
        s = ve - 1 - span;
        e = ve - 1;
        return true;
    }
    if (spanE)
    {
        s = vs - 1;
        e = s + span;
        return true;
    }
    s = vs - 1;
    e = ve - 1;
    if (e <= s)
    {
        // Reversed/equal lines: span 1 from the start (Chrome parity
        // wave 1 verifies `3/2` and `2/2` explicitly).
        e = s + 1;
    }
    return true;
}

// ── Auto-placement ─────────────────────────────────────────────

struct PlacedGrid
{
    // Occupancy (rows × cols), grown on demand.
    std::vector<std::vector<char>> occ;
    int rows = 0, cols = 0;
    void ensure(int r, int c)
    {
        if (r > rows)
        {
            occ.resize(r, std::vector<char>(cols, 0));
            rows = r;
        }
        if (c > cols)
        {
            for (auto& row : occ)
            {
                row.resize(c, 0);
            }
            cols = c;
        }
    }
    bool fits(int r, int c, int rs, int cs) const
    {
        for (int i = r; i < r + rs; i++)
        {
            for (int j = c; j < c + cs; j++)
            {
                if (i < rows && j < cols && occ[i][j])
                {
                    return false;
                }
            }
        }
        return true;
    }
    void occupy(int r, int c, int rs, int cs)
    {
        ensure(r + rs, c + cs);
        for (int i = r; i < r + rs; i++)
        {
            for (int j = c; j < c + cs; j++)
            {
                occ[i][j] = 1;
            }
        }
    }
};

// ── Container entry ────────────────────────────────────────────
//
// Lays out every in-flow child of a grid container. `cw` is the definite
// content width; `ch`/`heightDefinite` describe the content height
// (indefinite for auto-height containers: `%` rows fall back to content,
// `fr` rows size to their content). Reports the content extent through
// maxBottom/maxRight so container auto-sizing flows like other branches.
static void layoutGridContainer(MorphNode* self, const std::vector<MorphNode*>& normal,
                                float cx, float cy, float cw, float ch, bool heightDefinite,
                                const UnitEnv& env, Renderer* r,
                                float& maxBottom, float& maxRight)
{
    const MorphStyle& style = self->style;
    // Gaps: explicit longhands win, else the `gap` shorthand.
    UnitEnv gapEnv = env;
    gapEnv.pctBase = cw; // % gaps resolve against the inline size, both axes
    float rowGap = style.rowGapSet ? resolveUnits(style.rowGap, gapEnv)
                                   : resolveUnits(style.gap, gapEnv);
    float colGap = style.columnGapSet ? resolveUnits(style.columnGap, gapEnv)
                                      : resolveUnits(style.gap, gapEnv);
    if (rowGap < 0.0f)
    {
        rowGap = 0.0f;
    }
    if (colGap < 0.0f)
    {
        colGap = 0.0f;
    }

    // Explicit templates (+ areas, which imply tracks).
    GridTrackList colList, rowList;
    bool hasCols = morph::parseGridTrackList(style.gridTemplateColumns, colList);
    bool hasRows = morph::parseGridTrackList(style.gridTemplateRows, rowList);
    if (!hasCols)
    {
        colList.tracks.clear();
        colList.lineNames.clear();
        colList.lineNames.emplace_back();
        colList.repeats.clear();
    }
    if (!hasRows)
    {
        rowList.tracks.clear();
        rowList.lineNames.clear();
        rowList.lineNames.emplace_back();
        rowList.repeats.clear();
    }
    std::vector<GridAreaRect> areas;
    int areaCols = 0, areaRows = 0;
    if (!style.gridTemplateAreas.empty())
    {
        if (!morph::parseGridAreas(style.gridTemplateAreas, areas, areaCols, areaRows))
        {
            areas.clear();
            areaCols = areaRows = 0;
        }
    }
    int explicitCols = (int)colList.tracks.size();
    int explicitRows = (int)rowList.tracks.size();
    if (areaCols > explicitCols)
    {
        explicitCols = areaCols;
    }
    if (areaRows > explicitRows)
    {
        explicitRows = areaRows;
    }

    // Gather items: measure content, resolve margins + placement strings.
    struct WorkItem : GridItem
    {
        GridLine csL, ceL, rsL, reL;
        std::string area;
        int spanC = 1, spanR = 1;
    };
    std::vector<WorkItem> items;
    // A layout-transparent wrapper (the keyed ListContainer) has no box
    // of its own. Flatten its in-flow children into this grid as items
    // so cards flow through the real tracks, matching a browser's
    // direct-child DOM (mirrors the flex branch). Out-of-flow
    // descendants keep the wrapper as their containing block, so
    // leave those wrappers in the normal item path.
    std::vector<MorphNode*> transparentWrappers;
    std::function<bool(MorphNode*)> canFlatten = [&](MorphNode* n) {
        for (auto* gc : n->children) {
            if (gc->style.display == CSS::Display::None)
                continue;
#ifdef MORPH_FEATURE_POSITION
            if (gc->style.position == CSS::Position::Absolute
                || gc->style.position == CSS::Position::Fixed)
                return false;
#endif
            if (gc->isLayoutTransparent() && !canFlatten(gc))
                return false;
        }
        return true;
    };
    std::function<void(MorphNode*)> gatherItem = [&](MorphNode* c) {
        if (c->isLayoutTransparent() && canFlatten(c)) {
            transparentWrappers.push_back(c);
            for (auto* gc : c->children) {
                if (gc->style.display == CSS::Display::None)
                    continue;
                gatherItem(gc);
            }
            return;
        }
        if (c->isWhitespaceOnly())
        {
            return;
        }
        // Measure pass (mirrors the flex branch): provisional layout, then
        // intrinsic content size. Clear any previously injected stretch
        // sizes first so content measures true (author sizes untouched).
        if (c->m_gridStretchW)
        {
            c->style.explicitWidth.value = -1e9f;
            c->m_gridStretchW = false;
        }
        if (c->m_gridStretchH)
        {
            c->style.explicitHeight.value = -1e9f;
            c->m_gridStretchH = false;
        }
        if (!measureReusable(c, cw > 0.0f ? cw : 0.0f, 0.0f, r))
        {
            ProvisionalScope provScope;
            c->layout(0.0f, 0.0f, cw > 0.0f ? cw : 0.0f, 0.0f, r);
            storeMeasure(c, cw > 0.0f ? cw : 0.0f, 0.0f, r);
        }
        float cW = c->contentWidth(r);
        if (cW < 0.0f)
        {
            cW = 0.0f;
        }
        WorkItem it;
        it.node = c;
        it.contentW = cW;
        it.contentH = c->h > 0.0f ? c->h : 0.0f;
        UnitEnv itemEnv = c->unitEnv(cw > 0.0f ? cw : 0.0f, r);
        it.ml = resolveUnits(c->style.margin[3], itemEnv);
        it.mr = resolveUnits(c->style.margin[1], itemEnv);
        it.mt = resolveUnits(c->style.margin[0], itemEnv);
        it.mb = resolveUnits(c->style.margin[2], itemEnv);
        it.mlAuto = c->style.marginAuto[3];
        it.mrAuto = c->style.marginAuto[1];
        it.mtAuto = c->style.marginAuto[0];
        it.mbAuto = c->style.marginAuto[2];
        // Placement strings: "start / end" halves.
        auto splitPlacement = [](const std::string& s, GridLine& a, GridLine& b) {
            size_t slash = s.find('/');
            std::string l = (slash == std::string::npos) ? s : s.substr(0, slash);
            std::string rr = (slash == std::string::npos) ? "auto" : s.substr(slash + 1);
            auto trim = [](std::string t) {
                size_t p = 0;
                while (p < t.size() && (t[p] == ' ' || t[p] == '\t'))
                {
                    p++;
                }
                size_t q = t.size();
                while (q > p && (t[q - 1] == ' ' || t[q - 1] == '\t'))
                {
                    q--;
                }
                return t.substr(p, q - p);
            };
            l = trim(l);
            rr = trim(rr);
            if (l.empty())
            {
                l = "auto";
            }
            if (rr.empty())
            {
                rr = "auto";
            }
            GridLine la, lb;
            if (!morph::parseGridLine(l, la))
            {
                la.kind = GridLine::Auto;
            }
            if (!morph::parseGridLine(rr, lb))
            {
                lb.kind = GridLine::Auto;
            }
            a = la;
            b = lb;
        };
        splitPlacement(c->style.gridColumn, it.csL, it.ceL);
        splitPlacement(c->style.gridRow, it.rsL, it.reL);
        it.area = c->style.gridArea;
        items.push_back(it);
    };
    for (auto* c : normal)
        gatherItem(c);

    // auto-fill/fit expansion needs the inner width: expand repeats in the
    // column list (rows rarely repeat-auto; same helper both axes).
    struct RepeatRange
    {
        bool isRow = false;
        int at = 0;
        int count = 0;
        bool fill = true;
    };
    std::vector<RepeatRange> repeatRanges;
    auto expandRepeats = [&](GridTrackList& list, float inner, bool isRowAxis,
                             const std::vector<WorkItem>& its) {
        if (list.repeats.empty() || inner <= 0.0f)
        {
            return;
        }
        int inserted = 0;
        // Only auto-fill/fit survive Rust (fixed counts expand there).
        for (auto& rep : list.repeats)
        {
            // Repetition minimum: the largest minimum in the set (CSS
            // grid §7.2.3.2). Fixed/minmax-fixed minima are definite;
            // bare fr, auto and content minima use the largest item
            // contribution on this axis (bare-fr minima are automatic).
            float repMin = 0.0f;
            bool contentMin = false;
            for (auto& t : rep.inner)
            {
                using K = GridTrackSize::Kind;
                if (t.kind == K::Fixed)
                {
                    UnitEnv e2 = env;
                    e2.pctBase = inner;
                    float v = resolveUnits(t.len, e2);
                    if (v > repMin)
                    {
                        repMin = v;
                    }
                }
                else if (t.kind == K::MinMax)
                {
                    if (t.minKind == K::Fixed)
                    {
                        UnitEnv e2 = env;
                        e2.pctBase = inner;
                        float mn = resolveUnits(t.minLen, e2);
                        if (mn > repMin)
                        {
                            repMin = mn;
                        }
                    }
                    else
                    {
                        contentMin = true;
                    }
                }
                else
                {
                    // Auto/content/fit-content/bare-fr: content-sized.
                    contentMin = true;
                }
            }
            if (contentMin)
            {
                float cmax = 0.0f;
                for (auto& it : its)
                {
                    float v = isRowAxis ? it.contentH : it.contentW;
                    if (v > cmax)
                    {
                        cmax = v;
                    }
                }
                if (cmax > repMin)
                {
                    repMin = cmax;
                }
            }
            float gap = isRowAxis ? rowGap : colGap;
            int n = 1;
            if (repMin > 0.0f)
            {
                n = (int)std::floor((inner + gap) / (repMin + gap));
                if (n < 1)
                {
                    n = 1;
                }
            }
            else
            {
                // Zero-minimum set: one repetition (Chrome collapses
                // degenerate auto-fill to a single track).
                n = 1;
            }
            // Splice the repetitions into the track list.
            std::vector<GridTrackSize> expanded;
            expanded.reserve(list.tracks.size() + rep.inner.size() * (size_t)n);
            int actualAt = rep.at + inserted;
            if (actualAt < 0)
            {
                actualAt = 0;
            }
            if (actualAt > (int)list.tracks.size())
            {
                actualAt = (int)list.tracks.size();
            }
            for (int i = 0; i < actualAt && i < (int)list.tracks.size(); i++)
            {
                expanded.push_back(list.tracks[i]);
            }
            for (int k = 0; k < n; k++)
            {
                for (auto& t : rep.inner)
                {
                    expanded.push_back(t);
                }
            }
            for (int i = actualAt; i < (int)list.tracks.size(); i++)
            {
                expanded.push_back(list.tracks[i]);
            }
            list.tracks.swap(expanded);
            // Line names shift: names live per line index; repeats carry
            // none (Rust drops them), so pad empties.
            std::vector<std::vector<std::string>> newNames;
            newNames.reserve(list.tracks.size() + 1);
            for (int i = 0; i < actualAt && i < (int)list.lineNames.size(); i++)
            {
                newNames.push_back(list.lineNames[i]);
            }
            for (int k = 0; k < n * (int)rep.inner.size(); k++)
            {
                newNames.emplace_back();
            }
            for (int i = actualAt; i < (int)list.lineNames.size(); i++)
            {
                newNames.push_back(list.lineNames[i]);
            }
            list.lineNames.swap(newNames);
            repeatRanges.push_back({isRowAxis, actualAt, n * (int)rep.inner.size(), rep.fill});
            inserted += n * (int)rep.inner.size();
        }
        list.repeats.clear();
        explicitCols = (int)colList.tracks.size();
        explicitRows = (int)rowList.tracks.size();
        if (areaCols > explicitCols)
        {
            explicitCols = areaCols;
        }
        if (areaRows > explicitRows)
        {
            explicitRows = areaRows;
        }
    };
    expandRepeats(colList, cw, false, items);
    expandRepeats(rowList, heightDefinite ? ch : 0.0f, true, items);

    // Area lookup for items naming one.
    auto findArea = [&](const std::string& name) -> const GridAreaRect* {
        for (auto& a : areas)
        {
            if (a.name == name)
            {
                return &a;
            }
        }
        return nullptr;
    };

    // Definite placement first (CSS grid §8.4), then auto-placement.
    int expColLines = explicitCols + 1;
    int expRowLines = explicitRows + 1;
    PlacedGrid grid;
    // Cursor state for the auto-placement pass.
    for (auto& it : items)
    {
        int as = -1, ae = -1, ar0 = -1, ar1 = -1;
        if (!it.area.empty())
        {
            if (const GridAreaRect* a = findArea(it.area))
            {
                as = a->c0;
                ae = a->c1;
                ar0 = a->r0;
                ar1 = a->r1;
            }
        }
        // Explicit lines override the area on their own axis.
        int s = -1, e = -1;
        bool colDef = resolveAxis(it.csL, it.ceL, -1, -1, colList.lineNames, expColLines, s, e);
        int rs = -1, re = -1;
        bool rowDef = resolveAxis(it.rsL, it.reL, -1, -1, rowList.lineNames, expRowLines, rs, re);
        // Span-only axes record their span for auto-placement.
        if (!colDef)
        {
            if (it.csL.kind == GridLine::Span)
            {
                it.spanC = it.csL.span;
            }
            else if (it.ceL.kind == GridLine::Span)
            {
                it.spanC = it.ceL.span;
            }
        }
        if (!rowDef)
        {
            if (it.rsL.kind == GridLine::Span)
            {
                it.spanR = it.rsL.span;
            }
            else if (it.reL.kind == GridLine::Span)
            {
                it.spanR = it.reL.span;
            }
        }
        if (as >= 0 && colDef)
        {
            // Explicit lines win over the area on this axis.
        }
        else if (as >= 0)
        {
            s = as;
            e = ae;
            colDef = true;
        }
        if (ar0 >= 0 && rowDef)
        {
        }
        else if (ar0 >= 0)
        {
            rs = ar0;
            re = ar1;
            rowDef = true;
        }
        if (colDef && rowDef)
        {
            if (s < 0)
            {
                s = 0;
            }
            if (rs < 0)
            {
                rs = 0;
            }
            it.c0 = s;
            it.c1 = e;
            it.r0 = rs;
            it.r1 = re;
            it.colPlaced = it.rowPlaced = true;
            grid.occupy(rs, s, re - rs, e - s);
        }
        else if (colDef)
        {
            it.c0 = s < 0 ? 0 : s;
            it.c1 = e;
            it.colPlaced = true;
        }
        else if (rowDef)
        {
            it.r0 = rs < 0 ? 0 : rs;
            it.r1 = re;
            it.rowPlaced = true;
        }
    }

    // Auto-placement (CSS grid §8.5): definite items already occupy;
    // the rest flow in DOM order (no `order` support, like flex here).
    // Row flow wraps auto items at the explicit column count (implicit
    // columns come only from definite placement); column flow mirrors.
    bool columnFlow = (style.gridAutoFlow == CSS::GridAutoFlow::Column ||
                       style.gridAutoFlow == CSS::GridAutoFlow::ColumnDense);
    bool dense = (style.gridAutoFlow == CSS::GridAutoFlow::RowDense ||
                  style.gridAutoFlow == CSS::GridAutoFlow::ColumnDense);
    int limC = explicitCols > 0 ? explicitCols : 1;
    int limR = explicitRows > 0 ? explicitRows : 1;
    int curR = 0, curC = 0;
    // First fitting cell for a both-auto item: bounded scan (dense from
    // the grid start, sparse from the cursor), then append past the end.
    auto placeAuto = [&](int rs, int cs, int& r, int& c) {
        if (!columnFlow)
        {
            // Row flow: rows grow, columns wrap at the explicit count
            // (auto items never create implicit columns).
            int sr = dense ? 0 : curR;
            int sc0 = dense ? 0 : curC;
            for (int rr = sr; rr < sr + 8192; rr++)
            {
                for (int cc = (rr == sr ? sc0 : 0);; cc++)
                {
                    if (cc + cs > limC)
                    {
                        break;
                    }
                    if (grid.fits(rr, cc, rs, cs))
                    {
                        r = rr;
                        c = cc;
                        return;
                    }
                }
            }
            r = grid.rows;
            c = 0;
        }
        else
        {
            // Column flow mirrored: columns grow, rows wrap.
            int sc = dense ? 0 : curC;
            int sr0 = dense ? 0 : curR;
            for (int cc = sc; cc < sc + 8192; cc++)
            {
                for (int rr = (cc == sc ? sr0 : 0);; rr++)
                {
                    if (rr + rs > limR)
                    {
                        break;
                    }
                    if (grid.fits(rr, cc, rs, cs))
                    {
                        r = rr;
                        c = cc;
                        return;
                    }
                }
            }
            r = 0;
            c = grid.cols;
        }
    };
    for (auto& it : items)
    {
        if (it.colPlaced && it.rowPlaced)
        {
            continue;
        }
        int rs = it.spanR, cs = it.spanC;
        if (it.colPlaced && !it.rowPlaced)
        {
            // Definite column, auto row: scan rows from the cursor
            // (dense from the start), growing implicit rows as needed.
            int r = dense ? 0 : curR, c = it.c0;
            while (!grid.fits(r, c, rs, it.c1 - it.c0))
            {
                r++;
            }
            it.r0 = r;
            it.r1 = r + rs;
            it.rowPlaced = true;
            grid.occupy(r, c, rs, it.c1 - it.c0);
            if (!dense)
            {
                curR = r;
            }
        }
        else if (!it.colPlaced && it.rowPlaced)
        {
            // Definite row, auto column: scan columns (may extend implicit
            // columns when the row is full).
            int r = it.r0, c = (!dense && r == curR) ? curC : 0;
            while (!grid.fits(r, c, it.r1 - it.r0, cs))
            {
                c++;
            }
            it.c0 = c;
            it.c1 = c + cs;
            it.colPlaced = true;
            grid.occupy(r, c, it.r1 - it.r0, cs);
            if (!dense && r == curR)
            {
                curC = c;
            }
        }
        else
        {
            int r = 0, c = 0;
            placeAuto(rs, cs, r, c);
            it.r0 = r;
            it.c0 = c;
            it.r1 = r + rs;
            it.c1 = c + cs;
            it.colPlaced = it.rowPlaced = true;
            grid.occupy(r, c, rs, cs);
            if (!dense)
            {
                if (!columnFlow)
                {
                    curR = r;
                    curC = c + cs;
                }
                else
                {
                    curC = c;
                    curR = r + rs;
                }
            }
        }
    }
    int nCols = grid.cols;
    int nRows = grid.rows;
    // Negative lines resolving past the explicit start (e.g. `-10`)
    // create implicit tracks before line 1: shift everything right/down.
    {
        int minC = 0, minR = 0;
        for (auto& it : items)
        {
            if (it.c0 < minC)
            {
                minC = it.c0;
            }
            if (it.r0 < minR)
            {
                minR = it.r0;
            }
        }
        if (minC < 0 || minR < 0)
        {
            for (auto& it : items)
            {
                it.c0 -= minC;
                it.c1 -= minC;
                it.r0 -= minR;
                it.r1 -= minR;
            }
            nCols = 0;
            nRows = 0;
            for (auto& it : items)
            {
                if (it.c1 > nCols)
                {
                    nCols = it.c1;
                }
                if (it.r1 > nRows)
                {
                    nRows = it.r1;
                }
            }
        }
    }
    if (nCols < explicitCols)
    {
        nCols = explicitCols;
    }
    if (nRows < explicitRows)
    {
        nRows = explicitRows;
    }
    if (nCols < 1)
    {
        nCols = 1;
    }
    if (nRows < 1)
    {
        nRows = 1;
    }

    // auto-fit collapses empty tracks (CSS grid §7.2.3.2): unoccupied
    // tracks inside an auto-fit expansion take no space (auto-fill keeps
    // them). Collapsed tracks size to 0 with no surrounding gaps.
    std::vector<char> colCollapsed(nCols, 0), rowCollapsed(nRows, 0);
    for (auto& range : repeatRanges)
    {
        if (range.fill)
        {
            continue;
        }
        for (int k = 0; k < range.count; k++)
        {
            int t = range.at + k;
            bool occ = false;
            for (auto& it : items)
            {
                int s = range.isRow ? it.r0 : it.c0;
                int e = range.isRow ? it.r1 : it.c1;
                if (s >= 0 && t >= s && t < e)
                {
                    occ = true;
                    break;
                }
            }
            if (!occ)
            {
                if (range.isRow && t >= 0 && t < nRows)
                {
                    rowCollapsed[t] = 1;
                }
                if (!range.isRow && t >= 0 && t < nCols)
                {
                    colCollapsed[t] = 1;
                }
            }
        }
    }

    // Starts with collapsed-aware gaps: space lands only between two
    // adjacent visible tracks.
    auto computeStarts = [&](std::vector<float>& starts, const std::vector<float>& sizes,
                             const std::vector<char>& collapsed, int n, float gap,
                             float leading, float extra) {
        std::vector<int> vis;
        for (int i = 0; i < n; i++)
        {
            if (!collapsed[i])
            {
                vis.push_back(i);
            }
        }
        float acc = leading;
        for (size_t k = 0; k < vis.size(); k++)
        {
            int i = vis[k];
            starts[i] = acc;
            acc += sizes[i];
            if (k + 1 < vis.size())
            {
                acc += gap + extra;
            }
        }
        for (int i = 0; i < n; i++)
        {
            if (collapsed[i])
            {
                starts[i] = acc;
            }
        }
    };
    auto gapsBetween = [&](const std::vector<char>& collapsed, int n, float gap) {
        // Matches computeStarts: one gap between consecutive visible
        // tracks, none around collapsed ones.
        int v = 0;
        for (int i = 0; i < n; i++)
        {
            if (!collapsed[i])
            {
                v++;
            }
        }
        return gap * (float)(v > 0 ? v - 1 : 0);
    };

    // ── Track sizing ──
    // Implicit track sizes cycle the auto lists (default [auto]).
    GridTrackList impCols, impRows;
    if (!morph::parseGridTrackList(style.gridAutoColumns.empty() ? "auto" : style.gridAutoColumns, impCols))
    {
        impCols.tracks.clear();
    }
    if (!morph::parseGridTrackList(style.gridAutoRows.empty() ? "auto" : style.gridAutoRows, impRows))
    {
        impRows.tracks.clear();
    }
    auto trackAt = [&](const GridTrackList& expl, const GridTrackList& imp, int i) -> GridTrackSize {
        if (i < (int)expl.tracks.size())
        {
            return expl.tracks[i];
        }
        if (!imp.tracks.empty())
        {
            return imp.tracks[(i - expl.tracks.size()) % imp.tracks.size()];
        }
        GridTrackSize t;
        t.kind = GridTrackSize::Auto;
        return t;
    };

    // Content contributions per item (max-content approximations).
    // Columns: contentW; rows: measured height at final column width
    // (two-pass below). min-content ≈ max-content (documented; exact for
    // non-wrapping content).
    std::vector<float> colSizes(nCols, -1.0f), rowSizes(nRows, -1.0f);
    UnitEnv trackEnv = env;
    trackEnv.pctBase = cw;
    bool widthDefinite = cw > 0.0f;
    for (int i = 0; i < nCols; i++)
    {
        if (colCollapsed[i])
        {
            colSizes[i] = 0.0f;
            continue;
        }
        GridTrackSize t = trackAt(colList, impCols, i);
        float b = trackBaseSize(t, trackEnv, cw, widthDefinite);
        colSizes[i] = b;
    }
    UnitEnv rowEnv = env;
    rowEnv.pctBase = heightDefinite ? ch : 0.0f;
    for (int i = 0; i < nRows; i++)
    {
        if (rowCollapsed[i])
        {
            rowSizes[i] = 0.0f;
            continue;
        }
        GridTrackSize t = trackAt(rowList, impRows, i);
        float b = trackBaseSize(t, rowEnv, ch, heightDefinite);
        rowSizes[i] = b;
    }
    // Content pass: single-span items size their track; spanning items
    // grow afterwards (CSS grid §12.4 distribute). Columns resolve fully
    // first so row contributions measure at final column widths.
    auto contentSizedTrack = [&](const GridTrackSize& t, bool isCol) -> bool {
        if (t.kind == GridTrackSize::Auto || t.kind == GridTrackSize::MinContent ||
            t.kind == GridTrackSize::MaxContent || t.kind == GridTrackSize::FitContent ||
            (t.kind == GridTrackSize::MinMax &&
             (t.minKind == GridTrackSize::Auto || t.minKind == GridTrackSize::MinContent ||
              t.minKind == GridTrackSize::MaxContent)))
        {
            return true;
        }
        // Indefinite-height fr rows size to content.
        if (!isCol && !heightDefinite && t.kind == GridTrackSize::Flex)
        {
            return true;
        }
        return false;
    };
    auto sizeAxis = [&](bool isCol) {
        const GridTrackList& expl = isCol ? colList : rowList;
        const GridTrackList& imp = isCol ? impCols : impRows;
        const UnitEnv& tenv = isCol ? trackEnv : rowEnv;
        float gap = isCol ? colGap : rowGap;
        int n = isCol ? nCols : nRows;
        std::vector<float>& sizes = isCol ? colSizes : rowSizes;
        const std::vector<char>& collapsed = isCol ? colCollapsed : rowCollapsed;
        for (int pass = 0; pass < 2; pass++)
        {
            for (auto& it : items)
            {
                int s = isCol ? it.c0 : it.r0;
                int e = isCol ? it.c1 : it.r1;
                if (s < 0 || e <= s)
                {
                    continue;
                }
                float contrib = isCol ? it.contentW : it.contentH;
                // Margins eat into the area, not the track — tracks size
                // to border-box contributions; margins handled at place.
                if (pass == 0 && e - s == 1)
                {
                    if (collapsed[s])
                    {
                        continue; // auto-fit collapsed: stays 0
                    }
                    if (sizes[s] < 0.0f || contrib > sizes[s])
                    {
                        // Only grow content-sized tracks (fixed/%/fr keep
                        // their base; minmax max clamps below).
                        GridTrackSize t = trackAt(expl, imp, s);
                        if (contentSizedTrack(t, isCol))
                        {
                            float v = contrib;
                            if (t.kind == GridTrackSize::FitContent)
                            {
                                float lim = resolveUnits(t.len, tenv);
                                if (v > lim)
                                {
                                    v = lim;
                                }
                            }
                            if (t.kind == GridTrackSize::MinMax && t.maxKind == GridTrackSize::Fixed)
                            {
                                float mx = resolveUnits(t.maxLen, tenv);
                                if (v > mx)
                                {
                                    v = mx;
                                }
                            }
                            sizes[s] = v;
                        }
                    }
                }
                if (pass == 1 && e - s > 1)
                {
                    float have = 0.0f;
                    for (int k = s; k < e; k++)
                    {
                        have += sizes[k] >= 0.0f ? sizes[k] : 0.0f;
                    }
                    float gaps = gap * (float)(e - s - 1);
                    if (have + gaps < contrib)
                    {
                        float extra = (contrib - have - gaps) / (float)(e - s);
                        for (int k = s; k < e; k++)
                        {
                            if (sizes[k] < 0.0f)
                            {
                                sizes[k] = 0.0f;
                            }
                            sizes[k] += extra;
                        }
                    }
                }
            }
        }
    };
    // fr distribution (columns always; rows only when definite — else
    // content-sized above, matching Chrome).
    // fr distribution (columns always; rows only when definite — else
    // content-sized above, matching Chrome).
    auto distributeFr = [&](std::vector<float>& sizes, int n,
                            const GridTrackList& expl, const GridTrackList& imp,
                            const UnitEnv& tenv, float inner, float gap,
                            const std::vector<char>& collapsed) {
        auto isFrTrack = [&](int i, float& f, float& floor) -> bool {
            if (collapsed[i])
            {
                return false; // auto-fit collapsed: out of the fr pool
            }
            GridTrackSize t = trackAt(expl, imp, i);
            bool isFr = (t.kind == GridTrackSize::Flex) ||
                        (t.kind == GridTrackSize::MinMax && t.maxKind == GridTrackSize::Flex);
            if (!isFr)
            {
                return false;
            }
            f = (t.kind == GridTrackSize::Flex) ? t.flex : t.maxFlex;
            floor = 0.0f;
            if (t.kind == GridTrackSize::MinMax)
            {
                floor = (t.minKind == GridTrackSize::Fixed) ? resolveUnits(t.minLen, tenv)
                                                            : sizes[i];
            }
            return true;
        };
        float used = 0.0f;
        for (int i = 0; i < n; i++)
        {
            float f = 0.0f, floor = 0.0f;
            if (!isFrTrack(i, f, floor))
            {
                used += sizes[i];
            }
        }
        used += gapsBetween(collapsed, n, gap);
        float free = inner - used;
        if (free <= 0.0f)
        {
            return;
        }
        // CSS grid §12.7: freeze tracks that would drop below their
        // minimum, then share the remainder (repeat until stable).
        std::vector<char> frozen(n, 0);
        for (int round = 0; round < n + 1; round++)
        {
            float flex = 0.0f;
            for (int i = 0; i < n; i++)
            {
                float f = 0.0f, floor = 0.0f;
                if (!frozen[i] && isFrTrack(i, f, floor))
                {
                    flex += f;
                }
            }
            if (flex <= 0.0f)
            {
                return;
            }
            float share = free / flex;
            bool froze = false;
            for (int i = 0; i < n; i++)
            {
                float f = 0.0f, floor = 0.0f;
                if (frozen[i] || !isFrTrack(i, f, floor))
                {
                    continue;
                }
                if (share * f < floor)
                {
                    sizes[i] = floor;
                    free -= floor;
                    frozen[i] = 1;
                    froze = true;
                }
            }
            if (!froze)
            {
                for (int i = 0; i < n; i++)
                {
                    float f = 0.0f, floor = 0.0f;
                    if (frozen[i] || !isFrTrack(i, f, floor))
                    {
                        continue;
                    }
                    float want = share * f;
                    sizes[i] = want < floor ? floor : want;
                }
                return;
            }
        }
    };
    sizeAxis(true);
    for (int i = 0; i < nCols; i++)
    {
        if (colSizes[i] < 0.0f)
        {
            colSizes[i] = 0.0f;
        }
    }
    distributeFr(colSizes, nCols, colList, impCols, trackEnv, cw, colGap, colCollapsed);
    // Column widths are final: re-measure row contributions at their
    // real constraint (text wraps to the column, changing heights).
    {
        for (auto& it : items)
        {
            float w = 0.0f;
            for (int k = it.c0; k < it.c1 && k < nCols; k++)
            {
                w += colSizes[k];
            }
            if (it.c1 - it.c0 > 1)
            {
                w += colGap * (float)(it.c1 - it.c0 - 1);
            }
            w -= it.ml + it.mr;
            if (w < 0.0f)
            {
                w = 0.0f;
            }
            // Definite heights don't need measuring.
            if (!it.node->style.explicitHeight.isSet())
            {
                if (!measureReusable(it.node, w, heightDefinite ? ch : 0.0f, r))
                {
                    ProvisionalScope provScope;
                    it.node->layout(0.0f, 0.0f, w, heightDefinite ? ch : 0.0f, r);
                    storeMeasure(it.node, w, heightDefinite ? ch : 0.0f, r);
                }
                it.contentH = it.node->h > 0.0f ? it.node->h : 0.0f;
            }
        }
    }
    sizeAxis(false);
    for (int i = 0; i < nRows; i++)
    {
        if (rowSizes[i] < 0.0f)
        {
            rowSizes[i] = 0.0f;
        }
    }
    if (heightDefinite)
    {
        distributeFr(rowSizes, nRows, rowList, impRows, rowEnv, ch, rowGap, rowCollapsed);
    }
    // Track starts (content-box relative) + content distribution.
    std::vector<float> colStarts(nCols, 0.0f), rowStarts(nRows, 0.0f);
    computeStarts(colStarts, colSizes, colCollapsed, nCols, colGap, 0.0f, 0.0f);
    // Rows too: distributeContent below recomputes starts when it
    // actually distributes free space, but early-returns (leaving the
    // zero-initialized starts) when free <= 0 — exactly the common
    // definite case where `fr` tracks fill the container precisely.
    // Without this, every row past the first starts at 0 and overlaps
    // the first row.
    computeStarts(rowStarts, rowSizes, rowCollapsed, nRows, rowGap, 0.0f, 0.0f);
    // Align-content/justify-content: free space distribution. `stretch`
    // grows auto-sized tracks (verified vs Chrome); fixed-only grids
    // pack like `start`.
    auto distributeContent = [&](std::vector<float>& sizes, std::vector<float>& starts, int n,
                                 const GridTrackList& expl, const GridTrackList& imp,
                                 float inner, float gap, int contentMode /*0 justify,1 align*/,
                                 const std::vector<char>& collapsed,
                                 float& leading) {
        float total = 0.0f;
        for (int i = 0; i < n; i++)
        {
            total += sizes[i];
        }
        total += gapsBetween(collapsed, n, gap);
        float free = inner - total;
        leading = 0.0f;
        if (free <= 0.0f)
        {
            return free;
        }
        // Resolve the effective alignment.
        int mode = 0; // 0 start, 1 center, 2 end, 3 space-between, 4 space-around, 5 space-evenly, 6 stretch
        if (contentMode == 0)
        {
            switch (style.justifyContent)
            {
            case CSS::JustifyContent::Center:
                mode = 1;
                break;
            case CSS::JustifyContent::FlexEnd:
            case CSS::JustifyContent::End:
                mode = 2;
                break;
            case CSS::JustifyContent::SpaceBetween:
                mode = 3;
                break;
            case CSS::JustifyContent::SpaceAround:
                mode = 4;
                break;
            case CSS::JustifyContent::SpaceEvenly:
                mode = 5;
                break;
            case CSS::JustifyContent::Stretch:
            {
                // Grow auto-sized tracks; fixed-only packs start.
                int autos = 0;
                for (int i = 0; i < n; i++)
                {
                    if (collapsed[i])
                    {
                        continue;
                    }
                    GridTrackSize t = trackAt(expl, imp, i);
                    if (t.kind == GridTrackSize::Auto)
                    {
                        autos++;
                    }
                }
                mode = (autos > 0) ? 6 : 0;
                break;
            }
            default:
                mode = 0;
                break;
            }
        }
        else
        {
            switch (style.alignContent)
            {
            case CSS::AlignContent::Center:
                mode = 1;
                break;
            case CSS::AlignContent::End:
                mode = 2;
                break;
            case CSS::AlignContent::SpaceBetween:
                mode = 3;
                break;
            case CSS::AlignContent::SpaceAround:
                mode = 4;
                break;
            case CSS::AlignContent::SpaceEvenly:
                mode = 5;
                break;
            case CSS::AlignContent::Stretch:
            {
                int autos = 0;
                for (int i = 0; i < n; i++)
                {
                    if (collapsed[i])
                    {
                        continue;
                    }
                    GridTrackSize t = trackAt(expl, imp, i);
                    if (t.kind == GridTrackSize::Auto)
                    {
                        autos++;
                    }
                }
                mode = (autos > 0) ? 6 : 0;
                break;
            }
            default:
                mode = 0;
                break;
            }
        }
        if (mode == 1)
        {
            leading = free * 0.5f;
        }
        else if (mode == 2)
        {
            leading = free;
        }
        else if (mode == 6)
        {
            int autos = 0;
            for (int i = 0; i < n; i++)
            {
                if (collapsed[i])
                {
                    continue;
                }
                GridTrackSize t = trackAt(expl, imp, i);
                if (t.kind == GridTrackSize::Auto)
                {
                    autos++;
                }
            }
            if (autos > 0)
            {
                float add = free / (float)autos;
                for (int i = 0; i < n; i++)
                {
                    if (collapsed[i])
                    {
                        continue;
                    }
                    GridTrackSize t = trackAt(expl, imp, i);
                    if (t.kind == GridTrackSize::Auto)
                    {
                        sizes[i] += add;
                    }
                }
            }
        }
        // space-* spreads the free space into the visible gaps.
        int vis = 0;
        for (int i = 0; i < n; i++)
        {
            if (!collapsed[i])
            {
                vis++;
            }
        }
        float extra = 0.0f;
        if (mode == 3 && vis > 1)
        {
            extra = free / (float)(vis - 1);
        }
        else if (mode == 4 && vis > 0)
        {
            extra = free / (float)vis;
            leading += extra * 0.5f;
        }
        else if (mode == 5 && vis > 0)
        {
            extra = free / (float)(vis + 1);
            leading += extra;
        }
        computeStarts(starts, sizes, collapsed, n, gap, leading, extra);
        return free;
    };
    float leadX = 0.0f, leadY = 0.0f;
    float freeX = distributeContent(colSizes, colStarts, nCols, colList, impCols, cw, colGap, 0, colCollapsed, leadX);
    float freeY = 0.0f;
    if (heightDefinite)
    {
        freeY = distributeContent(rowSizes, rowStarts, nRows, rowList, impRows, ch, rowGap, 1, rowCollapsed, leadY);
    }
    else
    {
        computeStarts(rowStarts, rowSizes, rowCollapsed, nRows, rowGap, 0.0f, 0.0f);
    }
    (void)freeX;
    (void)freeY;
    (void)leadX;
    (void)leadY;

    // ── Place items ──
    for (auto& it : items)
    {
        MorphNode* c = it.node;
        if (it.c0 < 0 || it.r0 < 0)
        {
            continue; // cannot happen (auto-placement fills all)
        }
        float ax = cx + colStarts[it.c0];
        float aw = 0.0f;
        for (int k = it.c0; k < it.c1 && k < nCols; k++)
        {
            aw += colSizes[k];
        }
        if (it.c1 - it.c0 > 1)
        {
            aw += colGap * (float)(it.c1 - it.c0 - 1);
        }
        float ay = cy + rowStarts[it.r0];
        float ah = 0.0f;
        for (int k = it.r0; k < it.r1 && k < nRows; k++)
        {
            ah += rowSizes[k];
        }
        if (it.r1 - it.r0 > 1)
        {
            ah += rowGap * (float)(it.r1 - it.r0 - 1);
        }
        // Margins shrink the area; auto margins absorb free space.
        float ml = it.mlAuto ? 0.0f : it.ml;
        float mr = it.mrAuto ? 0.0f : it.mr;
        float mt = it.mtAuto ? 0.0f : it.mt;
        float mb = it.mbAuto ? 0.0f : it.mb;
        // Self alignment (justify = inline/column axis).
        CSS::JustifyContent ji = style.justifyItems;
        int jv = 0; // 0 stretch, 1 start, 2 center, 3 end
        if (c->style.justifySelf != CSS::JustifySelf::Auto)
        {
            switch (c->style.justifySelf)
            {
            case CSS::JustifySelf::Start:
                jv = 1;
                break;
            case CSS::JustifySelf::Center:
                jv = 2;
                break;
            case CSS::JustifySelf::End:
                jv = 3;
                break;
            default:
                jv = 0;
                break;
            }
        }
        else
        {
            switch (ji)
            {
            case CSS::JustifyContent::Start:
                jv = 1;
                break;
            case CSS::JustifyContent::Center:
                jv = 2;
                break;
            case CSS::JustifyContent::End:
                jv = 3;
                break;
            default:
                jv = 0;
                break;
            }
        }
        int av = 0;
        CSS::AlignItems ai = style.alignItems;
        if (c->style.alignSelf != CSS::AlignSelf::Auto)
        {
            switch (c->style.alignSelf)
            {
            case CSS::AlignSelf::FlexStart:
                av = 1;
                break;
            case CSS::AlignSelf::Center:
                av = 2;
                break;
            case CSS::AlignSelf::FlexEnd:
                av = 3;
                break;
            default:
                av = 0;
                break;
            }
        }
        else
        {
            switch (ai)
            {
            case CSS::AlignItems::FlexStart:
                av = 1;
                break;
            case CSS::AlignItems::Center:
                av = 2;
                break;
            case CSS::AlignItems::FlexEnd:
                av = 3;
                break;
            default:
                av = 0;
                break;
            }
        }
        float iw = aw - ml - mr;
        float ih = ah - mt - mb;
        if (iw < 0.0f)
        {
            iw = 0.0f;
        }
        if (ih < 0.0f)
        {
            ih = 0.0f;
        }
        bool widthSet = c->style.explicitWidth.isSet();
        bool heightSet = c->style.explicitHeight.isSet();
        // Padding/border allowance for resolving %-sizes against the
        // area (content-box sizes ignore the allowance, like layout()).
        float padBorW = 0.0f, padBorH = 0.0f;
        bool borderBox = false;
        {
            UnitEnv cEnv = c->unitEnv(cw, r);
            padBorW = resolveUnits(c->style.padding[3], cEnv) +
                      resolveUnits(c->style.padding[1], cEnv);
            padBorH = resolveUnits(c->style.padding[0], cEnv) +
                      resolveUnits(c->style.padding[2], cEnv);
#ifdef MORPH_FEATURE_BORDER
            padBorW += getBorderWidth(c->style, 3, cEnv) + getBorderWidth(c->style, 1, cEnv);
            padBorH += getBorderWidth(c->style, 0, cEnv) + getBorderWidth(c->style, 2, cEnv);
#endif
#ifdef MORPH_FEATURE_BORDER_BOX
            borderBox = (c->style.boxSizing == CSS::BoxSizing::BorderBox);
#endif
        }
        float fw = iw, fh = ih;
        if (jv != 0 || widthSet)
        {
            // Non-stretch: shrink-to-fit content, wrapping at the area.
            // Definite sizes are honored exactly (they overflow a
            // smaller area, verified vs Chrome).
            if (widthSet)
            {
                if (c->style.explicitWidth.isPercent())
                {
                    // `%` resolves against the grid area. The measure
                    // pass resolved it against the container width, so
                    // the measured size is wrong whenever the area is
                    // narrower (or wider) than the container.
                    UnitEnv wEnv = c->unitEnv(cw, r);
                    wEnv.pctBase = iw;
                    float v = resolveUnits(c->style.explicitWidth, wEnv);
                    fw = borderBox ? v : v + padBorW;
                }
                else
                {
                    // Explicit widths were honored in the measure pass.
                    fw = c->w;
                }
            }
            else
            {
                fw = it.contentW;
                if (fw > iw)
                {
                    fw = iw;
                }
            }
        }
        if (av != 0 || heightSet)
        {
            if (heightSet && c->style.explicitHeight.isPercent())
            {
                // `%` resolves against the grid area (see width above).
                // The measure pass ran with parentH = 0, so a percent
                // height measured as content height; using it here
                // would defeat definite `fr` tracks entirely.
                UnitEnv hEnv = c->unitEnv(cw, r);
                hEnv.pctBase = ih;
                float v = resolveUnits(c->style.explicitHeight, hEnv);
                fh = borderBox ? v : v + padBorH;
            }
            else if (heightSet)
            {
                fh = c->h;
            }
            else
            {
                fh = it.contentH;
                if (fh > ih)
                {
                    fh = ih;
                }
            }
        }
        float fx = ax + ml;
        float fy = ay + mt;
        if (jv == 2)
        {
            fx += (iw - fw) * 0.5f;
        }
        else if (jv == 3)
        {
            fx += iw - fw;
        }
        if (av == 2)
        {
            fy += (ih - fh) * 0.5f;
        }
        else if (av == 3)
        {
            fy += ih - fh;
        }
        // Auto margins absorb leftover (both → center, one → far side).
        if (it.mlAuto || it.mrAuto)
        {
            float free = iw - fw;
            if (free < 0.0f)
            {
                free = 0.0f;
            }
            if (it.mlAuto && it.mrAuto)
            {
                fx = ax + ml + free * 0.5f;
            }
            else if (it.mlAuto)
            {
                fx = ax + ml + free;
            }
        }
        if (it.mtAuto || it.mbAuto)
        {
            float free = ih - fh;
            if (free < 0.0f)
            {
                free = 0.0f;
            }
            if (it.mtAuto && it.mbAuto)
            {
                fy = ay + mt + free * 0.5f;
            }
            else if (it.mtAuto)
            {
                fy = ay + mt + free;
            }
        }
        // Stretched auto-sized items get their definite area size
        // injected before layout (like flex pinning), so %-heights
        // and fr tracks inside resolve in this pass instead of
        // collapsing to content height until a later relayout.
        // Author min/max the area would violate keep the item's own
        // sizing (only px min/max can be compared here; anything else
        // blocks forcing).
        auto axisForceOk = [](const CssLength& mn, const CssLength& mx, float area) {
            if (mn.isSet() && (mn.isPercent() || mn.unit != LengthUnit::Px || mn.value > area))
                return false;
            if (mx.isSet()
                && (mx.isPercent() || mx.unit != LengthUnit::Px || mx.value < area))
                return false;
            return true;
        };
        bool stretchW = (jv == 0 && !widthSet
                         && axisForceOk(c->style.minWidth, c->style.maxWidth, fw));
        bool stretchH =
            (av == 0 && !heightSet && axisForceOk(c->style.minHeight, c->style.maxHeight, fh));
        if (stretchW)
        {
            float ehW = borderBox ? fw : fw - padBorW;
            if (ehW < 0.0f)
                ehW = 0.0f;
            c->style.explicitWidth = pxLen(ehW);
            c->m_gridStretchW = true;
        }
        if (stretchH)
        {
            float ehH = borderBox ? fh : fh - padBorH;
            if (ehH < 0.0f)
                ehH = 0.0f;
            c->style.explicitHeight = pxLen(ehH);
            c->m_gridStretchH = true;
        }
        // Place by translation when the measure passes already laid
        // this subtree out at exactly the placed size (see
        // subtreeFreelyTranslatable). Measure origin is (0,0) with
        // margins applied; the place origin adds fx/fy plus margins.
        if (!stretchW && !stretchH && std::fabs(c->w - fw) < 0.01f
            && std::fabs(c->h - fh) < 0.01f && subtreeFreelyTranslatable(c))
        {
            translateSubtree(c, fx + ml - c->x, fy + mt - c->y);
            c->markDirty(PaintDirty);
        }
        else
        {
            c->layoutChildPlaced(c, fx, fy, fw, fh, r);
        }
        // Stretch fills the area exactly — even overriding an explicit
        // size (verified vs Chrome; grid differs from flex here).
        // An auto-sized stretched item also takes the area size as its
        // box when its content is larger (content overflows the box;
        // author min/max already clamped the layout above, so only
        // unset-min/max axes are forced here). Without this the item
        // keeps its content height and paints over following rows
        // even when its own overflow clips — the box must be the area.
        // Persist into style (not just the member): later standalone
        // relayouts of this child must recompute the stretched size
        // instead of collapsing to content height. Stored as a
        // content-box value (layout adds padding/border back for
        // content-box sizing), so the relayout lands on the same box.
        if ((jv == 0 && c->w < fw) || (av == 0 && c->h < fh) || stretchW || stretchH)
        {
            UnitEnv cEnv = c->unitEnv(cw, r);
            float cpl = resolveUnits(c->style.padding[3], cEnv);
            float cpr = resolveUnits(c->style.padding[1], cEnv);
            float cpt = resolveUnits(c->style.padding[0], cEnv);
            float cpb = resolveUnits(c->style.padding[2], cEnv);
#ifdef MORPH_FEATURE_BORDER
            float cbwL = getBorderWidth(c->style, 3, cEnv);
            float cbwR = getBorderWidth(c->style, 1, cEnv);
            float cbwT = getBorderWidth(c->style, 0, cEnv);
            float cbwB = getBorderWidth(c->style, 2, cEnv);
#else
            float cbwL = 0.0f, cbwR = 0.0f, cbwT = 0.0f, cbwB = 0.0f;
#endif
            bool borderBox = false;
#ifdef MORPH_FEATURE_BORDER_BOX
            borderBox = (c->style.boxSizing == CSS::BoxSizing::BorderBox);
#endif
            if (stretchW || (jv == 0 && c->w < fw))
            {
                c->w = fw;
                float ehW = borderBox ? fw : fw - cpl - cpr - cbwL - cbwR;
                if (ehW < 0.0f)
                {
                    ehW = 0.0f;
                }
                c->style.explicitWidth = pxLen(ehW);
                c->m_gridStretchW = true;
            }
            if (stretchH || (av == 0 && c->h < fh))
            {
                c->h = fh;
                float ehH = borderBox ? fh : fh - cpt - cpb - cbwT - cbwB;
                if (ehH < 0.0f)
                {
                    ehH = 0.0f;
                }
                c->style.explicitHeight = pxLen(ehH);
                c->m_gridStretchH = true;
            }
        }
        // Stretch persistence above mutates w/h after placement; keep
        // the placement slot's produced box in sync (see flex branch)
        // — slot and post must stay paired, or provisional geometry
        // validates as final on the next pass.
        if (c->m_placeSlotW > -1e8f)
        {
            c->m_placePostW = c->w;
            c->m_placePostH = c->h;
            c->m_placeSlotW = fw;
            c->m_placeSlotH = fh;
            c->m_placeSlotX = fx;
            c->m_placeSlotY = fy;
            c->m_placeFlexW = c->m_flexUsedWidth;
            c->m_placeFlexH = c->m_flexUsedHeight;
            c->m_placeApplyMargins = true;
        }
        float cb = c->y + c->h + (it.mbAuto ? 0.0f : it.mb);
        if (cb > maxBottom)
        {
            maxBottom = cb;
        }
        float rb = c->x + c->w + (it.mrAuto ? 0.0f : it.mr);
        if (rb > maxRight)
        {
            maxRight = rb;
        }
    }
    // Rebuild each transparent wrapper's box from the items it owns
    // (mirrors the flex branch; innermost first). The wrapper paints
    // nothing; the box exists for hit testing and clipping.
    for (auto it = transparentWrappers.rbegin(); it != transparentWrappers.rend(); ++it)
    {
        MorphNode* wrapper = *it;
        bool any = false;
        float ux0 = 0.0f, uy0 = 0.0f, ux1 = 0.0f, uy1 = 0.0f;
        for (auto* c : wrapper->children)
        {
            if (c->style.display == CSS::Display::None)
                continue;
            if (c->isWhitespaceOnly())
                continue;
            if (!any)
            {
                ux0 = c->x;
                uy0 = c->y;
                ux1 = c->x + c->w;
                uy1 = c->y + c->h;
                any = true;
            }
            else
            {
                if (c->x < ux0)
                    ux0 = c->x;
                if (c->y < uy0)
                    uy0 = c->y;
                if (c->x + c->w > ux1)
                    ux1 = c->x + c->w;
                if (c->y + c->h > uy1)
                    uy1 = c->y + c->h;
            }
        }
        if (any)
        {
            wrapper->x = ux0;
            wrapper->y = uy0;
            wrapper->w = ux1 - ux0;
            wrapper->h = uy1 - uy0;
        }
        else
        {
            wrapper->x = cx;
            wrapper->y = cy;
            wrapper->w = 0.0f;
            wrapper->h = 0.0f;
        }
        wrapper->contentW = wrapper->w;
        wrapper->contentH = wrapper->h;
        wrapper->clearDirty(LayoutDirty);
        wrapper->clearDirty(StyleDirty);
        wrapper->clearDirty(SubtreeDirty);
        wrapper->markDirty(PaintDirty);
        for (auto* c : wrapper->children)
            c->markDirty(PaintDirty);
    }

}

} // namespace grid_layout

#endif
