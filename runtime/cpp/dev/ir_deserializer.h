#pragma once
#include <cstring>
#include <cctype>
#include <cstdlib>
#include <vector>
#include "json_parser.h"
#include "node_registry.h"
#include "../core/node.h"
#include "../ui/rect.h"
#include "../ui/text.h"
#include "../ui/button.h"
#include "../ui/image.h"
#ifdef MORPH_FEATURE_SVG
#include "../ui/svg.h"
#endif
#include "../ui/input.h"
#include "../ui/morph_list.h"
#ifdef MORPH_FEATURE_SELECT
#include "../ui/select.h"
#endif
#ifdef MORPH_FEATURE_LIST_ITEM
#include "../ui/list_item.h"
#endif
#ifdef MORPH_FEATURE_LABEL
#include "../ui/label.h"
#endif
#ifdef MORPH_FEATURE_LINE_BREAK
#include "../ui/line_break.h"
#endif

// Defined below; style-array decoders near the top use it.
static void setLengthOpt(CssLength& dst, const JsonValue& val);

static void deleteNodeTree(MorphNode* node) {
    delete node;
}

// ── State var info from IR JSON ──
struct StateVarInfo {
    std::string getter;
    std::string setter;
    std::string init;
    std::string type; // deduced from init
};

// A string initializer arrives quoted (`"light"` or `'light'`). Detect it
// before numeric inference: a path such as "src/a.png" contains a dot and
// must not be mistaken for a double.
static inline bool morphQuotedInit(const std::string &raw) {
    if (raw.size() < 2)
        return false;
    return (raw.front() == '"' && raw.back() == '"') ||
           (raw.front() == '\'' && raw.back() == '\'');
}

// ── Style inheritance helpers ──────────────────────────────────
struct InheritedStyle {
    float color[4] = {0,0,0,1};
    CssLength fontSize = pxLen(16.0f);
    CSS::FontWeight fontWeight = CSS::FontWeight::Normal;
    CSS::TextAlign textAlign = CSS::TextAlign::Left;
};

static bool isDefaultColor(const float* c) {
    return c[0] == 0.0f && c[1] == 0.0f && c[2] == 0.0f && c[3] == 1.0f;
}

// Apply inherited values when child's value matches default
static void inheritStyle(MorphStyle& s, const InheritedStyle& parent) {
    if (isDefaultColor(s.color) && !isDefaultColor(parent.color))
        memcpy(s.color, parent.color, sizeof(float) * 4);
    if (s.fontSize == pxLen(16.0f) && parent.fontSize != pxLen(16.0f))
        s.fontSize = parent.fontSize;
    if (s.fontWeight == CSS::FontWeight::Normal && parent.fontWeight != CSS::FontWeight::Normal)
        s.fontWeight = parent.fontWeight;
    if (s.textAlign == CSS::TextAlign::Left && parent.textAlign != CSS::TextAlign::Left)
        s.textAlign = parent.textAlign;
}

// Compute the resolved style to pass to children
static InheritedStyle resolvedStyle(const MorphStyle& s, const InheritedStyle& parent) {
    InheritedStyle r = parent;
    if (!isDefaultColor(s.color)) memcpy(r.color, s.color, sizeof(float) * 4);
    if (s.fontSize != pxLen(16.0f)) r.fontSize = s.fontSize;
    if (s.fontWeight != CSS::FontWeight::Normal) r.fontWeight = s.fontWeight;
    if (s.textAlign != CSS::TextAlign::Left) r.textAlign = s.textAlign;
    return r;
}

// ── Style field helpers ────────────────────────────────────────
static void setColorFromJson(float* dst, const JsonValue& arr) {
    if (arr.type() == JsonType::Array && arr.size() >= 4) {
        dst[0] = arr[0].asFloat();
        dst[1] = arr[1].asFloat();
        dst[2] = arr[2].asFloat();
        dst[3] = arr[3].asFloat();
    }
}

#ifdef MORPH_FEATURE_SHADOW
// Mirror of the Rust serializer's `box_shadows` encoding: lengths ride as
// px numbers or unit strings (same `setLengthOpt` convention as radii).
static void setShadowsFromJson(MorphStyle& s, const JsonValue& arr) {
    if (arr.type() != JsonType::Array) {
        return;
    }
    s.boxShadowCount = 0;
    for (size_t i = 0; i < arr.size() && s.boxShadowCount < MORPH_SHADOW_MAX; i++) {
        const JsonValue& sh = arr[i];
        if (sh.type() != JsonType::Object) {
            continue;
        }
        BoxShadow& dst = s.boxShadows[s.boxShadowCount];
        dst.offsetX.value = 0.0f;
        dst.offsetX.unit = LengthUnit::Px;
        dst.offsetY.value = 0.0f;
        dst.offsetY.unit = LengthUnit::Px;
        dst.blur.value = 0.0f;
        dst.blur.unit = LengthUnit::Px;
        dst.spread.value = 0.0f;
        dst.spread.unit = LengthUnit::Px;
        if (!sh["offset_x"].isNull()) setLengthOpt(dst.offsetX, sh["offset_x"]);
        if (!sh["offset_y"].isNull()) setLengthOpt(dst.offsetY, sh["offset_y"]);
        if (!sh["blur"].isNull()) setLengthOpt(dst.blur, sh["blur"]);
        if (!sh["spread"].isNull()) setLengthOpt(dst.spread, sh["spread"]);
        setColorFromJson(dst.color, sh["color"]);
        dst.inset = !sh["inset"].isNull() && sh["inset"].asBool();
        s.boxShadowCount++;
    }
}
#endif

#ifdef MORPH_FEATURE_TEXT_SHADOW
static void setTextShadowsFromJson(MorphStyle& s, const JsonValue& arr) {
    if (arr.type() != JsonType::Array) return;
    s.textShadowSet = true;
    s.textShadowCount = 0;
    for (size_t i = 0; i < arr.size() && s.textShadowCount < 4; i++) {
        const JsonValue& sh = arr[i];
        if (sh.type() != JsonType::Object) continue;
        TextShadow& dst = s.textShadows[s.textShadowCount];
        dst.offsetX = pxLen(0.0f);
        dst.offsetY = pxLen(0.0f);
        dst.blur = pxLen(0.0f);
        if (!sh["offset_x"].isNull()) setLengthOpt(dst.offsetX, sh["offset_x"]);
        if (!sh["offset_y"].isNull()) setLengthOpt(dst.offsetY, sh["offset_y"]);
        if (!sh["blur"].isNull()) setLengthOpt(dst.blur, sh["blur"]);
        if (!sh["color"].isNull()) {
            dst.hasColor = true;
            setColorFromJson(dst.color, sh["color"]);
        } else {
            dst.hasColor = false;
            dst.color[0] = 0.0f; dst.color[1] = 0.0f;
            dst.color[2] = 0.0f; dst.color[3] = 1.0f;
        }
        s.textShadowCount++;
    }
}
#endif

#ifdef MORPH_FEATURE_GRADIENT
// Shape mirrors the Rust serializer (`serializer.rs::gradient`): angle xor
// corner, stops with [kind, value] positions and nullable hints.
static void setGradientFromJson(BgGradient& dst, const JsonValue& val) {
    if (val.type() != JsonType::Object) {
        return;
    }
    BgGradient g;
    if (!val["kind"].isNull()) {
        g.kind = val["kind"].asInt();
        if (g.kind < 0 || g.kind > 2) g.kind = 0;
    }
    if (!val["repeating"].isNull()) {
        g.repeating = val["repeating"].asBool();
    }
    if (!val["angle"].isNull()) {
        g.angleDeg = val["angle"].asFloat();
    }
    // Radial/conic center: [value, "percent"|"px"]. Center defaults to 50%.
    const JsonValue& center = val["center"];
    if (center.type() == JsonType::Array && center.size() >= 2) {
        auto readCenter = [](const JsonValue& c, float& v, bool& px) {
            if (c.type() != JsonType::Array || c.size() < 2) return;
            v = c[0].asFloat();
            px = c[1].asString() == "px";
        };
        readCenter(center[0], g.centerX, g.centerXPx);
        readCenter(center[1], g.centerY, g.centerYPx);
    }
    if (!val["radial_shape"].isNull()) {
        g.radialShape = val["radial_shape"].asInt();
    }
    if (!val["radial_size"].isNull()) {
        g.radialSize = val["radial_size"].asInt();
        g.radialExplicit = g.radialSize == 4;
        if (g.radialExplicit) {
            auto readRadius = [](const JsonValue& r, float& v, bool& pct) {
                if (r.type() != JsonType::Array || r.size() < 2) return;
                v = r[0].asFloat();
                pct = r[1].asString() == "percent";
            };
            readRadius(val["radial_x"], g.radialRX, g.radialRXPct);
            // A single explicit radius is a circle: y mirrors x.
            g.radialRY = g.radialRX;
            g.radialRYPct = g.radialRXPct;
            readRadius(val["radial_y"], g.radialRY, g.radialRYPct);
        }
    }
    if (!val["conic_from"].isNull()) {
        g.conicFrom = val["conic_from"].asFloat();
    }
    const JsonValue& corner = val["corner"];
    if (corner.type() == JsonType::Array && corner.size() >= 2) {
        g.isCorner = true;
        g.cornerX = corner[0].asFloat();
        g.cornerY = corner[1].asFloat();
    }
    const JsonValue& stops = val["stops"];
    if (stops.type() == JsonType::Array) {
        for (size_t i = 0; i < stops.size() && g.stopCount < MORPH_GRADIENT_MAX_STOPS; i++) {
            const JsonValue& s = stops[i];
            GradientStopData sd;
            setColorFromJson(sd.color, s["color"]);
            const JsonValue& pos = s["position"];
            if (pos.isNull()) {
                sd.posIsAuto = true;
            } else if (pos.type() == JsonType::Array && pos.size() >= 2) {
                sd.posIsAuto = false;
                sd.posIsPx = (pos[0].asString() == "px");
                sd.posValue = pos[1].asFloat();
            }
            if (!s["hint"].isNull()) {
                sd.hint = s["hint"].asFloat();
            }
            g.stops[g.stopCount++] = sd;
        }
    }
    if (g.stopCount >= 2) {
        dst = g;
        dst.enabled = true;
    }
}
#endif

