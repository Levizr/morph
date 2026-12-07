#pragma once
#include "features/base.h"
#ifdef MORPH_FEATURE_FLEX
#include "features/flex.h"
#endif
#ifdef MORPH_FEATURE_POSITION
#include "features/position.h"
#endif
#ifdef MORPH_FEATURE_SCROLL
#include "features/scroll.h"
#endif
#ifdef MORPH_FEATURE_CURSOR
#include "features/cursor.h"
#endif
#ifdef MORPH_FEATURE_BORDER
#include "features/border.h"
#endif
#ifdef MORPH_FEATURE_ZINDEX
#include "features/zindex.h"
#endif
#ifdef MORPH_FEATURE_OPACITY
#include "features/opacity.h"
#endif
#ifdef MORPH_FEATURE_TRANSFORM
#include "features/transform.h"
#endif
#ifdef MORPH_FEATURE_ANIMATION
#include "features/animation.h"
#endif
#ifdef MORPH_FEATURE_GRADIENT
#include "features/gradient.h"
#endif
#ifdef MORPH_FEATURE_GRID
#include "features/grid.h"
#endif
#ifdef MORPH_FEATURE_SHADOW
#include "features/shadow.h"
#endif
#ifdef MORPH_FEATURE_OUTLINE
#include "features/outline.h"
#endif
#ifdef MORPH_FEATURE_TEXT_SHADOW
#include "features/text_shadow.h"
#endif
#ifdef MORPH_FEATURE_LIST_ITEM
#include "features/list.h"
#endif

struct MorphStyle : StyleBase
#ifdef MORPH_FEATURE_FLEX
    , FlexStyle
#endif
#ifdef MORPH_FEATURE_POSITION
    , PositionStyle
#endif
#ifdef MORPH_FEATURE_SCROLL
    , ScrollStyle
#endif
#ifdef MORPH_FEATURE_CURSOR
    , CursorStyle
#endif
#ifdef MORPH_FEATURE_BORDER
    , BorderStyle
#endif
#ifdef MORPH_FEATURE_ZINDEX
    , ZIndexStyle
#endif
#ifdef MORPH_FEATURE_OPACITY
    , OpacityStyle
#endif
#ifdef MORPH_FEATURE_TRANSFORM
    , TransformStyle
#endif
#ifdef MORPH_FEATURE_ANIMATION
    , AnimationStyle
#endif
#ifdef MORPH_FEATURE_GRADIENT
    , GradientStyle
#endif
#ifdef MORPH_FEATURE_SHADOW
    , ShadowStyle
#endif
#ifdef MORPH_FEATURE_GRID
    , GridStyle
#endif
#ifdef MORPH_FEATURE_OUTLINE
    , OutlineStyle
#endif
#ifdef MORPH_FEATURE_TEXT_SHADOW
    , TextShadowStyle
#endif
#ifdef MORPH_FEATURE_LIST_ITEM
    , ListStyle
#endif
{};

// ── Transform operations (need the complete MorphStyle type) ─────────────

#ifdef MORPH_FEATURE_TRANSFORM

