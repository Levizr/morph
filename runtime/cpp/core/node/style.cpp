#include "../node.h"
#include "../renderer.h"
#include <cmath>
#include <cstring>

static float applyEasing(float t, Easing e) {
    switch (e) {
        case Easing::Linear:   return t;
        case Easing::EaseIn:   return t * t;
        case Easing::EaseOut:  return 1.0f - (1.0f - t) * (1.0f - t);
        case Easing::EaseInOut: return t < 0.5f ? 2.0f * t * t : 1.0f - (float)pow(-2.0f * t + 2.0f, 2.0f) / 2.0f;
    }
    return t;
}

static bool hasLayoutDiff(const MorphStyle& a, const MorphStyle& b);

static void setAnimProperty(MorphNode* node, AnimProperty prop, float val) {
    switch (prop) {
        case AnimProperty::X: node->x = val; node->markDirty(LayoutDirty); break;
        case AnimProperty::Y: node->y = val; node->markDirty(LayoutDirty); break;
        case AnimProperty::W: node->w = val; node->markDirty(LayoutDirty); break;
        case AnimProperty::H: node->h = val; node->markDirty(LayoutDirty); break;
        case AnimProperty::BgColorR: node->style.bgColor[0] = val; node->markDirty(PaintDirty); break;
        case AnimProperty::BgColorG: node->style.bgColor[1] = val; node->markDirty(PaintDirty); break;
        case AnimProperty::BgColorB: node->style.bgColor[2] = val; node->markDirty(PaintDirty); break;
        case AnimProperty::BgColorA: node->style.bgColor[3] = val; node->markDirty(PaintDirty); break;
        case AnimProperty::ColorR: node->style.color[0] = val; node->markDirty(PaintDirty); break;
        case AnimProperty::ColorG: node->style.color[1] = val; node->markDirty(PaintDirty); break;
        case AnimProperty::ColorB: node->style.color[2] = val; node->markDirty(PaintDirty); break;
        case AnimProperty::ColorA: node->style.color[3] = val; node->markDirty(PaintDirty); break;
        case AnimProperty::BorderRadius:
            node->style.borderRadius.value = val;
            node->style.borderRadius.unit = LengthUnit::Px;
            node->markDirty(PaintDirty);
            break;
    }
}

static float getAnimProperty(MorphNode* node, AnimProperty prop) {
    switch (prop) {
        case AnimProperty::X: return node->x;
        case AnimProperty::Y: return node->y;
        case AnimProperty::W: return node->w;
        case AnimProperty::H: return node->h;
        case AnimProperty::BgColorR: return node->style.bgColor[0];
        case AnimProperty::BgColorG: return node->style.bgColor[1];
        case AnimProperty::BgColorB: return node->style.bgColor[2];
        case AnimProperty::BgColorA: return node->style.bgColor[3];
        case AnimProperty::ColorR: return node->style.color[0];
        case AnimProperty::ColorG: return node->style.color[1];
        case AnimProperty::ColorB: return node->style.color[2];
        case AnimProperty::ColorA: return node->style.color[3];
        case AnimProperty::BorderRadius: return resolveUnits(node->style.borderRadius, node->unitEnv(node->w, nullptr));
    }
    return 0;
}

void MorphNode::startAnimation(AnimProperty prop, float to, float duration, Easing easing) {
    for (auto& a : m_animations) {
        if (a.property == prop) {
            a.from = getAnimProperty(this, prop);
            a.to = to;
            a.duration = duration;
            a.elapsed = 0;
            a.easing = easing;
            a.running = true;
            a.finished = false;
            markDirty(PaintDirty);
            return;
        }
    }
    MorphAnimation a;
    a.property = prop;
    a.from = getAnimProperty(this, prop);
    a.to = to;
    a.duration = duration;
    a.elapsed = 0;
    a.easing = easing;
    a.running = true;
    a.finished = false;
    m_animations.push_back(a);
    markDirty(PaintDirty);
}

void MorphNode::updateAnimations(float dt) {
    for (auto& a : m_animations) {
        if (!a.running || a.finished) continue;
        a.elapsed += dt;
        // Per-tick dirt: the compositor interpolates these every vsync,
        // but only a dirty tree schedules the commit+present that shows
        // it — without this, time-driven animations freeze in prod.
        markDirty(PaintDirty);
        float t = a.elapsed / a.duration;
        if (t >= 1.0f) {
            t = 1.0f;
            a.finished = true;
            a.running = false;
            float val = a.to;
            setAnimProperty(this, a.property, val);
        }
    }
}

