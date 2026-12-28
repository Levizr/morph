// CSS `animation` + `@keyframes` driver (feature: MORPH_FEATURE_ANIMATION).
//
// Entire file compiles to nothing without the feature define — apps that
// never use animations ship zero animation code (dead-code elimination).
#include "../node.h"

#ifdef MORPH_FEATURE_ANIMATION

#include <cmath>
#include <cstring>
#include <cstdlib>

namespace morph_anim_detail {

// Easing, keyframe lookup, per-property sampling, and the phase machine
// live in style/features/animation.h (shared with the SvgNode sampler).

// Resolve a raw CSS length against a base size. `%` uses the base;
// every other unit resolves through the node's own environment
// (font units vs its computed font, viewport units vs the window).
inline bool resolveCssLength(const std::string& css, float base, MorphNode* node, float& out) {
    CssLength l;
    if (!parseCssLength(css, l)) return false;
    UnitEnv e;
    e.pctBase = base;
    e.fontSize = node->resolvedFontSize(nullptr);
    e.rootFont = node->rootFontSize();
#ifdef MORPH_FEATURE_POSITION
    e.vw = node->m_winW;
    e.vh = node->m_winH;
#endif
    out = resolveUnits(l, e);
    return true;
}

// Resolve a raw CSS length / color / number into v[4].  Returns false when
// the value is invalid (property left untouched).
inline bool resolveValue(const KeyframeValue& kv, MorphNode* node, float out[4]) {
    switch (kv.prop) {
        case KeyframeProperty::Opacity:
        case KeyframeProperty::BorderRadius:
        case KeyframeProperty::FontSize:
        case KeyframeProperty::Width:
        case KeyframeProperty::Height:
        case KeyframeProperty::Left:
        case KeyframeProperty::Top:
        case KeyframeProperty::FillOpacity:
        case KeyframeProperty::StrokeOpacity:
        case KeyframeProperty::BorderWidth: {
            if (!kv.css.empty()) {
                // % resolves against the parent's box for width/height/left/top,
                // and the element's own min dimension for border-radius.
                float base = 0.0f;
                switch (kv.prop) {
                    case KeyframeProperty::Width:
                    case KeyframeProperty::Left:
                        base = node->parent ? node->parent->w : node->w;
                        break;
                    case KeyframeProperty::Height:
                    case KeyframeProperty::Top:
                        base = node->parent ? node->parent->h : node->h;
                        break;
                    case KeyframeProperty::BorderRadius:
                        base = node->w < node->h ? node->w : node->h;
                        break;
                    default: break;
                }
                if (!resolveCssLength(kv.css, base, node, out[0])) return false;
            } else {
                out[0] = kv.v[0];
            }
            return true;
        }
        case KeyframeProperty::BgColor:
        case KeyframeProperty::Color:
        case KeyframeProperty::BorderColor:
        case KeyframeProperty::Fill:
        case KeyframeProperty::Stroke:
            for (int i = 0; i < 4; i++) out[i] = kv.v[i];
            return true;
        default:
            return false;
    }
}

// Resolve a keyframe's raw transform CSS into a matrix against the node's
// own box.  Returns false when invalid (treated as no-op).
#ifdef MORPH_FEATURE_TRANSFORM
inline bool resolveTransform(const KeyframeValue& kv, MorphNode* node,
                             float out[16]) {
    MorphStyle tmp;
    if (kv.css.empty() || !morph::setCssTransform(tmp, kv.css, node->w, node->h))
        return false;
    std::memcpy(out, tmp.matrix, sizeof(float) * 16);
    return true;
}
#endif

// ── Sampling ────────────────────────────────────────────────────
// Per-property semantics live in morph_anim_detail::sampleProperty
// (animation.h), shared with the SVG element sampler.

// Write a sampled value onto the node's style, marking dirty appropriately.
inline void applyValue(MorphNode* node, KeyframeProperty prop, const float* v) {
    switch (prop) {
#ifdef MORPH_FEATURE_OPACITY
        case KeyframeProperty::Opacity:
            node->style.opacity = v[0] < 0.0f ? 0.0f : (v[0] > 1.0f ? 1.0f : v[0]);
            node->markDirty(PaintDirty);
            break;
#endif
        case KeyframeProperty::BgColor:
            node->style.bgColor[0] = v[0];
            node->style.bgColor[1] = v[1];
            node->style.bgColor[2] = v[2];
            node->style.bgColor[3] = v[3];
            node->markDirty(PaintDirty);
            break;
        case KeyframeProperty::Color:
            node->style.color[0] = v[0];
            node->style.color[1] = v[1];
            node->style.color[2] = v[2];
            node->style.color[3] = v[3];
            node->markDirty(PaintDirty);
            break;
        case KeyframeProperty::BorderRadius:
            node->style.borderRadius.value = v[0];
            node->style.borderRadius.unit = LengthUnit::Px;
            node->markDirty(PaintDirty);
            break;
#ifdef MORPH_FEATURE_BORDER
        case KeyframeProperty::BorderColor:
            node->style.borderColor[0] = v[0];
            node->style.borderColor[1] = v[1];
            node->style.borderColor[2] = v[2];
            node->style.borderColor[3] = v[3];
            node->markDirty(PaintDirty);
            break;
        case KeyframeProperty::BorderWidth:
            node->style.borderWidth.value = v[0];
            node->style.borderWidth.unit = LengthUnit::Px;
            node->markDirty(LayoutDirty);
            node->markDirty(PaintDirty);
            break;
#endif
        case KeyframeProperty::FontSize:
            node->style.fontSize.value = v[0];
            node->style.fontSize.unit = LengthUnit::Px;
            node->markDirty(LayoutDirty);
            node->markDirty(PaintDirty);
            break;
        case KeyframeProperty::Width:
            node->style.explicitWidth.value = v[0];
            node->style.explicitWidth.unit = LengthUnit::Px;
            node->markDirty(LayoutDirty);
            node->markDirty(PaintDirty);
            break;
        case KeyframeProperty::Height:
            node->style.explicitHeight.value = v[0];
            node->style.explicitHeight.unit = LengthUnit::Px;
            node->markDirty(LayoutDirty);
            node->markDirty(PaintDirty);
            break;
#ifdef MORPH_FEATURE_POSITION
        case KeyframeProperty::Left:
            node->style.left.value = v[0];
            node->style.left.unit = LengthUnit::Px;
            node->markDirty(LayoutDirty);
            node->markDirty(PaintDirty);
            break;
        case KeyframeProperty::Top:
            node->style.top.value = v[0];
            node->style.top.unit = LengthUnit::Px;
            node->markDirty(LayoutDirty);
            node->markDirty(PaintDirty);
            break;
#endif
        default:
            break;
    }
}

#ifdef MORPH_FEATURE_GRID
namespace morph_grid_anim {

// Discrete grid keyframe application: validates raw CSS with the same
// parsers layout uses, then stores it. Returns false on invalid CSS
// (caller keeps the underlying value).
inline std::string trimGrid(std::string s)
{
    size_t p = 0;
    while (p < s.size() && (s[p] == ' ' || s[p] == '\t' || s[p] == '\n' || s[p] == '\r'))
    {
        p++;
    }
    size_t q = s.size();
    while (q > p && (s[q - 1] == ' ' || s[q - 1] == '\t' || s[q - 1] == '\n' || s[q - 1] == '\r'))
    {
        q--;
    }
    return s.substr(p, q - p);
}

inline bool validGridLine(const std::string& s)
{
    std::string t = trimGrid(s);
    if (t.empty())
    {
        return true; // omitted side = auto
    }
    GridLine l;
    return morph::parseGridLine(t, l);
}

inline bool validGridKeyword(const std::string& s, const char* const* words, int n)
{
    std::string t = trimGrid(s);
    for (char& ch : t)
    {
        ch = (char)std::tolower((unsigned char)ch);
    }
    for (int i = 0; i < n; i++)
    {
        if (t == words[i])
        {
            return true;
        }
    }
    return false;
}

inline bool applyGridKeyframe(MorphStyle& style, KeyframeProperty prop,
                             const std::string& css)
{
    switch (prop)
    {
    case KeyframeProperty::GridTemplateColumns:
    case KeyframeProperty::GridTemplateRows:
    case KeyframeProperty::GridAutoColumns:
    case KeyframeProperty::GridAutoRows:
    {
        GridTrackList list;
        if (!morph::parseGridTrackList(css, list))
        {
            return false;
        }
        if (prop == KeyframeProperty::GridTemplateColumns)
        {
            style.gridTemplateColumns = css;
        }
        else if (prop == KeyframeProperty::GridTemplateRows)
        {
            style.gridTemplateRows = css;
        }
        else if (prop == KeyframeProperty::GridAutoColumns)
        {
            style.gridAutoColumns = css;
        }
        else
        {
            style.gridAutoRows = css;
        }
        return true;
    }
    case KeyframeProperty::GridAutoFlow:
    {
        static const char* kFlow[] = {"row", "column", "dense", "row dense",
                                      "dense row", "column dense", "dense column"};
        if (!validGridKeyword(css, kFlow, 7))
        {
            return false;
        }
        style.gridAutoFlow = CSS::parseGridAutoFlow(css);
        return true;
    }
    case KeyframeProperty::GridTemplateAreas:
    {
        std::vector<GridAreaRect> areas;
        int nc = 0, nr = 0;
        if (!morph::parseGridAreas(css, areas, nc, nr))
        {
            return false;
        }
        style.gridTemplateAreas = css;
        return true;
    }
    case KeyframeProperty::GridColumn:
    case KeyframeProperty::GridRow:
    {
        size_t slash = css.find('/');
        std::string l = (slash == std::string::npos) ? css : css.substr(0, slash);
        std::string r = (slash == std::string::npos) ? "" : css.substr(slash + 1);
        if (!validGridLine(l) || !validGridLine(r))
        {
            return false;
        }
        if (prop == KeyframeProperty::GridColumn)
        {
            style.gridColumn = css;
        }
        else
        {
            style.gridRow = css;
        }
        style.gridArea.clear();
        return true;
    }
    case KeyframeProperty::GridArea:
    {
        if (css.find('/') == std::string::npos)
        {
            std::string t = trimGrid(css);
            if (t.empty())
            {
                return false;
            }
            style.gridArea = t;
            return true;
        }
        // Four-line form: row-start / column-start / row-end / column-end.
        std::vector<std::string> parts;
        size_t start = 0;
        for (int i = 0; i < 4; i++)
        {
            size_t slash = css.find('/', start);
            std::string part = (slash == std::string::npos) ? css.substr(start)
                                                            : css.substr(start, slash - start);
            if (!validGridLine(part))
            {
                return false;
            }
            parts.push_back(trimGrid(part).empty() ? "auto" : trimGrid(part));
            if (slash == std::string::npos)
            {
                if (i != 3)
                {
                    return false;
                }
                break;
            }
            start = slash + 1;
        }
        style.gridRow = parts[0] + " / " + parts[2];
        style.gridColumn = parts[1] + " / " + parts[3];
        style.gridArea.clear();
        return true;
    }
    case KeyframeProperty::AlignContent:
    {
        static const char* kAlign[] = {"start", "left", "end", "right", "center",
                                       "stretch", "normal", "space-between", "space-around",
                                       "space-evenly", "flex-start", "flex-end"};
        if (!validGridKeyword(css, kAlign, 12))
        {
            return false;
        }
        style.alignContent = CSS::parseAlignContent(css);
        return true;
    }
    case KeyframeProperty::JustifyItems:
    {
        static const char* kItems[] = {"normal", "stretch", "start", "end", "left",
                                       "right", "center", "self-start", "self-end",
                                       "flex-start", "flex-end", "baseline",
                                       "first baseline", "last baseline"};
        if (!validGridKeyword(css, kItems, 14))
        {
            return false;
        }
        style.justifyItems = CSS::parseGridJustify(css);
        return true;
    }
    case KeyframeProperty::JustifySelf:
    {
        static const char* kSelf[] = {"auto", "normal", "stretch", "start", "end",
                                      "left", "right", "center"};
        if (!validGridKeyword(css, kSelf, 8))
        {
            return false;
        }
        style.justifySelf = CSS::parseJustifySelf(css);
        return true;
    }
    case KeyframeProperty::RowGap:
    case KeyframeProperty::ColumnGap:
    {
        CssLength l;
        if (!parseCssLength(css, l))
        {
            return false;
        }
        if (prop == KeyframeProperty::RowGap)
        {
            style.rowGap = l;
            style.rowGapSet = true;
        }
        else
        {
            style.columnGap = l;
            style.columnGapSet = true;
        }
        return true;
    }
    default:
        return false;
    }
}

} // namespace morph_grid_anim
#endif

// Restore one property from a pre-animation style snapshot.
inline void restoreProp(MorphNode* node, KeyframeProperty prop,
                        const MorphStyle& base) {
    switch (prop) {
        case KeyframeProperty::Opacity:
#ifdef MORPH_FEATURE_OPACITY
            node->style.opacity = base.opacity;
            node->markDirty(PaintDirty);
#endif
            break;
        case KeyframeProperty::BgColor:
            std::memcpy(node->style.bgColor, base.bgColor, sizeof(float) * 4);
            node->markDirty(PaintDirty);
            break;
        case KeyframeProperty::BgGradient:
#ifdef MORPH_FEATURE_GRADIENT
            node->style.bgGradient = base.bgGradient;
            std::memcpy(node->style.bgColor, base.bgColor, sizeof(float) * 4);
            node->markDirty(PaintDirty);
#endif
            break;
        case KeyframeProperty::Color:
            std::memcpy(node->style.color, base.color, sizeof(float) * 4);
            node->markDirty(PaintDirty);
            break;
        case KeyframeProperty::BorderRadius:
            node->style.borderRadius = base.borderRadius;
            node->markDirty(PaintDirty);
            break;
#ifdef MORPH_FEATURE_BORDER
        case KeyframeProperty::BorderColor:
            std::memcpy(node->style.borderColor, base.borderColor, sizeof(float) * 4);
            node->markDirty(PaintDirty);
            break;
        case KeyframeProperty::BorderWidth:
            node->style.borderWidth = base.borderWidth;
            node->markDirty(LayoutDirty);
            node->markDirty(PaintDirty);
            break;
#endif
#if defined(MORPH_FEATURE_GRADIENT) && defined(MORPH_FEATURE_BORDER)
        case KeyframeProperty::BorderGradient:
            node->style.borderGradient = base.borderGradient;
            node->style.borderGradientSet = base.borderGradientSet;
            node->style.borderImageEnabled = base.borderImageEnabled;
            node->style.borderImageIsGradient = base.borderImageIsGradient;
            std::memcpy(node->style.borderColor, base.borderColor, sizeof(float) * 4);
            node->markDirty(PaintDirty);
            break;
#endif
#ifdef MORPH_FEATURE_SHADOW
        case KeyframeProperty::BoxShadow:
            static_cast<ShadowStyle&>(node->style) =
                static_cast<const ShadowStyle&>(base);
            node->markDirty(PaintDirty);
            break;
#endif
#ifdef MORPH_FEATURE_GRID
        // Grid restores the whole grid sub-style (discrete properties
        // have no partial application to unwind).
        case KeyframeProperty::GridTemplateColumns:
        case KeyframeProperty::GridTemplateRows:
        case KeyframeProperty::GridAutoColumns:
        case KeyframeProperty::GridAutoRows:
        case KeyframeProperty::GridAutoFlow:
        case KeyframeProperty::GridTemplateAreas:
        case KeyframeProperty::GridArea:
        case KeyframeProperty::GridColumn:
        case KeyframeProperty::GridRow:
        case KeyframeProperty::AlignContent:
        case KeyframeProperty::JustifyItems:
        case KeyframeProperty::JustifySelf:
        case KeyframeProperty::RowGap:
        case KeyframeProperty::ColumnGap:
            static_cast<GridStyle&>(node->style) =
                static_cast<const GridStyle&>(base);
            node->markDirty(LayoutDirty);
            node->markDirty(PaintDirty);
            break;
#endif
        case KeyframeProperty::FontSize:
            node->style.fontSize = base.fontSize;
            node->markDirty(LayoutDirty);
            node->markDirty(PaintDirty);
            break;
        case KeyframeProperty::Width:
            node->style.explicitWidth = base.explicitWidth;
            node->markDirty(LayoutDirty);
            node->markDirty(PaintDirty);
            break;
        case KeyframeProperty::Height:
            node->style.explicitHeight = base.explicitHeight;
            node->markDirty(LayoutDirty);
            node->markDirty(PaintDirty);
            break;
        case KeyframeProperty::Left:
#ifdef MORPH_FEATURE_POSITION
            node->style.left = base.left;
            node->markDirty(LayoutDirty);
            node->markDirty(PaintDirty);
#endif
            break;
        case KeyframeProperty::Top:
#ifdef MORPH_FEATURE_POSITION
            node->style.top = base.top;
            node->markDirty(LayoutDirty);
            node->markDirty(PaintDirty);
#endif
            break;
        case KeyframeProperty::Transform:
            std::memcpy(node->style.matrix, base.matrix, sizeof(float) * 16);
            node->style.transformSet = base.transformSet;
            node->markDirty(PaintDirty);
            break;
        default:
            break;
    }
}

// Restore every property in the mask (KeyframeProperty bit indices).
// restoreProp no-ops properties with no MorphStyle field (the SVG paint
// properties), so the full 64-bit range is safe to walk.
inline void restoreProps(MorphNode* node, const MorphStyle& base,
                         uint64_t mask) {
    for (int p = 0; p < 64; p++)
        if (mask & ((uint64_t)1 << p))
            restoreProp(node, (KeyframeProperty)p, base);
}

} // namespace morph_anim_detail

