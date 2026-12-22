#pragma once
#include <cstdint>
#include <string>
#include <vector>

// SVG scene data shared by codegen-emitted builders, the dev-mode IR
// deserializer, and the runtime rasterizer. Mirrors `crates/morph-svg`'s
// canonical `SvgScene`: normalized absolute `M/L/C/Z` paths, resolved paints,
// paint servers, clip paths, folded transforms, and viewBox/preserveAspectRatio
// presentation state.

struct SvgPaint {
    enum Kind : uint8_t {
        None = 0,
        Color = 1,
        CurrentColor = 2,
        Gradient = 3,
        Pattern = 4,
        Image = 5,
    };
    uint8_t kind = None;
    float r = 0.0f, g = 0.0f, b = 0.0f, a = 1.0f;
    unsigned int gradientIndex = 0;
    unsigned int patternIndex = 0;
    unsigned int imageIndex = 0;

    static SvgPaint none() { return SvgPaint(); }
    static SvgPaint color(float cr, float cg, float cb, float ca) {
        SvgPaint p;
        p.kind = Color;
        p.r = cr; p.g = cg; p.b = cb; p.a = ca;
        return p;
    }
    static SvgPaint currentColor() {
        SvgPaint p;
        p.kind = CurrentColor;
        return p;
    }
    static SvgPaint gradient(unsigned int index) {
        SvgPaint p;
        p.kind = Gradient;
        p.gradientIndex = index;
        return p;
    }
    static SvgPaint pattern(unsigned int index) {
        SvgPaint p;
        p.kind = Pattern;
        p.patternIndex = index;
        return p;
    }
    static SvgPaint image(unsigned int index) {
        SvgPaint p;
        p.kind = Image;
        p.imageIndex = index;
        return p;
    }
};

struct SvgCmd {
    enum Type : uint8_t {
        Move = 0,
        Line = 1,
        Cubic = 2,
        Close = 3,
    };
    Type type = Move;
    float x = 0.0f, y = 0.0f;
    float x1 = 0.0f, y1 = 0.0f, x2 = 0.0f, y2 = 0.0f;

    static SvgCmd move(float mx, float my) {
        SvgCmd c;
        c.type = Move;
        c.x = mx; c.y = my;
        return c;
    }
    static SvgCmd line(float lx, float ly) {
        SvgCmd c;
        c.type = Line;
        c.x = lx; c.y = ly;
        return c;
    }
    static SvgCmd cubic(float c1x, float c1y, float c2x, float c2y, float ex, float ey) {
        SvgCmd c;
        c.type = Cubic;
        c.x1 = c1x; c.y1 = c1y;
        c.x2 = c2x; c.y2 = c2y;
        c.x = ex; c.y = ey;
        return c;
    }
    static SvgCmd close() {
        SvgCmd c;
        c.type = Close;
        return c;
    }
};

struct SvgGradientStop {
    float offset = 0.0f;
    SvgPaint color;
    float opacity = 1.0f;
};

struct SvgGradient {
    enum Kind : uint8_t {
        Linear = 0,
        Radial = 1,
    };
    enum Spread : uint8_t {
        Pad = 0,
        Reflect = 1,
        Repeat = 2,
    };
    Kind kind = Linear;
    Spread spread = Pad;
    // Linear: (x1,y1) -> (x2,y2). Radial: center (cx,cy), radius r, focal
    // point (fx,fy) and focal radius fr, all in gradient coordinate space.
    float x1 = 0.0f, y1 = 0.0f, x2 = 1.0f, y2 = 0.0f;
    float cx = 0.5f, cy = 0.5f, r = 0.5f, fx = 0.5f, fy = 0.5f, fr = 0.0f;
    // Forward matrix [a b c d e f]: gradient coordinates -> final scene
    // coordinates (objectBoundingBox and transforms already folded in).
    float matrix[6] = {1.0f, 0.0f, 0.0f, 1.0f, 0.0f, 0.0f};
    std::vector<SvgGradientStop> stops;
};

enum class SvgLineCap : uint8_t {
    Butt = 0,
    Round = 1,
    Square = 2,
};

enum class SvgLineJoin : uint8_t {
    Miter = 0,
    Round = 1,
    Bevel = 2,
};

struct SvgText {
    enum Anchor : uint8_t {
        Start = 0,
        Middle = 1,
        End = 2,
    };
    std::string content;
    // Forward matrix [a b c d e f]: text-local coordinates (baseline at
    // origin, user units) -> final scene coordinates.
    float matrix[6] = {1.0f, 0.0f, 0.0f, 1.0f, 0.0f, 0.0f};
    float fontSize = 16.0f;
    bool bold = false;
    std::string fontFamily;
    Anchor anchor = Start;
    bool hasTextLength = false;
    float textLength = 0.0f;
    bool adjustGlyphs = false;
};

