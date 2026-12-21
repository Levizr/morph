#pragma once
#include "svg_types.h"
#include "svg_text.h"
#ifdef MORPH_FEATURE_SVG_IMAGE
#include "../vendor/stb_image.h"
#endif
#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cstddef>
#include <vector>
#include <functional>

// Software rasterizer for the canonical SVG scene.
//
// The Rust `morph-svg` builder already resolved inheritance, `<use>`, arcs,
// quadratics, transforms, gradients, and clip coordinates into absolute
// `M/L/C/Z` paths plus resolved paint servers. This header owns the runtime
// half: viewBox fitting, adaptive cubic flattening, coverage-based AA fills
// (nonzero/evenodd), stroke outline expansion (caps/joins/miterlimit/dashes),
// gradient paint evaluation, clip-path masks, and straight-RGBA output ready
// for `Renderer::createTextureRGBA`.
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

inline void addCirclePoly(const Pt& c, float r,
                          std::vector<std::vector<Pt>>& out) {
    if (!(r > 0.0f)) return;
    constexpr int kSegs = 24;
    std::vector<Pt> poly;
    poly.reserve(kSegs);
    for (int i = 0; i < kSegs; ++i) {
        float a = (float)i * 6.28318530718f / (float)kSegs;
        poly.push_back({ c.x + std::cos(a) * r, c.y + std::sin(a) * r });
    }
    addOrientedPoly(poly, out);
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

inline void addJoinPoly(const Pt& p, const Pt& t0, const Pt& t1, float halfW,
                        SvgLineJoin join, float miterLimit,
                        std::vector<std::vector<Pt>>& out) {
    float cross = t0.x * t1.y - t0.y * t1.x;
    float dot = t0.x * t1.x + t0.y * t1.y;
    if (std::fabs(cross) < 1e-6f) return;
    if (join == SvgLineJoin::Round) {
        addCirclePoly(p, halfW, out);
        return;
    }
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
    if (join == SvgLineJoin::Miter && denom > 1e-4f) {
        float limit = std::max(1.0f, miterLimit);
        // (miterLength / strokeWidth)^2 == 2 / (1 + dot) in half-width terms.
        if ((2.0f / denom) <= limit * limit) {
            float k = halfW / denom;
            miter = { p.x + (n0.x + n1.x) * k, p.y + (n0.y + n1.y) * k };
            useMiter = true;
        }
    }
    std::vector<Pt> poly;
    if (useMiter) poly = { p, outer0, miter, outer1 };
    else poly = { p, outer0, outer1 };
    addOrientedPoly(poly, out);
}

inline void addCapPoly(const Pt& p, const Pt& tangent, float halfW,
                       SvgLineCap cap, std::vector<std::vector<Pt>>& out) {
    if (cap == SvgLineCap::Butt) return;
    if (cap == SvgLineCap::Round) {
        addCirclePoly(p, halfW, out);
        return;
    }
    // Square: extend the stroke half a width past the endpoint.
    float len = std::hypot(tangent.x, tangent.y);
    if (len < 1e-6f) return;
    float tx = tangent.x / len, ty = tangent.y / len;
    float nx = -ty * halfW, ny = tx * halfW;
    float ax = tx * halfW, ay = ty * halfW;
    std::vector<Pt> q = {
        {p.x + nx, p.y + ny},
        {p.x + nx + ax, p.y + ny + ay},
        {p.x - nx + ax, p.y - ny + ay},
        {p.x - nx, p.y - ny},
    };
    addOrientedPoly(q, out);
}

inline bool cleanPolyline(const Subpath& sp, std::vector<Pt>& pts, bool& closed) {
    pts.clear();
    for (const Pt& p : sp.pts) {
        if (pts.empty() || std::hypot(p.x - pts.back().x, p.y - pts.back().y) > 1e-4f)
            pts.push_back(p);
    }
    closed = sp.closed;
    if (closed && pts.size() > 1 &&
        std::hypot(pts.front().x - pts.back().x, pts.front().y - pts.back().y) <= 1e-4f)
        pts.pop_back();
    return pts.size() >= 2;
}

inline void strokeSolidPolyline(const std::vector<Pt>& pts, bool closed, float halfW,
                                SvgLineCap cap, SvgLineJoin join, float miterLimit,
                                std::vector<std::vector<Pt>>& out) {
    size_t n = pts.size();
    if (n < 2) return;
    size_t segCount = closed ? n : n - 1;
    for (size_t i = 0; i < segCount; ++i) {
        addSegmentQuad(pts[i], pts[(i + 1) % n], halfW, out);
    }
    auto tangent = [&](size_t i, size_t j, Pt& t) -> bool {
        float dx = pts[j].x - pts[i].x, dy = pts[j].y - pts[i].y;
        float len = std::hypot(dx, dy);
        if (len < 1e-6f) return false;
        t = { dx / len, dy / len };
        return true;
    };
    size_t joinStart = closed ? 0 : 1;
    size_t joinEnd = closed ? n : n - 1;
    for (size_t i = joinStart; i < joinEnd; ++i) {
        size_t prev = (i + n - 1) % n;
        size_t next = (i + 1) % n;
        if (!closed && i == 0) continue;
        Pt t0, t1;
        if (!tangent(prev, i, t0) || !tangent(i, next, t1)) continue;
        addJoinPoly(pts[i], t0, t1, halfW, join, miterLimit, out);
    }
    if (!closed) {
        Pt t0, t1;
        if (tangent(0, 1, t0)) addCapPoly(pts.front(), { -t0.x, -t0.y }, halfW, cap, out);
        if (tangent(n - 2, n - 1, t1)) addCapPoly(pts.back(), t1, halfW, cap, out);
    }
}

struct DashInterval {
    float start;
    float end;
};

// `pts` and `cum` already include the closing point for closed rings.
inline void slicePolyline(const std::vector<Pt>& ring, const std::vector<float>& cum,
                          float start, float end, Subpath& out) {
    if (!(end > start + 1e-7f)) return;
    float total = cum.back();
    start = std::max(0.0f, std::min(start, total));
    end = std::max(0.0f, std::min(end, total));
    if (end <= start + 1e-7f) return;

    auto pointAt = [&](float d, Pt& outPt) {
        if (d <= 0.0f) { outPt = ring.front(); return; }
        if (d >= total) { outPt = ring.back(); return; }
        for (size_t i = 0; i + 1 < ring.size(); ++i) {
            if (d <= cum[i + 1] || i + 2 == ring.size()) {
                float seg = cum[i + 1] - cum[i];
                float t = seg > 1e-9f ? (d - cum[i]) / seg : 0.0f;
                outPt = { ring[i].x + (ring[i + 1].x - ring[i].x) * t,
                          ring[i].y + (ring[i + 1].y - ring[i].y) * t };
                return;
            }
        }
        outPt = ring.back();
    };

    out.closed = false;
    Pt p;
    pointAt(start, p);
    out.pts.push_back(p);
    for (size_t i = 1; i + 1 < ring.size(); ++i) {
        if (cum[i] > start + 1e-6f && cum[i] < end - 1e-6f)
            out.pts.push_back(ring[i]);
    }
    pointAt(end, p);
    if (out.pts.empty() ||
        std::hypot(p.x - out.pts.back().x, p.y - out.pts.back().y) > 1e-6f)
        out.pts.push_back(p);
}

// Returns true when the caller should fall back to a solid stroke.
inline bool dashSubpath(const Subpath& sp, const std::vector<float>& rawPattern,
                        float dashOffset, std::vector<Subpath>& out) {
    std::vector<Pt> pts;
    bool closed = false;
    if (!cleanPolyline(sp, pts, closed)) return false;
    std::vector<float> pattern = rawPattern;
    if (pattern.empty()) return true;
    if (pattern.size() % 2 == 1) {
        size_t n = pattern.size();
        for (size_t i = 0; i < n; ++i) pattern.push_back(pattern[i]);
    }
    // Drop zero-length entries (they cannot contribute geometry).
    std::vector<float> compact;
    for (float v : pattern)
        if (v > 1e-7f) compact.push_back(v);
    if (compact.empty()) return true;
    pattern = std::move(compact);
    if (pattern.size() % 2 == 1) pattern.push_back(0.0f);
    float period = 0.0f;
    for (float v : pattern) period += v;
    if (!(period > 1e-7f)) return true;

    std::vector<Pt> ring = pts;
    std::vector<float> cum;
    cum.reserve(ring.size());
    float total = 0.0f;
    cum.push_back(0.0f);
    for (size_t i = 0; i + 1 < ring.size(); ++i) {
        total += std::hypot(ring[i + 1].x - ring[i].x, ring[i + 1].y - ring[i].y);
        cum.push_back(total);
    }
    if (closed) {
        float closeLen = std::hypot(ring.front().x - ring.back().x,
                                    ring.front().y - ring.back().y);
        if (closeLen > 1e-6f) {
            total += closeLen;
            ring.push_back(ring.front());
            cum.push_back(total);
        }
    }
    if (!(total > 1e-6f)) return false;

    // Pattern position at distance 0 is `dashOffset` (mod period).
    float phase = std::fmod(dashOffset, period);
    if (phase < 0.0f) phase += period;
    // Locate the entry containing phase.
    size_t idx = 0;
    float phaseIn = phase;
    for (size_t guard = 0; guard < pattern.size() * 2 + 2; ++guard) {
        float len = pattern[idx];
        if (phaseIn < len - 1e-9f) break;
        phaseIn -= len;
        idx = (idx + 1) % pattern.size();
        if (phaseIn <= 0.0f) { phaseIn = 0.0f; break; }
    }
    bool isDash = (idx % 2) == 0;

    std::vector<DashInterval> intervals;
    float pos = 0.0f;
    size_t guard = 0;
    size_t guardMax = pattern.size() * 4 + 1000000;
    while (pos < total - 1e-7f && guard++ < guardMax) {
        float len = pattern[idx];
        float remainInEntry = len - phaseIn;
        if (remainInEntry < 0.0f) remainInEntry = 0.0f;
        float step = std::min(remainInEntry, total - pos);
        if (step > 1e-7f) {
            if (isDash) {
                if (!intervals.empty() && std::fabs(intervals.back().end - pos) < 1e-6f)
                    intervals.back().end = pos + step;
                else
                    intervals.push_back({ pos, pos + step });
            }
            pos += step;
            phaseIn += step;
        }
        if (phaseIn >= len - 1e-9f && len > 0.0f) {
            idx = (idx + 1) % pattern.size();
            phaseIn = 0.0f;
            isDash = (idx % 2) == 0;
        } else if (remainInEntry <= 1e-9f) {
            // Zero-length entry: advance to avoid spinning.
            idx = (idx + 1) % pattern.size();
            phaseIn = 0.0f;
            isDash = (idx % 2) == 0;
        }
    }
    if (intervals.empty()) return false;

    // Closed paths: a dash spanning the seam becomes one continuous piece.
    bool seamMerge = closed && intervals.size() >= 2 &&
                     intervals.front().start <= 1e-5f &&
                     intervals.back().end >= total - 1e-5f;
    std::vector<Subpath> pieces;
    pieces.reserve(intervals.size());
    for (const DashInterval& iv : intervals) {
        Subpath p;
        slicePolyline(ring, cum, iv.start, iv.end, p);
        if (p.pts.size() >= 2) pieces.push_back(std::move(p));
    }
    if (closed && pieces.size() == 1 && intervals.size() == 1 &&
        intervals.front().start <= 1e-5f && intervals.front().end >= total - 1e-5f) {
        Subpath p;
        p.pts = pts;
        p.closed = true;
        out.push_back(std::move(p));
        return false;
    }
    if (seamMerge && pieces.size() >= 2) {
        Subpath last = std::move(pieces.back());
        pieces.pop_back();
        Subpath first = std::move(pieces.front());
        pieces.erase(pieces.begin());
        Subpath merged;
        merged.closed = false;
        merged.pts = std::move(last.pts);
        for (size_t i = 1; i < first.pts.size(); ++i) {
            const Pt& p = first.pts[i];
            if (std::hypot(p.x - merged.pts.back().x, p.y - merged.pts.back().y) > 1e-6f)
                merged.pts.push_back(p);
        }
        pieces.push_back(std::move(merged));
    }
    for (Subpath& p : pieces) out.push_back(std::move(p));
    return false;
}

inline void buildStrokePolys(const std::vector<Subpath>& paths, float strokeWidth,
                             SvgLineCap cap, SvgLineJoin join, float miterLimit,
                             const std::vector<float>& dashArray, float dashOffset,
                             std::vector<std::vector<Pt>>& polys) {
    if (!(strokeWidth > 0.0f)) return;
    float halfW = strokeWidth * 0.5f;
    bool dashed = !dashArray.empty();
    for (const Subpath& sp : paths) {
        if (sp.pts.size() < 2) continue;
        if (dashed) {
            std::vector<Subpath> pieces;
            bool fallbackSolid = dashSubpath(sp, dashArray, dashOffset, pieces);
            if (fallbackSolid) {
                std::vector<Pt> pts;
                bool closed = false;
                if (cleanPolyline(sp, pts, closed))
                    strokeSolidPolyline(pts, closed, halfW, cap, join, miterLimit, polys);
            } else {
                for (const Subpath& piece : pieces) {
                    std::vector<Pt> pts;
                    bool closed = false;
                    if (!cleanPolyline(piece, pts, closed)) continue;
                    strokeSolidPolyline(pts, closed || piece.closed, halfW, cap, join,
                                        miterLimit, polys);
                }
            }
        } else {
            std::vector<Pt> pts;
            bool closed = false;
            if (!cleanPolyline(sp, pts, closed)) continue;
            strokeSolidPolyline(pts, closed, halfW, cap, join, miterLimit, polys);
        }
    }
}
#endif

struct Edge {
    float x0, y0, x1, y1;
    int dir;
};

// Rasterize a set of implicitly-closed polygons into a per-pixel coverage
// mask (0..1) with 8 vertical sub-scanlines + analytic horizontal spans.
inline std::vector<float> coveragePolys(int w, int h,
                                        const std::vector<std::vector<Pt>>& polys,
                                        bool evenOdd) {
    std::vector<float> cov;
    if (w <= 0 || h <= 0) return cov;
    cov.assign((size_t)w * (size_t)h, 0.0f);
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
    if (edges.empty()) return cov;
    int rowStart = std::max(0, (int)std::floor(minY));
    int rowEnd = std::min(h - 1, (int)std::ceil(maxY));
    if (rowStart > rowEnd) return cov;

    constexpr int kSub = 8;
    struct Crossing {
        float x;
        int dir;
    };
    std::vector<Crossing> crossings;
    std::vector<float> row((size_t)w);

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
        std::fill(row.begin(), row.end(), 0.0f);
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
                        addSpan(startX, c.x, row);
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
                    else if (was && !now) addSpan(startX, c.x, row);
                }
            }
        }
        size_t base = (size_t)py * (size_t)w;
        for (int px = 0; px < w; ++px)
            cov[base + px] = std::min(1.0f, row[px]);
    }
    return cov;
}