static void applyStyleDelta(MorphStyle& target, const MorphStyle& delta) {
    if (delta.bgColor[0] != 0.0f || delta.bgColor[1] != 0.0f || delta.bgColor[2] != 0.0f || delta.bgColor[3] != 0.0f)
        memcpy(target.bgColor, delta.bgColor, sizeof(float)*4);
#ifdef MORPH_FEATURE_GRADIENT
    if (delta.bgGradientSet)
    {
        target.bgGradient = delta.bgGradient;
        target.bgGradientSet = true;
    }
#endif
#ifdef MORPH_FEATURE_SHADOW
    if (delta.boxShadowSet)
    {
        static_cast<ShadowStyle&>(target) = static_cast<const ShadowStyle&>(delta);
    }
#endif
    if (delta.color[0] != 0.0f || delta.color[1] != 0.0f || delta.color[2] != 0.0f || delta.color[3] != 1.0f)
        memcpy(target.color, delta.color, sizeof(float)*4);
    if (!delta.borderRadius.isZero()) target.borderRadius = delta.borderRadius;
    if (delta.fontSize != pxLen(16.0f)) target.fontSize = delta.fontSize;
    if (delta.letterSpacingSet) {
        target.letterSpacing = delta.letterSpacing;
        target.letterSpacingSet = true;
    }
    if (delta.fontWeight != CSS::FontWeight::Normal) target.fontWeight = delta.fontWeight;
    if (delta.textAlign != CSS::TextAlign::Left) target.textAlign = delta.textAlign;
    if (delta.display != CSS::Display::Block) target.display = delta.display;
    if (delta.overflowX != CSS::Overflow::Visible) target.overflowX = delta.overflowX;
    if (delta.overflowY != CSS::Overflow::Visible) target.overflowY = delta.overflowY;
    if (delta.position != CSS::Position::Static) target.position = delta.position;
    if (delta.boxSizing != CSS::BoxSizing::ContentBox) target.boxSizing = delta.boxSizing;
    if (!delta.padding[0].isZero() || !delta.padding[1].isZero() || !delta.padding[2].isZero() || !delta.padding[3].isZero())
        memcpy(target.padding, delta.padding, sizeof(CssLength)*4);
    if (!delta.margin[0].isZero() || !delta.margin[1].isZero() || !delta.margin[2].isZero() || !delta.margin[3].isZero())
        memcpy(target.margin, delta.margin, sizeof(CssLength)*4);
    if (delta.marginAuto[0] || delta.marginAuto[1] || delta.marginAuto[2] || delta.marginAuto[3])
        memcpy(target.marginAuto, delta.marginAuto, sizeof(bool)*4);
    if (delta.explicitWidth.isSet())  target.explicitWidth = delta.explicitWidth;
    if (delta.explicitHeight.isSet()) target.explicitHeight = delta.explicitHeight;
    if (delta.minWidth.isSet())       target.minWidth = delta.minWidth;
    if (delta.maxWidth.isSet())       target.maxWidth = delta.maxWidth;
    if (delta.minHeight.isSet())      target.minHeight = delta.minHeight;
    if (delta.maxHeight.isSet())      target.maxHeight = delta.maxHeight;
#ifdef MORPH_FEATURE_FLEX
    if (delta.flexDirection != CSS::FlexDirection::Row) target.flexDirection = delta.flexDirection;
    if (!delta.gap.isZero())             target.gap = delta.gap;
    if (delta.justifyContent != CSS::JustifyContent::FlexStart) target.justifyContent = delta.justifyContent;
    if (delta.alignItems != CSS::AlignItems::Stretch) target.alignItems = delta.alignItems;
    if (delta.alignSelf != CSS::AlignSelf::Auto) target.alignSelf = delta.alignSelf;
    if (delta.flexWrap != CSS::FlexWrap::Nowrap) target.flexWrap = delta.flexWrap;
    if (delta.flexGrow != 0.0f)        target.flexGrow = delta.flexGrow;
    if (delta.flexShrink != 1.0f)      target.flexShrink = delta.flexShrink;
    if (delta.flexBasis != "auto")     target.flexBasis = delta.flexBasis;
#endif
#ifdef MORPH_FEATURE_GRID
    // Grid hover/active deltas snap discretely (like display): only
    // non-default fields ride the delta.
    if (!delta.gridTemplateColumns.empty()) target.gridTemplateColumns = delta.gridTemplateColumns;
    if (!delta.gridTemplateRows.empty()) target.gridTemplateRows = delta.gridTemplateRows;
    if (delta.gridAutoColumns != "auto") target.gridAutoColumns = delta.gridAutoColumns;
    if (delta.gridAutoRows != "auto") target.gridAutoRows = delta.gridAutoRows;
    if (delta.gridAutoFlow != CSS::GridAutoFlow::Row) target.gridAutoFlow = delta.gridAutoFlow;
    if (!delta.gridTemplateAreas.empty()) target.gridTemplateAreas = delta.gridTemplateAreas;
    if (delta.gridColumn != "auto / auto") target.gridColumn = delta.gridColumn;
    if (delta.gridRow != "auto / auto") target.gridRow = delta.gridRow;
    if (!delta.gridArea.empty()) target.gridArea = delta.gridArea;
    if (delta.alignContent != CSS::AlignContent::Stretch) target.alignContent = delta.alignContent;
    if (delta.justifyItems != CSS::JustifyContent::Stretch) target.justifyItems = delta.justifyItems;
    if (delta.justifySelf != CSS::JustifySelf::Auto) target.justifySelf = delta.justifySelf;
    if (delta.rowGapSet) { target.rowGap = delta.rowGap; target.rowGapSet = true; }
    if (delta.columnGapSet) { target.columnGap = delta.columnGap; target.columnGapSet = true; }
#endif
#ifdef MORPH_FEATURE_POSITION
    if (delta.left.isSet())  target.left = delta.left;
    if (delta.right.isSet()) target.right = delta.right;
    if (delta.top.isSet())   target.top = delta.top;
    if (delta.bottom.isSet()) target.bottom = delta.bottom;
#endif
#ifdef MORPH_FEATURE_ZINDEX
    if (delta.zIndexSet) {
        target.zIndex = delta.zIndex;
        target.zIndexSet = true;
    }
#endif
#ifdef MORPH_FEATURE_OPACITY
    if (delta.opacity != 1.0f) target.opacity = delta.opacity;
#endif
#ifdef MORPH_FEATURE_CURSOR
    if (delta.cursor != CSS::Cursor::Default) target.cursor = delta.cursor;
#endif
#ifdef MORPH_FEATURE_BORDER
    if (!delta.borderWidth.isZero()) target.borderWidth = delta.borderWidth;
    if (delta.borderTopWidth.isSet()) target.borderTopWidth = delta.borderTopWidth;
    if (delta.borderRightWidth.isSet()) target.borderRightWidth = delta.borderRightWidth;
    if (delta.borderBottomWidth.isSet()) target.borderBottomWidth = delta.borderBottomWidth;
    if (delta.borderLeftWidth.isSet()) target.borderLeftWidth = delta.borderLeftWidth;
    if (delta.borderColor[0] != 0.0f || delta.borderColor[1] != 0.0f || delta.borderColor[2] != 0.0f || delta.borderColor[3] != 1.0f)
        memcpy(target.borderColor, delta.borderColor, sizeof(float)*4);
    if (delta.borderTopColor[0] >= 0.0f)
        memcpy(target.borderTopColor, delta.borderTopColor, sizeof(float)*4);
    if (delta.borderRightColor[0] >= 0.0f)
        memcpy(target.borderRightColor, delta.borderRightColor, sizeof(float)*4);
    if (delta.borderBottomColor[0] >= 0.0f)
        memcpy(target.borderBottomColor, delta.borderBottomColor, sizeof(float)*4);
    if (delta.borderLeftColor[0] >= 0.0f)
        memcpy(target.borderLeftColor, delta.borderLeftColor, sizeof(float)*4);
    if (delta.borderStyle != CSS::BorderStyle::None) target.borderStyle = delta.borderStyle;
    if (delta.borderTopStyle != CSS::BorderStyle::None) target.borderTopStyle = delta.borderTopStyle;
    if (delta.borderRightStyle != CSS::BorderStyle::None) target.borderRightStyle = delta.borderRightStyle;
    if (delta.borderBottomStyle != CSS::BorderStyle::None) target.borderBottomStyle = delta.borderBottomStyle;
    if (delta.borderLeftStyle != CSS::BorderStyle::None) target.borderLeftStyle = delta.borderLeftStyle;
    if (delta.borderTopLeftRadius.isSet()) target.borderTopLeftRadius = delta.borderTopLeftRadius;
    if (delta.borderTopRightRadius.isSet()) target.borderTopRightRadius = delta.borderTopRightRadius;
    if (delta.borderBottomRightRadius.isSet()) target.borderBottomRightRadius = delta.borderBottomRightRadius;
    if (delta.borderBottomLeftRadius.isSet()) target.borderBottomLeftRadius = delta.borderBottomLeftRadius;
    if (delta.borderImageEnabled)
    {
        target.borderImageEnabled = true;
        target.borderImageIsGradient = delta.borderImageIsGradient;
        target.borderImageSlice = delta.borderImageSlice;
    }
#endif
#ifdef MORPH_FEATURE_OUTLINE
    if (delta.outlineSet)
        static_cast<OutlineStyle&>(target) = static_cast<const OutlineStyle&>(delta);
#endif
#ifdef MORPH_FEATURE_TEXT_SHADOW
    if (delta.textShadowSet)
        static_cast<TextShadowStyle&>(target) = static_cast<const TextShadowStyle&>(delta);
#endif
#ifdef MORPH_FEATURE_GRADIENT
    if (delta.borderGradientSet)
    {
        target.borderGradient = delta.borderGradient;
        target.borderGradientSet = true;
    }
#endif
#ifdef MORPH_FEATURE_SCROLL
    if (delta.scrollbarWidth != 8.0f) target.scrollbarWidth = delta.scrollbarWidth;
    if (delta.scrollbarTrackColor[0] != 0.85f || delta.scrollbarTrackColor[1] != 0.85f || delta.scrollbarTrackColor[2] != 0.85f || delta.scrollbarTrackColor[3] != 0.4f)
        memcpy(target.scrollbarTrackColor, delta.scrollbarTrackColor, sizeof(float)*4);
    if (delta.scrollbarThumbColor[0] != 0.5f || delta.scrollbarThumbColor[1] != 0.5f || delta.scrollbarThumbColor[2] != 0.5f || delta.scrollbarThumbColor[3] != 0.6f)
        memcpy(target.scrollbarThumbColor, delta.scrollbarThumbColor, sizeof(float)*4);
    if (delta.scrollbarBorderRadius != 4.0f) target.scrollbarBorderRadius = delta.scrollbarBorderRadius;
#endif
#ifdef MORPH_FEATURE_TRANSFORM
    if (delta.transformSet) {
        memcpy(target.matrix, delta.matrix, sizeof(float) * 16);
        target.transformSet = true;
        // Carry the source CSS so the caller can re-resolve percentages
        // against the node's real border box.
        target.cssValue = delta.cssValue;
        target.cssW = delta.cssW;
        target.cssH = delta.cssH;
    }
    if (delta.originSet) {
        target.originX = delta.originX;
        target.originY = delta.originY;
        target.originSet = true;
    }
#endif
}

