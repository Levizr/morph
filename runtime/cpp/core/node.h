#pragma once
#include <vector>
#include <string>
#include <algorithm>
#include <chrono>
#include <functional>
#include "../style/style.h"
#include "event.h"
#include "../types/js_value.h"
#include "renderer.h"
#include "draw_op.h"
#include "render_frame.h"
#include "../reactivity/signal.h"

class Renderer;
class MorphNode;

#ifdef MORPH_FEATURE_REF
namespace morph
{
void releaseNodeHandle(MorphNode* node);
}
#endif

enum DirtyFlag : uint8_t {
    Clean        = 0,
    StyleDirty   = 1 << 0,
    LayoutDirty  = 1 << 1,
    PaintDirty   = 1 << 2,
    ScrollDirty  = 1 << 3,
    SubtreeDirty = 1 << 4,
};

struct DirtyStats {
    int layoutCount = 0;
    int paintCount = 0;
    int fullTreeCount = 0;
    int skippedCount = 0;
    int culledCount = 0;       // nodes skipped by off-screen flatten culling
    int damageArea = 0;        // forge: pixels repainted this frame (0 = no damage)
    int presentBytes = 0;      // forge: bytes blitted to the backbuffer this frame
    int tileCount = 0;         // forge: resident tiles in the tile pool
    int tileBytes = 0;         // forge: VRAM held by the tile pool
    int layerCount = 0;        // forge: retained mover layers alive
    int layerBytes = 0;        // forge: VRAM held by mover layers
    void reset() { layoutCount = 0; paintCount = 0; fullTreeCount = 0; skippedCount = 0;
                   culledCount = 0; damageArea = 0; presentBytes = 0; tileCount = 0;
                   tileBytes = 0; layerCount = 0; layerBytes = 0; }
};

// Layout-work counters for MORPH_PERF reporting (flash committer
// resets them per commit): total MorphNode::layout() calls and
// gather measure-reuse hits/misses. A miss is an origin re-measure
// of a subtree — the dominant per-commit layout cost on dirty paths.
extern long long g_morphLayoutCalls;
extern long long g_morphMeasureHits;
extern long long g_morphMeasureMisses;
// Miss breakdown: slot versions stale / font-signature mismatch /
// constraints mismatch (no slot matched; definite-size path also
// failed). Mutually exclusive per miss, first-failing-check wins.
extern long long g_morphMissVersion;
extern long long g_morphMissFont;
extern long long g_morphMissConstraint;
// layoutIfNeeded engine-skip outcomes (MORPH_PERF diagnostics):
// hits = engine skipped via stamp match; fails split by first
// mismatching stamp component (none/constraints/pins/signature).
extern long long g_morphSkipHits;
extern long long g_morphSkipFailNoStamp;
extern long long g_morphSkipFailGeom;
extern long long g_morphSkipFailPin;
extern long long g_morphSkipFailSig;

// Exact whitespace-token membership for runtime className strings
// (generated dynamic-class effects test candidate rules with this).
inline bool morphHasClassToken(const std::string& className, const char* token)
{
    size_t n = token ? std::char_traits<char>::length(token) : 0;
    if (n == 0)
        return false;
    size_t i = 0;
    while (i < className.size())
    {
        while (i < className.size() &&
               (className[i] == ' ' || className[i] == '\t' || className[i] == '\n' || className[i] == '\r'))
            i++;
        size_t start = i;
        while (i < className.size() &&
               !(className[i] == ' ' || className[i] == '\t' || className[i] == '\n' || className[i] == '\r'))
            i++;
        if (i - start == n && className.compare(start, n, token) == 0)
            return true;
    }
    return false;
}

enum class AnimProperty : uint8_t {
    X, Y, W, H,
    BgColorR, BgColorG, BgColorB, BgColorA,
    ColorR, ColorG, ColorB, ColorA,
    BorderRadius,
};

/// Behavior for programmatic scrolls, mirroring the CSSOM View
/// `ScrollBehavior` enum. `Auto` resolves against the scrolling box's
/// computed `scroll-behavior` (instant by default, smooth when set).
enum class ScrollBehavior : uint8_t { Auto, Smooth, Instant };

struct MorphAnimation {
    AnimProperty property;
    float from, to;
    float duration;
    float elapsed;
    Easing easing;
    bool running;
    bool finished;
};

// ── Combined hover/active transition state (heap-allocated only when active) ──
// Hover and active share ONE transition so the two state deltas cannot fight
// over `style` while interpolating concurrently. Each state keeps its own
// press/pre snapshots so the release unwinds them independently.
struct HoverTransition {
    MorphStyle startStyle;
    MorphStyle targetStyle;
    MorphStyle preHoverStyle; // snapshot before hover, for restore on exit
    MorphStyle pressStyle;    // snapshot at hover press
    MorphStyle preActiveStyle; // snapshot before active, for restore on release
    MorphStyle pressActiveStyle; // snapshot at active press
    float elapsed = 0.0f;
    bool active = false;
};

#ifdef MORPH_FEATURE_MEDIA
// One responsive `@media` breakpoint variant. Bounds are inclusive CSS
// pixels; `maxWidth < 0` means unbounded. The style is complete.
struct MediaStyle {
    int minWidth = 0;
    int maxWidth = -1;
    MorphStyle style;
    // Base element has no own color declaration. Restored with the variant
    // so descendant text and currentcolor keep following the live ancestor
    // color instead of stopping at a stale baked value.
    bool colorInherited = false;
    // Text nodes only: the variant carries its own `color`, so it must not
    // fall back to the parent's paint-time color after a resize.
    bool colorOverridden = false;
};
#endif

// ── Ancestor-hover rule (built at codegen / deserialization) ──
struct AncestorHoverRule {
    std::string ancestorTag;
    MorphStyle style;
};

// ── Ancestor-hover transition state ──
struct AncestorHoverTransition {
    MorphStyle revertStyle;  // style before ANY ancestor-hover was applied
    MorphStyle targetStyle;  // the rule's style
    float elapsed = 0.0f;
    bool active = false;
    bool applying = true;    // true = animating to target, false = animating back
    int applyCount = 0;      // number of active ancestor-hover rules
};

class MorphNode {
public:
    static MorphNode* s_lastHoveredNode;
    // Keyboard focus owner (browser-style). Set via requestFocus(), cleared
    // via blur(); KeyCb routes keys here instead of the hovered node.
    static MorphNode* s_focusedNode;
    // Mouse-drag capture (browser-style): while set, MouseMove/MouseUp go to
    // this node even when the cursor leaves its box or the window — lets
    // <input> drag-selection continue past its edges and end on release.
    static MorphNode* s_mouseCapture;
    // Node whose :active chain is currently applied (left button held down).
    // Cleared by the dtor so a release arriving after the pressed subtree was
    // deleted (e.g. a click handler swapped a conditional branch) never walks
    // freed memory.
    static MorphNode* s_activePressNode;
    // Last clicked node for double-click detection (pointer compare only,
    // never dereferenced; still cleared by the dtor so heap reuse across
    // navigations cannot forge a double-click).
    static MorphNode* s_lastClickNode;