// Tick predicate for CSS animations (see MorphNode::localTickWork):
// a tick is needed while any configured animation is not yet in its
// terminal reverted state. Paused animations are included (their
// tick re-applies the frozen frame over external writes, matching
// updateCssAnimations), as are delayed (Before) ones whose clock
// must advance, and FinishedHold ones whose fill the tick re-applies
// every frame. Only a finished-revert whose revert has been applied
// is quiescent — after that, state size/style changes re-enter via
// their paint marks.
bool MorphNode::cssAnimTickPending() const {
    const auto& anims = style.animations;
    if (anims.empty())
        return false;
    if (m_cssAnimStates.size() != anims.size())
        return true; // first tick creates/syncs the state slots
    for (size_t i = 0; i < anims.size(); i++)
    {
        const CssAnimation& anim = anims[i];
        if (anim.duration <= 0.0f || anim.iterations == 0.0f)
            continue;
        const CssAnimationState& st = m_cssAnimStates[i];
        float te = 0.0f;
        auto phase = morph_anim_detail::animationPhase(anim, st.elapsed, te);
        // FinishedRevert needs one more tick only to apply the revert
        // (base captured but not yet restored). With no base captured
        // (a long sleep jumped the clock straight past the active
        // window) nothing was ever applied and ticks are no-ops —
        // quiescent, matching the old st.active-derived flags.
        if (phase == morph_anim_detail::AnimPhase::FinishedRevert &&
            (!st.baseCaptured || st.reverted))
            continue;
        return true;
    }
    return false;
}

