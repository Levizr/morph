#pragma once
#include <string>
#include <vector>
#include <algorithm>
#include <unordered_map>
#include <cstdint>
#include <initializer_list>
#include "../../core/render_frame.h"

#ifdef MORPH_FEATURE_ANIMATION

// ── CSS `animation` + `@keyframes` runtime ─────────────────────
// Everything in this header is compiled out unless the feature define is
// set, so apps that never use animations ship zero animation code.

// Keyframe properties the runtime can interpolate.  Values are baked to
// pixels/colors at build time; transforms, % lengths and gradients stay raw
// CSS and resolve against the element's box at sample time.
enum class KeyframeProperty : uint8_t {
    None = 0,
    Opacity,
    BgColor,
    Color,
    BorderRadius,
    FontSize,
    Width,
    Height,
    Left,
    Top,
    Transform,
    BgGradient,
    BorderColor,
    BorderWidth,
    BorderGradient,
    BoxShadow,
#ifdef MORPH_FEATURE_GRID
    // Grid keyframes ride raw CSS and flip discretely at the midpoint
    // (like browsers). Gated like the render paths.
    GridTemplateColumns,
    GridTemplateRows,
    GridAutoColumns,
    GridAutoRows,
    GridAutoFlow,
    GridTemplateAreas,
    GridArea,
    GridColumn,
    GridRow,
    AlignContent,
    JustifyItems,
    JustifySelf,
    RowGap,
    ColumnGap,
#endif
    // SVG presentation attributes (Phase 2, feature svg_animate_css). The
    // MorphNode style sampler ignores them; the SvgNode element sampler
    // resolves their raw CSS against the shared keyframe registry.
    Fill,
    Stroke,
    FillOpacity,
    StrokeOpacity,
};

// One typed value inside a keyframe.
struct KeyframeValue {
    KeyframeProperty prop = KeyframeProperty::None;
    float v[4] = {0, 0, 0, 0};     // color [r,g,b,a] or a single float v[0]
    std::string css;               // raw CSS (Transform always; % lengths)
};

struct Keyframe {
    float offset = 0.0f;           // 0..1
    std::vector<KeyframeValue> values;
};

// `animation-direction` keywords.
enum class AnimDirection : uint8_t {
    Normal = 0,
    Reverse,
    Alternate,
    AlternateReverse,
};

// `animation-fill-mode` keywords.
enum class AnimFillMode : uint8_t {
    None = 0,
    Forwards,
    Backwards,
    Both,
};

// Immutable per-node `animation` config (parsed from CSS at build time).
struct CssAnimation {
    std::string name;
    float duration = 0.0f;         // seconds; 0 = no animation
    Easing easing = Easing::Linear;
    float delay = 0.0f;            // seconds
    float iterations = 1.0f;       // < 0 = infinite
    AnimDirection direction = AnimDirection::Normal;
    AnimFillMode fillMode = AnimFillMode::None;
    bool running = true;           // animation-play-state
};

// Per-node mutable clock for one running animation.
struct CssAnimationState {
    const CssAnimation* anim = nullptr;
    float elapsed = 0.0f;          // seconds since start (includes delay)
    bool started = false;          // delay elapsed
    bool active = false;           // producing values this frame
    // Revert bookkeeping for finite animations with fill-mode none/backwards
    // (the pre-animation style snapshot itself lives in MorphNode's
    // m_cssAnimBases, in parallel with this state vector).
    uint64_t propsMask = 0;        // KeyframeProperty bitmask (widened for SVG props)
    bool baseCaptured = false;
    bool reverted = false;
};

// ── Global @keyframes registry ─────────────────────────────────
// Populated once at startup (prod: generated code; dev: IR JSON).  The dev
// runtime clears it before every reload so stale keyframes never linger.
inline std::unordered_map<std::string, std::vector<Keyframe>>& morphKeyframes() {
    static std::unordered_map<std::string, std::vector<Keyframe>> reg;
    return reg;
}

inline void morphClearKeyframes() { morphKeyframes().clear(); }

inline void morphAddKeyframe(const std::string& name, float offset,
                             std::initializer_list<KeyframeValue> values) {
    auto& kfs = morphKeyframes()[name];
    kfs.push_back(Keyframe{offset, std::vector<KeyframeValue>(values)});
    std::sort(kfs.begin(), kfs.end(),
              [](const Keyframe& a, const Keyframe& b) {
                  return a.offset < b.offset;
              });
}

// Overload used by the dev IR deserializer (no initializer_list needed).
inline void morphAddKeyframe(const std::string& name, float offset,
                             std::vector<KeyframeValue> values) {
    auto& kfs = morphKeyframes()[name];
    kfs.push_back(Keyframe{offset, std::move(values)});
    std::sort(kfs.begin(), kfs.end(),
              [](const Keyframe& a, const Keyframe& b) {
                  return a.offset < b.offset;
              });
}

// Style extension carried on MorphStyle behind the feature define.
struct AnimationStyle {
    std::vector<CssAnimation> animations;
};