    float x = 0, y = 0, w = 0, h = 0;
    MorphStyle style;
    // Grid stretch injection: layoutGridContainer persists stretched item
    // sizes into explicitWidth/Height (so later standalone relayouts
    // recompute them instead of collapsing to content). The flags mark
    // injected values so the next grid pass clears them before measuring
    // true content — author-declared sizes are never touched.
    bool m_gridStretchW = false;
    bool m_gridStretchH = false;
    float m_computedMargin[4] = {0}; // resolved margins after latest layout()
    // Flex parent resolved a child's used main size after grow/shrink.
    // The next layout consumes the pending override so re-resolving an
    // explicit width/height cannot silently undo the flex result.
    float m_flexUsedWidth = -1.0f;
    float m_flexUsedHeight = -1.0f;
    // Intrinsic-width cache (contentWidth): valid until any
    // layout/style mark in this subtree, which clears it up the
    // ancestor chain (see markDirty).
    float m_cachedContentW = -1.0f;
    // Last measure-pass constraints (flex/grid gathers store theirs
    // after measuring), so a clean subtree measured at identical
    // constraints can reuse its rects instead of re-laying out.
    float m_lastMeasureW = -1e9f;
    float m_lastMeasureH = -1e9f;
    float m_lastMeasureResW = -1e9f; // produced width of the last measure
    float m_lastMeasureResH = -1e9f;
    // Second measure-cache slot: gathers measure the same subtree at
    // full width and at shrink-to-fit width within one pass, so a
    // single slot thrashes (each site evicts the other's constraints).
    float m_lastMeasureW2 = -1e9f;
    float m_lastMeasureH2 = -1e9f;
    float m_lastMeasureResW2 = -1e9f;
    float m_lastMeasureResH2 = -1e9f;
    float m_lastMeasureWinW2 = -1e9f;
    float m_lastMeasureWinH2 = -1e9f;
    uint32_t m_measureVersion2 = 0xFFFFFFFFu;
    float m_lastMeasureWinW = -1e9f;
    float m_lastMeasureWinH = -1e9f;
    // Layout-affecting change counter for this subtree: bumped on the
    // marked node and every ancestor by markDirty(Layout|StyleDirty).
    // Measure reuse compares m_measureVersion against it in O(1)
    // instead of walking the subtree for dirtiness.
    uint32_t m_layoutVersion = 0;
    uint32_t m_measureVersion = 0xFFFFFFFFu;
    // Font signature per measure slot: the effective font size /
    // letter-spacing / weight the stored rects were measured under.
    // measureReusable compares fresh resolves against these (exact
    // float equality is right: same inputs, same code path) instead
    // of scanning ancestor dirty flags — ancestors are mid-layout
    // (LayoutDirty still set) whenever a gather runs, which blocked
    // reuse for every item of every dirty-path container even when
    // fonts were unchanged.
    float m_measureFontSize[2] = {-1.0f, -1.0f};
    float m_measureLetterSpacing[2] = {-1.0f, -1.0f};
    int m_measureFontWeight[2] = {-1, -1};
    // Outer-size version: bumped by the placement funnels
    // (layoutChildPlaced / layoutIfNeeded) when this node's
    // w/h/content extent actually changes across a layout. Gather
    // reuse may key on it (with exact constraints + font signature
    // + unchanged child count): a dirty-path container whose size
    // did not change keeps its stored measure valid even though a
    // descendant mark bumped m_layoutVersion, so the gather skips
    // the origin re-measure — placement still layouts the dirty
    // subtree exactly once, at its final slot. (Trade-off: if the
    // pending relayout DOES change this size, an ancestor's
    // distribution lags one frame and self-corrects; child-count
    // changes — appends/removals — bypass this path entirely.)
    uint32_t m_sizeVersion = 0;
    uint32_t m_measureSizeVersion[2] = {0xFFFFFFFFu, 0xFFFFFFFFu};
    int m_measureChildCount[2] = {-1, -1};
    struct SizeSnapshot
    {
        float w, h, cw, ch;
    };
    SizeSnapshot sizeSnapshot() const { return {w, h, contentW, contentH}; }
    void noteSizeChangedSince(const SizeSnapshot& s);
    // Paint/geometry subtree versions for O(dirty-path) committer walks.
    // markDirty(Paint|Scroll|Style) bumps m_paintVersion on the node and
    // every ancestor; layout()/final placement bumps m_geomVersion the
    // same way. layoutIfNeeded / syncPaintDirtyTree / recordPaintTree
    // stamp the versions they last walked at and prune matching clean
    // subtrees, so a commit costs O(dirty path) instead of O(tree) —
    // the scaling difference that matters on huge applications.
    uint32_t m_paintVersion = 0;
    uint32_t m_geomVersion = 0;
    uint32_t m_seenLayoutVersion = 0xFFFFFFFFu;
    // layoutIfNeeded engine-skip stamp: call constraints + flex pins
    // + signature of direct children's (sizeVersion, x, y) at the
    // last completed pass. When only a descendant is dirty and the
    // stamp still matches after recursing, this node's engine does
    // not run at all — the dirty leaf relayouts itself and nothing
    // above it re-places siblings whose geometry provably did not
    // change. Signature sums are exact change detectors here:
    // sizeVersions only increase, and float bit patterns compare
    // equal iff the positions are identical.
    float m_lifPx = 0.0f, m_lifPy = 0.0f, m_lifPw = 0.0f, m_lifPh = 0.0f;
    float m_lifPinW = -1e9f, m_lifPinH = -1e9f;
    uint64_t m_lifChildSizeSig = 0;
    bool m_lifStampValid = false;
    uint64_t childSizeSig() const
    {
        uint64_t s = (uint64_t)children.size() * 0x9E3779B97F4A7C15ULL;
        for (auto* c : children)
        {
            uint32_t xb = 0, yb = 0;
            static_assert(sizeof(float) == sizeof(uint32_t));
            __builtin_memcpy(&xb, &c->x, sizeof(uint32_t));
            __builtin_memcpy(&yb, &c->y, sizeof(uint32_t));
            s += (uint64_t)(c->m_sizeVersion + 1u) * 0xBF58476D1CE4E5B9ULL;
            s += (uint64_t)xb * 0x94D049BB133111EBULL;
            s += (uint64_t)yb * 0x2545F4914F6CDD1DULL;
        }
        return s;
    }
    uint32_t m_seenGeomVersion = 0xFFFFFFFFu;
    uint32_t m_seenSyncPaintVersion = 0xFFFFFFFFu;
    uint32_t m_seenPaintVersion = 0xFFFFFFFFu;
    // Forge committer walk stamps: paintBefore collection, animation
    // scan (with cached subtree running count), and the damage walk
    // (merged prevRect update). Pruned when the relevant subtree
    // version chain has not moved since the last visit — forge
    // commits then cost O(dirty path), not O(tree) walks.
    uint32_t m_forgePaintSeen = 0xFFFFFFFFu;
    // Flatten resolve cache: corner radii / border radius+width /
    // resolved shadows for this node's box, keyed on (w, h, layout+
    // paint versions, effective + root font, viewport size). Style
    // mutations always mark Layout or Paint, both in the key, so a
    // hit means the resolves would reproduce identically.
    float m_flatRadii[4] = {0, 0, 0, 0};
    float m_flatBorderRadius = 0.0f;
    float m_flatBorderWidth = 0.0f;
    float m_flatBorderWidths[4] = {0, 0, 0, 0};
#ifdef MORPH_FEATURE_SHADOW
    BoxShadow m_flatShadows[MORPH_SHADOW_MAX] = {};
    int m_flatShadowCount = 0;
    bool m_flatShadowSet = false;
#endif
    float m_flatCacheW = -1e9f, m_flatCacheH = -1e9f;
    float m_flatCacheFont = -1.0f, m_flatCacheRootFont = -1.0f;
    float m_flatCacheWinW = -1e9f, m_flatCacheWinH = -1e9f;
    uint32_t m_flatCacheLayVer = 0xFFFFFFFFu;
    uint32_t m_flatCachePaintVer = 0xFFFFFFFFu;
    bool m_flatCacheValid = false;
    // subtreeMayMove memo (flatten offscreen-clip culling): valid
    // while m_paintVersion is unchanged — transition/anim
    // start/tick/finish all paint-mark, and descendant marks bump
    // ancestors' paint versions, so the key is sound.
    mutable uint32_t m_mayMoveCacheVer = 0xFFFFFFFFu;
    mutable bool m_mayMoveCacheVal = false;
    // update()-walk pruning memos (same paint-version keying): the
    // pump's per-frame update()/isAnimating()/nextUpdateDelay()
    // walks prune subtrees with no time-driven work in O(1) instead
    // of recursing the whole tree every pump. Sound because every
    // tick-work activation paint-marks the activating node (state/
    // ancestor transition starts, startAnimation, scroll-target sets,
    // focus changes, style writes) and paint marks bump every
    // ancestor's m_paintVersion — a stale cache can therefore never
    // hide work that appeared since it was taken. While tick work
    // runs it paint-marks per tick, so caches on the ticking path
    // recompute in O(changed path) and static subtrees stay pruned.
    mutable uint32_t m_tickCacheVer = 0xFFFFFFFFu;
    mutable bool m_tickCacheVal = false;
    mutable uint32_t m_schedCacheVer = 0xFFFFFFFFu;
    mutable bool m_schedCacheVal = false;
    uint32_t m_forgeAnimSeen = 0xFFFFFFFFu;
    int m_forgeAnimCount = 0;
    uint32_t m_forgeDmgGeom = 0xFFFFFFFFu;
    uint32_t m_forgeDmgPaint = 0xFFFFFFFFu;
    // Maintained subtree node count (add/removeChild adjust this and
    // every ancestor), so committers get the tree size in O(1) instead
    // of a full countNodes walk per commit.
    int m_subtreeSize = 1;
    void bumpPaintVersionChain();
    void bumpGeomVersionChain();
    int subtreeSize() const { return m_subtreeSize; }
    // Add delta to this node's and every ancestor's subtree size.
    // For child-list swaps that bypass addChild/removeChild.
    void adjustSubtreeSize(int delta);
    // Last final-placement slot (see layoutChildPlaced): the pre-margin
    // origin + constraints a parent engine placed this node with, the
    // flex pins in force, and the box it produced. A clean subtree
    // re-placed into the identical slot (same constraints/pins/result)
    // only translates — no layout work at all.
    float m_placeSlotX = 0.0f, m_placeSlotY = 0.0f;
    float m_placeSlotW = -1e9f, m_placeSlotH = -1e9f;
    float m_placePostW = -1e9f, m_placePostH = -1e9f;
    float m_placePostX = 0.0f, m_placePostY = 0.0f;
    float m_placeFlexW = -1e9f, m_placeFlexH = -1e9f;
    bool m_placeApplyMargins = false;
    // Resolved box metrics after latest layout(): font size, padding and
    // the last relative offset. Relative/font/viewport units in the style
    // resolve against layout context, so paint and intrinsic sizing read
    // these instead of re-resolving (or resolving against no base).
    mutable float m_computedFontSize = -1.0f; // < 0 = not yet resolved
    float m_computedPadding[4] = {0};
    // Element font / root font / viewport unit environment for one
    // resolution. pctBase is the caller's `%` base (CB dimension).
    UnitEnv unitEnv(float pctBase, Renderer* r) const;
    float parentFontSize() const;
    float rootFontSize() const;
    // Resolve style.fontSize (em/% vs parent, rem vs root) and store it.
    float computeFontSize(Renderer* r) const;
    float resolvedFontSize(Renderer* r) const {
        return m_computedFontSize >= 0.0f ? m_computedFontSize : computeFontSize(r);
    }
    // Effective letter-spacing in px. Letter-spacing inherits, but the text
    // node usually carries no own declaration, so look up the chain at paint
    // time. This also makes responsive/hover changes on an ancestor visible
    // to descendant text without emitting per-text breakpoint variants.
    float resolvedLetterSpacing(Renderer* r) const {
        const MorphNode* src = this;
        while (src) {
            if (src->style.letterSpacingSet) {
                // Resolve em/rem against the declaring element, not the text
                // run, while still using this node's width as the pct base.
                return resolveUnits(src->style.letterSpacing, src->unitEnv(w, r));
            }
            src = src->parent;
        }
        return 0.0f;
    }
    // Font-weight inherits. Text runs resolve it at paint time so a
    // responsive/hover weight on a wrapper reaches descendant text.
    CSS::FontWeight resolvedFontWeight() const {
        const MorphNode* src = this;
        while (src) {
            if (src->style.fontWeight != CSS::FontWeight::Normal)
                return src->style.fontWeight;
            src = src->parent;
        }
        return CSS::FontWeight::Normal;
    }
    // Effective `white-space` (inherited): true when this node or the
    // nearest ancestor declaring it says nowrap/pre (no soft wrapping).
    bool whiteSpaceNoWrap() const {
        for (const MorphNode* src = this; src; src = src->parent) {
            const std::string& ws = src->style.whiteSpace;
            if (!ws.empty() && ws != "normal")
                return ws == "nowrap" || ws == "pre";
        }
        return false;
    }
    // Nearest explicitly declared color on the live ancestor chain. Baked
    // inherited colors carry m_colorInherited and are skipped, so outline
    // currentcolor follows a parent that changed color via @media/hover.
    const float* effectiveColor() const {
        const float* fallback = style.color;
        for (const MorphNode* src = this; src; src = src->parent) {
            const float* c = src->style.color;
            fallback = c;
            bool nonDefault = c[0] != 0.0f || c[1] != 0.0f
                              || c[2] != 0.0f || c[3] != 1.0f;
            if (nonDefault && !src->m_colorInherited)
                return c;
        }
        return fallback;
    }
    // Paint-time resolutions (flatten/paint run post-layout, so the
    // computed font is fresh; ch/ex measure without a renderer falls
    // back to 0.5em). `%` radii resolve against the own box width.
#ifdef MORPH_FEATURE_BORDER
    float resolvedBorderWidth() const;
#endif
    void resolvedRadii(float out[4], bool snap) const;
    void resolvedControlRadii(float out[4], bool snap) const;
    MorphStyle* hoverStyle = nullptr; // allocated only when :hover rules exist
    MorphStyle* activeStyle = nullptr; // allocated only when :active rules exist
#ifdef MORPH_FEATURE_MEDIA
    // Width-based @media variants (empty for non-responsive nodes). The
    // runtime picks one at layout time and re-picks when the window resizes.
    std::vector<MediaStyle> mediaStyles;
    int m_mediaStyleIndex = -2;
    void applyResponsiveStyles(float viewportWidth);
    // Cached computed font sizes depend on ancestor styles. Responsive
    // variant swaps invalidate the subtree so text re-inherits a changed
    // font-size/font-weight from its wrapper.
    void invalidateFontCacheSubtree() {
        m_computedFontSize = -1.0f;
        for (MorphNode* child : children)
            child->invalidateFontCacheSubtree();
    }
#endif

#ifdef MORPH_FEATURE_POSITION
    // ── Positioned-element layout context ──────────────────
    // Containing block for THIS node's own absolute positioning = padding box
    // of the nearest positioned ancestor (window coords). Set by the parent
    // before layout; a positioned node overwrites it with its own padding box.
    float m_absCbX = 0, m_absCbY = 0, m_absCbW = 0, m_absCbH = 0;
    // Static position (window coords): the flow slot this out-of-flow box
    // would occupy. Set by the parent from laid-out siblings before
    // layout; used wherever the corresponding offset is auto.
    float m_staticX = 0, m_staticY = 0;
    // True when this node is (or contains) position:fixed. Set during
    // layout; lets flatten/render/hit-test exempt the fixed subtree from
    // ancestor scroll offsets and overflow clips (viewport-locked).
    bool m_subtreeHasFixed = false;
    // Last applied relative offset (0 unless position:relative). Lets
    // layoutIfNeeded() re-pass the unoffset flow slot: layout() would
    // otherwise add the offset onto the already-offset box.
    float m_relOffX = 0, m_relOffY = 0;
    // Viewport size (for `fixed` positioning and the initial containing block).
    float m_winW = 0, m_winH = 0;
    // Normal-flow position after relative offset, before any sticky clamp.
    float m_flowX = 0, m_flowY = 0;