void MorphNode::updateCssAnimations(float dt) {
    auto& anims = style.animations;
    if (anims.empty()) return;

    if (m_cssAnimStates.size() != anims.size()) {
        m_cssAnimStates.resize(anims.size());
        m_cssAnimBases.resize(anims.size());
        for (size_t i = 0; i < anims.size(); i++)
            m_cssAnimStates[i].anim = &anims[i];
    }

    for (size_t i = 0; i < anims.size(); i++) {
        const CssAnimation& anim = anims[i];
        CssAnimationState& st = m_cssAnimStates[i];
        if (st.anim != &anim) {
            // Animation list changed (e.g. :hover swapped it in/out) —
            // restart the clock so hover animations begin fresh.
            st.anim = &anim;
            st.elapsed = 0.0f;
            st.started = false;
            st.baseCaptured = false;
            st.reverted = false;
            st.propsMask = 0;
        }
        st.active = false;

        if (anim.duration <= 0.0f || anim.iterations == 0.0f) continue;

        // Advance the clock (play-state: paused freezes the sample position).
        if (anim.running) st.elapsed += dt;

        auto sampleAndApply = [&](float te) {
            // Snapshot the pre-animation style before this animation writes
            // anything, so a non-holding fill can revert it on finish.
            if (!st.baseCaptured) {
                m_cssAnimBases[i] = style;
                st.baseCaptured = true;
            }
            const auto& kfs = morphKeyframes()[anim.name];
            if (kfs.empty()) return;

            for (KeyframeProperty prop : {
                     KeyframeProperty::Opacity, KeyframeProperty::BgColor,
                     KeyframeProperty::Color, KeyframeProperty::BorderRadius,
                     KeyframeProperty::FontSize, KeyframeProperty::Width,
                     KeyframeProperty::Height, KeyframeProperty::Left,
                     KeyframeProperty::Top, KeyframeProperty::Transform,
                     KeyframeProperty::BgGradient, KeyframeProperty::BorderColor,
                     KeyframeProperty::BorderWidth, KeyframeProperty::BorderGradient,
                     KeyframeProperty::BoxShadow
#ifdef MORPH_FEATURE_GRID
                     , KeyframeProperty::GridTemplateColumns,
                     KeyframeProperty::GridTemplateRows,
                     KeyframeProperty::GridAutoColumns,
                     KeyframeProperty::GridAutoRows,
                     KeyframeProperty::GridAutoFlow,
                     KeyframeProperty::GridTemplateAreas,
                     KeyframeProperty::GridArea,
                     KeyframeProperty::GridColumn,
                     KeyframeProperty::GridRow,
                     KeyframeProperty::AlignContent,
                     KeyframeProperty::JustifyItems,
                     KeyframeProperty::JustifySelf,
                     KeyframeProperty::RowGap,
                     KeyframeProperty::ColumnGap
#endif
            }) {
                auto sv = morph_anim_detail::sampleProperty(kfs, prop, te);
                if (!sv.applies) continue;

                if (prop == KeyframeProperty::Transform) {
#ifdef MORPH_FEATURE_TRANSFORM
                    if (sv.right && !sv.left->css.empty() &&
                        !sv.right->css.empty()) {
                        // Op-list interpolation: preserves rotation
                        // wraparound (rotate(0deg)→rotate(360deg)) that
                        // matrix interpolation collapses to identity.
                        if (morph::interpolateTransformCss(
                                style, sv.left->css, sv.right->css,
                                sv.f, w, h)) {
                            style.transformSet = true;
                            markDirty(PaintDirty);
                            continue;
                        }
                    }
                    // Fallback: matrix interpolation of composed matrices.
                    float mA[16], mB[16];
                    bool hasA = morph_anim_detail::resolveTransform(
                        *sv.left, this, mA);
                    bool hasB = sv.right &&
                        morph_anim_detail::resolveTransform(*sv.right, this, mB);
                    if (!hasA) continue;              // invalid → underlying
                    if (hasB) {
                        morph::mat4Interpolate(mA, mB, sv.f, style.matrix);
                    } else {
                        std::memcpy(style.matrix, mA, sizeof(float) * 16);
                    }
                    style.transformSet = true;
                    markDirty(PaintDirty);
#endif
                    continue;
                }

                if (prop == KeyframeProperty::BgGradient) {
#ifdef MORPH_FEATURE_GRADIENT
                    BgGradient ga;
                    if (!morph::parseGradientCss(sv.left->css, ga))
                        continue;              // invalid → underlying
                    BgGradient sampled = ga;
                    if (sv.right) {
                        BgGradient gb;
                        if (morph::parseGradientCss(sv.right->css, gb)) {
                            if (morph::gradientsCompatible(ga, gb)) {
                                morph::lerpGradient(sampled, ga, gb, sv.f);
                            } else if (sv.f >= 0.5f) {
                                sampled = gb;  // discrete flip, like browsers
                            }
                        }
                    }
                    style.bgGradient = sampled;
                    if (sampled.enabled && sampled.stopCount > 0)
                        std::memcpy(style.bgColor, sampled.stops[0].color,
                                    sizeof(float) * 4);
                    markDirty(PaintDirty);
#endif
                    continue;
                }

#if defined(MORPH_FEATURE_GRADIENT) && defined(MORPH_FEATURE_BORDER)
                if (prop == KeyframeProperty::BorderGradient) {
                    BgGradient ga;
                    if (!morph::parseGradientCss(sv.left->css, ga))
                        continue;              // invalid → underlying
                    BgGradient sampled = ga;
                    if (sv.right) {
                        BgGradient gb;
                        if (morph::parseGradientCss(sv.right->css, gb)) {
                            if (morph::gradientsCompatible(ga, gb)) {
                                morph::lerpGradient(sampled, ga, gb, sv.f);
                            } else if (sv.f >= 0.5f) {
                                sampled = gb;  // discrete flip, like browsers
                            }
                        }
                    }
                    style.borderGradient = sampled;
                    style.borderGradientSet = true;
                    style.borderImageEnabled = true;
                    style.borderImageIsGradient = true;
                    if (sampled.enabled && sampled.stopCount > 0)
                        std::memcpy(style.borderColor, sampled.stops[0].color,
                                    sizeof(float) * 4);
                    markDirty(PaintDirty);
                    continue;
                }
#endif
#ifdef MORPH_FEATURE_SHADOW
                if (prop == KeyframeProperty::BoxShadow) {
                    ShadowStyle ga;
                    ga.boxShadowSet = false;
                    if (!morph::parseShadowCss(sv.left->css, ga))
                        continue;              // invalid → underlying
                    ShadowStyle sampled = ga;
                    if (sv.right) {
                        ShadowStyle gb;
                        gb.boxShadowSet = false;
                        if (morph::parseShadowCss(sv.right->css, gb)) {
                            if (morph::shadowsCompatible(ga, gb)) {
                                morph::lerpShadow(sampled, ga, gb, sv.f);
                            } else if (sv.f >= 0.5f) {
                                sampled = gb;  // discrete flip, like browsers
                            }
                        }
                    }
                    static_cast<ShadowStyle&>(style) = sampled;
                    markDirty(PaintDirty);
                    continue;
                }
#endif

#ifdef MORPH_FEATURE_GRID
                // Grid properties are discrete: flip at the midpoint like
                // browsers. Invalid CSS keeps the underlying value.
                if (prop == KeyframeProperty::GridTemplateColumns ||
                    prop == KeyframeProperty::GridTemplateRows ||
                    prop == KeyframeProperty::GridAutoColumns ||
                    prop == KeyframeProperty::GridAutoRows ||
                    prop == KeyframeProperty::GridAutoFlow ||
                    prop == KeyframeProperty::GridTemplateAreas ||
                    prop == KeyframeProperty::GridArea ||
                    prop == KeyframeProperty::GridColumn ||
                    prop == KeyframeProperty::GridRow ||
                    prop == KeyframeProperty::AlignContent ||
                    prop == KeyframeProperty::JustifyItems ||
                    prop == KeyframeProperty::JustifySelf ||
                    prop == KeyframeProperty::RowGap ||
                    prop == KeyframeProperty::ColumnGap) {
                    const std::string* use = &sv.left->css;
                    if (sv.right && sv.f >= 0.5f && !sv.right->css.empty())
                        use = &sv.right->css;
                    if (!use->empty() &&
                        morph_anim_detail::morph_grid_anim::applyGridKeyframe(style, prop, *use)) {
                        markDirty(LayoutDirty);
                        markDirty(PaintDirty);
                    }
                    continue;
                }
#endif

                float a[4], b[4];
                if (!morph_anim_detail::resolveValue(*sv.left, this, a))
                    continue;
                float out[4];
                if (sv.right && morph_anim_detail::resolveValue(*sv.right, this, b)) {
                    for (int c = 0; c < 4; c++) out[c] = a[c] + (b[c] - a[c]) * sv.f;
                } else {
                    for (int c = 0; c < 4; c++) out[c] = a[c];   // hold
                }
                morph_anim_detail::applyValue(this, prop, out);
            }
            st.active = true;
        };

        float te = 0.0f;
        switch (morph_anim_detail::animationPhase(anim, st.elapsed, te)) {
            case morph_anim_detail::AnimPhase::Before:
                // Not started: `backwards`/`both` show the first keyframe.
                if (anim.fillMode == AnimFillMode::Backwards ||
                    anim.fillMode == AnimFillMode::Both) {
                    sampleAndApply(te);
                }
                break;
            case morph_anim_detail::AnimPhase::Active:
                st.started = true;
                sampleAndApply(te);
                break;
            case morph_anim_detail::AnimPhase::FinishedHold:
                // `forwards`/`both` hold the end state (see animationPhase
                // for the just-before-boundary sampling rationale).
                sampleAndApply(te);
                break;
            case morph_anim_detail::AnimPhase::FinishedRevert:
                if (st.baseCaptured && !st.reverted) {
                    // fill none/backwards: the animation's effect ends —
                    // revert the properties it animated to their
                    // pre-animation values (browsers drop the effect).
                    if (st.propsMask == 0) {
                        const auto& kfs = morphKeyframes()[anim.name];
                        for (const auto& kf : kfs)
                            for (const auto& v : kf.values)
                                st.propsMask |= (uint64_t)1 << (int)v.prop;
                    }
                    morph_anim_detail::restoreProps(this, m_cssAnimBases[i], st.propsMask);
                    st.reverted = true;
                }
                break;
        }
    }
}

#endif // MORPH_FEATURE_ANIMATION