struct SvgImage {
    std::string href;
    float width = 0.0f;
    float height = 0.0f;
    // Forward matrix [a b c d e f]: normalized viewport [0,1]x[0,1] ->
    // final scene coordinates.
    float matrix[6] = {1.0f, 0.0f, 0.0f, 1.0f, 0.0f, 0.0f};
    int preserveAlign = 5;
    bool preserveSlice = false;
};

struct SvgClipShape {
    std::vector<SvgCmd> path;
    bool evenOdd = false;
};

// ── Phase 2: CSS animation metadata ─────────────────────────────
// Plain data mirrors of the Rust scene types; the sampler in `ui/svg.h`
// turns SvgAnimConfig into the shared CssAnimation timing model only when
// MORPH_FEATURE_ANIMATION + MORPH_FEATURE_SVG_ANIMATE_CSS are compiled in.

struct SvgAnimConfig {
    std::string name;
    float duration = 0.0f;
    float delay = 0.0f;
    float iterations = 1.0f;  // < 0 = infinite
    uint8_t easing = 3;       // Easing index (Linear/EaseIn/EaseOut/EaseInOut)
    uint8_t direction = 0;    // AnimDirection index
    uint8_t fillMode = 0;     // AnimFillMode index
    bool running = true;
};

struct SvgStateStyle {
    bool hasFill = false;
    SvgPaint fill;
    bool hasStroke = false;
    SvgPaint stroke;
    bool hasFillOpacity = false;
    float fillOpacity = 1.0f;
    bool hasStrokeOpacity = false;
    float strokeOpacity = 1.0f;
    bool hasOpacity = false;
    float opacity = 1.0f;  // the element's own opacity factor
    bool hasTransform = false;
    std::string transformCss;
};

struct SvgElementAnim {
    std::string tag;
    std::vector<SvgAnimConfig> animations;
    float transitionDuration = 0.0f;
    uint8_t transitionEasing = 3;  // Easing index
    SvgStateStyle hover;
    SvgStateStyle active;
};

struct SvgChainEntry {
    uint32_t element = 0;
    float ownMatrix[6] = {1.0f, 0.0f, 0.0f, 1.0f, 0.0f, 0.0f};
    float plainMatrix[6] = {1.0f, 0.0f, 0.0f, 1.0f, 0.0f, 0.0f};
    std::string transformCss;
    float entryMatrix[6] = {1.0f, 0.0f, 0.0f, 1.0f, 0.0f, 0.0f};
    float origin[2] = {0.0f, 0.0f};
    float refSize[2] = {0.0f, 0.0f};
    float staticOpacity = 1.0f;
    bool hasFill = false;
    bool hasStroke = false;
    bool hasFillOpacity = false;
    bool hasStrokeOpacity = false;
    bool isRoot = false;
};

struct SvgShape {
    std::vector<SvgCmd> path;
    SvgPaint fill;
    float fillOpacity = 1.0f;
    bool evenOdd = false;
    SvgPaint stroke;
    float strokeOpacity = 1.0f;
    float strokeWidth = 1.0f;
    float opacity = 1.0f;
    SvgLineCap strokeLineCap = SvgLineCap::Butt;
    SvgLineJoin strokeLineJoin = SvgLineJoin::Miter;
    float strokeMiterLimit = 4.0f;
    std::vector<float> strokeDashArray;
    float strokeDashOffset = 0.0f;
    std::vector<uint32_t> clips;
    std::vector<uint32_t> masks;
    bool hasText = false;
    SvgText text;
    // Element chain (root → leaf) for the Phase-2 sampler; empty for
    // pattern/mask sub-shapes and statically lowered scenes.
    std::vector<SvgChainEntry> chain;
};

struct SvgMask {
    bool luminance = true;
    std::vector<SvgCmd> region;
    std::vector<SvgShape> shapes;
};

struct SvgPattern {
    float width = 0.0f;
    float height = 0.0f;
    float matrix[6] = {1.0f, 0.0f, 0.0f, 1.0f, 0.0f, 0.0f};
    std::vector<SvgShape> shapes;
};

// PreserveAspectRatio align indices (match `PreserveAlign::index()` in Rust).
enum SvgPreserveAlign : int {
    SvgAlignNone = 0,
    SvgAlignXMinYMin = 1,
    SvgAlignXMidYMin = 2,
    SvgAlignXMaxYMin = 3,
    SvgAlignXMinYMid = 4,
    SvgAlignXMidYMid = 5,
    SvgAlignXMaxYMid = 6,
    SvgAlignXMinYMax = 7,
    SvgAlignXMidYMax = 8,
    SvgAlignXMaxYMax = 9,
};