#ifdef MORPH_FEATURE_ANIMATION
// ── @keyframes / animation deserialization (feature: animation) ─

static KeyframeProperty keyframePropFor(const std::string& cssProp) {
    if (cssProp == "opacity") return KeyframeProperty::Opacity;
    if (cssProp == "background-color") return KeyframeProperty::BgColor;
    if (cssProp == "color") return KeyframeProperty::Color;
    if (cssProp == "border-radius") return KeyframeProperty::BorderRadius;
    if (cssProp == "font-size") return KeyframeProperty::FontSize;
    if (cssProp == "width") return KeyframeProperty::Width;
    if (cssProp == "height") return KeyframeProperty::Height;
    if (cssProp == "left") return KeyframeProperty::Left;
    if (cssProp == "top") return KeyframeProperty::Top;
    if (cssProp == "transform") return KeyframeProperty::Transform;
#ifdef MORPH_FEATURE_SVG_ANIMATE_CSS
    if (cssProp == "fill") return KeyframeProperty::Fill;
    if (cssProp == "stroke") return KeyframeProperty::Stroke;
    if (cssProp == "fill-opacity") return KeyframeProperty::FillOpacity;
    if (cssProp == "stroke-opacity") return KeyframeProperty::StrokeOpacity;
#endif
#ifdef MORPH_FEATURE_GRADIENT
    if (cssProp == "background-image") return KeyframeProperty::BgGradient;
#endif
#if defined(MORPH_FEATURE_GRADIENT) && defined(MORPH_FEATURE_BORDER)
    if (cssProp == "border-image") return KeyframeProperty::BorderGradient;
#endif
#ifdef MORPH_FEATURE_SHADOW
    if (cssProp == "box-shadow") return KeyframeProperty::BoxShadow;
#endif
#ifdef MORPH_FEATURE_GRID
    if (cssProp == "grid-template-columns") return KeyframeProperty::GridTemplateColumns;
    if (cssProp == "grid-template-rows") return KeyframeProperty::GridTemplateRows;
    if (cssProp == "grid-auto-columns") return KeyframeProperty::GridAutoColumns;
    if (cssProp == "grid-auto-rows") return KeyframeProperty::GridAutoRows;
    if (cssProp == "grid-auto-flow") return KeyframeProperty::GridAutoFlow;
    if (cssProp == "grid-template-areas") return KeyframeProperty::GridTemplateAreas;
    if (cssProp == "grid-area") return KeyframeProperty::GridArea;
    if (cssProp == "grid-column") return KeyframeProperty::GridColumn;
    if (cssProp == "grid-row") return KeyframeProperty::GridRow;
    if (cssProp == "align-content") return KeyframeProperty::AlignContent;
    if (cssProp == "justify-items") return KeyframeProperty::JustifyItems;
    if (cssProp == "justify-self") return KeyframeProperty::JustifySelf;
    if (cssProp == "row-gap") return KeyframeProperty::RowGap;
    if (cssProp == "column-gap") return KeyframeProperty::ColumnGap;
#endif
    return KeyframeProperty::None;
}

static void pushKeyframeValue(std::vector<KeyframeValue>& values,
                              KeyframeProperty prop, float a = 0.0f,
                              float b = 0.0f, float c = 0.0f, float d = 0.0f,
                              const std::string& css = "") {
    KeyframeValue v;
    v.prop = prop;
    v.v[0] = a; v.v[1] = b; v.v[2] = c; v.v[3] = d;
    v.css = css;
    values.push_back(std::move(v));
}

// Extract the animatable values from a serialized (partial) keyframe style
// into KeyframeValues.  The IR serializer emits only the fields the keyframe
// explicitly declares (presence == declared), so no default-value heuristics
// here — `opacity: 1` and `background-color: #000` are legit declarations.
// Raw (% / transform) values come from `raw`.
static void keyframeValuesFromStyle(std::vector<KeyframeValue>& values,
                                    const JsonValue& styleVal,
                                    const JsonValue& rawVal) {
    if (styleVal.type() == JsonType::Object) {
        const JsonValue& o = styleVal["opacity"];
        if (!o.isNull())
            pushKeyframeValue(values, KeyframeProperty::Opacity, o.asFloat());
        const JsonValue& bg = styleVal["bg_color"];
        if (bg.type() == JsonType::Array && bg.size() >= 4)
            pushKeyframeValue(values, KeyframeProperty::BgColor,
                              bg[0].asFloat(), bg[1].asFloat(),
                              bg[2].asFloat(), bg[3].asFloat());
        const JsonValue& col = styleVal["color"];
        if (col.type() == JsonType::Array && col.size() >= 4)
            pushKeyframeValue(values, KeyframeProperty::Color,
                              col[0].asFloat(), col[1].asFloat(),
                              col[2].asFloat(), col[3].asFloat());
        const JsonValue& br = styleVal["border_radius"];
        if (!br.isNull())
            pushKeyframeValue(values, KeyframeProperty::BorderRadius, br.asFloat());
#ifdef MORPH_FEATURE_BORDER
        const JsonValue& bc = styleVal["border_color"];
        if (bc.type() == JsonType::Array && bc.size() >= 4)
            pushKeyframeValue(values, KeyframeProperty::BorderColor,
                              bc[0].asFloat(), bc[1].asFloat(),
                              bc[2].asFloat(), bc[3].asFloat());
        const JsonValue& bw = styleVal["border_width"];
        if (!bw.isNull())
            pushKeyframeValue(values, KeyframeProperty::BorderWidth, bw.asFloat());
#endif
        const JsonValue& fs = styleVal["font_size"];
        if (!fs.isNull())
            pushKeyframeValue(values, KeyframeProperty::FontSize, fs.asFloat());
        const JsonValue& w = styleVal["width"];
        if (w.type() == JsonType::Number)
            pushKeyframeValue(values, KeyframeProperty::Width, w.asFloat());
        const JsonValue& h = styleVal["height"];
        if (h.type() == JsonType::Number)
            pushKeyframeValue(values, KeyframeProperty::Height, h.asFloat());
        const JsonValue& l = styleVal["left"];
        if (l.type() == JsonType::Number)
            pushKeyframeValue(values, KeyframeProperty::Left, l.asFloat());
        const JsonValue& t = styleVal["top"];
        if (t.type() == JsonType::Number)
            pushKeyframeValue(values, KeyframeProperty::Top, t.asFloat());
    }
    // Raw (unresolved) values: transforms always; % lengths.
    if (rawVal.type() == JsonType::Object) {
        for (size_t i = 0; i < rawVal.size(); i++) {
            const std::string& prop = rawVal.key(i);
            KeyframeProperty kp = keyframePropFor(prop);
            if (kp == KeyframeProperty::None) continue;
            pushKeyframeValue(values, kp, 0, 0, 0, 0, rawVal.value(i).asString());
        }
    }
}

static bool parseIRKeyframes(const JsonValue& root) {
    // Reset the registry on every (re)load so hot-reloads never carry
    // stale keyframes from a previous version of the stylesheet.
    morphClearKeyframes();
    if (root.type() != JsonType::Object || !root.has("windows"))
        return false;
    auto& win = root["windows"];
    if (win.type() != JsonType::Array || win.size() == 0) return false;
    if (!win[0].has("keyframes") || win[0]["keyframes"].type() != JsonType::Object)
        return true;  // no keyframes — not an error
    auto& kfs = win[0]["keyframes"];
    for (size_t i = 0; i < kfs.size(); i++) {
        const std::string& name = kfs.key(i);
        auto& list = kfs.value(i);
        if (list.type() != JsonType::Array) continue;
        for (size_t j = 0; j < list.size(); j++) {
            auto& kf = list[j];
            float offset = kf.has("offset") && !kf["offset"].isNull()
                ? kf["offset"].asFloat() : 0.0f;
            std::vector<KeyframeValue> values;
            if (kf.has("style"))
                keyframeValuesFromStyle(values, kf["style"], kf["raw"]);
            morphAddKeyframe(name, offset, std::move(values));
        }
    }
    return true;
}

static void deserializeAnimations(MorphNode* node, const JsonValue& val,
                                  bool hover = false) {
    const char* key = hover ? "hover_animations" : "animations";
    if (!val.has(key) || val[key].type() != JsonType::Array)
        return;
    std::vector<CssAnimation>& dst = hover
        ? node->hoverStyle->animations : node->style.animations;
    auto& arr = val[key];
    for (size_t i = 0; i < arr.size(); i++) {
        auto& a = arr[i];
        CssAnimation ca;
        if (a.has("name") && !a["name"].isNull()) ca.name = a["name"].asString();
        if (a.has("duration") && !a["duration"].isNull()) ca.duration = a["duration"].asFloat();
        if (a.has("delay") && !a["delay"].isNull()) ca.delay = a["delay"].asFloat();
        if (a.has("iterations") && !a["iterations"].isNull())
            ca.iterations = a["iterations"].asFloat();
        if (a.has("running") && !a["running"].isNull()) ca.running = a["running"].asBool();
        if (a.has("easing") && !a["easing"].isNull()) {
            std::string e = a["easing"].asString();
            if (e == "linear") ca.easing = Easing::Linear;
            else if (e == "ease-in") ca.easing = Easing::EaseIn;
            else if (e == "ease-out") ca.easing = Easing::EaseOut;
            else if (e == "ease-in-out") ca.easing = Easing::EaseInOut;
        }
        if (a.has("direction") && !a["direction"].isNull()) {
            std::string d = a["direction"].asString();
            if (d == "reverse") ca.direction = AnimDirection::Reverse;
            else if (d == "alternate") ca.direction = AnimDirection::Alternate;
            else if (d == "alternate-reverse") ca.direction = AnimDirection::AlternateReverse;
        }
        if (a.has("fill_mode") && !a["fill_mode"].isNull()) {
            std::string f = a["fill_mode"].asString();
            if (f == "forwards") ca.fillMode = AnimFillMode::Forwards;
            else if (f == "backwards") ca.fillMode = AnimFillMode::Backwards;
            else if (f == "both") ca.fillMode = AnimFillMode::Both;
        }
        if (a.has("play_state") && !a["play_state"].isNull())
            ca.running = a["play_state"].asString() == "running";
        dst.push_back(std::move(ca));
    }
}
#endif // MORPH_FEATURE_ANIMATION