namespace morph {

// Apply a CSS `transform` value to a style.  Percentages resolve against
// the element's own border-box size (own_w / own_h).  Returns false when
// the value is invalid (style left unchanged).
inline bool setCssTransform(MorphStyle& s, const std::string& value,
                            float own_w, float own_h) {
    size_t i = 0;
    size_t n = value.size();
    // Skip leading whitespace.
    while (i < n && (value[i] == ' ' || value[i] == '\t' ||
                     value[i] == '\n' || value[i] == '\r'))
        i++;
    if (i >= n) return false;

    // `none` and global keywords → no transform.
    size_t start = i;
    while (i < n && (isalnum((unsigned char)value[i]) || value[i] == '-')) i++;
    std::string first = value.substr(start, i - start);
    std::string low;
    low.reserve(first.size());
    for (char c : first) low += (char)tolower((unsigned char)c);
    if (low == "none" || low == "inherit" || low == "initial" ||
        low == "revert" || low == "revert-layer" || low == "unset") {
        s.transformSet = false;
        s.cssValue.clear();
        s.cssW = s.cssH = 0.0f;
        return true;
    }
    // Rewind so the function-list loop below parses the first function
    // (the token above was only consumed for the keyword check).
    i = start;

    // Parse the function list.
    float acc[16];
    mat4Identity(acc);
    while (i < n) {
        while (i < n && (value[i] == ' ' || value[i] == '\t' ||
                         value[i] == '\n' || value[i] == '\r'))
            i++;
        if (i >= n) break;
        start = i;
        while (i < n && (isalnum((unsigned char)value[i]) || value[i] == '-')) i++;
        std::string name = value.substr(start, i - start);
        for (char& c : name) c = (char)tolower((unsigned char)c);
        while (i < n && (value[i] == ' ' || value[i] == '\t' ||
                         value[i] == '\n' || value[i] == '\r'))
            i++;
        if (i >= n || value[i] != '(') return false;  // missing '('
        int depth = 1;
        size_t j = i + 1;
        while (j < n && depth > 0) {
            if (value[j] == '(') depth++;
            else if (value[j] == ')') depth--;
            j++;
        }
        if (depth != 0) return false;  // unbalanced parens
        std::string inner = value.substr(i + 1, j - i - 2);
        std::vector<std::string> args;
        detail::tSplitArgs(inner, args);
        float opm[16];
        if (!detail::tOpMatrix(name, args, own_w, own_h, opm)) return false;
        float tmp[16];
        mat4Multiply(tmp, acc, opm);
        mat4Copy(acc, tmp);
        i = j;
    }
    mat4Copy(s.matrix, acc);
    s.transformSet = true;
    s.cssValue = value;
    s.cssW = own_w;
    s.cssH = own_h;
    return true;
}

// Re-resolve a CSS-sourced transform after layout has fixed the element's
// border-box size. Percentages (`translate(-50%, -50%)`) depend on it.
// Returns true when the matrix changed.
inline bool resolveCssTransform(MorphStyle& s, float own_w, float own_h) {
    if (s.cssValue.empty()) return false;
    if (s.cssW == own_w && s.cssH == own_h) return false;
    return setCssTransform(s, s.cssValue, own_w, own_h);
}

// Reset a style's transform to `none`.
inline void resetCssTransform(MorphStyle& s) {
    s.transformSet = false;
    s.cssValue.clear();
    s.cssW = s.cssH = 0.0f;
}

// Apply a CSS `transform-origin` value to a style.  Lengths and percentages
// are stored as fractions of the element's own border-box size (own_w/h).
// Supports keywords (left/top/center/right/bottom), `%` and px.  One value
// sets both axes (second defaults to center).  Returns false on invalid
// input (style left unchanged).
inline bool setCssTransformOrigin(MorphStyle& s, const std::string& value,
                                  float own_w, float own_h) {
    std::vector<std::string> parts;
    detail::tSplitArgs(value, parts);
    if (parts.empty() || parts.size() > 2) return false;
    auto axisFraction = [](const std::string& tok, float size,
                           float& frac) -> bool {
        std::string t = tok;
        for (char& c : t) c = (char)tolower((unsigned char)c);
        if (t == "left" || t == "top")    { frac = 0.0f; return true; }
        if (t == "center")                { frac = 0.5f; return true; }
        if (t == "right" || t == "bottom"){ frac = 1.0f; return true; }
        float v; bool pct;
        if (!detail::tLength(tok, v, pct)) return false;
        frac = pct ? (v / 100.0f)
                   : (size > 1e-6f ? (v / size) : 0.0f);
        return true;
    };
    float fx, fy;
    if (!axisFraction(parts[0], own_w, fx)) return false;
    if (parts.size() == 2) {
        if (!axisFraction(parts[1], own_h, fy)) return false;
    } else {
        fy = 0.5f;
    }
    s.originX = fx;
    s.originY = fy;
    s.originSet = true;
    return true;
}

// Interpolate two transform matrices into `s` (for hover/active
// transitions).  Falls back to `a` when decomposition fails.
inline void interpolateTransform(MorphStyle& s, const float a[16],
                                 const float b[16], float t) {
    mat4Interpolate(a, b, t, s.matrix);
    s.transformSet = true;
}

// Interpolate two CSS `transform` values numerically (keyframe
// interpolation).  Uses op-list semantics when both sides share the same
// function structure — handles rotation wraparound that matrix
// interpolation cannot — and falls back to matrix interpolation otherwise.
// Returns false when either value is invalid.
inline bool interpolateTransformCss(MorphStyle& s, const std::string& a,
                                    const std::string& b, float t,
                                    float own_w, float own_h) {
    std::vector<detail::TransformOp> opsA, opsB;
    if (!detail::tParseTransformOps(a, own_w, own_h, opsA) ||
        !detail::tParseTransformOps(b, own_w, own_h, opsB))
        return false;
    if (!detail::tInterpolateTransformOps(opsA, opsB, t, s.matrix))
        return false;
    s.transformSet = true;
    return true;
}

} // namespace morph

#endif // MORPH_FEATURE_TRANSFORM