// Kept for callers/tests that want a direct solid fill helper.
inline void fillPolys(int w, int h, const std::vector<std::vector<Pt>>& polys,
                      bool evenOdd, float cr, float cg, float cb, float ca,
                      std::vector<float>& dst) {
    if (w <= 0 || h <= 0 || ca <= 0.0f) return;
    std::vector<float> cov = coveragePolys(w, h, polys, evenOdd);
    for (size_t i = 0; i < cov.size(); ++i) {
        float c = cov[i];
        if (c <= 0.0f) continue;
        float a = ca * c;
        size_t idx = i * 4;
        float inv = 1.0f - a;
        dst[idx + 0] = cr * a + dst[idx + 0] * inv;
        dst[idx + 1] = cg * a + dst[idx + 1] * inv;
        dst[idx + 2] = cb * a + dst[idx + 2] * inv;
        dst[idx + 3] = a + dst[idx + 3] * inv;
    }
}

inline void compositeSolid(int w, int h, const std::vector<float>& cov,
                           float cr, float cg, float cb, float ca,
                           std::vector<float>& dst) {
    if (w <= 0 || h <= 0 || ca <= 0.0f) return;
    size_t n = (size_t)w * (size_t)h;
    for (size_t i = 0; i < n; ++i) {
        float c = i < cov.size() ? cov[i] : 0.0f;
        if (c <= 0.0f) continue;
        float a = ca * c;
        if (a > 1.0f) a = 1.0f;
        size_t idx = i * 4;
        float inv = 1.0f - a;
        dst[idx + 0] = cr * a + dst[idx + 0] * inv;
        dst[idx + 1] = cg * a + dst[idx + 1] * inv;
        dst[idx + 2] = cb * a + dst[idx + 2] * inv;
        dst[idx + 3] = a + dst[idx + 3] * inv;
    }
}