static void setFloatOpt(float& dst, const JsonValue& val, float sentinel = -1.0f) {
    if (!val.isNull()) dst = val.asFloat();
    else dst = sentinel;
}

// A serialized length is either a px number or a unit string (see the
// IR serializer: "50%", "1.5em", "10vw", ...). Null resets to unset,
// like the float optional above.
static void setLengthOpt(CssLength& dst, const JsonValue& val) {
    if (val.type() == JsonType::Number) {
        dst.value = val.asFloat();
        dst.unit = LengthUnit::Px;
    } else if (val.type() == JsonType::String) {
        CssLength l;
        if (parseCssLength(val.asString(), l)) dst = l;
    } else {
        dst.value = -1e9f;
        dst.unit = LengthUnit::Px;
    }
}

// A required length (never unset): null/missing keeps the current value.
static void setLength(CssLength& dst, const JsonValue& val) {
    if (val.isNull()) return;
    setLengthOpt(dst, val);
    if (!dst.isSet()) {
        dst.value = 0.0f;
        dst.unit = LengthUnit::Px;
    }
}

// A 4-side length array (margin/padding): numbers ride as px, strings
// carry their unit. Short arrays leave the remaining sides untouched.
static void setLength4(CssLength* dst, const JsonValue& arr) {
    if (arr.type() == JsonType::Array) {
        for (size_t i = 0; i < arr.size() && i < 4; i++)
            setLength(dst[i], arr[i]);
    }
}

static void setFloat4(float* dst, const JsonValue& arr) {
    if (arr.type() == JsonType::Array && arr.size() >= 4) {
        dst[0] = arr[0].asFloat();
        dst[1] = arr[1].asFloat();
        dst[2] = arr[2].asFloat();
        dst[3] = arr[3].asFloat();
    }
}

