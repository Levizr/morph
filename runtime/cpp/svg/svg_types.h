#pragma once
#include <cstdint>
#include <vector>

// Phase-0 SVG scene data shared by codegen-emitted builders, the dev-mode IR
// deserializer, and the runtime rasterizer. Mirrors `crates/morph-svg`'s
// canonical `SvgScene`: normalized absolute `M/L/C/Z` paths, resolved paints,
// folded transforms, and viewBox/preserveAspectRatio presentation state.

struct SvgPaint {
    enum Kind : uint8_t {
        None = 0,
        Color = 1,
        CurrentColor = 2,
    };
    uint8_t kind = None;
    float r = 0.0f, g = 0.0f, b = 0.0f, a = 1.0f;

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

struct SvgShape {
    std::vector<SvgCmd> path;
    SvgPaint fill;
    float fillOpacity = 1.0f;
    bool evenOdd = false;
    SvgPaint stroke;
    float strokeOpacity = 1.0f;
    float strokeWidth = 1.0f;
    float opacity = 1.0f;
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