#ifdef MORPH_FEATURE_SVG_GRADIENT
struct ResolvedStop {
    float offset;
    float r, g, b, a;
};

inline void resolveGradientStops(const SvgGradient& g, const float* currentColor,
                                 std::vector<ResolvedStop>& stops) {
    stops.clear();
    stops.reserve(g.stops.size());
    for (const SvgGradientStop& s : g.stops) {
        float r = 0.0f, gg = 0.0f, b = 0.0f, a = 1.0f;
        if (s.color.kind == SvgPaint::Color) {
            r = s.color.r; gg = s.color.g; b = s.color.b; a = s.color.a;
        } else if (s.color.kind == SvgPaint::CurrentColor) {
            r = currentColor[0]; gg = currentColor[1];
            b = currentColor[2]; a = currentColor[3];
        }
        stops.push_back({ s.offset, r, gg, b, a * s.opacity });
    }
    std::sort(stops.begin(), stops.end(),
              [](const ResolvedStop& a, const ResolvedStop& b) { return a.offset < b.offset; });
}

inline float spreadParam(float t, SvgGradient::Spread spread) {
    if (!std::isfinite(t)) return 1.0f;
    switch (spread) {
        case SvgGradient::Repeat:
            t = t - std::floor(t);
            if (t < 0.0f) t += 1.0f;
            return t;
        case SvgGradient::Reflect: {
            float m = std::fmod(t, 2.0f);
            if (m < 0.0f) m += 2.0f;
            return m <= 1.0f ? m : 2.0f - m;
        }
        case SvgGradient::Pad:
        default:
            if (t < 0.0f) return 0.0f;
            if (t > 1.0f) return 1.0f;
            return t;
    }
}

inline void sampleStops(const std::vector<ResolvedStop>& stops, float t,
                        float& r, float& g, float& b, float& a) {
    if (stops.empty()) {
        r = g = b = 0.0f;
        a = 0.0f;
        return;
    }
    if (t <= stops.front().offset) {
        r = stops.front().r; g = stops.front().g;
        b = stops.front().b; a = stops.front().a;
        return;
    }
    if (t >= stops.back().offset) {
        r = stops.back().r; g = stops.back().g;
        b = stops.back().b; a = stops.back().a;
        return;
    }
    for (size_t i = 0; i + 1 < stops.size(); ++i) {
        const ResolvedStop& s0 = stops[i];
        const ResolvedStop& s1 = stops[i + 1];
        if (t >= s0.offset && t <= s1.offset) {
            float span = s1.offset - s0.offset;
            float u = span > 1e-9f ? (t - s0.offset) / span : 0.0f;
            r = s0.r + (s1.r - s0.r) * u;
            g = s0.g + (s1.g - s0.g) * u;
            b = s0.b + (s1.b - s0.b) * u;
            a = s0.a + (s1.a - s0.a) * u;
            return;
        }
    }
    r = stops.back().r; g = stops.back().g;
    b = stops.back().b; a = stops.back().a;
}

#endif // MORPH_FEATURE_SVG_GRADIENT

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

inline bool invertMatrix(const float m[6], float out[6]) {
    float a = m[0], b = m[1], c = m[2], d = m[3], e = m[4], f = m[5];
    float det = a * d - b * c;
    if (std::fabs(det) < 1e-12f) return false;
    float inv = 1.0f / det;
    out[0] = d * inv;
    out[1] = -b * inv;
    out[2] = -c * inv;
    out[3] = a * inv;
    out[4] = (c * f - d * e) * inv;
    out[5] = (b * e - a * f) * inv;
    return true;
}

#ifdef MORPH_FEATURE_SVG_IMAGE
struct SvgDecodedImage {
    int w = 0;
    int h = 0;
    // Premultiplied RGBA in 0..1.
    std::vector<float> rgba;
    bool attempted = false;
};

inline int svgBase64Value(char c) {
    if (c >= 'A' && c <= 'Z') return c - 'A';
    if (c >= 'a' && c <= 'z') return c - 'a' + 26;
    if (c >= '0' && c <= '9') return c - '0' + 52;
    if (c == '+') return 62;
    if (c == '/') return 63;
    return -1;
}