    bool isPositioned() const { return style.position != CSS::Position::Static; }
    // True when a transformed ancestor sits above this node. A transform
    // makes that ancestor the containing block for fixed descendants (no
    // filter/perspective in the engine, so transform alone decides), and
    // they keep scrolling with its content — scroll/clip exemption stays
    // off for them.
    bool hasTransformedAncestor() const {
#ifdef MORPH_FEATURE_TRANSFORM
        for (const MorphNode* p = parent; p; p = p->parent)
            if (p->style.transformSet) return true;
#endif
        return false;
    }
    MorphNode* nearestScrollContainer() {
        for (MorphNode* p = parent; p; p = p->parent)
            if (p->scrollXEnabled || p->scrollYEnabled) return p;
        return nullptr;
    }
    void applySticky();
    void updateStickySubtree();
#endif

    // ── Paint order ──────────────────────────────────────────────────
    // Returns the parent's children in CSS stacking order. Always available
    // (widgets call it unconditionally); with MORPH_FEATURE_ZINDEX it resolves
    // a cached reordering, otherwise it degrades to DOM order (children).
    const std::vector<MorphNode*>& paintOrder();
#ifdef MORPH_FEATURE_ZINDEX
    // ── Paint-order cache (CSS 2.1 stacking layers) ──────────────
    // Rebuilt lazily; invalidated on child list changes and runtime z-index
    // style changes.
    std::vector<MorphNode*> m_paintOrder;
    bool m_paintOrderValid = false;
    void ensurePaintOrder();
    // A node can participate in an ancestor's stacking context, so clearing
    // a cache must walk all the way up: a hoisted popup changes both its DOM
    // parent's and the stacking-context ancestor's cached order.
    void invalidatePaintOrder() {
        for (MorphNode* n = this; n; n = n->parent) n->m_paintOrderValid = false;
    }
    // True when this node starts a new CSS stacking context (root, positioned
    // with z-index, fixed/sticky, transformed or translucent).
    bool createsStackingContext() const;
    // Where this node paints: its DOM parent, or the nearest stacking-context
    // ancestor when it is a positioned participant that can escape its
    // non-stacking ancestors without crossing a clip/scroll boundary.
    MorphNode* paintParent() const;
#else
    // No cached order to invalidate when z-index is compiled out.
    void invalidatePaintOrder() {}
#endif