#ifdef MORPH_FEATURE_TRANSFORM
// A state delta may carry a percentage transform. Its matrix was composed
// against a zero box (state styles are build-time deltas), so re-resolve it
// against the node's current size after the delta lands.
static void resolveDeltaTransform(MorphNode* node, MorphStyle& target) {
    if (!target.cssValue.empty())
        morph::resolveCssTransform(target, node->w, node->h);
}
#endif

#ifdef MORPH_FEATURE_TEXT_SHADOW
// Compare every field of the shadow style, not just set/count: a hover rule
// may change offsets, blur, or color without changing the layer count.
static bool textShadowStyleEqual(const MorphStyle& a, const MorphStyle& b) {
    const auto& x = static_cast<const TextShadowStyle&>(a);
    const auto& y = static_cast<const TextShadowStyle&>(b);
    if (x.textShadowSet != y.textShadowSet || x.textShadowCount != y.textShadowCount)
        return false;
    if (!x.textShadowSet)
        return true;
    int count = x.textShadowCount;
    if (count < 0) count = 0;
    if (count > 4) count = 4;
    for (int i = 0; i < count; i++) {
        const TextShadow& s = x.textShadows[i];
        const TextShadow& t = y.textShadows[i];
        if (s.offsetX != t.offsetX || s.offsetY != t.offsetY || s.blur != t.blur
            || s.hasColor != t.hasColor
            || std::memcmp(s.color, t.color, sizeof(float) * 4) != 0)
            return false;
    }
    return true;
}
#endif