inline bool svgDecodeBase64(const std::string& in, std::vector<unsigned char>& out) {
    out.clear();
    int vals[4] = {0, 0, 0, 0};
    int n = 0;
    int pad = 0;
    for (char c : in) {
        if (c == ' ' || c == '\n' || c == '\r' || c == '\t') continue;
        if (c == '=') {
            vals[n++] = 0;
            ++pad;
        } else {
            int v = svgBase64Value(c);
            if (v < 0) return false;
            vals[n++] = v;
        }
        if (n == 4) {
            out.push_back((unsigned char)((vals[0] << 2) | (vals[1] >> 4)));
            if (pad < 2)
                out.push_back((unsigned char)(((vals[1] & 15) << 4) | (vals[2] >> 2)));
            if (pad < 1)
                out.push_back((unsigned char)(((vals[2] & 3) << 6) | vals[3]));
            n = 0;
            pad = 0;
        }
    }
    return !out.empty();
}

inline SvgDecodedImage decodeSvgImage(const std::string& rawHref) {
    SvgDecodedImage dec;
    size_t a = rawHref.find_first_not_of(" \t\r\n");
    size_t b = rawHref.find_last_not_of(" \t\r\n");
    if (a == std::string::npos || b == std::string::npos) return dec;
    std::string href = rawHref.substr(a, b - a + 1);
    std::string lower = href;
    for (char& c : lower) {
        if (c >= 'A' && c <= 'Z') c = (char)(c - 'A' + 'a');
    }
    unsigned char* data = nullptr;
    int w = 0, h = 0, n = 0;
    if (lower.rfind("data:", 0) == 0) {
        size_t comma = href.find(',');
        if (comma == std::string::npos) return dec;
        std::string meta = lower.substr(0, comma);
        if (meta.find(";base64") == std::string::npos) return dec;
        std::vector<unsigned char> bytes;
        if (!svgDecodeBase64(href.substr(comma + 1), bytes)) return dec;
        data = stbi_load_from_memory(bytes.data(), (int)bytes.size(), &w, &h, &n, 4);
    } else {
        std::string path = href.substr(0, href.find_first_of("?#"));
        if (path.rfind("file://", 0) == 0) path = path.substr(7);
        if (path.empty()) return dec;
        data = stbi_load(path.c_str(), &w, &h, &n, 4);
    }
    if (!data || w <= 0 || h <= 0) {
        if (data) stbi_image_free(data);
        return dec;
    }
    dec.w = w;
    dec.h = h;
    dec.rgba.resize((size_t)w * (size_t)h * 4);
    for (size_t i = 0; i < (size_t)w * (size_t)h; ++i) {
        float r = (float)data[i * 4 + 0] / 255.0f;
        float g = (float)data[i * 4 + 1] / 255.0f;
        float bl = (float)data[i * 4 + 2] / 255.0f;
        float al = (float)data[i * 4 + 3] / 255.0f;
        dec.rgba[i * 4 + 0] = r * al;
        dec.rgba[i * 4 + 1] = g * al;
        dec.rgba[i * 4 + 2] = bl * al;
        dec.rgba[i * 4 + 3] = al;
    }
    stbi_image_free(data);
    return dec;
}

inline void compositeImage(int w, int h, const std::vector<float>& cov,
                           const SvgImage& img, const SvgDecodedImage& dec,
                           const ViewTransform& vt, float paintOpacity,
                           std::vector<float>& dst) {
    if (dec.w <= 0 || dec.h <= 0) return;
    const float* m = img.matrix;
    float F[6] = {
        vt.sx * m[0], vt.sy * m[1], vt.sx * m[2],
        vt.sy * m[3], vt.sx * m[4] + vt.tx, vt.sy * m[5] + vt.ty,
    };
    float inv[6];
    if (!invertMatrix(F, inv)) return;
    int align = img.preserveAlign;
    bool alignNone = align <= 0;
    float scale = 1.0f, offX = 0.0f, offY = 0.0f;
    if (!alignNone && img.width > 0.0f && img.height > 0.0f) {
        float sx = img.width / (float)dec.w;
        float sy = img.height / (float)dec.h;
        scale = img.preserveSlice ? std::max(sx, sy) : std::min(sx, sy);
        float dw = (float)dec.w * scale;
        float dh = (float)dec.h * scale;
        int idx = align - 1;
        if (idx < 0) idx = 0;
        if (idx > 8) idx = 8;
        static const float kFactors[3] = { 0.0f, 0.5f, 1.0f };
        offX = (img.width - dw) * kFactors[idx % 3];
        offY = (img.height - dh) * kFactors[idx / 3];
    }
    size_t n = (size_t)w * (size_t)h;
    auto sample = [&](int sx, int sy, int ch) -> float {
        if (sx < 0) sx = 0;
        else if (sx >= dec.w) sx = dec.w - 1;
        if (sy < 0) sy = 0;
        else if (sy >= dec.h) sy = dec.h - 1;
        return dec.rgba[((size_t)sy * (size_t)dec.w + (size_t)sx) * 4 + ch];
    };
    for (size_t i = 0; i < n; ++i) {
        float c = i < cov.size() ? cov[i] : 0.0f;
        if (c <= 0.0f) continue;
        int px = (int)(i % (size_t)w);
        int py = (int)(i / (size_t)w);
        float dx = (float)px + 0.5f, dy = (float)py + 0.5f;
        float u = inv[0] * dx + inv[2] * dy + inv[4];
        float v = inv[1] * dx + inv[3] * dy + inv[5];
        float ix, iy;
        if (alignNone) {
            ix = u * (float)dec.w;
            iy = v * (float)dec.h;
        } else {
            if (!(scale > 1e-9f)) continue;
            ix = (u * img.width - offX) / scale;
            iy = (v * img.height - offY) / scale;
        }
        if (ix < 0.0f || iy < 0.0f || ix >= (float)dec.w || iy >= (float)dec.h) continue;
        float fx = ix - 0.5f, fy = iy - 0.5f;
        int x0 = (int)std::floor(fx);
        int y0 = (int)std::floor(fy);
        float tx = fx - (float)x0;
        float ty = fy - (float)y0;
        float w00 = (1.0f - tx) * (1.0f - ty);
        float w10 = tx * (1.0f - ty);
        float w01 = (1.0f - tx) * ty;
        float w11 = tx * ty;
        float pr = sample(x0, y0, 0) * w00 + sample(x0 + 1, y0, 0) * w10 +
                   sample(x0, y0 + 1, 0) * w01 + sample(x0 + 1, y0 + 1, 0) * w11;
        float pg = sample(x0, y0, 1) * w00 + sample(x0 + 1, y0, 1) * w10 +
                   sample(x0, y0 + 1, 1) * w01 + sample(x0 + 1, y0 + 1, 1) * w11;
        float pb = sample(x0, y0, 2) * w00 + sample(x0 + 1, y0, 2) * w10 +
                   sample(x0, y0 + 1, 2) * w01 + sample(x0 + 1, y0 + 1, 2) * w11;
        float pa = sample(x0, y0, 3) * w00 + sample(x0 + 1, y0, 3) * w10 +
                   sample(x0, y0 + 1, 3) * w01 + sample(x0 + 1, y0 + 1, 3) * w11;
        float k = c * paintOpacity;
        float sa = pa * k;
        if (sa <= 0.0f) continue;
        if (sa > 1.0f) sa = 1.0f;
        size_t idx = i * 4;
        float invA = 1.0f - sa;
        dst[idx + 0] = pr * k + dst[idx + 0] * invA;
        dst[idx + 1] = pg * k + dst[idx + 1] * invA;
        dst[idx + 2] = pb * k + dst[idx + 2] * invA;
        dst[idx + 3] = sa + dst[idx + 3] * invA;
    }
}
#endif // MORPH_FEATURE_SVG_IMAGE