static void applyStyle(MorphStyle& s, const JsonValue& styleVal) {
    if (styleVal.type() != JsonType::Object) return;

    setColorFromJson(s.bgColor, styleVal["bg_color"]);
    setColorFromJson(s.color, styleVal["color"]);
    if (styleVal.has("accent_color") && !styleVal["accent_color"].isNull())
    {
        setColorFromJson(s.accentColor, styleVal["accent_color"]);
        s.accentColorSet = true;
    }
#ifdef MORPH_FEATURE_GRADIENT
    if (styleVal.has("bg_gradient") && !styleVal["bg_gradient"].isNull())
    {
        setGradientFromJson(s.bgGradient, styleVal["bg_gradient"]);
        s.bgGradientSet = true;
    }
#endif

    setLengthOpt(s.explicitWidth, styleVal["width"]);
    setLengthOpt(s.explicitHeight, styleVal["height"]);
    setLengthOpt(s.minWidth, styleVal["min_width"]);
    setLengthOpt(s.maxWidth, styleVal["max_width"]);
    setLengthOpt(s.minHeight, styleVal["min_height"]);
    setLengthOpt(s.maxHeight, styleVal["max_height"]);

    setLength4(s.margin, styleVal["margin"]);
    if (styleVal.has("margin_auto") && styleVal["margin_auto"].type() == JsonType::Array && styleVal["margin_auto"].size() >= 4) {
        for (int i = 0; i < 4; i++)
            s.marginAuto[i] = styleVal["margin_auto"][i].asBool();
    }
    setLength4(s.padding, styleVal["padding"]);

    setLength(s.borderRadius, styleVal["border_radius"]);
    setLengthOpt(s.borderTopLeftRadius, styleVal["border_top_left_radius"]);
    setLengthOpt(s.borderTopRightRadius, styleVal["border_top_right_radius"]);
    setLengthOpt(s.borderBottomRightRadius, styleVal["border_bottom_right_radius"]);
    setLengthOpt(s.borderBottomLeftRadius, styleVal["border_bottom_left_radius"]);
    setLength(s.fontSize, styleVal["font_size"]);

    if (!styleVal["font_weight"].isNull())
        s.fontWeight = CSS::parseFontWeight(styleVal["font_weight"].asString());
    if (!styleVal["text_align"].isNull())
        s.textAlign = CSS::parseTextAlign(styleVal["text_align"].asString());
    if (!styleVal["display"].isNull())
        s.display = CSS::parseDisplay(styleVal["display"].asString());
    if (!styleVal["overflow-x"].isNull())
        s.overflowX = CSS::parseOverflow(styleVal["overflow-x"].asString());
    if (!styleVal["overflow-y"].isNull())
        s.overflowY = CSS::parseOverflow(styleVal["overflow-y"].asString());
    if (!styleVal["position"].isNull())
        s.position = CSS::parsePosition(styleVal["position"].asString());
    if (!styleVal["cursor"].isNull())
        s.cursor = CSS::parseCursor(styleVal["cursor"].asString());
#ifdef MORPH_FEATURE_SCROLL
    if (!styleVal["scroll_behavior_smooth"].isNull())
        s.scrollBehaviorSmooth = styleVal["scroll_behavior_smooth"].asBool();
#endif
#ifdef MORPH_FEATURE_LIST_ITEM
    if (!styleVal["list_style_type"].isNull())
        s.listStyleType = CSS::parseListStyleType(styleVal["list_style_type"].asString());
    if (!styleVal["list_style_position"].isNull())
        s.listStylePosition =
            CSS::parseListStylePosition(styleVal["list_style_position"].asString());
#endif
    if (!styleVal["box_sizing"].isNull())
        s.boxSizing = CSS::parseBoxSizing(styleVal["box_sizing"].asString());

#ifdef MORPH_FEATURE_TRANSFORM
    // Serialized only when the feature is compiled in; a null value means
    // "no transform" (identity).
    if (!styleVal["transform_matrix"].isNull()) {
        const JsonValue& m = styleVal["transform_matrix"];
        if (m.type() == JsonType::Array && m.size() >= 16) {
            for (int i = 0; i < 16; i++)
                s.matrix[i] = m[i].asFloat();
            s.transformSet = true;
        }
    }
    // Percentage transforms keep their source text so layout can resolve
    // them against the final border box.
    if (styleVal.has("transform_raw") && !styleVal["transform_raw"].isNull()) {
        s.cssValue = styleVal["transform_raw"].asString();
        s.cssW = s.cssH = 0.0f;
    }
    // transform-origin as fractions of the border box (default center).
    if (!styleVal["transform_origin"].isNull()) {
        const JsonValue& o = styleVal["transform_origin"];
        if (o.type() == JsonType::Array && o.size() >= 2) {
            s.originX = o[0].asFloat();
            s.originY = o[1].asFloat();
            s.originSet = true;
        }
    }
#endif
    if (!styleVal["border_style"].isNull())
        s.borderStyle = CSS::parseBorderStyle(styleVal["border_style"].asString());
    if (!styleVal["flex_wrap"].isNull())
        s.flexWrap = CSS::parseFlexWrap(styleVal["flex_wrap"].asString());

    if (!styleVal["flex_dir"].isNull())
        s.flexDirection = CSS::parseFlexDirection(styleVal["flex_dir"].asString());
    bool isGridDisplay =
        s.display == CSS::Display::Grid;
    if (!styleVal["justify_content"].isNull())
        s.justifyContent = isGridDisplay
            ? CSS::parseGridJustify(styleVal["justify_content"].asString())
            : CSS::parseJustifyContent(styleVal["justify_content"].asString());
    if (!styleVal["align_items"].isNull())
        s.alignItems = isGridDisplay
            ? CSS::parseGridAlignItems(styleVal["align_items"].asString())
            : CSS::parseAlignItems(styleVal["align_items"].asString());
    if (!styleVal["align_self"].isNull())
        s.alignSelf = CSS::parseAlignSelf(styleVal["align_self"].asString());

    if (!styleVal["flex_grow"].isNull())
        s.flexGrow = styleVal["flex_grow"].asFloat();
    if (!styleVal["flex_shrink"].isNull())
        s.flexShrink = styleVal["flex_shrink"].asFloat();
    if (!styleVal["flex_basis"].isNull())
        s.flexBasis = styleVal["flex_basis"].asString();

    if (!styleVal["aspect_ratio"].isNull())
        s.aspectRatio = styleVal["aspect_ratio"].asString();
    if (!styleVal["white_space"].isNull())
        s.whiteSpace = styleVal["white_space"].asString();

    setLength(s.gap, styleVal["gap"]);
#ifdef MORPH_FEATURE_GRID
    if (!styleVal["grid_template_columns"].isNull())
        s.gridTemplateColumns = styleVal["grid_template_columns"].asString();
    if (!styleVal["grid_template_rows"].isNull())
        s.gridTemplateRows = styleVal["grid_template_rows"].asString();
    if (!styleVal["grid_auto_columns"].isNull())
        s.gridAutoColumns = styleVal["grid_auto_columns"].asString();
    if (!styleVal["grid_auto_rows"].isNull())
        s.gridAutoRows = styleVal["grid_auto_rows"].asString();
    if (!styleVal["grid_auto_flow"].isNull())
        s.gridAutoFlow = CSS::parseGridAutoFlow(styleVal["grid_auto_flow"].asString());
    if (!styleVal["grid_template_areas"].isNull())
        s.gridTemplateAreas = styleVal["grid_template_areas"].asString();
    if (!styleVal["grid_column"].isNull())
        s.gridColumn = styleVal["grid_column"].asString();
    if (!styleVal["grid_row"].isNull())
        s.gridRow = styleVal["grid_row"].asString();
    if (!styleVal["grid_area"].isNull())
        s.gridArea = styleVal["grid_area"].asString();
    if (!styleVal["align_content"].isNull())
        s.alignContent = CSS::parseAlignContent(styleVal["align_content"].asString());
    if (!styleVal["justify_items"].isNull())
        s.justifyItems = CSS::parseGridJustify(styleVal["justify_items"].asString());
    if (!styleVal["justify_self"].isNull())
        s.justifySelf = CSS::parseJustifySelf(styleVal["justify_self"].asString());
    if (!styleVal["row_gap"].isNull()) {
        setLengthOpt(s.rowGap, styleVal["row_gap"]);
        s.rowGapSet = true;
    }
    if (!styleVal["column_gap"].isNull()) {
        setLengthOpt(s.columnGap, styleVal["column_gap"]);
        s.columnGapSet = true;
    }
#endif

    if (!styleVal["left"].isNull())
        setLengthOpt(s.left, styleVal["left"]);
    if (!styleVal["right"].isNull())
        setLengthOpt(s.right, styleVal["right"]);
    if (!styleVal["top"].isNull())
        setLengthOpt(s.top, styleVal["top"]);
    if (!styleVal["bottom"].isNull())
        setLengthOpt(s.bottom, styleVal["bottom"]);
#ifdef MORPH_FEATURE_ZINDEX
    if (!styleVal["z_index"].isNull()) {
        s.zIndex = styleVal["z_index"].asInt();
        s.zIndexSet = true;
    }
#endif
#ifdef MORPH_FEATURE_OPACITY
    if (!styleVal["opacity"].isNull())
        s.opacity = styleVal["opacity"].asFloat();
#endif

    if (!styleVal["scrollbar_width"].isNull())
        s.scrollbarWidth = styleVal["scrollbar_width"].asFloat();
    if (!styleVal["scrollbar_border_radius"].isNull())
        s.scrollbarBorderRadius = styleVal["scrollbar_border_radius"].asFloat();

    setColorFromJson(s.scrollbarTrackColor, styleVal["scrollbar_track_color"]);
    setColorFromJson(s.scrollbarThumbColor, styleVal["scrollbar_thumb_color"]);

    setLength(s.borderWidth, styleVal["border_width"]);
    setColorFromJson(s.borderColor, styleVal["border_color"]);

    // Per-side border widths
    setLengthOpt(s.borderTopWidth, styleVal["border_top_width"]);
    setLengthOpt(s.borderRightWidth, styleVal["border_right_width"]);
    setLengthOpt(s.borderBottomWidth, styleVal["border_bottom_width"]);
    setLengthOpt(s.borderLeftWidth, styleVal["border_left_width"]);

    // Per-side border colors
    setColorFromJson(s.borderTopColor, styleVal["border_top_color"]);
    setColorFromJson(s.borderRightColor, styleVal["border_right_color"]);
    setColorFromJson(s.borderBottomColor, styleVal["border_bottom_color"]);
    setColorFromJson(s.borderLeftColor, styleVal["border_left_color"]);

    // Per-side border styles
    if (!styleVal["border_top_style"].isNull())
        s.borderTopStyle = CSS::parseBorderStyle(styleVal["border_top_style"].asString());
    if (!styleVal["border_right_style"].isNull())
        s.borderRightStyle = CSS::parseBorderStyle(styleVal["border_right_style"].asString());
    if (!styleVal["border_bottom_style"].isNull())
        s.borderBottomStyle = CSS::parseBorderStyle(styleVal["border_bottom_style"].asString());
    if (!styleVal["border_left_style"].isNull())
        s.borderLeftStyle = CSS::parseBorderStyle(styleVal["border_left_style"].asString());

    // border-image
    if (!styleVal["border_image"].isNull())
    {
        std::string img = styleVal["border_image"].asString();
        // Parse gradient from border-image (e.g., "linear-gradient(red, blue) 1")
        if (!img.empty())
        {
            s.borderImageEnabled = true;
            if (img.find("linear-gradient") != std::string::npos ||
                img.find("radial-gradient") != std::string::npos ||
                img.find("conic-gradient") != std::string::npos)
            {
                s.borderImageIsGradient = true;
                // Parse slice value if present (e.g., "linear-gradient(red, blue) 1")
                size_t slicePos = img.find_last_of(' ');
                if (slicePos != std::string::npos && slicePos + 1 < img.size())
                {
                    try
                    {
                        s.borderImageSlice = std::stof(img.substr(slicePos + 1));
                    }
                    catch (...)
                    {
                        s.borderImageSlice = 1.0f;
                    }
                }
                // The serializer emits the parsed gradient under
                // `border_gradient`; it must not clobber the background.
#ifdef MORPH_FEATURE_GRADIENT
                if (styleVal.has("border_gradient") && !styleVal["border_gradient"].isNull())
                {
                    setGradientFromJson(s.borderGradient, styleVal["border_gradient"]);
                    s.borderGradientSet = true;
                }
#endif
            }
        }
    }

    // Box shadows are element-level, independent of border-image. The
    // `box_shadow_set` flag distinguishes an explicit `none` from an
    // undeclared shadow so variants can clear an inherited base shadow.
#ifdef MORPH_FEATURE_SHADOW
    if (styleVal.has("box_shadow_set") && styleVal["box_shadow_set"].asBool())
    {
        s.boxShadowSet = true;
        s.boxShadowCount = 0;
        if (!styleVal["box_shadows"].isNull())
            setShadowsFromJson(s, styleVal["box_shadows"]);
    }
#endif

    if (!styleVal["border_image_slice"].isNull())
        s.borderImageSlice = styleVal["border_image_slice"].asFloat();

#ifdef MORPH_FEATURE_OUTLINE
    if (!styleVal["outline_width"].isNull()) {
        setLengthOpt(s.outlineWidth, styleVal["outline_width"]);
        s.outlineSet = true;
    }
    if (!styleVal["outline_color"].isNull()) {
        setColorFromJson(s.outlineColor, styleVal["outline_color"]);
        s.outlineColorCurrent = false;
        s.outlineSet = true;
    }
    if (styleVal.has("outline_color_current") && styleVal["outline_color_current"].asBool()) {
        s.outlineColorCurrent = true;
        s.outlineSet = true;
    }
    if (!styleVal["outline_style"].isNull()) {
        s.outlineStyle = CSS::parseBorderStyle(styleVal["outline_style"].asString());
        s.outlineSet = true;
    }
    if (!styleVal["outline_offset"].isNull()) {
        setLengthOpt(s.outlineOffset, styleVal["outline_offset"]);
        s.outlineSet = true;
    }
#endif
    if (!styleVal["letter_spacing"].isNull()) {
        setLengthOpt(s.letterSpacing, styleVal["letter_spacing"]);
        s.letterSpacingSet = true;
    }
#ifdef MORPH_FEATURE_TEXT_SHADOW
    if (styleVal.has("text_shadow_set") && styleVal["text_shadow_set"].asBool()) {
        s.textShadowSet = true;
        s.textShadowCount = 0;
    }
    if (styleVal.has("text_shadows") && !styleVal["text_shadows"].isNull())
        setTextShadowsFromJson(s, styleVal["text_shadows"]);
#endif
}

// ── SVG scene deserialization (dev mode) ───────────────────────
#ifdef MORPH_FEATURE_SVG
static SvgPaint svgPaintFromJson(const JsonValue& p) {
    if (p.isNull() || p.type() != JsonType::Object || !p.has("kind"))
        return SvgPaint::none();
    const std::string& k = p["kind"].asString();
    if (k == "color") {
        return SvgPaint::color(p["r"].asFloat(), p["g"].asFloat(),
                               p["b"].asFloat(), p["a"].asFloat());
    }
    if (k == "currentcolor")
        return SvgPaint::currentColor();
    if (k == "gradient" && p.has("index"))
        return SvgPaint::gradient((unsigned int)p["index"].asInt());
    if (k == "pattern" && p.has("index"))
        return SvgPaint::pattern((unsigned int)p["index"].asInt());
    if (k == "image" && p.has("index"))
        return SvgPaint::image((unsigned int)p["index"].asInt());
    return SvgPaint::none();
}

static void appendSvgPathFromJson(const JsonValue& arr, std::vector<SvgCmd>& out) {
    if (arr.type() != JsonType::Array) return;
    for (size_t j = 0; j < arr.size(); ++j) {
        const JsonValue& cmd = arr[j];
        if (cmd.type() == JsonType::String) {
            if (cmd.asString() == "z" || cmd.asString() == "Z")
                out.push_back(SvgCmd::close());
        } else if (cmd.type() == JsonType::Object) {
            if (cmd.has("m")) {
                const JsonValue& a = cmd["m"];
                if (a.type() == JsonType::Array && a.size() >= 2)
                    out.push_back(SvgCmd::move(a[0].asFloat(), a[1].asFloat()));
            } else if (cmd.has("l")) {
                const JsonValue& a = cmd["l"];
                if (a.type() == JsonType::Array && a.size() >= 2)
                    out.push_back(SvgCmd::line(a[0].asFloat(), a[1].asFloat()));
            } else if (cmd.has("c")) {
                const JsonValue& a = cmd["c"];
                if (a.type() == JsonType::Array && a.size() >= 6) {
                    out.push_back(SvgCmd::cubic(
                        a[0].asFloat(), a[1].asFloat(), a[2].asFloat(),
                        a[3].asFloat(), a[4].asFloat(), a[5].asFloat()));
                }
            }
        }
    }
}