// Build the release target for a hover/active state: start from the current
// style, then for every field the state delta touched at press, revert it to
// its pre-state value — but only if it was left untouched (still equal to the
// press value). Fields that reactive effects updated during the state keep
// their current value, so effect-driven style changes are never clobbered by
// the pre-state snapshot.
static void buildReleaseStyle(MorphStyle& target, const MorphStyle& current,
                              const MorphStyle& pressStyle, const MorphStyle& preState) {
    target = current;
    auto arrDiff = [](const float* a, const float* b) {
        return std::memcmp(a, b, sizeof(float) * 4) != 0;
    };
    auto arrSame = [](const float* a, const float* b) {
        return std::memcmp(a, b, sizeof(float) * 4) == 0;
    };
    auto lenArrDiff = [](const CssLength* a, const CssLength* b) {
        for (int i = 0; i < 4; i++)
            if (a[i] != b[i]) return true;
        return false;
    };
    auto lenArrSame = [](const CssLength* a, const CssLength* b) {
        for (int i = 0; i < 4; i++)
            if (a[i] != b[i]) return false;
        return true;
    };
    if (arrDiff(pressStyle.bgColor, preState.bgColor) && arrSame(current.bgColor, pressStyle.bgColor))
        memcpy(target.bgColor, preState.bgColor, sizeof(float) * 4);
#ifdef MORPH_FEATURE_SHADOW
    if ((pressStyle.boxShadowSet != preState.boxShadowSet ||
         !morph::shadowsEqual(pressStyle, preState)) &&
        current.boxShadowSet == pressStyle.boxShadowSet &&
        morph::shadowsEqual(current, pressStyle))
    {
        static_cast<ShadowStyle&>(target) = static_cast<const ShadowStyle&>(preState);
    }
#endif
#ifdef MORPH_FEATURE_GRADIENT
    if ((pressStyle.bgGradientSet != preState.bgGradientSet ||
         !morph::gradientsEqual(pressStyle.bgGradient, preState.bgGradient)) &&
        current.bgGradientSet == pressStyle.bgGradientSet &&
        morph::gradientsEqual(current.bgGradient, pressStyle.bgGradient))
    {
        target.bgGradient = preState.bgGradient;
        target.bgGradientSet = preState.bgGradientSet;
    }
#endif
    if (arrDiff(pressStyle.color, preState.color) && arrSame(current.color, pressStyle.color))
        memcpy(target.color, preState.color, sizeof(float) * 4);
    if (lenArrDiff(pressStyle.padding, preState.padding) && lenArrSame(current.padding, pressStyle.padding))
        memcpy(target.padding, preState.padding, sizeof(CssLength) * 4);
    if (lenArrDiff(pressStyle.margin, preState.margin) && lenArrSame(current.margin, pressStyle.margin))
        memcpy(target.margin, preState.margin, sizeof(CssLength) * 4);
    if (std::memcmp(pressStyle.marginAuto, preState.marginAuto, sizeof(bool) * 4) != 0
        && std::memcmp(current.marginAuto, pressStyle.marginAuto, sizeof(bool) * 4) == 0)
        memcpy(target.marginAuto, preState.marginAuto, sizeof(bool) * 4);
#define SCALAR_REVERT(field)                                                        \
    if (pressStyle.field != preState.field && current.field == pressStyle.field)   \
        target.field = preState.field
    SCALAR_REVERT(borderRadius);
    SCALAR_REVERT(fontSize);
    SCALAR_REVERT(letterSpacing);
    SCALAR_REVERT(letterSpacingSet);
    SCALAR_REVERT(fontWeight);
    SCALAR_REVERT(textAlign);
    SCALAR_REVERT(display);
    SCALAR_REVERT(overflowX);
    SCALAR_REVERT(overflowY);
    SCALAR_REVERT(position);
    SCALAR_REVERT(boxSizing);
    SCALAR_REVERT(explicitWidth);
    SCALAR_REVERT(explicitHeight);
    SCALAR_REVERT(minWidth);
    SCALAR_REVERT(maxWidth);
    SCALAR_REVERT(minHeight);
    SCALAR_REVERT(maxHeight);
#ifdef MORPH_FEATURE_BORDER
    SCALAR_REVERT(borderWidth);
    SCALAR_REVERT(borderTopWidth);
    SCALAR_REVERT(borderRightWidth);
    SCALAR_REVERT(borderBottomWidth);
    SCALAR_REVERT(borderLeftWidth);
    SCALAR_REVERT(borderStyle);
    SCALAR_REVERT(borderTopStyle);
    SCALAR_REVERT(borderRightStyle);
    SCALAR_REVERT(borderBottomStyle);
    SCALAR_REVERT(borderLeftStyle);
    SCALAR_REVERT(borderTopLeftRadius);
    SCALAR_REVERT(borderTopRightRadius);
    SCALAR_REVERT(borderBottomRightRadius);
    SCALAR_REVERT(borderBottomLeftRadius);
    SCALAR_REVERT(borderImageEnabled);
    SCALAR_REVERT(borderImageIsGradient);
    SCALAR_REVERT(borderImageSlice);
#ifdef MORPH_FEATURE_OUTLINE
    SCALAR_REVERT(outlineSet);
    SCALAR_REVERT(outlineWidth);
    SCALAR_REVERT(outlineStyle);
    SCALAR_REVERT(outlineOffset);
    SCALAR_REVERT(outlineColorCurrent);
    if (arrDiff(pressStyle.outlineColor, preState.outlineColor)
        && arrSame(current.outlineColor, pressStyle.outlineColor))
        memcpy(target.outlineColor, preState.outlineColor, sizeof(float) * 4);
#endif
#ifdef MORPH_FEATURE_TEXT_SHADOW
    if (!textShadowStyleEqual(pressStyle, preState)
        && textShadowStyleEqual(current, pressStyle))
        static_cast<TextShadowStyle&>(target) = static_cast<const TextShadowStyle&>(preState);
#endif
    if (arrDiff(pressStyle.borderColor, preState.borderColor) && arrSame(current.borderColor, pressStyle.borderColor))
        memcpy(target.borderColor, preState.borderColor, sizeof(float) * 4);
    if (arrDiff(pressStyle.borderTopColor, preState.borderTopColor) && arrSame(current.borderTopColor, pressStyle.borderTopColor))
        memcpy(target.borderTopColor, preState.borderTopColor, sizeof(float) * 4);
    if (arrDiff(pressStyle.borderRightColor, preState.borderRightColor) && arrSame(current.borderRightColor, pressStyle.borderRightColor))
        memcpy(target.borderRightColor, preState.borderRightColor, sizeof(float) * 4);
    if (arrDiff(pressStyle.borderBottomColor, preState.borderBottomColor) && arrSame(current.borderBottomColor, pressStyle.borderBottomColor))
        memcpy(target.borderBottomColor, preState.borderBottomColor, sizeof(float) * 4);
    if (arrDiff(pressStyle.borderLeftColor, preState.borderLeftColor) && arrSame(current.borderLeftColor, pressStyle.borderLeftColor))
        memcpy(target.borderLeftColor, preState.borderLeftColor, sizeof(float) * 4);
#endif
#ifdef MORPH_FEATURE_GRADIENT
    if ((pressStyle.borderGradientSet != preState.borderGradientSet ||
         !morph::gradientsEqual(pressStyle.borderGradient, preState.borderGradient)) &&
        current.borderGradientSet == pressStyle.borderGradientSet &&
        morph::gradientsEqual(current.borderGradient, pressStyle.borderGradient))
    {
        target.borderGradient = preState.borderGradient;
        target.borderGradientSet = preState.borderGradientSet;
    }
#endif
#ifdef MORPH_FEATURE_FLEX
    SCALAR_REVERT(flexDirection);
    SCALAR_REVERT(gap);
    SCALAR_REVERT(justifyContent);
    SCALAR_REVERT(alignItems);
    SCALAR_REVERT(alignSelf);
    SCALAR_REVERT(flexWrap);
    SCALAR_REVERT(flexGrow);
    SCALAR_REVERT(flexShrink);
    SCALAR_REVERT(flexBasis);
#endif
#ifdef MORPH_FEATURE_POSITION
    SCALAR_REVERT(left);
    SCALAR_REVERT(right);
    SCALAR_REVERT(top);
    SCALAR_REVERT(bottom);
#endif
#ifdef MORPH_FEATURE_GRID
    SCALAR_REVERT(gridTemplateColumns);
    SCALAR_REVERT(gridTemplateRows);
    SCALAR_REVERT(gridAutoColumns);
    SCALAR_REVERT(gridAutoRows);
    SCALAR_REVERT(gridAutoFlow);
    SCALAR_REVERT(gridTemplateAreas);
    SCALAR_REVERT(gridColumn);
    SCALAR_REVERT(gridRow);
    SCALAR_REVERT(gridArea);
    SCALAR_REVERT(alignContent);
    SCALAR_REVERT(justifyItems);
    SCALAR_REVERT(justifySelf);
    SCALAR_REVERT(rowGap);
    SCALAR_REVERT(rowGapSet);
    SCALAR_REVERT(columnGap);
    SCALAR_REVERT(columnGapSet);
#endif
#ifdef MORPH_FEATURE_ZINDEX
    SCALAR_REVERT(zIndex);
    SCALAR_REVERT(zIndexSet);
#endif
#ifdef MORPH_FEATURE_OPACITY
    SCALAR_REVERT(opacity);
#endif
#ifdef MORPH_FEATURE_SCROLL
    SCALAR_REVERT(scrollbarWidth);
    SCALAR_REVERT(scrollbarBorderRadius);
    if (arrDiff(pressStyle.scrollbarTrackColor, preState.scrollbarTrackColor) && arrSame(current.scrollbarTrackColor, pressStyle.scrollbarTrackColor))
        memcpy(target.scrollbarTrackColor, preState.scrollbarTrackColor, sizeof(float) * 4);
    if (arrDiff(pressStyle.scrollbarThumbColor, preState.scrollbarThumbColor) && arrSame(current.scrollbarThumbColor, pressStyle.scrollbarThumbColor))
        memcpy(target.scrollbarThumbColor, preState.scrollbarThumbColor, sizeof(float) * 4);
#endif
#ifdef MORPH_FEATURE_CURSOR
    SCALAR_REVERT(cursor);
#endif
#ifdef MORPH_FEATURE_TRANSFORM
    SCALAR_REVERT(transformSet);
    if (memcmp(pressStyle.matrix, preState.matrix, sizeof(float) * 16) != 0
        && memcmp(current.matrix, pressStyle.matrix, sizeof(float) * 16) == 0)
        memcpy(target.matrix, preState.matrix, sizeof(float) * 16);
    // The source CSS drives post-layout percentage resolution. A released
    // state must restore it too, or a later resize would re-apply the hover
    // transform.
    if (pressStyle.cssValue != preState.cssValue
        && current.cssValue == pressStyle.cssValue) {
        target.cssValue = preState.cssValue;
        target.cssW = preState.cssW;
        target.cssH = preState.cssH;
    }
    SCALAR_REVERT(originSet);
    if (pressStyle.originSet && !preState.originSet
        && current.originSet == pressStyle.originSet) {
        target.originSet = false;
    }
    if ((pressStyle.originX != preState.originX || pressStyle.originY != preState.originY)
        && current.originX == pressStyle.originX && current.originY == pressStyle.originY) {
        target.originX = preState.originX;
        target.originY = preState.originY;
    }
#endif
#undef SCALAR_REVERT
}

#ifdef MORPH_FEATURE_MEDIA
void MorphNode::applyResponsiveStyles(float viewportWidth) {
    if (!mediaStyles.empty()) {
        int width = (int)std::floor(viewportWidth);
        int chosen = -1;
        for (size_t i = 0; i < mediaStyles.size(); i++) {
            const MediaStyle& media = mediaStyles[i];
            if (width >= media.minWidth &&
                (media.maxWidth < 0 || width <= media.maxWidth)) {
                chosen = (int)i;
                break;
            }
        }
        if (chosen != m_mediaStyleIndex) {
            MorphStyle beforeVariant = style;
            if (chosen >= 0) {
                style = mediaStyles[(size_t)chosen].style;
                m_colorInherited = mediaStyles[(size_t)chosen].colorInherited;
                m_colorOverridden = mediaStyles[(size_t)chosen].colorOverridden;
            }
            m_mediaStyleIndex = chosen;
            invalidateFontCacheSubtree();
            // A resize while hovered/active keeps the state delta on top of
            // the newly selected breakpoint base.
            if (m_hoverState && hoverStyle) {
                applyStyleDelta(style, *hoverStyle);
#ifdef MORPH_FEATURE_TRANSFORM
                resolveDeltaTransform(this, style);
#endif
            }
            if (m_activeState && activeStyle) {
                applyStyleDelta(style, *activeStyle);
#ifdef MORPH_FEATURE_TRANSFORM
                resolveDeltaTransform(this, style);
#endif
            }
            // Breakpoint switched to a paint-only variant: repaint
            // without relayout (same gate as hover/state deltas).
            markDirty(PaintDirty);
            if (hasLayoutDiff(beforeVariant, style))
                markDirty(LayoutDirty);
        }
    }
    for (MorphNode* child : children) {
        child->applyResponsiveStyles(viewportWidth);
    }
}
#endif