#ifdef MORPH_FEATURE_SVG_GRADIENT
inline void compositeGradient(int w, int h, const std::vector<float>& cov,
                              const SvgGradient& g, const ViewTransform& vt,
                              const float* currentColor, float paintOpacity,
                              std::vector<float>& dst) {
    if (w <= 0 || h <= 0 || g.stops.empty()) return;
    float inv[6];
    if (!invertMatrix(g.matrix, inv)) return;
    std::vector<ResolvedStop> stops;
    resolveGradientStops(g, currentColor, stops);
    if (stops.empty()) return;
    const float vtx = vt.sx, vty = vt.sy, vttx = vt.tx, vtty = vt.ty;
    if (std::fabs(vtx) < 1e-9f || std::fabs(vty) < 1e-9f) return;
    const float length2 = (g.x2 - g.x1) * (g.x2 - g.x1) + (g.y2 - g.y1) * (g.y2 - g.y1);
    size_t n = (size_t)w * (size_t)h;
    for (size_t i = 0; i < n; ++i) {
        float c = i < cov.size() ? cov[i] : 0.0f;
        if (c <= 0.0f) continue;
        int px = (int)(i % (size_t)w);
        int py = (int)(i / (size_t)w);
        float dx = (float)px + 0.5f, dy = (float)py + 0.5f;
        float ux = (dx - vttx) / vtx;
        float uy = (dy - vtty) / vty;
        float gx = inv[0] * ux + inv[2] * uy + inv[4];
        float gy = inv[1] * ux + inv[3] * uy + inv[5];
        float t;
        if (g.kind == SvgGradient::Linear) {
            if (length2 < 1e-12f) {
                t = 1.0f;
            } else {
                t = ((gx - g.x1) * (g.x2 - g.x1) + (gy - g.y1) * (g.y2 - g.y1)) / length2;
            }
        } else {
            if (!(g.r > 0.0f)) {
                t = 1.0f;
            } else {
                float ddx = gx - g.fx, ddy = gy - g.fy;
                float dist2 = ddx * ddx + ddy * ddy;
                if (dist2 < 1e-12f) {
                    t = 0.0f;
                } else {
                    float ox = g.fx - g.cx, oy = g.fy - g.cy;
                    float A = dist2;
                    float B = 2.0f * (ox * ddx + oy * ddy);
                    float C = ox * ox + oy * oy - g.r * g.r;
                    float disc = B * B - 4.0f * A * C;
                    if (disc < 0.0f) {
                        t = 1.0f;
                    } else {
                        float sq = std::sqrt(disc);
                        float s1 = (-B + sq) / (2.0f * A);
                        float s2 = (-B - sq) / (2.0f * A);
                        float s = s1 > 0.0f ? s1 : (s2 > 0.0f ? s2 : 0.0f);
                        if (s <= 1e-6f) {
                            t = 1.0f;
                        } else {
                            float dist = std::sqrt(dist2);
                            float outer = s * dist;
                            float inner = g.fr;
                            if (outer > inner + 1e-6f)
                                t = (dist - inner) / (outer - inner);
                            else
                                t = 1.0f;
                        }
                    }
                }
            }
        }
        t = spreadParam(t, g.spread);
        float r, gg, b, a;
        sampleStops(stops, t, r, gg, b, a);
        a *= paintOpacity * c;
        if (a <= 0.0f) continue;
        if (a > 1.0f) a = 1.0f;
        size_t idx = i * 4;
        float invA = 1.0f - a;
        dst[idx + 0] = r * a + dst[idx + 0] * invA;
        dst[idx + 1] = gg * a + dst[idx + 1] * invA;
        dst[idx + 2] = b * a + dst[idx + 2] * invA;
        dst[idx + 3] = a + dst[idx + 3] * invA;
    }
}

#endif // MORPH_FEATURE_SVG_GRADIENT

inline bool resolvePaintColor(const SvgPaint& p, const float* currentColor,
                              float& r, float& g, float& b, float& a) {
    if (p.kind == SvgPaint::Color) {
        r = p.r; g = p.g; b = p.b; a = p.a;
        return true;
    }
    if (p.kind == SvgPaint::CurrentColor) {
        r = currentColor[0]; g = currentColor[1];
        b = currentColor[2]; a = currentColor[3];
        return true;
    }
    return false;
}

inline void applyMaskToCoverage(std::vector<float>& cov, const std::vector<float>& mask) {
    if (mask.empty()) return;
    size_t n = std::min(cov.size(), mask.size());
    for (size_t i = 0; i < n; ++i) cov[i] *= mask[i];
}

inline std::vector<float> buildClipMask(
    int w, int h, const std::vector<uint32_t>& clipIndices,
    const std::vector<std::vector<SvgClipShape>>& clips,
    const ViewTransform& vt, float tol) {
    std::vector<float> total;
#ifndef MORPH_FEATURE_SVG_CLIP
    (void)w; (void)h; (void)clipIndices; (void)clips; (void)vt; (void)tol;
    return total;
#else
    if (clipIndices.empty()) return total;
    size_t count = (size_t)w * (size_t)h;
    total.assign(count, 1.0f);
    for (uint32_t ci : clipIndices) {
        std::vector<float> unionCov(count, 0.0f);
        if (ci < clips.size()) {
            for (const SvgClipShape& cs : clips[ci]) {
                std::vector<Subpath> subs;
                flattenPath(cs.path, tol, subs);
                if (subs.empty()) continue;
                std::vector<std::vector<Pt>> polys;
                polys.reserve(subs.size());
                for (const Subpath& sp : subs) {
                    std::vector<Pt> dev;
                    dev.reserve(sp.pts.size());
                    for (const Pt& p : sp.pts) dev.push_back(vt.apply(p));
                    polys.push_back(std::move(dev));
                }
                std::vector<float> cov = coveragePolys(w, h, polys, cs.evenOdd);
                for (size_t i = 0; i < count; ++i)
                    if (cov[i] > unionCov[i]) unionCov[i] = cov[i];
            }
        }
        for (size_t i = 0; i < count; ++i) total[i] *= unionCov[i];
    }
    return total;
#endif
}