static SvgShape svgShapeFromJson(const JsonValue& sv) {
    SvgShape shape;
    if (sv.has("path"))
        appendSvgPathFromJson(sv["path"], shape.path);
    shape.fill = svgPaintFromJson(sv["fill"]);
    if (sv.has("fill_opacity") && !sv["fill_opacity"].isNull())
        shape.fillOpacity = sv["fill_opacity"].asFloat();
    if (sv.has("fill_rule") && !sv["fill_rule"].isNull())
        shape.evenOdd = sv["fill_rule"].asString() == "evenodd";
    shape.stroke = svgPaintFromJson(sv["stroke"]);
    if (sv.has("stroke_opacity") && !sv["stroke_opacity"].isNull())
        shape.strokeOpacity = sv["stroke_opacity"].asFloat();
    if (sv.has("stroke_width") && !sv["stroke_width"].isNull())
        shape.strokeWidth = sv["stroke_width"].asFloat();
    if (sv.has("opacity") && !sv["opacity"].isNull())
        shape.opacity = sv["opacity"].asFloat();
    if (sv.has("stroke_linecap") && !sv["stroke_linecap"].isNull()) {
        const std::string& cap = sv["stroke_linecap"].asString();
        if (cap == "round") shape.strokeLineCap = SvgLineCap::Round;
        else if (cap == "square") shape.strokeLineCap = SvgLineCap::Square;
        else shape.strokeLineCap = SvgLineCap::Butt;
    }
    if (sv.has("stroke_linejoin") && !sv["stroke_linejoin"].isNull()) {
        const std::string& join = sv["stroke_linejoin"].asString();
        if (join == "round") shape.strokeLineJoin = SvgLineJoin::Round;
        else if (join == "bevel") shape.strokeLineJoin = SvgLineJoin::Bevel;
        else shape.strokeLineJoin = SvgLineJoin::Miter;
    }
    if (sv.has("stroke_miterlimit") && !sv["stroke_miterlimit"].isNull())
        shape.strokeMiterLimit = sv["stroke_miterlimit"].asFloat();
    if (sv.has("stroke_dasharray") &&
        sv["stroke_dasharray"].type() == JsonType::Array) {
        const JsonValue& da = sv["stroke_dasharray"];
        for (size_t j = 0; j < da.size(); ++j)
            shape.strokeDashArray.push_back(da[j].asFloat());
    }
    if (sv.has("stroke_dashoffset") && !sv["stroke_dashoffset"].isNull())
        shape.strokeDashOffset = sv["stroke_dashoffset"].asFloat();
    if (sv.has("clips") && sv["clips"].type() == JsonType::Array) {
        const JsonValue& cl = sv["clips"];
        for (size_t j = 0; j < cl.size(); ++j)
            shape.clips.push_back((uint32_t)cl[j].asInt());
    }
    if (sv.has("masks") && sv["masks"].type() == JsonType::Array) {
        const JsonValue& ml = sv["masks"];
        for (size_t j = 0; j < ml.size(); ++j)
            shape.masks.push_back((uint32_t)ml[j].asInt());
    }
    if (sv.has("text") && !sv["text"].isNull() && sv["text"].type() == JsonType::Object) {
        const JsonValue& tv = sv["text"];
        shape.hasText = true;
        if (tv.has("content") && !tv["content"].isNull())
            shape.text.content = tv["content"].asString();
        if (tv.has("matrix") && tv["matrix"].type() == JsonType::Array &&
            tv["matrix"].size() >= 6) {
            for (int m = 0; m < 6; ++m)
                shape.text.matrix[m] = tv["matrix"][(size_t)m].asFloat();
        }
        if (tv.has("font_size") && !tv["font_size"].isNull())
            shape.text.fontSize = tv["font_size"].asFloat();
        if (tv.has("font_weight_bold") && !tv["font_weight_bold"].isNull())
            shape.text.bold = tv["font_weight_bold"].asBool();
        if (tv.has("font_family") && !tv["font_family"].isNull())
            shape.text.fontFamily = tv["font_family"].asString();
        if (tv.has("anchor") && !tv["anchor"].isNull()) {
            const std::string& a = tv["anchor"].asString();
            if (a == "middle") shape.text.anchor = SvgText::Middle;
            else if (a == "end") shape.text.anchor = SvgText::End;
            else shape.text.anchor = SvgText::Start;
        }
        if (tv.has("text_length") && !tv["text_length"].isNull()) {
            shape.text.hasTextLength = true;
            shape.text.textLength = tv["text_length"].asFloat();
        }
        if (tv.has("length_adjust") && !tv["length_adjust"].isNull())
            shape.text.adjustGlyphs =
                tv["length_adjust"].asString() == "spacingAndGlyphs";
    }
    if (sv.has("chain") && sv["chain"].type() == JsonType::Array) {
        const JsonValue& ch = sv["chain"];
        auto read6 = [](const JsonValue& obj, const char* key, float out[6]) {
            if (obj.has(key) && obj[key].type() == JsonType::Array &&
                obj[key].size() >= 6)
                for (int m = 0; m < 6; ++m) out[m] = obj[key][(size_t)m].asFloat();
        };
        auto read2 = [](const JsonValue& obj, const char* key, float out[2]) {
            if (obj.has(key) && obj[key].type() == JsonType::Array &&
                obj[key].size() >= 2) {
                out[0] = obj[key][0].asFloat();
                out[1] = obj[key][1].asFloat();
            }
        };
        for (size_t j = 0; j < ch.size(); ++j) {
            const JsonValue& ev = ch[j];
            if (ev.type() != JsonType::Object) continue;
            SvgChainEntry e;
            if (ev.has("element") && !ev["element"].isNull())
                e.element = (uint32_t)ev["element"].asInt();
            read6(ev, "own_matrix", e.ownMatrix);
            read6(ev, "plain_matrix", e.plainMatrix);
            read6(ev, "entry_matrix", e.entryMatrix);
            if (ev.has("transform_css") && !ev["transform_css"].isNull())
                e.transformCss = ev["transform_css"].asString();
            read2(ev, "origin", e.origin);
            read2(ev, "ref_size", e.refSize);
            if (ev.has("static_opacity") && !ev["static_opacity"].isNull())
                e.staticOpacity = ev["static_opacity"].asFloat();
            if (ev.has("has_fill") && !ev["has_fill"].isNull())
                e.hasFill = ev["has_fill"].asBool();
            if (ev.has("has_stroke") && !ev["has_stroke"].isNull())
                e.hasStroke = ev["has_stroke"].asBool();
            if (ev.has("has_fill_opacity") && !ev["has_fill_opacity"].isNull())
                e.hasFillOpacity = ev["has_fill_opacity"].asBool();
            if (ev.has("has_stroke_opacity") && !ev["has_stroke_opacity"].isNull())
                e.hasStrokeOpacity = ev["has_stroke_opacity"].asBool();
            if (ev.has("is_root") && !ev["is_root"].isNull())
                e.isRoot = ev["is_root"].asBool();
            shape.chain.push_back(std::move(e));
        }
    }
    return shape;
}

static uint8_t svgEasingIndexFromName(const std::string& s) {
    if (s == "linear") return 0;
    if (s == "ease-in") return 1;
    if (s == "ease-out") return 2;
    return 3;
}

static uint8_t svgDirectionIndexFromName(const std::string& s) {
    if (s == "reverse") return 1;
    if (s == "alternate") return 2;
    if (s == "alternate-reverse") return 3;
    return 0;
}

static uint8_t svgFillModeIndexFromName(const std::string& s) {
    if (s == "forwards") return 1;
    if (s == "backwards") return 2;
    if (s == "both") return 3;
    return 0;
}

static void svgStateStyleFromJson(const JsonValue& v, SvgStateStyle& st) {
    if (v.type() != JsonType::Object) return;
    if (v.has("fill") && !v["fill"].isNull()) {
        st.hasFill = true;
        st.fill = svgPaintFromJson(v["fill"]);
    }
    if (v.has("stroke") && !v["stroke"].isNull()) {
        st.hasStroke = true;
        st.stroke = svgPaintFromJson(v["stroke"]);
    }
    if (v.has("fill_opacity") && !v["fill_opacity"].isNull()) {
        st.hasFillOpacity = true;
        st.fillOpacity = v["fill_opacity"].asFloat();
    }
    if (v.has("stroke_opacity") && !v["stroke_opacity"].isNull()) {
        st.hasStrokeOpacity = true;
        st.strokeOpacity = v["stroke_opacity"].asFloat();
    }
    if (v.has("opacity") && !v["opacity"].isNull()) {
        st.hasOpacity = true;
        st.opacity = v["opacity"].asFloat();
    }
    if (v.has("transform_css") && !v["transform_css"].isNull()) {
        st.hasTransform = true;
        st.transformCss = v["transform_css"].asString();
    }
}