static void _retargetState(MorphNode* node, bool hover, bool on) {
    MorphStyle* delta = hover ? node->hoverStyle : node->activeStyle;
    if (!delta) return;
    if (hover)
        node->m_hoverState = on;
    else
        node->m_activeState = on;

    HoverTransition*& trans = node->m_stateTransition;
    if (!trans) {
        trans = new HoverTransition();
        // States that are never pressed must still unwind cleanly on release,
        // so seed every snapshot with the current style (press == pre → the
        // release reverts are no-ops).
        trans->preHoverStyle = node->style;
        trans->pressStyle = node->style;
        trans->preActiveStyle = node->style;
        trans->pressActiveStyle = node->style;
    }
    MorphStyle layoutBefore = node->style;

    // Complete any in-flight transition first. A mid-interpolation value is
    // neither the state's full style nor a settled value, so the release
    // equality tests below could not unwind it (that froze the style
    // permanently under rapid clicks). Snapping to the target leaves the
    // state fields equal to `pressStyle`, so reverts match cleanly.
    if (trans->active) {
        node->style = trans->targetStyle;
        trans->active = false;
    }

    MorphStyle target = node->style;
#ifdef MORPH_FEATURE_ANIMATION
    bool animRestored = false;
#endif
    if (on) {
        applyStyleDelta(target, *delta);
#ifdef MORPH_FEATURE_TRANSFORM
        resolveDeltaTransform(node, target);
#endif
        // Snapshot the pre-state at press — must capture the BASE animation
        // list (node->style is untouched so far) before the swap below.
        if (hover) {
            trans->preHoverStyle = node->style;
        } else {
            trans->preActiveStyle = node->style;
        }
#ifdef MORPH_FEATURE_ANIMATION
        // CSS `animation` configs from :hover rules swap in/out with the
        // state (browsers run hover animations only while hovered). The
        // swap is instant — the style transition interpolates scalars only,
        // so the animation must not wait for it to complete.
        target.animations = delta->animations;
        node->style.animations = delta->animations;
#endif
        // Press target must carry the swapped animation list so the hover-off
        // matrix restore can tell the hover state owned an animation.
        if (hover) {
            trans->pressStyle = target;
        } else {
            trans->pressActiveStyle = target;
        }
    } else {
        // Unwind the OFF states in reverse delta-stack order (active sits on
        // top of hover), so each revert restores the values the next revert's
        // equality check expects. Fields a reactive effect changed (never
        // equal to the press snapshot) keep their effect value.
        if (!node->m_activeState)
            buildReleaseStyle(target, target, trans->pressActiveStyle, trans->preActiveStyle);
        if (!node->m_hoverState)
            buildReleaseStyle(target, target, trans->pressStyle, trans->preHoverStyle);
#ifdef MORPH_FEATURE_ANIMATION
        // Restore the base `animation` configs when the hover state ends —
        // instantly, while scalar fields still transition. The animation was
        // writing the transform matrix every frame (so the equality check
        // above can't revert it), so restore the pre-hover matrix too.
        if (!node->m_hoverState) {
            target.animations = trans->preHoverStyle.animations;
            node->style.animations = trans->preHoverStyle.animations;
#ifdef MORPH_FEATURE_TRANSFORM
            if (!trans->preHoverStyle.animations.empty() ||
                !trans->pressStyle.animations.empty()) {
                memcpy(target.matrix, trans->preHoverStyle.matrix,
                       sizeof(float) * 16);
                target.transformSet = trans->preHoverStyle.transformSet;
                animRestored = true;
            }
#endif
        }
#endif
    }

    if (node->m_transitionDuration > 0.0f) {
        trans->startStyle = node->style;
        trans->targetStyle = target;
        trans->elapsed = 0.0f;
        trans->active = true;
    } else {
        node->style = target;
    }
#ifdef MORPH_FEATURE_ANIMATION
#ifdef MORPH_FEATURE_TRANSFORM
    if (animRestored) {
        // Browsers revert a removed animation's properties instantly — the
        // transition only interpolates the non-animated scalar deltas, never
        // the animation's transform. Snap the matrix now and freeze it in
        // the transition's start snapshot so the unwind doesn't animate back.
        memcpy(node->style.matrix, target.matrix, sizeof(float) * 16);
        node->style.transformSet = target.transformSet;
        if (trans->active)
            memcpy(trans->startStyle.matrix, target.matrix,
                   sizeof(float) * 16);
    }
#endif
#endif
    node->invalidatePaintOrder();
    node->markDirty(PaintDirty);
    if (hasLayoutDiff(layoutBefore, node->style))
        node->markDirty(LayoutDirty);
}

void MorphNode::onHover(bool state) {
    _retargetState(this, true, state);
    _applyAncestorHover(state);
}

void MorphNode::onActive(bool state) {
    _retargetState(this, false, state);
    _applyAncestorActive(state);
}

static void _applyOneAncestorRule(MorphNode* child, const AncestorHoverRule& rule,
                                  AncestorHoverTransition*& t, bool state) {
    if (state) {
        if (!t) {
            t = new AncestorHoverTransition();
        }
        if (t->applyCount == 0)
            t->revertStyle = child->style;
        t->applyCount++;

        MorphStyle layoutBefore = child->style;
        if (child->m_transitionDuration > 0.0f && t->active) {
            t->targetStyle = child->style;
            applyStyleDelta(t->targetStyle, rule.style);
#ifdef MORPH_FEATURE_TRANSFORM
            resolveDeltaTransform(child, t->targetStyle);
#endif
            t->applying = true;
            t->elapsed = 0.0f;
        } else if (child->m_transitionDuration > 0.0f) {
            t->targetStyle = child->style;
            applyStyleDelta(t->targetStyle, rule.style);
#ifdef MORPH_FEATURE_TRANSFORM
            resolveDeltaTransform(child, t->targetStyle);
#endif
            t->applying = true;
            t->elapsed = 0.0f;
            t->active = true;
        } else {
            applyStyleDelta(child->style, rule.style);
#ifdef MORPH_FEATURE_TRANSFORM
            resolveDeltaTransform(child, child->style);
#endif
        }
        child->invalidatePaintOrder();
        child->markDirty(PaintDirty);
        if (hasLayoutDiff(layoutBefore, child->style))
            child->markDirty(LayoutDirty);
    } else {
        if (!t) return;
        t->applyCount--;
        if (t->applyCount > 0) return;

        MorphStyle layoutBefore = child->style;
        if (t->active) {
            t->applying = false;
            t->elapsed = 0.0f;
        } else if (child->m_transitionDuration > 0.0f) {
            t->applying = false;
            t->elapsed = 0.0f;
            t->active = true;
        } else {
            child->style = t->revertStyle;
        }
        child->invalidatePaintOrder();
        child->markDirty(PaintDirty);
        if (hasLayoutDiff(layoutBefore, child->style))
            child->markDirty(LayoutDirty);
    }
}

void MorphNode::_applyAncestorHover(bool state) {
    for (auto* child : children) {
        child->_applyAncestorHover(state);
        for (auto& rule : child->m_ancestorHoverRules) {
            if (rule.ancestorTag.empty() || ::toString(type) == rule.ancestorTag) {
                _applyOneAncestorRule(child, rule, child->m_ancestorHoverTransition, state);
            }
        }
    }
}