namespace morph_anim_detail {

// ── Shared timing/sampling core ──────────────────────────────────
// One implementation of easing + per-property keyframe sampling + the
// delay/iterations/direction/fill-phase machine, used by both the
// MorphNode style sampler (animation.cpp) and the SvgNode element sampler
// (ui/svg.h). Phase 2 added no new timing code.

inline float applyEasing(float t, Easing e) {
    switch (e) {
        case Easing::Linear:   return t;
        case Easing::EaseIn:   return t * t;
        case Easing::EaseOut:  return 1.0f - (1.0f - t) * (1.0f - t);
        case Easing::EaseInOut:
            return t < 0.5f ? 2.0f * t * t
                            : 1.0f - (float)pow(-2.0f * t + 2.0f, 2.0f) / 2.0f;
    }
    return t;
}

inline const KeyframeValue* findValue(const Keyframe& kf,
                                      KeyframeProperty prop) {
    for (const auto& v : kf.values)
        if (v.prop == prop) return &v;
    return nullptr;
}

// Per-property keyframe semantics (CSS Animations L2):
//   - Between two keyframes that both set the property → interpolate.
//   - After the last keyframe that sets it → hold that keyframe's value.
//   - Before any keyframe sets it → use the underlying style value.
// Duplicate offsets were merged at parse time (later block wins per prop).
struct SampledValue {
    bool applies = false;          // false → leave the style value untouched
    const KeyframeValue* left = nullptr;   // last keyframe ≤ t that sets prop
    const KeyframeValue* right = nullptr;  // first keyframe ≥ t that sets prop
    float f = 0.0f;                // interpolation factor within [left, right]
};

inline SampledValue sampleProperty(const std::vector<Keyframe>& kfs,
                                   KeyframeProperty prop, float t) {
    SampledValue out;
    const Keyframe* leftKf = nullptr;
    const Keyframe* rightKf = nullptr;
    for (const auto& kf : kfs) {
        const KeyframeValue* v = findValue(kf, prop);
        if (!v) continue;
        if (kf.offset <= t + 1e-6f) {
            out.left = v;
            leftKf = &kf;
        } else if (!out.right) {
            out.right = v;
            rightKf = &kf;
            break;
        }
    }
    if (!out.left) return out;             // before any keyframe → underlying
    out.applies = true;
    if (!out.right || leftKf == rightKf) { // hold the last defined value
        out.right = nullptr;
        return out;
    }
    float span = rightKf->offset - leftKf->offset;
    if (span <= 1e-9f) { out.right = nullptr; return out; }
    out.f = (t - leftKf->offset) / span;
    return out;
}

// Map an iteration position through direction + easing to keyframe time.
inline float easedIterPos(const CssAnimation& a, float iterPos) {
    float iter = std::floor(iterPos);
    float local = iterPos - iter;
    int iterIdx = (int)iter;
    float t;
    switch (a.direction) {
        case AnimDirection::Reverse: t = 1.0f - local; break;
        case AnimDirection::Alternate:
            t = (iterIdx % 2 == 0) ? local : 1.0f - local;
            break;
        case AnimDirection::AlternateReverse:
            t = (iterIdx % 2 == 0) ? 1.0f - local : local;
            break;
        default: t = local; break;
    }
    float te = applyEasing(t, a.easing);
    if (te > 1.0f) te = 1.0f;
    if (te < 0.0f) te = 0.0f;
    return te;
}

enum class AnimPhase {
    Before,          // in delay; caller decides backwards-fill sampling
    Active,          // teOut is the live sample time
    FinishedHold,    // finished; teOut holds the end state (fill forwards)
    FinishedRevert,  // finished; caller drops the animation's effect
};

// Advance-free phase computation: `elapsed` is the caller's clock (already
// advanced for play-state), mirroring updateCssAnimations exactly.
inline AnimPhase animationPhase(const CssAnimation& a, float elapsed,
                                float& teOut) {
    if (a.duration <= 0.0f || a.iterations == 0.0f) {
        teOut = easedIterPos(a, 0.0f);
        return AnimPhase::Before;
    }
    float p = elapsed - a.delay;
    if (p < 0.0f) {
        teOut = easedIterPos(a, 0.0f);
        return AnimPhase::Before;
    }
    float iterPos = p / a.duration;
    if (a.iterations >= 0.0f && iterPos >= a.iterations) {
        if ((a.fillMode == AnimFillMode::Forwards ||
             a.fillMode == AnimFillMode::Both) &&
            a.iterations > 0.0f) {
            // Sampling just before the boundary reproduces the final
            // keyframe (exact `iterations` would wrap to iteration 0).
            teOut = easedIterPos(a, a.iterations - 1e-5f);
            return AnimPhase::FinishedHold;
        }
        teOut = easedIterPos(a, 0.0f);
        return AnimPhase::FinishedRevert;
    }
    teOut = easedIterPos(a, iterPos);
    return AnimPhase::Active;
}

} // namespace morph_anim_detail

#endif // MORPH_FEATURE_ANIMATION