static void applySvgScene(SvgNode* node, const JsonValue& scene) {
    if (scene.type() != JsonType::Object)
        return;
    if (scene.has("view_box") && !scene["view_box"].isNull()) {
        const JsonValue& vb = scene["view_box"];
        if (vb.type() == JsonType::Array && vb.size() >= 4) {
            node->setViewBox(vb[0].asFloat(), vb[1].asFloat(),
                             vb[2].asFloat(), vb[3].asFloat());
        }
    }
    if (scene.has("preserve_aspect_ratio") && !scene["preserve_aspect_ratio"].isNull()) {
        const JsonValue& par = scene["preserve_aspect_ratio"];
        int align = SvgAlignXMidYMid;
        if (par.has("align") && !par["align"].isNull()) {
            const std::string& a = par["align"].asString();
            if (a == "None") align = SvgAlignNone;
            else if (a == "XMinYMin") align = SvgAlignXMinYMin;
            else if (a == "XMidYMin") align = SvgAlignXMidYMin;
            else if (a == "XMaxYMin") align = SvgAlignXMaxYMin;
            else if (a == "XMinYMid") align = SvgAlignXMinYMid;
            else if (a == "XMidYMid") align = SvgAlignXMidYMid;
            else if (a == "XMaxYMid") align = SvgAlignXMaxYMid;
            else if (a == "XMinYMax") align = SvgAlignXMinYMax;
            else if (a == "XMidYMax") align = SvgAlignXMidYMax;
            else if (a == "XMaxYMax") align = SvgAlignXMaxYMax;
        }
        bool slice = par.has("slice") && !par["slice"].isNull() && par["slice"].asBool();
        node->setPreserveAspectRatio(align, slice);
    }
    if (scene.has("image_context") && scene["image_context"].type() == JsonType::Bool &&
        scene["image_context"].asBool()) {
        // SVG-as-image: sealed document (no inherited currentColor, no
        // interaction). Intrinsic size mirrors SvgScene::intrinsic_size.
        node->imageContext = true;
        float iw = (scene.has("width") && !scene["width"].isNull()) ? scene["width"].asFloat() : 0.0f;
        float ih = (scene.has("height") && !scene["height"].isNull()) ? scene["height"].asFloat() : 0.0f;
        float vbw = 0.0f, vbh = 0.0f;
        if (scene.has("view_box") && !scene["view_box"].isNull() &&
            scene["view_box"].type() == JsonType::Array && scene["view_box"].size() >= 4) {
            vbw = scene["view_box"][2].asFloat();
            vbh = scene["view_box"][3].asFloat();
        }
        float w = iw, h = ih;
        if (w > 0.0f && !(h > 0.0f))
            h = (vbw > 0.0f && vbh > 0.0f) ? w * vbh / vbw : 150.0f;
        else if (h > 0.0f && !(w > 0.0f))
            w = (vbw > 0.0f && vbh > 0.0f) ? h * vbw / vbh : 300.0f;
        else if (!(w > 0.0f) && !(h > 0.0f)) {
            w = vbw;
            h = vbh;
        }
        node->intrinsicW = w;
        node->intrinsicH = h;
    }
    if (scene.has("gradients") && scene["gradients"].type() == JsonType::Array) {
        const JsonValue& gs = scene["gradients"];
        for (size_t i = 0; i < gs.size(); ++i) {
            const JsonValue& gv = gs[i];
            if (gv.type() != JsonType::Object) continue;
            SvgGradient g;
            // Canonical serde shape nests the tagged geometry under `kind`
            // (`{"kind":{"kind":"linear","x1":...}}`); older/flat producers
            // put `kind` and geometry at the same level. Accept both.
            const JsonValue* geom = &gv;
            std::string kind;
            if (gv.has("kind") && gv["kind"].type() == JsonType::Object) {
                geom = &gv["kind"];
                kind = (*geom)["kind"].asString();
            } else if (gv.has("kind")) {
                kind = gv["kind"].asString();
            }
            if (kind == "radial") {
                g.kind = SvgGradient::Radial;
                g.cx = (*geom)["cx"].asFloat();
                g.cy = (*geom)["cy"].asFloat();
                g.r = (*geom)["r"].asFloat();
                g.fx = (*geom)["fx"].asFloat();
                g.fy = (*geom)["fy"].asFloat();
                g.fr = (*geom)["fr"].asFloat();
            } else {
                g.kind = SvgGradient::Linear;
                g.x1 = (*geom)["x1"].asFloat();
                g.y1 = (*geom)["y1"].asFloat();
                g.x2 = (*geom)["x2"].asFloat();
                g.y2 = (*geom)["y2"].asFloat();
            }
            if (gv.has("spread") && !gv["spread"].isNull()) {
                const std::string& sp = gv["spread"].asString();
                if (sp == "reflect") g.spread = SvgGradient::Reflect;
                else if (sp == "repeat") g.spread = SvgGradient::Repeat;
                else g.spread = SvgGradient::Pad;
            }
            if (gv.has("matrix") && gv["matrix"].type() == JsonType::Array &&
                gv["matrix"].size() >= 6) {
                for (int m = 0; m < 6; ++m)
                    g.matrix[m] = gv["matrix"][(size_t)m].asFloat();
            }
            if (gv.has("stops") && gv["stops"].type() == JsonType::Array) {
                const JsonValue& stops = gv["stops"];
                for (size_t j = 0; j < stops.size(); ++j) {
                    const JsonValue& sv = stops[j];
                    if (sv.type() != JsonType::Object) continue;
                    SvgGradientStop st;
                    st.offset = sv["offset"].asFloat();
                    st.color = svgPaintFromJson(sv["color"]);
                    if (sv.has("opacity") && !sv["opacity"].isNull())
                        st.opacity = sv["opacity"].asFloat();
                    g.stops.push_back(st);
                }
            }
            node->gradients.push_back(std::move(g));
        }
    }
    if (scene.has("clips") && scene["clips"].type() == JsonType::Array) {
        const JsonValue& cs = scene["clips"];
        for (size_t i = 0; i < cs.size(); ++i) {
            std::vector<SvgClipShape> clip;
            const JsonValue& shapes = cs[i];
            if (shapes.type() == JsonType::Array) {
                for (size_t j = 0; j < shapes.size(); ++j) {
                    const JsonValue& cv = shapes[j];
                    if (cv.type() != JsonType::Object) continue;
                    SvgClipShape shape;
                    if (cv.has("path"))
                        appendSvgPathFromJson(cv["path"], shape.path);
                    if (cv.has("even_odd") && !cv["even_odd"].isNull())
                        shape.evenOdd = cv["even_odd"].asBool();
                    clip.push_back(std::move(shape));
                }
            }
            node->clips.push_back(std::move(clip));
        }
    }
    if (scene.has("masks") && scene["masks"].type() == JsonType::Array) {
        const JsonValue& ms = scene["masks"];
        for (size_t i = 0; i < ms.size(); ++i) {
            const JsonValue& mv = ms[i];
            if (mv.type() != JsonType::Object) continue;
            SvgMask mask;
            if (mv.has("luminance") && !mv["luminance"].isNull())
                mask.luminance = mv["luminance"].asBool();
            if (mv.has("region"))
                appendSvgPathFromJson(mv["region"], mask.region);
            if (mv.has("shapes") && mv["shapes"].type() == JsonType::Array) {
                const JsonValue& shs = mv["shapes"];
                for (size_t j = 0; j < shs.size(); ++j) {
                    if (shs[j].type() != JsonType::Object) continue;
                    mask.shapes.push_back(svgShapeFromJson(shs[j]));
                }
            }
            node->masks.push_back(std::move(mask));
        }
    }
    if (scene.has("patterns") && scene["patterns"].type() == JsonType::Array) {
        const JsonValue& ps = scene["patterns"];
        for (size_t i = 0; i < ps.size(); ++i) {
            const JsonValue& pv = ps[i];
            if (pv.type() != JsonType::Object) continue;
            SvgPattern pattern;
            if (pv.has("width") && !pv["width"].isNull())
                pattern.width = pv["width"].asFloat();
            if (pv.has("height") && !pv["height"].isNull())
                pattern.height = pv["height"].asFloat();
            if (pv.has("matrix") && pv["matrix"].type() == JsonType::Array &&
                pv["matrix"].size() >= 6) {
                for (int m = 0; m < 6; ++m)
                    pattern.matrix[m] = pv["matrix"][(size_t)m].asFloat();
            }
            if (pv.has("shapes") && pv["shapes"].type() == JsonType::Array) {
                const JsonValue& shs = pv["shapes"];
                for (size_t j = 0; j < shs.size(); ++j) {
                    if (shs[j].type() != JsonType::Object) continue;
                    pattern.shapes.push_back(svgShapeFromJson(shs[j]));
                }
            }
            node->patterns.push_back(std::move(pattern));
        }
    }
    if (scene.has("images") && scene["images"].type() == JsonType::Array) {
        const JsonValue& imgs = scene["images"];
        for (size_t i = 0; i < imgs.size(); ++i) {
            const JsonValue& iv = imgs[i];
            if (iv.type() != JsonType::Object) continue;
            SvgImage img;
            if (iv.has("href") && !iv["href"].isNull())
                img.href = iv["href"].asString();
            if (iv.has("width") && !iv["width"].isNull())
                img.width = iv["width"].asFloat();
            if (iv.has("height") && !iv["height"].isNull())
                img.height = iv["height"].asFloat();
            if (iv.has("matrix") && iv["matrix"].type() == JsonType::Array &&
                iv["matrix"].size() >= 6) {
                for (int m = 0; m < 6; ++m)
                    img.matrix[m] = iv["matrix"][(size_t)m].asFloat();
            }
            if (iv.has("preserve_aspect_ratio") &&
                !iv["preserve_aspect_ratio"].isNull()) {
                const JsonValue& par = iv["preserve_aspect_ratio"];
                if (par.has("align") && !par["align"].isNull()) {
                    const std::string& a = par["align"].asString();
                    if (a == "None") img.preserveAlign = SvgAlignNone;
                    else if (a == "XMinYMin") img.preserveAlign = SvgAlignXMinYMin;
                    else if (a == "XMidYMin") img.preserveAlign = SvgAlignXMidYMin;
                    else if (a == "XMaxYMin") img.preserveAlign = SvgAlignXMaxYMin;
                    else if (a == "XMinYMid") img.preserveAlign = SvgAlignXMinYMid;
                    else if (a == "XMidYMid") img.preserveAlign = SvgAlignXMidYMid;
                    else if (a == "XMaxYMid") img.preserveAlign = SvgAlignXMaxYMid;
                    else if (a == "XMinYMax") img.preserveAlign = SvgAlignXMinYMax;
                    else if (a == "XMidYMax") img.preserveAlign = SvgAlignXMidYMax;
                    else if (a == "XMaxYMax") img.preserveAlign = SvgAlignXMaxYMax;
                }
                if (par.has("slice") && !par["slice"].isNull())
                    img.preserveSlice = par["slice"].asBool();
            }
            node->images.push_back(std::move(img));
        }
    }
    if (scene.has("shapes") && scene["shapes"].type() == JsonType::Array) {
        for (size_t i = 0; i < scene["shapes"].size(); ++i) {
            const JsonValue& sv = scene["shapes"][i];
            if (sv.type() != JsonType::Object) continue;
            node->shapes.push_back(svgShapeFromJson(sv));
        }
    }
    if (scene.has("elements") && scene["elements"].type() == JsonType::Array) {
        const JsonValue& els = scene["elements"];
        for (size_t i = 0; i < els.size(); ++i) {
            const JsonValue& ev = els[i];
            if (ev.type() != JsonType::Object) continue;
            SvgElementAnim ea;
            if (ev.has("tag") && !ev["tag"].isNull())
                ea.tag = ev["tag"].asString();
            if (ev.has("animations") && ev["animations"].type() == JsonType::Array) {
                const JsonValue& ans = ev["animations"];
                for (size_t j = 0; j < ans.size(); ++j) {
                    const JsonValue& av = ans[j];
                    if (av.type() != JsonType::Object) continue;
                    SvgAnimConfig ac;
                    if (av.has("name") && !av["name"].isNull())
                        ac.name = av["name"].asString();
                    if (av.has("duration") && !av["duration"].isNull())
                        ac.duration = av["duration"].asFloat();
                    if (av.has("delay") && !av["delay"].isNull())
                        ac.delay = av["delay"].asFloat();
                    if (av.has("iterations") && !av["iterations"].isNull())
                        ac.iterations = av["iterations"].asFloat();
                    if (av.has("easing") && !av["easing"].isNull())
                        ac.easing = svgEasingIndexFromName(av["easing"].asString());
                    if (av.has("direction") && !av["direction"].isNull())
                        ac.direction = svgDirectionIndexFromName(av["direction"].asString());
                    if (av.has("fill_mode") && !av["fill_mode"].isNull())
                        ac.fillMode = svgFillModeIndexFromName(av["fill_mode"].asString());
                    if (av.has("running") && !av["running"].isNull())
                        ac.running = av["running"].asBool();
                    ea.animations.push_back(std::move(ac));
                }
            }
            if (ev.has("transition_duration") && !ev["transition_duration"].isNull())
                ea.transitionDuration = ev["transition_duration"].asFloat();
            if (ev.has("transition_easing") && !ev["transition_easing"].isNull())
                ea.transitionEasing =
                    svgEasingIndexFromName(ev["transition_easing"].asString());
            if (ev.has("hover") && !ev["hover"].isNull())
                svgStateStyleFromJson(ev["hover"], ea.hover);
            if (ev.has("active") && !ev["active"].isNull())
                svgStateStyleFromJson(ev["active"], ea.active);
            node->elements.push_back(std::move(ea));
        }
    }
}
#endif