void MorphNode::_applyAncestorActive(bool state) {
    for (auto* child : children) {
        child->_applyAncestorActive(state);
        for (auto& rule : child->m_ancestorActiveRules) {
            if (rule.ancestorTag.empty() || ::toString(type) == rule.ancestorTag) {
                _applyOneAncestorRule(child, rule, child->m_ancestorActiveTransition, state);
            }
        }
    }
}

static void _updateStateTransition(MorphNode* node, HoverTransition*& trans, float dt) {
    if (!trans || !trans->active) return;
    trans->elapsed += dt;
    float t = trans->elapsed / node->m_transitionDuration;
    if (t >= 1.0f) {
        t = 1.0f;
        node->style = trans->targetStyle;
        trans->active = false;
    } else {
        MorphNode::interpolateStyles(node->style, trans->startStyle,
                                     trans->targetStyle,
                                     applyEasing(t, node->m_transitionEasing));
    }
    node->markDirty(PaintDirty);
}

void MorphNode::updateStateTransition(float dt) {
    _updateStateTransition(this, m_stateTransition, dt);
}

void MorphNode::interruptStateTransitions() {
    // A reactive effect is about to (or just did) write style fields. Any
    // running state transition must be completed to its target first: a
    // mid-interpolation value is neither the state's full style nor the
    // effect's value, so a later hover/active release would misread it as an
    // effect-write and keep it stuck. Snapping to the target leaves non-effect
    // fields equal to `pressStyle`, so `buildReleaseStyle` reverts them cleanly
    // while effect-written fields (set after this call) keep their value.
    if (m_stateTransition && m_stateTransition->active) {
        style = m_stateTransition->targetStyle;
        m_stateTransition->active = false;
    }
}

void MorphNode::interpolateStyles(MorphStyle& out, const MorphStyle& a,
                                   const MorphStyle& b, float t) {
    // Lengths lerp when both sides use the same unit; anything unset or
    // mixed-unit snaps to the target (calc()-style cross-unit lerp needs
    // resolved px on both sides, which transitions don't carry).
    auto lerpLength = [t](const CssLength& av, const CssLength& bv) {
        if (!av.isSet() || !bv.isSet() || av.unit != bv.unit) return bv;
        CssLength o;
        o.value = av.value + (bv.value - av.value) * t;
        o.unit = av.unit;
        return o;
    };
    for (int i = 0; i < 4; i++) {
        out.bgColor[i] = a.bgColor[i] + (b.bgColor[i] - a.bgColor[i]) * t;
        out.color[i] = a.color[i] + (b.color[i] - a.color[i]) * t;
        out.padding[i] = lerpLength(a.padding[i], b.padding[i]);
        out.margin[i] = lerpLength(a.margin[i], b.margin[i]);
        out.marginAuto[i] = b.marginAuto[i];
    }
    out.borderRadius = lerpLength(a.borderRadius, b.borderRadius);
    out.fontSize = lerpLength(a.fontSize, b.fontSize);

#ifdef MORPH_FEATURE_GRADIENT
    if (a.bgGradientSet && b.bgGradientSet)
    {
        morph::lerpGradient(out.bgGradient, a.bgGradient, b.bgGradient, t);
        out.bgGradientSet = true;
    }
    else if (t < 0.5f)
    {
        // Discrete flip toward/away from "no gradient", like browsers.
        out.bgGradient = a.bgGradient;
        out.bgGradientSet = a.bgGradientSet;
    }
    else
    {
        out.bgGradient = b.bgGradient;
        out.bgGradientSet = b.bgGradientSet;
    }
#endif

    out.explicitWidth = lerpLength(a.explicitWidth, b.explicitWidth);
    out.explicitHeight = lerpLength(a.explicitHeight, b.explicitHeight);
    out.minWidth = lerpLength(a.minWidth, b.minWidth);
    out.maxWidth = lerpLength(a.maxWidth, b.maxWidth);
    out.minHeight = lerpLength(a.minHeight, b.minHeight);
    out.maxHeight = lerpLength(a.maxHeight, b.maxHeight);

    out.fontWeight = b.fontWeight;
    out.overflowX = b.overflowX;
    out.overflowY = b.overflowY;
    out.display = b.display;
#ifdef MORPH_FEATURE_GRID
    // Grid transitions flip discretely at the midpoint, like browsers
    // (no track interpolation).
    if (t < 0.5f)
    {
        static_cast<GridStyle&>(out) = static_cast<const GridStyle&>(a);
    }
    else
    {
        static_cast<GridStyle&>(out) = static_cast<const GridStyle&>(b);
    }
#endif
    out.position = b.position;
    out.textAlign = b.textAlign;
    out.boxSizing = b.boxSizing;

#ifdef MORPH_FEATURE_BORDER
    out.borderWidth = lerpLength(a.borderWidth, b.borderWidth);
    // Per-side widths/colors and corners interpolate from their used
    // values: an unset side falls back to its shorthand, so a hover
    // that introduces a per-side override animates smoothly instead of
    // snapping. Both unset stays unset.
    auto lerpSide = [t](const CssLength& as, const CssLength& bs,
                      const CssLength& ah, const CssLength& bh) {
        if (!as.isSet() && !bs.isSet()) return bs;
        const CssLength& ea = as.isSet() ? as : ah;
        const CssLength& eb = bs.isSet() ? bs : bh;
        if (ea.unit != eb.unit) return t < 0.5f ? ea : eb;
        CssLength o;
        o.value = ea.value + (eb.value - ea.value) * t;
        o.unit = ea.unit;
        return o;
    };
    out.borderTopWidth = lerpSide(a.borderTopWidth, b.borderTopWidth, a.borderWidth, b.borderWidth);
    out.borderRightWidth = lerpSide(a.borderRightWidth, b.borderRightWidth, a.borderWidth, b.borderWidth);
    out.borderBottomWidth = lerpSide(a.borderBottomWidth, b.borderBottomWidth, a.borderWidth, b.borderWidth);
    out.borderLeftWidth = lerpSide(a.borderLeftWidth, b.borderLeftWidth, a.borderWidth, b.borderWidth);
    for (int i = 0; i < 4; i++)
        out.borderColor[i] = a.borderColor[i] + (b.borderColor[i] - a.borderColor[i]) * t;
    auto lerpSideColor = [t](const float* as, const float* bs, const float* ah, const float* bh, float* o) {
        if (as[0] < 0.0f && bs[0] < 0.0f) {
            for (int i = 0; i < 4; i++) o[i] = bs[i];
            return;
        }
        const float* ea = as[0] >= 0.0f ? as : ah;
        const float* eb = bs[0] >= 0.0f ? bs : bh;
        for (int i = 0; i < 4; i++) o[i] = ea[i] + (eb[i] - ea[i]) * t;
    };
    lerpSideColor(a.borderTopColor, b.borderTopColor, a.borderColor, b.borderColor, out.borderTopColor);
    lerpSideColor(a.borderRightColor, b.borderRightColor, a.borderColor, b.borderColor, out.borderRightColor);
    lerpSideColor(a.borderBottomColor, b.borderBottomColor, a.borderColor, b.borderColor, out.borderBottomColor);
    lerpSideColor(a.borderLeftColor, b.borderLeftColor, a.borderColor, b.borderColor, out.borderLeftColor);
    out.borderStyle = b.borderStyle;
    out.borderTopStyle = b.borderTopStyle;
    out.borderRightStyle = b.borderRightStyle;
    out.borderBottomStyle = b.borderBottomStyle;
    out.borderLeftStyle = b.borderLeftStyle;
    out.borderTopLeftRadius = lerpSide(a.borderTopLeftRadius, b.borderTopLeftRadius, a.borderRadius, b.borderRadius);
    out.borderTopRightRadius = lerpSide(a.borderTopRightRadius, b.borderTopRightRadius, a.borderRadius, b.borderRadius);
    out.borderBottomRightRadius = lerpSide(a.borderBottomRightRadius, b.borderBottomRightRadius, a.borderRadius, b.borderRadius);
    out.borderBottomLeftRadius = lerpSide(a.borderBottomLeftRadius, b.borderBottomLeftRadius, a.borderRadius, b.borderRadius);
    out.borderImageEnabled = b.borderImageEnabled;
    out.borderImageIsGradient = b.borderImageIsGradient;
    out.borderImageSlice = b.borderImageSlice;
#endif
#ifdef MORPH_FEATURE_GRADIENT
    if (a.borderGradientSet && b.borderGradientSet)
    {
        morph::lerpGradient(out.borderGradient, a.borderGradient, b.borderGradient, t);
        out.borderGradientSet = true;
    }
    else if (t < 0.5f)
    {
        // Discrete flip toward/away from "no gradient", like browsers.
        out.borderGradient = a.borderGradient;
        out.borderGradientSet = a.borderGradientSet;
    }
    else
    {
        out.borderGradient = b.borderGradient;
        out.borderGradientSet = b.borderGradientSet;
    }
#endif
#ifdef MORPH_FEATURE_SHADOW
    if (a.boxShadowSet && b.boxShadowSet)
    {
        ShadowStyle sa = static_cast<const ShadowStyle&>(a);
        ShadowStyle sb = static_cast<const ShadowStyle&>(b);
        ShadowStyle so;
        morph::lerpShadow(so, sa, sb, t);
        static_cast<ShadowStyle&>(out) = so;
    }
    else if (t < 0.5f)
    {
        // Discrete flip toward/away from "no shadow", like browsers.
        static_cast<ShadowStyle&>(out) = static_cast<const ShadowStyle&>(a);
    }
    else
    {
        static_cast<ShadowStyle&>(out) = static_cast<const ShadowStyle&>(b);
    }
#endif

#ifdef MORPH_FEATURE_FLEX
    out.gap = lerpLength(a.gap, b.gap);
    out.flexDirection = b.flexDirection;
    out.justifyContent = b.justifyContent;
    out.alignItems = b.alignItems;
    out.alignSelf = b.alignSelf;
    out.flexWrap = b.flexWrap;
#endif

#ifdef MORPH_FEATURE_POSITION
    out.left = lerpLength(a.left, b.left);
    out.right = lerpLength(a.right, b.right);
    out.top = lerpLength(a.top, b.top);
    out.bottom = lerpLength(a.bottom, b.bottom);
#endif

#ifdef MORPH_FEATURE_ZINDEX
    out.zIndex = b.zIndex;
    out.zIndexSet = b.zIndexSet;
#endif

#ifdef MORPH_FEATURE_OPACITY
    out.opacity = a.opacity + (b.opacity - a.opacity) * t;
#endif

#ifdef MORPH_FEATURE_SCROLL
    out.scrollbarWidth = a.scrollbarWidth + (b.scrollbarWidth - a.scrollbarWidth) * t;
    for (int i = 0; i < 4; i++) {
        out.scrollbarTrackColor[i] = a.scrollbarTrackColor[i] + (b.scrollbarTrackColor[i] - a.scrollbarTrackColor[i]) * t;
        out.scrollbarThumbColor[i] = a.scrollbarThumbColor[i] + (b.scrollbarThumbColor[i] - a.scrollbarThumbColor[i]) * t;
    }
    out.scrollbarBorderRadius = a.scrollbarBorderRadius + (b.scrollbarBorderRadius - a.scrollbarBorderRadius) * t;
#endif

#ifdef MORPH_FEATURE_CURSOR
    out.cursor = b.cursor;
#endif

#ifdef MORPH_FEATURE_TRANSFORM
    // Transition between transforms: interpolate the matrices; a missing
    // (none) side interpolates against identity.  The origin interpolates
    // linearly (browsers interpolate it as a simple pair).
    if (a.transformSet || b.transformSet) {
        float ma[16], mb[16];
        morph::mat4Identity(ma);
        morph::mat4Identity(mb);
        if (a.transformSet) memcpy(ma, a.matrix, sizeof(float) * 16);
        if (b.transformSet) memcpy(mb, b.matrix, sizeof(float) * 16);
        morph::mat4Interpolate(ma, mb, t, out.matrix);
        out.transformSet = true;
    } else {
        out.transformSet = false;
    }
    if (a.originSet || b.originSet) {
        out.originX = a.originX + (b.originX - a.originX) * t;
        out.originY = a.originY + (b.originY - a.originY) * t;
        out.originSet = true;
    }
#endif
}