    // Transition config (0 duration = no transition, instant snap)
    float m_transitionDuration = 0.0f;
    Easing m_transitionEasing = Easing::EaseInOut;

    std::string nodeId;
    MorphNode* parent = nullptr;
    std::vector<MorphNode*> children;
    bool focused = false;
    bool m_colorInherited = false;
    // Text nodes only: paint with this node's own color instead of walking
    // ancestors. Restored per responsive variant.
    bool m_colorOverridden = false;
    // False when this text run shares its line with other text runs: the
    // renderer then uses one content-independent (em-box) baseline for all
    // of them instead of optically centering each run's own ink (which puts
    // siblings like "Cheers: " and "0" on slightly different baselines).
    bool m_centerInk = true;
    NodeType type = NodeType::Div;
    // Scroll state (always present — zero overhead when unused).
    // Both axes scroll independently like browsers: vertical uses scrollY
    // against contentH, horizontal uses scrollX against contentW.
    float scrollX = 0;
    float scrollY = 0;
    // Glide targets for `scroll-behavior: smooth`: the wheel advances the
    // target and each frame eases the rendered offset toward it. Direct
    // manipulation (thumb drag) and layout clamps keep both in sync, so
    // `auto` boxes never observe a stale target.
    float scrollTargetX = 0;
    float scrollTargetY = 0;
    float contentW = 0;
    float contentH = 0;
    bool scrollXEnabled = false;
    bool scrollYEnabled = false;
    bool scrollThumbHover = false;
    bool scrollDragging = false;
    // Drag axis: false = vertical thumb, true = horizontal thumb.
    bool scrollDragX = false;
    float scrollDragStartX = 0;
    float scrollDragStartY = 0;
    float scrollDragStartVal = 0;
    // Advance an in-progress thumb drag to the given point (window coords).
    // Absolute from the grab point, so out-of-box/out-of-window moves
    // through the capture path land exactly where the cursor is.
    void scrollDragTo(float ex, float ey);
    // Wheel scroll for one chaining level: consumes scrollable axes into
    // the event, leaving the remainder for ancestors (see events.cpp).
    void scrollWheel(MorphEvent& e);
    // Ease rendered offsets toward the smooth-scroll targets. Called every
    // frame from update(); marks paint-dirty while gliding so frames keep
    // coming, and goes quiet once snapped. Virtual so controls with their
    // own internal scroll offset (textareas) share the same cadence.
#ifdef MORPH_FEATURE_SCROLL
    virtual void updateSmoothScroll(float dt);
#endif
    // Scroll/clip predicates shared by the retained (window) and immediate
    // (ui/) render paths, resolved against the given box size. Unconditional:
    // the state they read costs nothing when scrolling is unused.
    bool scrollsVertically(float boxH) const { return scrollYEnabled && contentH > boxH; }
    bool scrollsHorizontally(float boxW) const { return scrollXEnabled && contentW > boxW; }
    bool clipsOverflowBox() const {
        return CSS::clipsOverflow(style.overflowX) || CSS::clipsOverflow(style.overflowY);
    }
    float effScrollX(float boxW) const { return scrollsHorizontally(boxW) ? scrollX : 0.0f; }
    float effScrollY(float boxH) const { return scrollsVertically(boxH) ? scrollY : 0.0f; }
    // Scrollbar thumb for a track of length trackLen (window coords):
    // outputs clamp into [0, trackLen] and fill the track when content
    // fits (overflow:scroll without overflow). Single source of truth
    // for paint and hit-testing geometry.
    void hScrollThumb(float trackLen, float* pos, float* size) const {
        float t = (contentW > 0.0f) ? (trackLen / contentW) * trackLen : trackLen;
        if (t > trackLen) t = trackLen;
        float p = 0.0f;
        if (scrollXEnabled && contentW > w)
            p = (scrollX / (contentW - w)) * (trackLen - t);
        if (p < 0.0f) p = 0.0f;
        if (p + t > trackLen) p = trackLen - t;
        *pos = p;
        *size = t;
    }
    void vScrollThumb(float trackLen, float* pos, float* size) const {
        float t = (contentH > 0.0f) ? (trackLen / contentH) * trackLen : trackLen;
        if (t > trackLen) t = trackLen;
        float p = 0.0f;
        if (scrollYEnabled && contentH > h)
            p = (scrollY / (contentH - h)) * (trackLen - t);
        if (p < 0.0f) p = 0.0f;
        if (p + t > trackLen) p = trackLen - t;
        *pos = p;
        *size = t;
    }