struct SvgPatternTile {
    int w = 0;
    int h = 0;
    std::vector<float> rgba; // premultiplied RGBA
};

class SvgRenderer {
public:
    int w;
    int h;
    ViewTransform vt;
    float tol;
    const std::vector<SvgGradient>& gradients;
    const std::vector<std::vector<SvgClipShape>>& clips;
    const std::vector<SvgMask>& masks;
    const std::vector<SvgPattern>& patterns;
    const std::vector<SvgImage>& images;
    const float* currentColor;

    std::vector<std::vector<float>> maskCov;
    std::vector<uint8_t> maskState;
#ifdef MORPH_FEATURE_SVG_PATTERN
    std::vector<SvgPatternTile> patternTiles;
    std::vector<uint8_t> patternState;
#endif
#ifdef MORPH_FEATURE_SVG_IMAGE
    std::vector<SvgDecodedImage> imageCache;
#endif

    SvgRenderer(int width, int height, const ViewTransform& transform, float tolerance,
                const std::vector<SvgGradient>& grads,
                const std::vector<std::vector<SvgClipShape>>& clipList,
                const std::vector<SvgMask>& maskList,
                const std::vector<SvgPattern>& patternList,
                const std::vector<SvgImage>& imageList,
                const float* color)
        : w(width), h(height), vt(transform), tol(tolerance), gradients(grads),
          clips(clipList), masks(maskList), patterns(patternList), images(imageList),
          currentColor(color), maskCov(maskList.size()),
          maskState(maskList.size(), 0) {
#ifndef MORPH_FEATURE_SVG_MASK
        (void)masks;
#endif
#ifndef MORPH_FEATURE_SVG_PATTERN
        (void)patterns;
#else
        patternTiles.resize(patternList.size());
        patternState.assign(patternList.size(), 0);
#endif
#ifndef MORPH_FEATURE_SVG_IMAGE
        (void)images;
#else
        imageCache.resize(imageList.size());
#endif
    }

    const std::vector<float>& getMaskCoverage(uint32_t mi, int depth);
    SvgPatternTile& getPatternTile(uint32_t pi, int depth);
#ifdef MORPH_FEATURE_SVG_IMAGE
    const SvgDecodedImage& getImage(uint32_t ii);
#endif
    void compositePattern(const std::vector<float>& cov, uint32_t index,
                          float paintOpacity, std::vector<float>& dst, int depth);
    void paintShapeInto(const SvgShape& s, std::vector<float>& target, int depth);
    void renderShapes(const std::vector<SvgShape>& list, std::vector<float>& target,
                      int depth);
    std::vector<uint8_t> renderToBytes(const std::vector<SvgShape>& shapes);
};

inline const std::vector<float>& SvgRenderer::getMaskCoverage(uint32_t mi, int depth) {
    static const std::vector<float> kEmptyCoverage;
#ifdef MORPH_FEATURE_SVG_MASK
    if (mi >= masks.size() || depth > 16) return kEmptyCoverage;
    if (maskState[mi] == 2) return maskCov[mi];
    if (maskState[mi] == 1) return kEmptyCoverage;
    maskState[mi] = 1;
    const SvgMask& m = masks[mi];
    size_t count = (size_t)w * (size_t)h;
    std::vector<float> layer(count * 4, 0.0f);
    renderShapes(m.shapes, layer, depth + 1);
    if (m.region.empty()) {
        maskCov[mi].assign(count, 0.0f);
        maskState[mi] = 2;
        return maskCov[mi];
    }
    std::vector<Subpath> rsubs;
    flattenPath(m.region, tol, rsubs);
    std::vector<std::vector<Pt>> rpolys;
    rpolys.reserve(rsubs.size());
    for (const Subpath& sp : rsubs) {
        std::vector<Pt> dev;
        dev.reserve(sp.pts.size());
        for (const Pt& p : sp.pts) dev.push_back(vt.apply(p));
        rpolys.push_back(std::move(dev));
    }
    std::vector<float> region = rpolys.empty()
        ? std::vector<float>(count, 0.0f)
        : coveragePolys(w, h, rpolys, false);
    std::vector<float> out(count, 0.0f);
    for (size_t i = 0; i < count; ++i) {
        float cov = 0.0f;
        float a = layer[i * 4 + 3];
        if (a > 0.0f) {
            if (m.luminance) {
                float invA = 1.0f / a;
                float r = layer[i * 4 + 0] * invA;
                float g = layer[i * 4 + 1] * invA;
                float b = layer[i * 4 + 2] * invA;
                r = r < 0.0f ? 0.0f : (r > 1.0f ? 1.0f : r);
                g = g < 0.0f ? 0.0f : (g > 1.0f ? 1.0f : g);
                b = b < 0.0f ? 0.0f : (b > 1.0f ? 1.0f : b);
                float lum = 0.2126f * r + 0.7152f * g + 0.0722f * b;
                cov = lum * a;
            } else {
                cov = a;
            }
            if (cov > 1.0f) cov = 1.0f;
            cov *= region[i];
        }
        out[i] = cov;
    }
    maskCov[mi] = std::move(out);
    maskState[mi] = 2;
    return maskCov[mi];
#else
    (void)mi;
    (void)depth;
    return kEmptyCoverage;
#endif
}

#ifdef MORPH_FEATURE_SVG_IMAGE
inline const SvgDecodedImage& SvgRenderer::getImage(uint32_t ii) {
    static const SvgDecodedImage kEmpty;
    if (ii >= images.size() || ii >= imageCache.size()) return kEmpty;
    SvgDecodedImage& dec = imageCache[ii];
    if (!dec.attempted) {
        dec = decodeSvgImage(images[ii].href);
        dec.attempted = true;
    }
    return dec;
}
#endif

inline SvgPatternTile& SvgRenderer::getPatternTile(uint32_t pi, int depth) {
    static SvgPatternTile kEmptyTile;
#ifdef MORPH_FEATURE_SVG_PATTERN
    if (pi >= patterns.size() || depth > 8) return kEmptyTile;
    if (patternState[pi] == 2) return patternTiles[pi];
    if (patternState[pi] == 1) return kEmptyTile;
    const SvgPattern& p = patterns[pi];
    if (!(p.width > 1e-6f) || !(p.height > 1e-6f) || p.shapes.empty()) {
        patternState[pi] = 2;
        return patternTiles[pi];
    }
    patternState[pi] = 1;
    const float* pm = p.matrix;
    float fa = vt.sx * pm[0];
    float fb = vt.sy * pm[1];
    float fc = vt.sx * pm[2];
    float fd = vt.sy * pm[3];
    float sxLen = std::sqrt(fa * fa + fb * fb);
    float syLen = std::sqrt(fc * fc + fd * fd);
    if (!(sxLen > 1e-6f) || !(syLen > 1e-6f)) {
        patternState[pi] = 2;
        return patternTiles[pi];
    }
    int tw = (int)std::ceil(p.width * sxLen);
    int th = (int)std::ceil(p.height * syLen);
    if (tw < 1) tw = 1;
    if (th < 1) th = 1;
    const int kMaxTile = 4096;
    if (tw > kMaxTile) tw = kMaxTile;
    if (th > kMaxTile) th = kMaxTile;

    ViewTransform tileVt;
    tileVt.sx = (float)tw / p.width;
    tileVt.sy = (float)th / p.height;
    tileVt.tx = 0.0f;
    tileVt.ty = 0.0f;
    float maxScale = std::max(std::fabs(tileVt.sx), std::fabs(tileVt.sy));
    if (!(maxScale > 1e-6f)) maxScale = 1.0f;
    float subTol = 0.2f / maxScale;
    if (subTol < 1e-4f) subTol = 1e-4f;

    SvgRenderer sub(tw, th, tileVt, subTol, gradients, clips, masks, patterns, images,
                    currentColor);
    std::vector<float> rgba((size_t)tw * (size_t)th * 4, 0.0f);
    sub.renderShapes(p.shapes, rgba, depth + 1);
    patternTiles[pi].w = tw;
    patternTiles[pi].h = th;
    patternTiles[pi].rgba = std::move(rgba);
    patternState[pi] = 2;
    return patternTiles[pi];
#else
    (void)pi;
    (void)depth;
    return kEmptyTile;
#endif
}