static void _updateAncestorTransition(MorphNode* node, AncestorHoverTransition* t, float dt) {
    if (!t || !t->active) return;
    float dur = node->m_transitionDuration > 0.0f ? node->m_transitionDuration : 0.3f;
    t->elapsed += dt;
    float tt = t->elapsed / dur;
    if (tt >= 1.0f) {
        tt = 1.0f;
        if (t->applying) {
            node->style = t->targetStyle;
        } else {
            node->style = t->revertStyle;
        }
        t->active = false;
    } else {
        const MorphStyle& from = t->applying
            ? t->revertStyle
            : t->targetStyle;
        const MorphStyle& to = t->applying
            ? t->targetStyle
            : t->revertStyle;
        MorphNode::interpolateStyles(node->style, from, to, applyEasing(tt, node->m_transitionEasing));
    }
    node->markDirty(PaintDirty);
}

void MorphNode::updateAncestorHoverTransition(float dt) {
    _updateAncestorTransition(this, m_ancestorHoverTransition, dt);
}

void MorphNode::updateAncestorActiveTransition(float dt) {
    _updateAncestorTransition(this, m_ancestorActiveTransition, dt);
}

static bool hasLayoutDiff(const MorphStyle& a, const MorphStyle& b) {
    // Layout-affecting fields only: colors, gradients, radii,
    // shadows, opacity, transforms and cursor are paint/compositor
    // state and deliberately excluded — a delta touching only those
    // repaints without relayout (hover backgrounds, color anims).
    // Keep coverage complete: a missing field here is a stale-layout
    // bug on state transitions (hover/active/responsive deltas).
    if (memcmp(a.padding, b.padding, sizeof(a.padding)) != 0) return true;
    if (memcmp(a.margin, b.margin, sizeof(a.margin)) != 0) return true;
    if (memcmp(a.marginAuto, b.marginAuto, sizeof(a.marginAuto)) != 0) return true;
    if (a.explicitWidth != b.explicitWidth) return true;
    if (a.explicitHeight != b.explicitHeight) return true;
    if (a.minWidth != b.minWidth || a.maxWidth != b.maxWidth) return true;
    if (a.minHeight != b.minHeight || a.maxHeight != b.maxHeight) return true;
    if (a.fontSize != b.fontSize) return true;
    if (a.fontWeight != b.fontWeight) return true;
    if (a.letterSpacing != b.letterSpacing || a.letterSpacingSet != b.letterSpacingSet) return true;
    if (a.aspectRatio != b.aspectRatio) return true;
    if (a.whiteSpace != b.whiteSpace) return true;
    if (a.overflowX != b.overflowX || a.overflowY != b.overflowY) return true;
    if (a.display != b.display || a.position != b.position) return true;
    if (a.textAlign != b.textAlign || a.boxSizing != b.boxSizing) return true;
#ifdef MORPH_FEATURE_BORDER
    if (a.borderWidth != b.borderWidth) return true;
    if (a.borderTopWidth != b.borderTopWidth) return true;
    if (a.borderRightWidth != b.borderRightWidth) return true;
    if (a.borderBottomWidth != b.borderBottomWidth) return true;
    if (a.borderLeftWidth != b.borderLeftWidth) return true;
#endif
#ifdef MORPH_FEATURE_FLEX
    if (a.gap != b.gap) return true;
    if (a.alignSelf != b.alignSelf) return true;
    if (a.flexDirection != b.flexDirection || a.justifyContent != b.justifyContent ||
        a.alignItems != b.alignItems || a.flexWrap != b.flexWrap) return true;
    if (a.flexGrow != b.flexGrow || a.flexShrink != b.flexShrink) return true;
    if (a.flexBasis != b.flexBasis) return true;
#endif
#ifdef MORPH_FEATURE_GRID
    if (a.gridTemplateColumns != b.gridTemplateColumns ||
        a.gridTemplateRows != b.gridTemplateRows ||
        a.gridAutoColumns != b.gridAutoColumns || a.gridAutoRows != b.gridAutoRows ||
        a.gridAutoFlow != b.gridAutoFlow || a.gridTemplateAreas != b.gridTemplateAreas ||
        a.gridColumn != b.gridColumn || a.gridRow != b.gridRow || a.gridArea != b.gridArea ||
        a.alignContent != b.alignContent || a.justifyItems != b.justifyItems ||
        a.justifySelf != b.justifySelf) return true;
    if (a.rowGap != b.rowGap || a.rowGapSet != b.rowGapSet ||
        a.columnGap != b.columnGap || a.columnGapSet != b.columnGapSet) return true;
#endif
#ifdef MORPH_FEATURE_POSITION
    if (a.left != b.left || a.right != b.right || a.top != b.top || a.bottom != b.bottom) return true;
#endif
#ifdef MORPH_FEATURE_SCROLL
    if (a.scrollbarWidth != b.scrollbarWidth) return true;
#endif
#ifdef MORPH_FEATURE_ZINDEX
    if (a.zIndex != b.zIndex || a.zIndexSet != b.zIndexSet) return true;
#endif
    return false;
}