    // ── Programmatic scroll surface (morphRef handles) ────────────
    // Boxes scroll their children through scrollX/scrollY. Text controls
    // keep their own offsets instead, so handles resolve the same API
    // through these virtuals rather than poking at generic fields.
    virtual float scrollTopValue() const { return scrollY; }
    virtual float scrollLeftValue() const { return scrollX; }
    virtual float scrollWidthValue() const { return contentW; }
    virtual float scrollHeightValue() const { return contentH; }
    virtual float scrollViewportWidth() const { return w; }
    virtual float scrollViewportHeight() const { return h; }
    virtual bool scrollableY() const { return scrollYEnabled; }
    // ── Agent-bridge semantic surface (agent/agent_semantic.cpp) ──
    // Widget facts the semantic tree needs (role/name/value/disabled)
    // resolved through one virtual instead of RTTI/downcasts (app builds
    // run -fno-rtti), mirroring the morphRef scroll surface above.
    // Defaults: no override — the semantic walk falls back to NodeType.
    struct AgentInfo
    {
        std::string role;   // empty = derive from NodeType
        std::string name;   // empty = derive from text content
        std::string value;  // valid when hasValue
        bool hasValue = false;
        bool disabled = false;
        bool password = false; // value is sensitive (already redacted by the widget)
    };
    virtual AgentInfo agentInfo() const { return {}; }
    virtual bool scrollableX() const { return scrollXEnabled; }
    /// Where the box will settle once an in-flight smooth glide finishes.
    /// Instant updates keep the target synced with the rendered offset, so
    /// both accessors return the live offset when nothing is gliding.
    virtual float scrollTargetLeftValue() const { return scrollTargetX; }
    virtual float scrollTargetTopValue() const { return scrollTargetY; }
    /// True when a scroll call should glide: explicit "smooth" always does,
    /// explicit "instant" never does, and "auto" follows the computed CSS
    /// `scroll-behavior` on this box.
    bool smoothScrollFor(ScrollBehavior behavior) const {
#ifdef MORPH_FEATURE_SCROLL
        if (behavior == ScrollBehavior::Smooth) return true;
        if (behavior == ScrollBehavior::Instant) return false;
        return style.scrollBehaviorSmooth;
#else
        (void)behavior;
        return false;
#endif
    }
    /// Positional morphRef scroll calls resolve with "auto" behavior, so CSS
    /// `scroll-behavior: smooth` controls them unless a call overrides it.
    virtual void setScrollOffset(float nx, float ny) {
        setScrollOffsetWithBehavior(nx, ny, ScrollBehavior::Auto);
    }
    virtual void setScrollOffsetWithBehavior(float nx, float ny, ScrollBehavior behavior) {
        const float maxX =
            scrollableX() ? std::max(0.0f, scrollWidthValue() - scrollViewportWidth()) : 0.0f;
        const float maxY =
            scrollableY() ? std::max(0.0f, scrollHeightValue() - scrollViewportHeight()) : 0.0f;
        nx = std::clamp(nx, 0.0f, maxX);
        ny = std::clamp(ny, 0.0f, maxY);
        if (smoothScrollFor(behavior)) {
            if (scrollTargetX == nx && scrollTargetY == ny) return;
            scrollTargetX = nx;
            scrollTargetY = ny;
            if (nx != scrollX || ny != scrollY) {
                markDirty(PaintDirty);
                for (auto* c : children) c->markDirty(PaintDirty);
            }
            return;
        }
        // Instant jump also cancels any in-flight glide (even when landing on
        // the current rendered offset).
        scrollTargetX = nx;
        scrollTargetY = ny;
        if (nx == scrollX && ny == scrollY) return;
        scrollX = nx;
        scrollY = ny;
        markDirty(PaintDirty);
        for (auto* c : children) c->markDirty(PaintDirty);
#ifdef MORPH_FEATURE_POSITION
        updateStickySubtree();
#endif
    }

    // True while this node has an active hover/programmatic transition (no propagation)
    bool m_isTransitioning = false;
    // True when active transition changes layout-affecting properties (size, margin, padding, etc.)
    bool m_hasLayoutTransition = false;

    // Dirty rendering state
    uint8_t m_dirtyFlags = Clean | LayoutDirty | PaintDirty;

    void markDirty(DirtyFlag f);
    void clearDirty(DirtyFlag f) { m_dirtyFlags &= ~f; }
    bool isDirty(DirtyFlag f) const { return (m_dirtyFlags & f) != 0; }
    bool isFullyClean() const
    {
        if (m_dirtyFlags != Clean) return false;
        for (auto* c : children)
            if (!c->isFullyClean()) return false;
        return true;
    }

    // Time-driven work owned by THIS node only (active transitions,
    // running animations, smooth-scroll glide, CSS animations).
    // Overrides add node-specific tick needs (caret blink, SVG element
    // sampler, select popup). subtreeTickWork() memoizes the
    // whole-subtree answer on m_paintVersion (see m_tickCacheVer) so
    // update()/isAnimating() prune static subtrees in O(1).
    virtual bool localTickWork() const;
    bool subtreeTickWork() const;
#ifdef MORPH_FEATURE_ANIMATION
    bool cssAnimTickPending() const;
#endif

    // True while time-driven work needs update() every frame (transitions,
    // keyframe animations, smooth scrolling). Unlike the dirty flags this
    // survives a commit: the main loop uses it to decide whether to keep the
    // 60 Hz cadence or block until an event. Equivalent to the subtree
    // tick predicate: the transitioning flags are recomputed from the
    // same active states every tick, and smooth-scroll-in-progress is
    // part of the predicate.
    virtual bool isAnimating() const
    {
        return subtreeTickWork();
    }