// ── Node deserialization with inheritance ──────────────────────
static MorphNode* deserializeNode(const JsonValue& val,
                                   NodeRegistry& registry,
                                   const InheritedStyle& parentStyle = InheritedStyle()) {
    std::string type = val["type"].asString();
    MorphNode* node = nullptr;

    if (type == "__conditional__") {
        node = new RectNode(0.0f, 0.0f, 0.0f, 0.0f);
    } else if (type == "__list__") {
        node = new morph::ListContainer(0.0f, 0.0f, 0.0f, 0.0f);
    } else if (type == "__text__" || type == "__expr__") {
        // Rust IR keeps reactive expression placeholders as `__expr__`;
        // Python's builder folds them into `__text__`. Both deserialize to
        // a TextNode so the logic library can setText() them via effects.
        std::string text;
        if (val.has("text") && !val["text"].isNull())
            text = val["text"].asString();
        node = new TextNode(text);
    } else if (type == "button") {
        node = new RectNode(0, 0, 0, 0);
    } else if (type == "input" || type == "textarea") {
        auto* input = new InputNode();
        if (val.has("attrs") && val["attrs"].type() == JsonType::Object) {
            auto& a = val["attrs"];
            if (a.has("value") && !a["value"].isNull())
                input->setValue(a["value"].asString());
            if (a.has("placeholder") && !a["placeholder"].isNull())
                input->placeholder = a["placeholder"].asString();
            if (a.has("maxLength") && !a["maxLength"].isNull())
                input->maxLength = atoi(a["maxLength"].asString().c_str());
            if (a.has("minLength") && !a["minLength"].isNull())
                input->minLength = atoi(a["minLength"].asString().c_str());
            if (a.has("disabled") && !a["disabled"].isNull()) {
                std::string d = a["disabled"].asString();
                input->disabled = (d == "true" || d == "1");
            }
            if (a.has("type") && !a["type"].isNull())
                input->inputType = a["type"].asString();
            if (type == "textarea") {
                input->multiline = true;
                if (a.has("rows") && !a["rows"].isNull())
                    input->rows = atoi(a["rows"].asString().c_str());
            }
        }
        node = input;
#ifdef MORPH_FEATURE_SELECT
    } else if (type == "select") {
        auto* select = new SelectNode();
        std::string wants;
        if (val.has("attrs") && val["attrs"].type() == JsonType::Object) {
            auto& a = val["attrs"];
            if (a.has("value") && !a["value"].isNull())
                wants = a["value"].asString();
            if (a.has("disabled") && !a["disabled"].isNull()) {
                std::string d = a["disabled"].asString();
                select->disabled = (d == "true" || d == "1");
            }
        }
        // Options are data for the select, never mounted as child boxes.
        bool chosen = false;
        if (val.has("children") && val["children"].type() == JsonType::Array) {
            for (size_t i = 0; i < val["children"].size(); i++) {
                const JsonValue& child = val["children"][i];
                if (child["type"].asString() != "option") continue;
                std::string text = child.has("text") ? child["text"].asString() : "";
                std::string value = text;
                bool disabled = false;
                bool selected = false;
                if (child.has("attrs") && child["attrs"].type() == JsonType::Object) {
                    auto& ca = child["attrs"];
                    if (ca.has("value") && !ca["value"].isNull())
                        value = ca["value"].asString();
                    if (ca.has("disabled") && !ca["disabled"].isNull()) {
                        std::string d = ca["disabled"].asString();
                        disabled = (d == "true" || d == "1");
                    }
                    if (ca.has("selected") && !ca["selected"].isNull()) {
                        std::string s = ca["selected"].asString();
                        selected = (s == "true" || s == "1");
                    }
                }
                const std::string& label = text.empty() ? value : text;
                selected = selected || (!wants.empty() && value == wants)
                           || (wants.empty() && !chosen && !disabled);
                if (selected) chosen = true;
                select->addOption(value, label, selected, disabled);
            }
        }
        node = select;
#endif
#ifdef MORPH_FEATURE_LIST_ITEM
    } else if (type == "li") {
        auto* item = new ListItemNode();
        if (val.has("attrs") && val["attrs"].type() == JsonType::Object) {
            auto& a = val["attrs"];
            if (a.has("value") && !a["value"].isNull())
                item->explicitValue = atoi(a["value"].asString().c_str());
        }
        node = item;
#endif
#ifdef MORPH_FEATURE_LINE_BREAK
    } else if (type == "br") {
        node = new LineBreakNode();
#endif
#ifdef MORPH_FEATURE_LABEL
    } else if (type == "label") {
        auto* label = new LabelNode();
        if (val.has("attrs") && val["attrs"].type() == JsonType::Object) {
            auto& a = val["attrs"];
            if (a.has("htmlFor") && !a["htmlFor"].isNull())
                label->htmlFor = a["htmlFor"].asString();
        }
        node = label;
#endif
    } else if (type == "img") {
        std::string src, alt;
        if (val.has("attrs") && val["attrs"].type() == JsonType::Object) {
            auto& a = val["attrs"];
            if (a.has("src") && !a["src"].isNull()) src = a["src"].asString();
            if (a.has("alt") && !a["alt"].isNull()) alt = a["alt"].asString();
        }
        node = new ImageNode(src, alt);
#ifdef MORPH_FEATURE_SVG
    } else if (type == "svg") {
        auto* svg = new SvgNode();
        if (val.has("svg_scene") && !val["svg_scene"].isNull())
            applySvgScene(svg, val["svg_scene"]);
        node = svg;
#endif
    } else {
        node = new RectNode(0, 0, 0, 0);
    }
    node->type = parseNodeType(type);
    if (val.has("id") && !val["id"].isNull())
        node->nodeId = val["id"].asString();
    if (!node->nodeId.empty())
        registry.put(node->nodeId, node);

    // Apply style from JSON
    if (val.has("style"))
        applyStyle(node->style, val["style"]);

    // Apply style inheritance (same logic as codegen)
    // For text nodes, skip color inheritance — text reads parent's
    // color at render time to support hover animation.
    if (type == "__text__" || type == "__expr__") {
        InheritedStyle noColor = parentStyle;
        noColor.color[0] = 0; noColor.color[1] = 0;
        noColor.color[2] = 0; noColor.color[3] = 1;
        inheritStyle(node->style, noColor);
        // After noColor inheritance, any non-default color was explicitly set
        // in CSS/JSON (since noColor prevents parent color inheritance).
        if (!isDefaultColor(node->style.color))
            static_cast<TextNode*>(node)->m_colorOverridden = true;
    } else {
        bool colorWasDefault = isDefaultColor(node->style.color);
        inheritStyle(node->style, parentStyle);
        // No own color means text below this node must keep resolving
        // through the live ancestor chain, even if the base color is black.
        node->m_colorInherited = colorWasDefault;
    }

    // Apply hover style if present
    if (val.has("hover_style") && val["hover_style"].type() == JsonType::Object) {
        node->hoverStyle = new MorphStyle();
        // Copy base as starting point, then override with hover properties
        *node->hoverStyle = node->style;
        applyStyle(*node->hoverStyle, val["hover_style"]);
    }
#ifdef MORPH_FEATURE_ANIMATION
    // `:hover` animations — live on hoverStyle so the shared hover runtime
    // swaps them into style on hover enter/leave.
    if (val.has("hover_animations") && val["hover_animations"].type() == JsonType::Array) {
        if (!node->hoverStyle) node->hoverStyle = new MorphStyle();
        deserializeAnimations(node, val, /*hover=*/true);
    }
#endif

    // Apply active style if present
    if (val.has("active_style") && val["active_style"].type() == JsonType::Object) {
        node->activeStyle = new MorphStyle();
        // Copy base as starting point, then override with active properties
        *node->activeStyle = node->style;
        applyStyle(*node->activeStyle, val["active_style"]);
    }

    // Responsive breakpoint variants (full styles, not deltas).
    if (val.has("media_styles") && val["media_styles"].type() == JsonType::Array) {
        for (size_t i = 0; i < val["media_styles"].size(); i++) {
            const JsonValue& mv = val["media_styles"][i];
            if (mv.type() != JsonType::Object) continue;
            MediaStyle media;
            if (!mv["min_width"].isNull()) media.minWidth = mv["min_width"].asInt();
            if (!mv["max_width"].isNull()) media.maxWidth = mv["max_width"].asInt();
            if (mv.has("style") && mv["style"].type() == JsonType::Object) {
                bool isText = type == "__text__" || type == "__expr__";
                applyStyle(media.style, mv["style"]);
                // Mirrors codegen: text variants resolve color at paint time,
                // while base-element variants record whether the color was
                // inherited so descendants keep following the live ancestor.
                bool colorWasDefault = isDefaultColor(media.style.color);
                if (isText) {
                    InheritedStyle noColor = parentStyle;
                    noColor.color[0] = 0; noColor.color[1] = 0;
                    noColor.color[2] = 0; noColor.color[3] = 1;
                    inheritStyle(media.style, noColor);
                    media.colorOverridden = !isDefaultColor(media.style.color);
                } else {
                    inheritStyle(media.style, parentStyle);
                    media.colorInherited = colorWasDefault;
                }
            }
            node->mediaStyles.push_back(media);
        }
        node->m_mediaStyleIndex = -2;
    }

    // Transition config
    if (val.has("transition_duration") && !val["transition_duration"].isNull())
        node->m_transitionDuration = val["transition_duration"].asFloat();
    if (val.has("transition_easing") && !val["transition_easing"].isNull()) {
        std::string e = val["transition_easing"].asString();
        if (e == "linear")      node->m_transitionEasing = Easing::Linear;
        else if (e == "ease-in")   node->m_transitionEasing = Easing::EaseIn;
        else if (e == "ease-out")  node->m_transitionEasing = Easing::EaseOut;
        else if (e == "ease-in-out") node->m_transitionEasing = Easing::EaseInOut;
    }

#ifdef MORPH_FEATURE_ANIMATION
    // CSS `animation` configs
    deserializeAnimations(node, val);
#endif

    // Deserialize ancestor hover rules
    if (val.has("ancestor_hover_rules") && val["ancestor_hover_rules"].type() == JsonType::Array) {
        auto& rules = val["ancestor_hover_rules"];
        for (size_t i = 0; i < rules.size(); i++) {
            auto& r = rules[i];
            AncestorHoverRule rule;
            if (r.has("ancestor_tag") && !r["ancestor_tag"].isNull())
                rule.ancestorTag = r["ancestor_tag"].asString();
            if (r.has("style") && r["style"].type() == JsonType::Object)
                applyStyle(rule.style, r["style"]);
            node->m_ancestorHoverRules.push_back(rule);
        }
    }

    // Deserialize ancestor active rules
    if (val.has("ancestor_active_rules") && val["ancestor_active_rules"].type() == JsonType::Array) {
        auto& rules = val["ancestor_active_rules"];
        for (size_t i = 0; i < rules.size(); i++) {
            auto& r = rules[i];
            AncestorHoverRule rule;
            if (r.has("ancestor_tag") && !r["ancestor_tag"].isNull())
                rule.ancestorTag = r["ancestor_tag"].asString();
            if (r.has("style") && r["style"].type() == JsonType::Object)
                applyStyle(rule.style, r["style"]);
            node->m_ancestorActiveRules.push_back(rule);
        }
    }

    // Compute resolved style for children
    InheritedStyle resolved = resolvedStyle(node->style, parentStyle);

    // Set initial positions (layout recalculates them anyway)
    if (val.has("x") && !val["x"].isNull()) node->x = val["x"].asFloat();
    if (val.has("y") && !val["y"].isNull()) node->y = val["y"].asFloat();
    if (val.has("w") && !val["w"].isNull()) node->w = val["w"].asFloat();
    if (val.has("h") && !val["h"].isNull()) node->h = val["h"].asFloat();

    // Recurse children with resolved parent style. Select options were
    // consumed above as option data, not mounted boxes.
    if (type != "select" && val.has("children") &&
        val["children"].type() == JsonType::Array) {
        for (size_t i = 0; i < val["children"].size(); i++) {
            MorphNode* child = deserializeNode(val["children"][i], registry, resolved);
            if (child) node->addChild(child);
        }
    }

    // Deserialize conditional branch nodes into the registry (not added as children).
    // The logic .so attaches/detaches them dynamically via effects.
    if (val.has("then_nodes") && val["then_nodes"].type() == JsonType::Array) {
        for (size_t i = 0; i < val["then_nodes"].size(); i++) {
            deserializeNode(val["then_nodes"][i], registry, resolved);
        }
    }
    if (val.has("else_nodes") && val["else_nodes"].type() == JsonType::Array) {
        for (size_t i = 0; i < val["else_nodes"].size(); i++) {
            deserializeNode(val["else_nodes"][i], registry, resolved);
        }
    }

    return node;
}