inline void SvgRenderer::compositePattern(const std::vector<float>& cov, uint32_t index,
                                          float paintOpacity, std::vector<float>& dst,
                                          int depth) {
#ifdef MORPH_FEATURE_SVG_PATTERN
    if (index >= patterns.size()) return;
    const SvgPattern& p = patterns[index];
    if (!(p.width > 1e-6f) || !(p.height > 1e-6f)) return;
    const SvgPatternTile& tile = getPatternTile(index, depth);
    if (tile.w <= 0 || tile.h <= 0) return;
    const float* pm = p.matrix;
    float F[6] = {
        vt.sx * pm[0], vt.sy * pm[1], vt.sx * pm[2],
        vt.sy * pm[3], vt.sx * pm[4] + vt.tx, vt.sy * pm[5] + vt.ty,
    };
    float inv[6];
    if (!invertMatrix(F, inv)) return;
    size_t n = (size_t)w * (size_t)h;
    auto wrapIdx = [](int x, int m) {
        x %= m;
        if (x < 0) x += m;
        return x;
    };
    for (size_t i = 0; i < n; ++i) {
        float c = i < cov.size() ? cov[i] : 0.0f;
        if (c <= 0.0f) continue;
        int px = (int)(i % (size_t)w);
        int py = (int)(i / (size_t)w);
        float dx = (float)px + 0.5f, dy = (float)py + 0.5f;
        float lx = inv[0] * dx + inv[2] * dy + inv[4];
        float ly = inv[1] * dx + inv[3] * dy + inv[5];
        float fx = std::fmod(lx, p.width);
        if (fx < 0.0f) fx += p.width;
        float fy = std::fmod(ly, p.height);
        if (fy < 0.0f) fy += p.height;
        float u = (fx / p.width) * (float)tile.w - 0.5f;
        float v = (fy / p.height) * (float)tile.h - 0.5f;
        int x0 = (int)std::floor(u);
        int y0 = (int)std::floor(v);
        float fu = u - (float)x0;
        float fv = v - (float)y0;
        int x1 = wrapIdx(x0 + 1, tile.w);
        int y1 = wrapIdx(y0 + 1, tile.h);
        x0 = wrapIdx(x0, tile.w);
        y0 = wrapIdx(y0, tile.h);
        const float* p00 = &tile.rgba[((size_t)y0 * (size_t)tile.w + (size_t)x0) * 4];
        const float* p10 = &tile.rgba[((size_t)y0 * (size_t)tile.w + (size_t)x1) * 4];
        const float* p01 = &tile.rgba[((size_t)y1 * (size_t)tile.w + (size_t)x0) * 4];
        const float* p11 = &tile.rgba[((size_t)y1 * (size_t)tile.w + (size_t)x1) * 4];
        float w00 = (1.0f - fu) * (1.0f - fv);
        float w10 = fu * (1.0f - fv);
        float w01 = (1.0f - fu) * fv;
        float w11 = fu * fv;
        float pr = p00[0] * w00 + p10[0] * w10 + p01[0] * w01 + p11[0] * w11;
        float pg = p00[1] * w00 + p10[1] * w10 + p01[1] * w01 + p11[1] * w11;
        float pb = p00[2] * w00 + p10[2] * w10 + p01[2] * w01 + p11[2] * w11;
        float pa = p00[3] * w00 + p10[3] * w10 + p01[3] * w01 + p11[3] * w11;
        float k = c * paintOpacity;
        float sr = pr * k, sg = pg * k, sb = pb * k, sa = pa * k;
        if (sa <= 0.0f) continue;
        if (sa > 1.0f) sa = 1.0f;
        size_t idx = i * 4;
        float invA = 1.0f - sa;
        dst[idx + 0] = sr + dst[idx + 0] * invA;
        dst[idx + 1] = sg + dst[idx + 1] * invA;
        dst[idx + 2] = sb + dst[idx + 2] * invA;
        dst[idx + 3] = sa + dst[idx + 3] * invA;
    }
#else
    (void)cov; (void)index; (void)paintOpacity; (void)dst; (void)depth;
#endif
}