    // This node schedules its own sparse time-based work (caret blink
    // deadline). subtreeHasSchedule() memoizes existence subtree-wide
    // on m_paintVersion so nextUpdateDelay() prunes static subtrees.
    virtual bool localHasSchedule() const { return false; }
    bool subtreeHasSchedule() const;

    // Shortest delay until this subtree needs update() for sparse time-based
    // work (a focused input's caret blink). -1 = nothing scheduled.
    virtual double nextUpdateDelay() const
    {
        double best = -1.0;
        for (auto* c : children)
        {
            if (!c->subtreeHasSchedule()) continue;
            const double d = c->nextUpdateDelay();
            if (d >= 0.0 && (best < 0.0 || d < best)) best = d;
        }
        return best;
    }

    // Geometry that was current when this node's display list was last
    // recorded. After a layout pass these are compared against the live box:
    // only nodes whose absolute position/size (or scrollport) actually changed
    // need to re-record their display list and repaint, instead of every node
    // that merely ran layout. flatten() bakes absolute coordinates into the
    // recorded ops, so any moved box MUST be re-recorded to stay correct.
    float m_lastPaintX = 0.0f, m_lastPaintY = 0.0f;
    float m_lastPaintW = 0.0f, m_lastPaintH = 0.0f;
    float m_lastPaintContentH = 0.0f;
    float m_lastPaintContentW = 0.0f;
    float m_lastPaintScrollX = 0.0f;
    float m_lastPaintScrollY = 0.0f;
    bool m_lastPaintScrollXEnabled = false;
    bool m_lastPaintScrollYEnabled = false;
    bool m_hasPaintedOnce = false;
    // Effective (inherited) color at last recorded paint: display-list
    // ops bake currentColor-derived colors, so an ancestor color change
    // must re-record descendants even when their geometry is unchanged.
    float m_lastPaintEffColor[4] = {0.0f, 0.0f, 0.0f, 0.0f};
    // Snapshot the live box/color against the last recorded paint.
    // Returns true when the snapshot changed (geometry, scrollport or
    // effective color): the committer walk force-descends after a
    // change so descendants re-check their own snapshots (a parent
    // color change alters every descendant's effective color).
    bool syncPaintDirtyAfterLayout();

    // `applyMargins=false` is used by flex after it has already folded the
    // item's margins into its position; applying them again would double gaps.
    virtual void layout(float px, float py, float parentW, float parentH,
                        Renderer* r = nullptr, bool applyMargins = true);
    virtual void draw(Renderer& r) = 0;
    // How far this node's painting extends beyond its border box
    // (left, top, right, bottom) — e.g. a range thumb taller than
    // the track box. Retained-damage renderers expand damage by
    // this so overflow pixels repaint instead of ghosting.
    virtual void paintOverflow(float& l, float& t, float& r, float& b) const
    {
        l = t = r = b = 0.0f;
    }
    virtual void update(float dt);
    virtual void setText(const std::string&) {}

    // Runtime class name tracking (for dev-mode reactive className)
    std::string className;
    void setClassName(const std::string& c) {
        if (className == c) return;
        className = c;
        markDirty(PaintDirty);
    }

    // ── Dynamic class application ────────────────────────────────
    // Generated reactive-class effects bracket their token-presence
    // checks with beginDynamicClassApply(): the first call snapshots
    // the build-time base style, later calls restore it so classes
    // that left the className un-apply cleanly (browser cascade).
    MorphStyle m_dynamicClassBase;
    bool m_dynamicClassBaseSet = false;
    void beginDynamicClassApply() {
        if (!m_dynamicClassBaseSet) {
            m_dynamicClassBase = style;
            m_dynamicClassBaseSet = true;
        } else {
            style = m_dynamicClassBase;
        }
    }

    std::function<void(JsObject)> onClick;
    std::function<void(JsObject)> onDoubleClick;
    std::function<void(JsObject)> onMouseDown;
    std::function<void(JsObject)> onMouseUp;
    std::function<void(JsObject)> onMouseMove;
    std::function<void(JsObject)> onMouseEnter;
    std::function<void(JsObject)> onMouseLeave;
    std::function<void(JsObject)> onContextMenu;
    std::function<void(JsObject)> onPointerDown;
    std::function<void(JsObject)> onPointerMove;
    std::function<void(JsObject)> onPointerUp;
    std::function<void(JsObject)> onWheel;
    std::function<void(JsObject)> onKeyDown;
    std::function<void(JsObject)> onKeyUp;
    std::function<void(JsObject)> onChange;
    std::function<void(JsObject)> onInput;
    std::function<void(JsObject)> onFocus;
    std::function<void(JsObject)> onBlur;

    // ── Keyboard focus model (browser-style) ────────────────────
    // Nodes opt out (disabled inputs) by overriding focusable().
    virtual bool focusable() const {
        return style.display != CSS::Display::None;
    }
    // Gives this node keyboard focus. The previously focused node gets
    // blurred first; Focus/Blur handlers fire around the swap. Blur runs
    // before the switch (like browsers), so a blur handler that moves
    // focus elsewhere wins and this request is dropped.
    void requestFocus() {
        if (s_focusedNode == this) {
            if (!focused) {
                focused = true;
                markDirty(PaintDirty);
            }
            return;
        }
        if (!focusable()) return;
        MorphNode* old = s_focusedNode;
        if (old) {
            old->focused = false;
            old->markDirty(PaintDirty);
            if (old->onBlur) {
                MorphEvent be;
                be.type = EventType::Blur;
                old->onBlur(buildEventJs(be));
            }
            if (s_focusedNode != old) return;
        }
        s_focusedNode = this;
        focused = true;
        markDirty(PaintDirty);
        if (onFocus) {
            MorphEvent fe;
            fe.type = EventType::Focus;
            onFocus(buildEventJs(fe));
        }
    }
    // Releases keyboard focus if this node currently holds it.
    void blur() {
        if (s_mouseCapture == this)
            s_mouseCapture = nullptr;
        if (s_focusedNode != this) { focused = false; return; }
        s_focusedNode = nullptr;
        focused = false;
        markDirty(PaintDirty);
        if (onBlur) {
            JsObject evt;
            evt.set("type", JsString("blur"));
            onBlur(evt);
        }
    }

    // Key-routing hook for focused nodes. Called from KeyCb BEFORE the
    // normal hovered-node dispatch; returning true consumes the event.
    virtual bool onKeyEvent(const MorphEvent& e) { (void)e; return false; }
    // Text-input hook (GLFW char callback): receives Unicode codepoints
    // with shift/dead-key handling already applied.
    virtual void onTextChar(unsigned int codepoint) { (void)codepoint; }

    // {id, type} identity object for target/currentTarget/relatedTarget.
    JsObject targetJs() {
        JsObject target;
        target.set("id", JsString(nodeId));
        target.set("type", JsString(toString(type)));
        return target;
    }

