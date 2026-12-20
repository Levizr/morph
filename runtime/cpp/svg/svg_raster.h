#pragma once
#include "svg_types.h"
#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cstddef>
#include <vector>

// Phase-0 software rasterizer for the canonical SVG scene.
//
// The Rust `morph-svg` builder already resolved inheritance, `<use>`, arcs,
// quadratics, and transforms into absolute `M/L/C/Z` paths. This header owns
// the runtime half: viewBox fitting, adaptive cubic flattening, coverage-based
// AA fills (nonzero/evenodd), stroke outline expansion, and straight-RGBA
// output ready for `Renderer::createTextureRGBA`.
//
// Coverage: 8 vertical sub-scanlines per pixel with analytic horizontal span
// overlap, src-over compositing in premultiplied float, unpremultiplied when
// handed to the GPU texture path.

namespace morph_svg_detail {

struct Pt {
    float x = 0.0f;
    float y = 0.0f;
};

struct Subpath {
    std::vector<Pt> pts;
    bool closed = false;
};

inline Pt midpoint(const Pt& a, const Pt& b) {
    return { (a.x + b.x) * 0.5f, (a.y + b.y) * 0.5f };
}

inline void flattenCubic(const Pt& p0, const Pt& p1, const Pt& p2, const Pt& p3,
                         float tol, int depth, std::vector<Pt>& out) {
    float dx = p3.x - p0.x;
    float dy = p3.y - p0.y;
    float len2 = dx * dx + dy * dy;
    float d1, d2;
    if (len2 > 1e-12f) {
        float len = std::sqrt(len2);
        d1 = std::fabs((p1.x - p0.x) * dy - (p1.y - p0.y) * dx) / len;
        d2 = std::fabs((p2.x - p0.x) * dy - (p2.y - p0.y) * dx) / len;
    } else {
        d1 = std::hypot(p1.x - p0.x, p1.y - p0.y);
        d2 = std::hypot(p2.x - p0.x, p2.y - p0.y);
    }
    if (depth <= 0 || (d1 <= tol && d2 <= tol)) {
        out.push_back(p3);
        return;
    }
    Pt p01 = midpoint(p0, p1);
    Pt p12 = midpoint(p1, p2);
    Pt p23 = midpoint(p2, p3);
    Pt p012 = midpoint(p01, p12);
    Pt p123 = midpoint(p12, p23);
    Pt p0123 = midpoint(p012, p123);
    flattenCubic(p0, p01, p012, p0123, tol, depth - 1, out);
    flattenCubic(p0123, p123, p23, p3, tol, depth - 1, out);
}

inline void flattenPath(const std::vector<SvgCmd>& cmds, float tolerance,
                        std::vector<Subpath>& out) {
    Subpath cur;
    bool hasCur = false;
    Pt curPt{0.0f, 0.0f};
    Pt startPt{0.0f, 0.0f};
    bool hasStart = false;

    auto ensureSubpath = [&]() {
        if (!hasCur) {
            cur = Subpath();
            if (hasStart) cur.pts.push_back(curPt);
            hasCur = true;
        }
    };

    for (const SvgCmd& cmd : cmds) {
        switch (cmd.type) {
            case SvgCmd::Move:
                if (hasCur) {
                    if (!cur.pts.empty()) out.push_back(std::move(cur));
                    cur = Subpath();
                    hasCur = false;
                }
                cur = Subpath();
                cur.pts.push_back({cmd.x, cmd.y});
                hasCur = true;
                curPt = {cmd.x, cmd.y};
                startPt = curPt;
                hasStart = true;
                break;
            case SvgCmd::Line:
                ensureSubpath();
                cur.pts.push_back({cmd.x, cmd.y});
                curPt = {cmd.x, cmd.y};
                break;
            case SvgCmd::Cubic: {
                ensureSubpath();
                Pt p0 = curPt;
                Pt p1{cmd.x1, cmd.y1};
                Pt p2{cmd.x2, cmd.y2};
                Pt p3{cmd.x, cmd.y};
                flattenCubic(p0, p1, p2, p3, tolerance, 14, cur.pts);
                curPt = p3;
                break;
            }
            case SvgCmd::Close:
                if (hasCur) {
                    cur.closed = true;
                    if (!cur.pts.empty()) out.push_back(std::move(cur));
                    cur = Subpath();
                    hasCur = false;
                }
                if (hasStart) curPt = startPt;
                break;
        }
    }
    if (hasCur && !cur.pts.empty()) out.push_back(std::move(cur));
}

#ifdef MORPH_FEATURE_SVG_STROKE
inline void addOrientedPoly(const std::vector<Pt>& poly,
                            std::vector<std::vector<Pt>>& out) {
    if (poly.size() < 3) return;
    float area2 = 0.0f;
    for (size_t i = 0; i < poly.size(); ++i) {
        const Pt& a = poly[i];
        const Pt& b = poly[(i + 1) % poly.size()];
        area2 += a.x * b.y - b.x * a.y;
    }
    if (std::fabs(area2) < 1e-7f) return;
    if (area2 > 0.0f) {
        out.push_back(poly);
    } else {
        std::vector<Pt> rev(poly.rbegin(), poly.rend());
        out.push_back(std::move(rev));
    }
}

inline void addSegmentQuad(const Pt& a, const Pt& b, float halfW,
                           std::vector<std::vector<Pt>>& out) {
    float dx = b.x - a.x, dy = b.y - a.y;
    float len = std::hypot(dx, dy);
    if (len < 1e-6f) return;
    float nx = -dy / len * halfW;
    float ny = dx / len * halfW;
    std::vector<Pt> q = {
        {a.x + nx, a.y + ny},
        {b.x + nx, b.y + ny},
        {b.x - nx, b.y - ny},
        {a.x - nx, a.y - ny},
    };
    addOrientedPoly(q, out);
}

// Butt caps + miter joins (limit 4, bevel fallback) are the initial default
// SVG stroke geometry; extended cap/join attributes are rejected by the
// Phase-0 parser. Every piece is normalized to one winding orientation so a
// single nonzero fill unions segments and joins without seams.
inline void addJoinPoly(const Pt& p, const Pt& t0, const Pt& t1, float halfW,
                        std::vector<std::vector<Pt>>& out) {
    float cross = t0.x * t1.y - t0.y * t1.x;
    float dot = t0.x * t1.x + t0.y * t1.y;
    if (std::fabs(cross) < 1e-6f) return;
    Pt n0, n1;
    if (cross > 0.0f) {
        n0 = { t0.y, -t0.x };
        n1 = { t1.y, -t1.x };
    } else {
        n0 = { -t0.y, t0.x };
        n1 = { -t1.y, t1.x };
    }
    Pt outer0{ p.x + n0.x * halfW, p.y + n0.y * halfW };
    Pt outer1{ p.x + n1.x * halfW, p.y + n1.y * halfW };
    float denom = 1.0f + dot;
    bool useMiter = false;
    Pt miter{};
    if (denom > 1e-4f && (2.0f / denom) <= 16.0f) {
        float k = halfW / denom;
        miter = { p.x + (n0.x + n1.x) * k, p.y + (n0.y + n1.y) * k };
        useMiter = true;
    }
    std::vector<Pt> poly;
    if (useMiter) poly = { p, outer0, miter, outer1 };
    else poly = { p, outer0, outer1 };
    addOrientedPoly(poly, out);
}

inline void buildStrokePolys(const std::vector<Subpath>& paths, float strokeWidth,
                             std::vector<std::vector<Pt>>& polys) {
    if (!(strokeWidth > 0.0f)) return;
    float halfW = strokeWidth * 0.5f;
    for (const Subpath& sp : paths) {
        if (sp.pts.size() < 2) continue;
        std::vector<Pt> pts;
        for (const Pt& p : sp.pts) {
            if (pts.empty() || std::hypot(p.x - pts.back().x, p.y - pts.back().y) > 1e-4f)
                pts.push_back(p);
        }
        bool closed = sp.closed;
        if (closed && pts.size() > 1 &&
            std::hypot(pts.front().x - pts.back().x, pts.front().y - pts.back().y) <= 1e-4f)
            pts.pop_back();
        if (pts.size() < 2) continue;
        size_t n = pts.size();
        size_t segCount = closed ? n : n - 1;
        for (size_t i = 0; i < segCount; ++i) {
            addSegmentQuad(pts[i], pts[(i + 1) % n], halfW, polys);
        }
        auto tangent = [&](size_t i, size_t j, Pt& out) -> bool {
            float dx = pts[j].x - pts[i].x, dy = pts[j].y - pts[i].y;
            float len = std::hypot(dx, dy);
            if (len < 1e-6f) return false;
            out = { dx / len, dy / len };
            return true;
        };
        size_t joinStart = closed ? 0 : 1;
        size_t joinEnd = closed ? n : n - 1;
        for (size_t i = joinStart; i < joinEnd; ++i) {
            size_t prev = (i + n - 1) % n;
            size_t next = (i + 1) % n;
            Pt t0, t1;
            if (!tangent(prev, i, t0) || !tangent(i, next, t1)) continue;
            addJoinPoly(pts[i], t0, t1, halfW, polys);
        }
    }
}
#endif

struct Edge {
    float x0, y0, x1, y1;
    int dir;
};

// Rasterize a set of implicitly-closed polygons into a premultiplied float
// RGBA target with src-over compositing.
inline void fillPolys(int w, int h, const std::vector<std::vector<Pt>>& polys,
                      bool evenOdd, float cr, float cg, float cb, float ca,
                      std::vector<float>& dst) {
    if (w <= 0 || h <= 0 || ca <= 0.0f) return;
    std::vector<Edge> edges;
    float minY = 1e30f, maxY = -1e30f;
    for (const auto& poly : polys) {
        if (poly.size() < 3) continue;
        size_t n = poly.size();
        for (size_t i = 0; i < n; ++i) {
            const Pt& a = poly[i];
            const Pt& b = poly[(i + 1) % n];
            if (std::fabs(b.y - a.y) < 1e-7f) continue;
            Edge e;
            if (a.y < b.y) {
                e = { a.x, a.y, b.x, b.y, +1 };
            } else {
                e = { b.x, b.y, a.x, a.y, -1 };
            }
            if (e.y0 < minY) minY = e.y0;
            if (e.y1 > maxY) maxY = e.y1;
            edges.push_back(e);
        }
    }
    if (edges.empty()) return;
    int rowStart = std::max(0, (int)std::floor(minY));
    int rowEnd = std::min(h - 1, (int)std::ceil(maxY));
    if (rowStart > rowEnd) return;

    constexpr int kSub = 8;
    struct Crossing {
        float x;
        int dir;
    };
    std::vector<Crossing> crossings;
    std::vector<float> cov((size_t)w);

    auto addSpan = [&](float xa, float xb, std::vector<float>& cover) {
        if (xb <= xa) return;
        if (xa < 0.0f) xa = 0.0f;
        if (xb > (float)w) xb = (float)w;
        if (xb <= xa) return;
        int p0 = (int)std::floor(xa);
        int p1 = (int)std::ceil(xb) - 1;
        if (p0 < 0) p0 = 0;
        if (p1 >= w) p1 = w - 1;
        for (int p = p0; p <= p1; ++p) {
            float l = std::max(xa, (float)p);
            float r = std::min(xb, (float)(p + 1));
            if (r > l) cover[p] += (r - l) * (1.0f / (float)kSub);
        }
    };

    for (int py = rowStart; py <= rowEnd; ++py) {
        std::fill(cov.begin(), cov.end(), 0.0f);
        for (int sy = 0; sy < kSub; ++sy) {
            float y = (float)py + ((float)sy + 0.5f) / (float)kSub;
            crossings.clear();
            for (const Edge& e : edges) {
                if (y < e.y0 || y >= e.y1) continue;
                float t = (y - e.y0) / (e.y1 - e.y0);
                float x = e.x0 + (e.x1 - e.x0) * t;
                crossings.push_back({ x, e.dir });
            }
            if (crossings.empty()) continue;
            std::sort(crossings.begin(), crossings.end(),
                      [](const Crossing& a, const Crossing& b) { return a.x < b.x; });
            if (evenOdd) {
                bool inside = false;
                float startX = 0.0f;
                for (const Crossing& c : crossings) {
                    if (!inside) {
                        startX = c.x;
                        inside = true;
                    } else {
                        addSpan(startX, c.x, cov);
                        inside = false;
                    }
                }
            } else {
                int winding = 0;
                float startX = 0.0f;
                for (const Crossing& c : crossings) {
                    bool was = winding != 0;
                    winding += c.dir;
                    bool now = winding != 0;
                    if (!was && now) startX = c.x;
                    else if (was && !now) addSpan(startX, c.x, cov);
                }
            }
        }
        for (int px = 0; px < w; ++px) {
            float coverage = cov[px];
            if (coverage <= 0.0f) continue;
            if (coverage > 1.0f) coverage = 1.0f;
            float a = ca * coverage;
            if (a <= 0.0f) continue;
            size_t idx = ((size_t)py * (size_t)w + (size_t)px) * 4;
            float inv = 1.0f - a;
            dst[idx + 0] = cr * a + dst[idx + 0] * inv;
            dst[idx + 1] = cg * a + dst[idx + 1] * inv;
            dst[idx + 2] = cb * a + dst[idx + 2] * inv;
            dst[idx + 3] = a + dst[idx + 3] * inv;
        }
    }
}

struct ViewTransform {
    float sx = 1.0f, sy = 1.0f;
    float tx = 0.0f, ty = 0.0f;
    Pt apply(const Pt& p) const {
        return { p.x * sx + tx, p.y * sy + ty };
    }
};

inline ViewTransform makeViewTransform(int w, int h, bool hasViewBox,
                                       const float* viewBox, int align, bool slice) {
    ViewTransform vt;
    if (!hasViewBox || !viewBox) return vt;
    float vx = viewBox[0], vy = viewBox[1], vw = viewBox[2], vh = viewBox[3];
    if (!(vw > 0.0f) || !(vh > 0.0f)) return vt;
    float W = (float)w, H = (float)h;
    if (align <= 0) {
        vt.sx = W / vw;
        vt.sy = H / vh;
        vt.tx = -vx * vt.sx;
        vt.ty = -vy * vt.sy;
        return vt;
    }
    float s = slice ? std::max(W / vw, H / vh) : std::min(W / vw, H / vh);
    static const float kFactors[3] = { 0.0f, 0.5f, 1.0f };
    int idx = align - 1;
    if (idx < 0) idx = 0;
    if (idx > 8) idx = 8;
    float fx = kFactors[idx % 3];
    float fy = kFactors[idx / 3];
    float extraX = W - vw * s;
    float extraY = H - vh * s;
    vt.sx = vt.sy = s;
    vt.tx = -vx * s + extraX * fx;
    vt.ty = -vy * s + extraY * fy;
    return vt;
}

inline std::vector<uint8_t> rasterizeSvg(int w, int h, bool hasViewBox,
                                         const float* viewBox, int preserveAlign,
                                         bool preserveSlice,
                                         const std::vector<SvgShape>& shapes,
                                         const float* currentColor) {
    if (w <= 0 || h <= 0) return {};
    ViewTransform vt = makeViewTransform(w, h, hasViewBox, viewBox,
                                         preserveAlign, preserveSlice);
    float maxScale = std::max(std::fabs(vt.sx), std::fabs(vt.sy));
    if (!(maxScale > 1e-6f)) maxScale = 1.0f;
    float tol = 0.2f / maxScale;
    if (tol < 1e-4f) tol = 1e-4f;

    std::vector<float> dst((size_t)w * (size_t)h * 4, 0.0f);

    auto paintInto = [&](const SvgShape& s, std::vector<float>& target) {
        if (s.fill.kind == SvgPaint::None && s.stroke.kind == SvgPaint::None) return;
        std::vector<Subpath> subs;
        flattenPath(s.path, tol, subs);
        if (subs.empty()) return;

        if (s.fill.kind != SvgPaint::None) {
            float r, g, b, a;
            if (s.fill.kind == SvgPaint::Color) {
                r = s.fill.r; g = s.fill.g; b = s.fill.b; a = s.fill.a;
            } else {
                r = currentColor[0]; g = currentColor[1];
                b = currentColor[2]; a = currentColor[3];
            }
            float alpha = a * s.fillOpacity;
            if (alpha > 0.0f) {
                std::vector<std::vector<Pt>> polys;
                polys.reserve(subs.size());
                for (const Subpath& sp : subs) {
                    std::vector<Pt> dev;
                    dev.reserve(sp.pts.size());
                    for (const Pt& p : sp.pts) dev.push_back(vt.apply(p));
                    polys.push_back(std::move(dev));
                }
                fillPolys(w, h, polys, s.evenOdd, r, g, b, alpha, target);
            }
        }
#ifdef MORPH_FEATURE_SVG_STROKE
        if (s.stroke.kind != SvgPaint::None && s.strokeWidth > 0.0f) {
            float r, g, b, a;
            if (s.stroke.kind == SvgPaint::Color) {
                r = s.stroke.r; g = s.stroke.g; b = s.stroke.b; a = s.stroke.a;
            } else {
                r = currentColor[0]; g = currentColor[1];
                b = currentColor[2]; a = currentColor[3];
            }
            float alpha = a * s.strokeOpacity;
            if (alpha > 0.0f) {
                std::vector<std::vector<Pt>> outline;
                buildStrokePolys(subs, s.strokeWidth, outline);
                std::vector<std::vector<Pt>> devPolys;
                devPolys.reserve(outline.size());
                for (const auto& poly : outline) {
                    std::vector<Pt> dp;
                    dp.reserve(poly.size());
                    for (const Pt& p : poly) dp.push_back(vt.apply(p));
                    devPolys.push_back(std::move(dp));
                }
                fillPolys(w, h, devPolys, false, r, g, b, alpha, target);
            }
        }
#endif
    };

    for (const SvgShape& s : shapes) {
        if (s.opacity < 1.0f) {
            std::vector<float> layer((size_t)w * (size_t)h * 4, 0.0f);
            paintInto(s, layer);
            float op = std::max(0.0f, s.opacity);
            if (op > 1.0f) op = 1.0f;
            for (size_t i = 0; i < layer.size(); i += 4) {
                float sa = layer[i + 3] * op;
                if (sa <= 0.0f) continue;
                float inv = 1.0f - sa;
                dst[i + 0] = layer[i + 0] * op + dst[i + 0] * inv;
                dst[i + 1] = layer[i + 1] * op + dst[i + 1] * inv;
                dst[i + 2] = layer[i + 2] * op + dst[i + 2] * inv;
                dst[i + 3] = sa + dst[i + 3] * inv;
            }
        } else {
            paintInto(s, dst);
        }
    }

    std::vector<uint8_t> out((size_t)w * (size_t)h * 4, 0);
    auto toByte = [](float v) -> uint8_t {
        if (v < 0.0f) v = 0.0f;
        if (v > 1.0f) v = 1.0f;
        return (uint8_t)(v * 255.0f + 0.5f);
    };
    for (size_t i = 0; i < (size_t)w * (size_t)h; ++i) {
        float a = dst[i * 4 + 3];
        if (a <= 0.0f) continue;
        if (a > 1.0f) a = 1.0f;
        float invA = 1.0f / a;
        out[i * 4 + 0] = toByte(dst[i * 4 + 0] * invA);
        out[i * 4 + 1] = toByte(dst[i * 4 + 1] * invA);
        out[i * 4 + 2] = toByte(dst[i * 4 + 2] * invA);
        out[i * 4 + 3] = toByte(a);
    }
    return out;
}

} // namespace morph_svg_detail