// ── Window config ──────────────────────────────────────────────
struct DevWindowConfig {
    std::string title;
    int width = 800;
    int height = 600;
    bool visible = true;
    std::string renderer = "flash"; // "flash" (default) | "forge"
    int minWidth = -1;
    int minHeight = -1;
    int maxWidth = -1;
    int maxHeight = -1;
};

static bool parseIR(const JsonValue& root, MorphNode*& outRoot,
                    DevWindowConfig& config,
                    NodeRegistry& registry,
                    std::vector<StateVarInfo>& stateVars) {
    outRoot = nullptr;
    registry.clear();
    stateVars.clear();

    if (root.type() != JsonType::Object) return false;
    if (!root.has("windows")) return false;

#ifdef MORPH_FEATURE_ANIMATION
    // Register @keyframes (cleared first so hot reloads never leak stale
    // keyframes from a previous stylesheet).
    parseIRKeyframes(root);
#endif

    auto& windows = root["windows"];
    if (windows.type() != JsonType::Array || windows.size() == 0)
        return false;

    auto& win = windows[0];

    if (win.has("title") && !win["title"].isNull())
        config.title = win["title"].asString();
    if (win.has("width") && !win["width"].isNull())
        config.width = win["width"].asInt();
    if (win.has("height") && !win["height"].isNull())
        config.height = win["height"].asInt();
    if (win.has("visible") && !win["visible"].isNull())
        config.visible = win["visible"].asBool();
    if (win.has("renderer") && !win["renderer"].isNull())
        config.renderer = win["renderer"].asString();
    if (win.has("min_width") && !win["min_width"].isNull())
        config.minWidth = win["min_width"].asInt();
    if (win.has("max_width") && !win["max_width"].isNull())
        config.maxWidth = win["max_width"].asInt();
    if (win.has("min_height") && !win["min_height"].isNull())
        config.minHeight = win["min_height"].asInt();
    if (win.has("max_height") && !win["max_height"].isNull())
        config.maxHeight = win["max_height"].asInt();

    // Extract state vars
    if (win.has("state_vars") && win["state_vars"].type() == JsonType::Array) {
        auto& svs = win["state_vars"];
        for (size_t i = 0; i < svs.size(); i++) {
            StateVarInfo sv;
            auto& s = svs[i];
            if (s.has("getter") && !s["getter"].isNull())
                sv.getter = s["getter"].asString();
            if (s.has("setter") && !s["setter"].isNull())
                sv.setter = s["setter"].asString();
            if (s.has("init") && !s["init"].isNull())
                sv.init = s["init"].asString();
            // Deduce type from init. String values are stored unquoted so
            // the signal store seeds the exact runtime value.
            std::string raw = sv.init;
            if (raw == "true" || raw == "false")
                sv.type = "bool";
            else if (morphQuotedInit(raw))
            {
                sv.type = "std::string";
                sv.init = raw.substr(1, raw.size() - 2);
            }
            else if (raw.find('.') != std::string::npos)
                sv.type = "double";
            else if (!raw.empty() &&
                     (std::isdigit(static_cast<unsigned char>(raw[0])) || raw[0] == '-'))
                sv.type = "int";
            else
                sv.type = "auto";
            stateVars.push_back(sv);
        }
    }

    // Build node tree from window's top-level nodes
    if (win.has("nodes") && win["nodes"].type() == JsonType::Array) {
        std::vector<MorphNode*> topLevel;
        InheritedStyle rootStyle;
        for (size_t i = 0; i < win["nodes"].size(); i++) {
            MorphNode* n = deserializeNode(win["nodes"][i], registry, rootStyle);
            if (n) topLevel.push_back(n);
        }

        if (topLevel.empty()) return true;

        if (topLevel.size() == 1) {
            outRoot = topLevel[0];
        } else {
            auto* root = new RectNode(0, 0, (float)config.width, (float)config.height);
            for (auto* c : topLevel) root->addChild(c);
            outRoot = root;
        }
    }

    return true;
}