    // React-style event object for handler callbacks. Legacy x/y stay
    // (clientX/clientY alias them); key is the printable string;
    // target/currentTarget carry {id, type} (no bubbling: both are this).
    JsObject buildEventJs(const MorphEvent& e) {
        JsObject evt;
        evt.set("x", JsNumber(e.x));
        evt.set("y", JsNumber(e.y));
        evt.set("clientX", JsNumber(e.x));
        evt.set("clientY", JsNumber(e.y));
        evt.set("offsetX", JsNumber(e.x - x));
        evt.set("offsetY", JsNumber(e.y - y));
        float pageX = e.x;
        float pageY = e.y;
        for (MorphNode* p = parent; p; p = p->parent) pageY += p->scrollY;
        for (MorphNode* p = parent; p; p = p->parent) pageX += p->scrollX;
        evt.set("pageX", JsNumber(pageX));
        evt.set("pageY", JsNumber(pageY));
        const auto ms = std::chrono::duration<double, std::milli>(
            std::chrono::steady_clock::now().time_since_epoch()).count();
        evt.set("timeStamp", JsNumber((float)ms));
        evt.set("button", JsNumber(e.button));
        evt.set("buttons", JsNumber(e.buttons));
        evt.set("detail", JsNumber(e.detail));
        evt.set("key", JsString(e.key));
        evt.set("code", JsString(e.code));
        evt.set("repeat", JsBoolean(e.repeat));
        evt.set("scroll", JsNumber(e.scroll));
        evt.set("deltaY", JsNumber(e.scroll));
        evt.set("deltaX", JsNumber(e.scrollX));
        evt.set("ctrlKey", JsBoolean((e.mods & 0x02) != 0));
        evt.set("shiftKey", JsBoolean((e.mods & 0x01) != 0));
        evt.set("altKey", JsBoolean((e.mods & 0x04) != 0));
        evt.set("metaKey", JsBoolean((e.mods & 0x08) != 0));
        JsObject target = targetJs();
        evt.set("target", target);
        evt.set("currentTarget", target);
        evt.set("relatedTarget", JsNull{});
        evt.set("pointerId", JsNumber(1));
        evt.set("pointerType", JsString("mouse"));
        evt.set("isPrimary", JsBoolean(true));
        {
            const char* tn = "unknown";
            switch (e.type) {
                case EventType::Click: tn = "click"; break;
                case EventType::DoubleClick: tn = "dblclick"; break;
                case EventType::MouseMove: tn = "mousemove"; break;
                case EventType::MouseDown: tn = "mousedown"; break;
                case EventType::MouseUp: tn = "mouseup"; break;
                case EventType::KeyUp: tn = "keyup"; break;
                case EventType::KeyDown: tn = "keydown"; break;
                case EventType::Scroll: tn = "scroll"; break;
                case EventType::Resize: tn = "resize"; break;
                case EventType::Focus: tn = "focus"; break;
                case EventType::Blur: tn = "blur"; break;
                case EventType::MouseEnter: tn = "mouseenter"; break;
                case EventType::MouseLeave: tn = "mouseleave"; break;
                case EventType::ContextMenu: tn = "contextmenu"; break;
                case EventType::PointerDown: tn = "pointerdown"; break;
                case EventType::PointerMove: tn = "pointermove"; break;
                case EventType::PointerUp: tn = "pointerup"; break;
            }
            evt.set("type", JsString(tn));
        }
        return evt;
    }

    // <viewport> control hook (app::viewport::setVisible): no-op for
    // plain nodes; ViewportNode overrides. (Virtual, not dynamic_cast —
    // builds run -fno-rtti.)
    virtual void onViewportSetVisible(bool) {}

    virtual bool onEvent(MorphEvent& e) {
        JsObject evt = buildEventJs(e);
        if (e.type == EventType::Click && onClick) {
            onClick(evt);
            return true;
        }
        if (e.type == EventType::DoubleClick && onDoubleClick) {
            onDoubleClick(evt);
            return true;
        }
        if (e.type == EventType::MouseDown && onMouseDown) {
            onMouseDown(evt);
            return true;
        }
        if (e.type == EventType::MouseUp && onMouseUp) {
            onMouseUp(evt);
            return true;
        }
        if (e.type == EventType::MouseMove && onMouseMove) {
            onMouseMove(evt);
            return true;
        }
        if (e.type == EventType::KeyDown && onKeyDown) {
            onKeyDown(evt);
            return true;
        }
        if (e.type == EventType::KeyUp && onKeyUp) {
            onKeyUp(evt);
            return true;
        }
        if (e.type == EventType::ContextMenu && onContextMenu) {
            onContextMenu(evt);
            return true;
        }
        if (e.type == EventType::PointerDown && onPointerDown) {
            onPointerDown(evt);
            return true;
        }
        if (e.type == EventType::PointerMove && onPointerMove) {
            onPointerMove(evt);
            return true;
        }
        if (e.type == EventType::PointerUp && onPointerUp) {
            onPointerUp(evt);
            return true;
        }
        if (e.type == EventType::Scroll && onWheel) {
            onWheel(evt);
            return true;
        }
        return false;
    }
    virtual void onHover(bool state);
    virtual void onActive(bool state);

    // ── Combined hover/active state transition ──
    HoverTransition* m_stateTransition = nullptr;
    void updateStateTransition(float dt);
    bool m_hoverState = false;  // current :hover state
    bool m_activeState = false; // current :active state
    // Cancel any in-flight hover/active state transition. Reactive style
    // effects call this after writing style values so a stale state
    // animation (snapshotted before the effect ran) cannot clobber the
    // effect's value.
    void interruptStateTransitions();
    static void interpolateStyles(MorphStyle& out, const MorphStyle& a,
                                  const MorphStyle& b, float t);

    // ── Ancestor-hover rules + transitions ──
    std::vector<AncestorHoverRule> m_ancestorHoverRules;
    AncestorHoverTransition* m_ancestorHoverTransition = nullptr;
    void _applyAncestorHover(bool state);
    void updateAncestorHoverTransition(float dt);

    // ── Ancestor-active rules + transitions ──
    std::vector<AncestorHoverRule> m_ancestorActiveRules;
    AncestorHoverTransition* m_ancestorActiveTransition = nullptr;
    void _applyAncestorActive(bool state);
    void updateAncestorActiveTransition(float dt);

    void startAnimation(AnimProperty prop, float to, float duration, Easing easing = Easing::Linear);