inline void SvgRenderer::paintShapeInto(const SvgShape& s, std::vector<float>& target,
                                        int depth) {
    if (s.fill.kind == SvgPaint::None && s.stroke.kind == SvgPaint::None) return;
    std::vector<SvgCmd> textPath;
    const std::vector<SvgCmd>* shapePath = &s.path;
    if (s.hasText) {
#ifdef MORPH_FEATURE_SVG_TEXT
        appendSvgTextPath(s.text, textPath);
        shapePath = &textPath;
#else
        return;
#endif
    }
    if (shapePath->empty()) return;
    std::vector<Subpath> subs;
    flattenPath(*shapePath, tol, subs);
    if (subs.empty()) return;
    std::vector<float> covMul = buildClipMask(w, h, s.clips, clips, vt, tol);
#ifdef MORPH_FEATURE_SVG_MASK
    if (!s.masks.empty()) {
        if (covMul.empty()) covMul.assign((size_t)w * (size_t)h, 1.0f);
        for (uint32_t mi : s.masks) {
            const std::vector<float>& mc = getMaskCoverage(mi, depth);
            if (mc.empty()) continue;
            size_t n = std::min(covMul.size(), mc.size());
            for (size_t i = 0; i < n; ++i) covMul[i] *= mc[i];
        }
    }
#endif

    std::vector<std::vector<Pt>> devicePolys;
    devicePolys.reserve(subs.size());
    for (const Subpath& sp : subs) {
        std::vector<Pt> dev;
        dev.reserve(sp.pts.size());
        for (const Pt& p : sp.pts) dev.push_back(vt.apply(p));
        devicePolys.push_back(std::move(dev));
    }

    if (s.fill.kind != SvgPaint::None) {
        bool handled = false;
#ifdef MORPH_FEATURE_SVG_GRADIENT
        if (s.fill.kind == SvgPaint::Gradient) {
            handled = true;
            if (s.fill.gradientIndex < gradients.size()) {
                std::vector<float> cov = coveragePolys(w, h, devicePolys, s.evenOdd);
                applyMaskToCoverage(cov, covMul);
                compositeGradient(w, h, cov, gradients[s.fill.gradientIndex], vt,
                                  currentColor, s.fillOpacity, target);
            }
        }
#endif
#ifdef MORPH_FEATURE_SVG_PATTERN
        if (!handled && s.fill.kind == SvgPaint::Pattern) {
            handled = true;
            if (s.fill.patternIndex < patterns.size()) {
                std::vector<float> cov = coveragePolys(w, h, devicePolys, s.evenOdd);
                applyMaskToCoverage(cov, covMul);
                compositePattern(cov, s.fill.patternIndex, s.fillOpacity, target, depth);
            }
        }
#endif
#ifdef MORPH_FEATURE_SVG_IMAGE
        if (!handled && s.fill.kind == SvgPaint::Image) {
            handled = true;
            if (s.fill.imageIndex < images.size()) {
                const SvgDecodedImage& dec = getImage(s.fill.imageIndex);
                if (dec.w > 0 && dec.h > 0) {
                    std::vector<float> cov = coveragePolys(w, h, devicePolys, s.evenOdd);
                    applyMaskToCoverage(cov, covMul);
                    compositeImage(w, h, cov, images[s.fill.imageIndex], dec, vt,
                                   s.fillOpacity, target);
                }
            }
        }
#endif
        if (!handled) {
            float r, g, b, a;
            if (resolvePaintColor(s.fill, currentColor, r, g, b, a)) {
                float alpha = a * s.fillOpacity;
                if (alpha > 0.0f) {
                    std::vector<float> cov = coveragePolys(w, h, devicePolys, s.evenOdd);
                    applyMaskToCoverage(cov, covMul);
                    compositeSolid(w, h, cov, r, g, b, alpha, target);
                }
            }
        }
    }
#ifdef MORPH_FEATURE_SVG_STROKE
    if (s.stroke.kind != SvgPaint::None && s.strokeWidth > 0.0f) {
        std::vector<std::vector<Pt>> outline;
        buildStrokePolys(subs, s.strokeWidth, s.strokeLineCap, s.strokeLineJoin,
                         s.strokeMiterLimit, s.strokeDashArray, s.strokeDashOffset,
                         outline);
        if (!outline.empty()) {
            std::vector<std::vector<Pt>> devPolys;
            devPolys.reserve(outline.size());
            for (const auto& poly : outline) {
                std::vector<Pt> dp;
                dp.reserve(poly.size());
                for (const Pt& p : poly) dp.push_back(vt.apply(p));
                devPolys.push_back(std::move(dp));
            }
            bool handled = false;
#ifdef MORPH_FEATURE_SVG_GRADIENT
            if (s.stroke.kind == SvgPaint::Gradient) {
                handled = true;
                if (s.stroke.gradientIndex < gradients.size()) {
                    std::vector<float> cov = coveragePolys(w, h, devPolys, false);
                    applyMaskToCoverage(cov, covMul);
                    compositeGradient(w, h, cov, gradients[s.stroke.gradientIndex], vt,
                                      currentColor, s.strokeOpacity, target);
                }
            }
#endif
#ifdef MORPH_FEATURE_SVG_PATTERN
            if (!handled && s.stroke.kind == SvgPaint::Pattern) {
                handled = true;
                if (s.stroke.patternIndex < patterns.size()) {
                    std::vector<float> cov = coveragePolys(w, h, devPolys, false);
                    applyMaskToCoverage(cov, covMul);
                    compositePattern(cov, s.stroke.patternIndex, s.strokeOpacity, target,
                                     depth);
                }
            }
#endif
            if (!handled) {
                float r, g, b, a;
                if (resolvePaintColor(s.stroke, currentColor, r, g, b, a)) {
                    float alpha = a * s.strokeOpacity;
                    if (alpha > 0.0f) {
                        std::vector<float> cov = coveragePolys(w, h, devPolys, false);
                        applyMaskToCoverage(cov, covMul);
                        compositeSolid(w, h, cov, r, g, b, alpha, target);
                    }
                }
            }
        }
    }
#endif
}

inline void SvgRenderer::renderShapes(const std::vector<SvgShape>& list,
                                      std::vector<float>& target, int depth) {
    for (const SvgShape& s : list) {
        if (s.opacity < 1.0f) {
            std::vector<float> layer((size_t)w * (size_t)h * 4, 0.0f);
            paintShapeInto(s, layer, depth);
            float op = std::max(0.0f, s.opacity);
            if (op > 1.0f) op = 1.0f;
            if (op <= 0.0f) continue;
            for (size_t i = 0; i < layer.size(); i += 4) {
                float sa = layer[i + 3] * op;
                if (sa <= 0.0f) continue;
                float inv = 1.0f - sa;
                target[i + 0] = layer[i + 0] * op + target[i + 0] * inv;
                target[i + 1] = layer[i + 1] * op + target[i + 1] * inv;
                target[i + 2] = layer[i + 2] * op + target[i + 2] * inv;
                target[i + 3] = sa + target[i + 3] * inv;
            }
        } else {
            paintShapeInto(s, target, depth);
        }
    }
}

inline std::vector<uint8_t> SvgRenderer::renderToBytes(const std::vector<SvgShape>& shapes) {
    std::vector<float> dst((size_t)w * (size_t)h * 4, 0.0f);
    renderShapes(shapes, dst, 0);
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

inline std::vector<uint8_t> rasterizeSvg(int w, int h, bool hasViewBox,
                                         const float* viewBox, int preserveAlign,
                                         bool preserveSlice,
                                         const std::vector<SvgShape>& shapes,
                                         const std::vector<SvgGradient>& gradients,
                                         const std::vector<std::vector<SvgClipShape>>& clips,
                                         const std::vector<SvgMask>& masks,
                                         const std::vector<SvgPattern>& patterns,
                                         const float* currentColor,
                                         const std::vector<SvgImage>& images = {}) {
    if (w <= 0 || h <= 0) return {};
#ifndef MORPH_FEATURE_SVG_GRADIENT
    (void)gradients;
#endif
#ifndef MORPH_FEATURE_SVG_IMAGE
    (void)images;
#endif
    ViewTransform vt = makeViewTransform(w, h, hasViewBox, viewBox,
                                         preserveAlign, preserveSlice);
    float maxScale = std::max(std::fabs(vt.sx), std::fabs(vt.sy));
    if (!(maxScale > 1e-6f)) maxScale = 1.0f;
    float tol = 0.2f / maxScale;
    if (tol < 1e-4f) tol = 1e-4f;
    SvgRenderer renderer(w, h, vt, tol, gradients, clips, masks, patterns, images,
                         currentColor);
    return renderer.renderToBytes(shapes);
}

} // namespace morph_svg_detail