static bool isLayoutAnimProperty(AnimProperty p) {
    return p == AnimProperty::X || p == AnimProperty::Y
        || p == AnimProperty::W || p == AnimProperty::H;
}

bool MorphNode::localTickWork() const {
    if (m_stateTransition && m_stateTransition->active)
        return true;
    if (m_ancestorHoverTransition && m_ancestorHoverTransition->active)
        return true;
    if (m_ancestorActiveTransition && m_ancestorActiveTransition->active)
        return true;
    for (const auto& a : m_animations)
        if (a.running && !a.finished)
            return true;
#ifdef MORPH_FEATURE_SCROLL
    if (scrollTargetX != scrollX || scrollTargetY != scrollY)
        return true;
#endif
#ifdef MORPH_FEATURE_ANIMATION
    if (cssAnimTickPending())
        return true;
#endif
    return false;
}

bool MorphNode::subtreeTickWork() const {
    if (m_tickCacheVer == m_paintVersion)
        return m_tickCacheVal;
    bool r = localTickWork();
    if (!r)
    {
        for (auto* c : children)
            if (c->subtreeTickWork()) { r = true; break; }
    }
    m_tickCacheVer = m_paintVersion;
    m_tickCacheVal = r;
    return r;
}

bool MorphNode::subtreeHasSchedule() const {
    if (m_schedCacheVer == m_paintVersion)
        return m_schedCacheVal;
    bool r = localHasSchedule();
    if (!r)
    {
        for (auto* c : children)
            if (c->subtreeHasSchedule()) { r = true; break; }
    }
    m_schedCacheVer = m_paintVersion;
    m_schedCacheVal = r;
    return r;
}

void MorphNode::update(float dt) {
    // Prune static subtrees: no time-driven work anywhere below (and
    // none on this node) means every tick function would early-out
    // and the flag recompute below would only re-derive false/false.
    // Invalidation is sound via m_paintVersion (see node.h): tick
    // work can only appear through paint-marking activations.
    if (!subtreeTickWork())
    {
        // Defensive flag hygiene: interruptStateTransitions() can
        // clear tick work without an update() recompute in between;
        // never leave stale transitioning flags behind (they would
        // keep isAnimating()'s old flag readers honest and mirror
        // the recompute tail below).
        if (m_isTransitioning || m_hasLayoutTransition)
        {
            m_isTransitioning = false;
            m_hasLayoutTransition = false;
            markDirty(PaintDirty);
        }
        return;
    }
    const uint32_t paintVerBefore = m_paintVersion;
    bool wasTransitioning = m_isTransitioning;
    bool wasLayoutTransition = m_hasLayoutTransition;
    m_isTransitioning = false;
    m_hasLayoutTransition = false;

    updateStateTransition(dt);
    updateAncestorHoverTransition(dt);
    updateAncestorActiveTransition(dt);
    updateAnimations(dt);
#ifdef MORPH_FEATURE_SCROLL
    updateSmoothScroll(dt);
#endif
#ifdef MORPH_FEATURE_ANIMATION
    updateCssAnimations(dt);
#endif

    if (m_stateTransition && m_stateTransition->active) {
        m_isTransitioning = true;
        if (hasLayoutDiff(m_stateTransition->startStyle, m_stateTransition->targetStyle))
            m_hasLayoutTransition = true;
    }
    if (m_ancestorHoverTransition && m_ancestorHoverTransition->active) {
        m_isTransitioning = true;
        if (hasLayoutDiff(m_ancestorHoverTransition->revertStyle, m_ancestorHoverTransition->targetStyle))
            m_hasLayoutTransition = true;
    }
    if (m_ancestorActiveTransition && m_ancestorActiveTransition->active) {
        m_isTransitioning = true;
        if (hasLayoutDiff(m_ancestorActiveTransition->revertStyle, m_ancestorActiveTransition->targetStyle))
            m_hasLayoutTransition = true;
    }
    if (m_ancestorActiveTransition && m_ancestorActiveTransition->active) {
        m_isTransitioning = true;
        if (hasLayoutDiff(m_ancestorActiveTransition->revertStyle, m_ancestorActiveTransition->targetStyle))
            m_hasLayoutTransition = true;
    }
    for (auto& a : m_animations) {
        if (a.running && !a.finished) {
            m_isTransitioning = true;
            if (isLayoutAnimProperty(a.property))
                m_hasLayoutTransition = true;
        }
    }
#ifdef MORPH_FEATURE_ANIMATION
    for (auto& st : m_cssAnimStates) {
        if (st.active) {
            m_isTransitioning = true;
            // Keep the subtree in the render frame (culling guard); whether
            // layout actually re-runs is decided by the dirty flags the
            // driver set on individual properties.
            m_hasLayoutTransition = true;
        }
    }
#endif

    for (auto* c : children) c->update(dt);

    if (m_isTransitioning != wasTransitioning) markDirty(PaintDirty);
    if (m_hasLayoutTransition != wasLayoutTransition) markDirty(PaintDirty);

    // Some tick sources advance time without paint-marking (CSS
    // animation delay phases, a clock jump straight past the active
    // window, caret idle timers). Their tick predicates read state
    // that changed without a version bump, which would leave
    // subtreeTickWork()'s cache stale-true forever. If this tick
    // produced no paint mark anywhere in the subtree, bump the
    // chain so caches recompute next pump (descendant bumps during
    // the loop above already changed m_paintVersion, which is how
    // ancestors detect their subtree ticked-with-marks).
    if (m_paintVersion == paintVerBefore)
        bumpPaintVersionChain();
}