    virtual float contentWidth(Renderer* r);
    // Min-content sizes (flex/grid automatic minimums, CSS Flexbox
    // §4.5): content-based, deliberately ignoring explicit sizes.
    // Width uses the renderer for text measuring; height is
    // font-signatures only. Defaults mirror computeContentWidth's
    // structure with explicit sizes dropped; text overrides measure
    // the longest word / single line.
    virtual float minContentWidth(Renderer* r);
    virtual float minContentHeight();
    // Uncached intrinsic-width computation behind contentWidth().
    float computeContentWidth(Renderer* r);
    virtual bool isWhitespaceOnly() const { return false; }
    virtual bool isTextRun() const { return false; }
    // `<br>`: forces the inline positioner onto a fresh line.
    virtual bool isLineBreak() const { return false; }
    // Extra left inset for list markers placed inside the content box.
    virtual float contentInsetLeft(Renderer*) { return 0.0f; }
    // Browser-style focus forwarding (labels point at their control).
    virtual MorphNode* focusTarget() { return nullptr; }
    // Ordinal seed for `<ol start>`; only read by list-item markers.
    int listStart = 1;
    bool listStartSet = false;
    // Synthetic wrappers (list reconciliation containers) generate no box of
    // their own: flex layout treats their children as direct items so CSS
    // `align-self`, `gap`, and cross-axis sizing still apply to the items.
    virtual bool isLayoutTransparent() const { return false; }
    // True for text/expression runs holding no characters: they measure
    // zero instead of falling back to the full container width.
    virtual bool isEmptyText() const { return false; }
    // Raw text for word-splitting during line breaking (empty by default).
    virtual std::string textContent() const { return {}; }
    MorphNode* hitTest(float ex, float ey);
    // Recursive hit test carrying the inverse accumulated transform
    // (nullptr when no transform is compiled, else the identity for the
    // root). Screen coords are mapped into each node's local space.
    virtual MorphNode* hitTestImpl(float ex, float ey, const float* accInv);
    void addChild(MorphNode* child) {
        children.push_back(child);
        child->parent = this;
        adjustSubtreeSize(child->m_subtreeSize);
        child->markDirty(LayoutDirty);
        child->markDirty(PaintDirty);
#ifdef MORPH_FEATURE_ZINDEX
        invalidatePaintOrder();
#endif
    }
    void removeChild(MorphNode* child) {
        auto it = std::find(children.begin(), children.end(), child);
        if (it != children.end()) {
            adjustSubtreeSize(-child->m_subtreeSize);
            children.erase(it);
            child->parent = nullptr;
            markDirty(SubtreeDirty);
#ifdef MORPH_FEATURE_ZINDEX
            invalidatePaintOrder();
#endif
        }
    }
    void removeAllChildren() {
        int removed = 0;
        for (auto* c : children) removed += c->m_subtreeSize;
        if (removed != 0) adjustSubtreeSize(-removed);
        for (auto* c : children) c->parent = nullptr;
        children.clear();
        markDirty(SubtreeDirty);
#ifdef MORPH_FEATURE_ZINDEX
        invalidatePaintOrder();
#endif
    }
    bool dispatchEvent(MorphEvent& e, float ex, float ey);

    // Animation state
    std::vector<MorphAnimation> m_animations;
    void updateAnimations(float dt);

#ifdef MORPH_FEATURE_ANIMATION
    // CSS `animation` runtime state (one entry per style.animations config).
    // Behind the feature define so the struct layout is unchanged when the
    // feature is compiled out (dead-code elimination in prod builds).
    std::vector<CssAnimationState> m_cssAnimStates;
    // Pre-animation style snapshots for the revert-on-finish path, indexed
    // in parallel with m_cssAnimStates.
    std::vector<MorphStyle> m_cssAnimBases;
    void updateCssAnimations(float dt);
#endif

    // Associated reactive effects (cleaned up on destruction)
    std::vector<morph::EffectNode*> m_associatedEffects;

    // Re-run every associated effect (used by keyed list reconciliation to
    // refresh a reused item node after its binding's item value changed).
    void runAssociatedEffects()
    {
        for (auto* ef : m_associatedEffects)
        {
            if (ef && !ef->dead) ef->run();
        }
        for (auto* child : children) child->runAssociatedEffects();
    }

    // Dirty rendering
    std::vector<struct DrawOp> m_displayList;
    // Word fragments for text split across lines by the line breaker
    // (browser-style mid-run wraps). Painted instead of whole lines when
    // non-empty; rebuilt every layout pass that breaks the node.
    struct TextFrag
    {
        std::string text;
        float x = 0, y = 0, w = 0, h = 0;
    };
    std::vector<TextFrag> m_frags;
    virtual void layoutIfNeeded(float px, float py, float parentW, float parentH,
                                Renderer* r = nullptr, DirtyStats* stats = nullptr,
                                bool force = false);
    // Final placement through an engine: identical-slot clean subtrees
    // translate instead of re-laying out (see layout.cpp).
    void layoutChildPlaced(MorphNode* c, float px, float py, float pw, float ph,
                           Renderer* r, bool applyMargins = true);
    virtual void recordDisplayList(Renderer& r);
    virtual void executeDisplayList(Renderer& r);

    // Flatten into a lock-free render frame for the compositor thread
    virtual int flatten(RenderFrame& frame, int parentId,
                        float scrollOffset = 0.0f, float scrollOffsetX = 0.0f);
    // Recursive flatten with the accumulated parent transform matrix
    // (identity when MORPH_FEATURE_TRANSFORM is off or no ancestor
    // carries a transform) and the accumulated parent opacity product.
    int flattenImpl(RenderFrame& frame, int parentId, float scrollOffset,
                    const float* parentAcc, float parentOpacity,
                    float scrollOffsetX = 0.0f);
    virtual int flattenExtra(RenderFrame& frame, FlatRenderNode& fn);

#ifdef MORPH_FEATURE_TRANSFORM
    // Legacy-path model push: composes rel (this node's position delta from
    // its parent) × own matrix onto the renderer's transform stack, anchored
    // at the node's (interpolated) layout position. Returns true when a
    // matching popTransform is required. Only relevant on the model path —
    // when neither this node nor any ancestor has a transform it is a no-op.
    bool pushSelfTransform(Renderer& r, float sx, float sy)
    {
        bool pushSelf = style.transformSet || r.transformStackActive();
        if (pushSelf)
        {
            float rel[16], tmp[16];
            morph::mat4Identity(rel);
            rel[12] = sx - (parent ? parent->x : 0.0f);
            rel[13] = sy - (parent ? parent->y : 0.0f);
            morph::mat4Multiply(tmp, rel, style.matrix);
            r.pushTransform(tmp, sx, sy);
        }
        return pushSelf;
    }
#endif

    // True if this subtree could change its screen position this frame
    // (running compositor animations or transitions). Guards the off-screen
    // culling: such subtrees must stay in the frame or the compositor would
    // freeze their interpolation and stall the completion event.
    virtual bool subtreeMayMove() const;

    virtual ~MorphNode() {
#ifdef MORPH_FEATURE_REF
        morph::releaseNodeHandle(this);
#endif
        if (this == s_lastHoveredNode) s_lastHoveredNode = nullptr;
        if (this == s_activePressNode) s_activePressNode = nullptr;
        if (this == s_mouseCapture) s_mouseCapture = nullptr;
        if (this == s_focusedNode) s_focusedNode = nullptr;
        if (this == s_lastClickNode) s_lastClickNode = nullptr;
#ifdef MORPH_FEATURE_REACTIVITY
        for (auto* ef : m_associatedEffects) morph::destroy_associated_effect(ef);
#else
        for (auto* ef : m_associatedEffects) ef->dead = true;
#endif
        m_associatedEffects.clear();
        delete hoverStyle; delete activeStyle;
        delete m_stateTransition; delete m_ancestorHoverTransition;
        delete m_ancestorActiveTransition;
        for (auto* child : children) delete child;
    }
};
