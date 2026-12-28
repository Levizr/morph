#pragma once
#include "../core/node.h"
#include "../svg/svg_types.h"
#include "../svg/svg_raster.h"
#include "radius.h"
#include <algorithm>
#include <cctype>
#include <cmath>
#include <cstdlib>
#include <cstring>
#include <unordered_set>
#include <vector>

// Inline `<svg>` root node. The Rust `morph-svg` frontend lowers the subtree
// into a flat list of normalized paths with resolved paints; this node owns
// the rasterized RGBA texture cache and composites it as one `TextureQuad`.
// Layout, CSS sizing, opacity, and transforms ride the standard MorphNode
// pipeline, and `currentColor` is resolved through `effectiveColor()`.
//
// The same node also renders SVG-as-image (`<img src="…svg">`) when
// `imageContext` is set: the document is sealed from the host page —
// `currentColor` resolves to the initial color instead of the inherited
// one, hover/animation sampling never engages, and intrinsic size drives
// replaced-element aspect derivation at layout.
class SvgNode : public MorphNode {
public:
    bool hasViewBox = false;
    float viewBox[4] = {0.0f, 0.0f, 0.0f, 0.0f};
    int preserveAlign = SvgAlignXMidYMid;
    bool preserveSlice = false;
    std::vector<SvgShape> shapes;
    std::vector<SvgGradient> gradients;
    std::vector<std::vector<SvgClipShape>> clips;
    std::vector<SvgMask> masks;
    std::vector<SvgPattern> patterns;
    std::vector<SvgImage> images;
    // Phase-2 per-element CSS animation metadata (index-aligned with the
    // chain entries' `element` fields). Empty for static scenes.
    std::vector<SvgElementAnim> elements;
    // SVG-as-image (`<img src="…svg">`) context: sealed document (see the
    // class comment). Set by codegen/the dev deserializer for baked file
    // scenes; inline `<svg>` scenes leave it false.
    bool imageContext = false;
    // Intrinsic size from the source document (root width/height or
    // viewBox), used for aspect derivation when only one dimension is
    // declared. Zero for inline scenes without a baked intrinsic size.
    float intrinsicW = 0.0f, intrinsicH = 0.0f;

    // Texture cache keyed by rounded layout size + resolved effective color
    // + the sampled-animation hash (0 when no element animation applies).
    mutable unsigned int svgTexture = 0;
    mutable int svgTexW = 0, svgTexH = 0;
    mutable float svgCachedColor[4] = {0.0f, 0.0f, 0.0f, 1.0f};
    mutable bool svgCacheValid = false;
    mutable uint64_t svgCachedAnimHash = 0;

    // ── Phase-2 sampler state (compiled only with the feature) ──
#if defined(MORPH_FEATURE_ANIMATION)
    struct SvgElemSample {
        bool hasFill = false;
        SvgPaint fill;
        bool hasStroke = false;
        SvgPaint stroke;
        bool hasFillOpacity = false;
        float fillOpacity = 1.0f;
        bool hasStrokeOpacity = false;
        float strokeOpacity = 1.0f;
        bool hasOpacity = false;
        float opacity = 1.0f;
        bool hasTransform = false;
        const KeyframeValue* tLeft = nullptr;
        const KeyframeValue* tRight = nullptr;
        float tF = 0.0f;
    };
#endif
    mutable std::vector<std::vector<float>> svgAnimElapsed;
    mutable std::vector<float> svgHoverProgress;
    mutable std::vector<float> svgActiveProgress;
    mutable std::vector<SvgShape> effShapes;
    mutable std::vector<SvgGradient> effGradients;
    mutable std::vector<std::vector<SvgClipShape>> effClips;
    mutable std::vector<SvgMask> effMasks;
    mutable std::vector<SvgPattern> effPatterns;
    mutable std::vector<SvgImage> effImages;
    mutable bool svgEffActive = false;
    mutable bool svgEffBuilt = false;
    mutable bool svgAnimRunning = false;
    mutable uint64_t svgEffHash = 0;
    mutable int svgHoveredShape = -1;

    SvgNode() {
        type = NodeType::Svg;
    }

    void setViewBox(float x, float y, float w, float h) {
        hasViewBox = true;
        viewBox[0] = x;
        viewBox[1] = y;
        viewBox[2] = w;
        viewBox[3] = h;
    }

    void setPreserveAspectRatio(int align, bool slice) {
        preserveAlign = align;
        preserveSlice = slice;
    }

    void releaseSvgTexture(Renderer& r) const {
        if (svgTexture) {
            r.releaseDynamicTexture(svgTexture);
            svgTexture = 0;
        }
        svgTexW = 0;
        svgTexH = 0;
        svgCacheValid = false;
        svgCachedAnimHash = 0;
    }

    void ensureSvgTexture(Renderer& r) const {
        if (!(w > 0.0f) || !(h > 0.0f)) {
            if (svgTexture) releaseSvgTexture(r);
            svgCacheValid = true;
            svgTexW = 0;
            svgTexH = 0;
            return;
        }
        int rw = std::max(1, (int)std::lround(w));
        int rh = std::max(1, (int)std::lround(h));
        // Guard against pathological viewport sizes (rasterizing a giant
        // vector surface would allocate unbounded host memory).
        const int kMaxDim = 8192;
        if (rw > kMaxDim) rw = kMaxDim;
        if (rh > kMaxDim) rh = kMaxDim;
        // Image context is sealed: `currentColor` resolves to the initial
        // color value, never the host page's inherited text color.
        static const float kSealedColor[4] = {0.0f, 0.0f, 0.0f, 1.0f};
        const float* color = imageContext ? kSealedColor : effectiveColor();
        const uint64_t animHash = svgEffActive ? svgEffHash : 0;
        if (svgCacheValid && svgTexW == rw && svgTexH == rh &&
            svgCachedAnimHash == animHash &&
            svgCachedColor[0] == color[0] && svgCachedColor[1] == color[1] &&
            svgCachedColor[2] == color[2] && svgCachedColor[3] == color[3]) {
            return;
        }
        if (svgTexture) {
            r.releaseDynamicTexture(svgTexture);
            svgTexture = 0;
        }
        const bool useEff = svgEffActive && svgEffBuilt;
        std::vector<uint8_t> pixels = morph_svg_detail::rasterizeSvg(
            rw, rh, hasViewBox, viewBox, preserveAlign, preserveSlice,
            useEff ? effShapes : shapes,
            useEff ? effGradients : gradients,
            useEff ? effClips : clips,
            useEff ? effMasks : masks,
            useEff ? effPatterns : patterns, color,
            useEff ? effImages : images);
        if (pixels.empty()) {
            svgCacheValid = true;
            svgTexW = 0;
            svgTexH = 0;
            return;
        }
        unsigned int tex = r.createTextureRGBA(rw, rh, pixels.data());
        svgTexture = tex;
        svgTexW = rw;
        svgTexH = rh;
        std::memcpy(svgCachedColor, color, sizeof(svgCachedColor));
        svgCachedAnimHash = animHash;
        svgCacheValid = true;
    }

#if defined(MORPH_FEATURE_SVG_ANIMATE_CSS) && defined(MORPH_FEATURE_ANIMATION)
    // ── Phase-2 element sampler ───────────────────────────────────
    // Reuses the shared animation core (morph_anim_detail in
    // style/features/animation.h): same easing curves, per-property
    // sampling, and delay/iterations/direction/fill phase machine as the
    // MorphNode style sampler. Static base shapes are never mutated; the
    // effective copies above carry the sampled values for one frame.

    static void mul6(float out[6], const float a[6], const float b[6]) {
        float r[6];
        r[0] = a[0] * b[0] + a[2] * b[1];
        r[1] = a[1] * b[0] + a[3] * b[1];
        r[2] = a[0] * b[2] + a[2] * b[3];
        r[3] = a[1] * b[2] + a[3] * b[3];
        r[4] = a[0] * b[4] + a[2] * b[5] + a[4];
        r[5] = a[1] * b[4] + a[3] * b[5] + a[5];
        for (int i = 0; i < 6; i++) out[i] = r[i];
    }

    static void wrapOrigin(const float origin[2], const float plain[6], float out[6]) {
        float t[6] = {1.0f, 0.0f, 0.0f, 1.0f, origin[0], origin[1]};
        float ti[6] = {1.0f, 0.0f, 0.0f, 1.0f, -origin[0], -origin[1]};
        float tmp[6];
        mul6(tmp, t, plain);
        mul6(out, tmp, ti);
    }

    static bool parseSvgScalar(const std::string& css, float& out) {
        size_t b = 0, e = css.size();
        while (b < e && isspace((unsigned char)css[b])) b++;
        while (e > b && isspace((unsigned char)css[e - 1])) e--;
        if (b >= e) return false;
        bool pct = css[e - 1] == '%';
        if (pct) e--;
        if (b >= e) return false;
        char* endp = nullptr;
        float v = std::strtof(css.c_str() + b, &endp);
        if (endp != css.c_str() + e) return false;
        out = pct ? v / 100.0f : v;
        return true;
    }

    // Parse a keyframe/state paint value (`none`, `currentColor`, hex,
    // rgb()/rgba(), named colors) mirroring the Rust paint parser.
    static bool parseSvgPaintCss(const std::string& raw, SvgPaint& out) {
        std::string s;
        s.reserve(raw.size());
        for (char c : raw) s += (char)tolower((unsigned char)c);
        size_t b = s.find_first_not_of(" \t\r\n");
        size_t e = s.find_last_not_of(" \t\r\n");
        if (b == std::string::npos) return false;
        s = s.substr(b, e - b + 1);
        if (s == "none") { out = SvgPaint::none(); return true; }
        if (s == "currentcolor") { out = SvgPaint::currentColor(); return true; }
        if (s.rfind("url(", 0) == 0) return false;  // diagnosed at build time
        if (s[0] == '#') {
            std::string hex = s.substr(1);
            auto hv = [](char c) -> int {
                if (c >= '0' && c <= '9') return c - '0';
                if (c >= 'a' && c <= 'f') return c - 'a' + 10;
                return -1;
            };
            float ch[4] = {0, 0, 0, 1.0f};
            if (hex.size() == 3 || hex.size() == 4) {
                for (size_t i = 0; i < hex.size(); i++) {
                    int v = hv(hex[i]);
                    if (v < 0) return false;
                    ch[i] = (float)(v * 17) / 255.0f;
                }
            } else if (hex.size() == 6 || hex.size() == 8) {
                for (size_t i = 0; i < 4 && i * 2 + 1 < hex.size(); i++) {
                    int hi = hv(hex[i * 2]), lo = hv(hex[i * 2 + 1]);
                    if (hi < 0 || lo < 0) return false;
                    ch[i] = (float)(hi * 16 + lo) / 255.0f;
                }
            } else {
                return false;
            }
            out = SvgPaint::color(ch[0], ch[1], ch[2], ch[3]);
            return true;
        }
        if (s.rfind("rgb", 0) == 0) {
            size_t open = s.find('('), close = s.rfind(')');
            if (open == std::string::npos || close == std::string::npos || close <= open)
                return false;
            std::string inner = s.substr(open + 1, close - open - 1);
            float comp[4] = {0, 0, 0, 1.0f};
            int n = 0;
            size_t i = 0;
            while (i < inner.size() && n < 4) {
                while (i < inner.size() &&
                       (isspace((unsigned char)inner[i]) || inner[i] == ',' || inner[i] == '/'))
                    i++;
                if (i >= inner.size()) break;
                size_t j = i;
                while (j < inner.size() && inner[j] != ',' && inner[j] != '/' &&
                       !isspace((unsigned char)inner[j]))
                    j++;
                std::string tok = inner.substr(i, j - i);
                float v;
                if (!parseSvgScalar(tok, v)) return false;
                bool pct = !tok.empty() && tok.back() == '%';
                if (n < 3) comp[n] = pct ? v : v / 255.0f;
                else comp[n] = v;
                n++;
                i = j;
            }
            if (n != 3 && n != 4) return false;
            for (int k = 0; k < 4; k++)
                comp[k] = comp[k] < 0.0f ? 0.0f : (comp[k] > 1.0f ? 1.0f : comp[k]);
            out = SvgPaint::color(comp[0], comp[1], comp[2], comp[3]);
            return true;
        }
        struct Named { const char* name; uint32_t rgb; };
        static const Named kNamed[] = {
            {"black", 0x000000}, {"silver", 0xc0c0c0}, {"gray", 0x808080},
            {"grey", 0x808080}, {"white", 0xffffff}, {"maroon", 0x800000},
            {"red", 0xff0000}, {"purple", 0x800080}, {"fuchsia", 0xff00ff},
            {"green", 0x008000}, {"lime", 0x00ff00}, {"olive", 0x808000},
            {"yellow", 0xffff00}, {"navy", 0x000080}, {"blue", 0x0000ff},
            {"teal", 0x008080}, {"aqua", 0x00ffff}, {"cyan", 0x00ffff},
            {"orange", 0xffa500}, {"orangered", 0xff4500}, {"gold", 0xffd700},
            {"pink", 0xffc0cb}, {"hotpink", 0xff69b4}, {"indigo", 0x4b0082},
            {"violet", 0xee82ee}, {"brown", 0xa52a2a}, {"crimson", 0xdc143c},
            {"coral", 0xff7f50}, {"tomato", 0xff6347}, {"salmon", 0xfa8072},
            {"khaki", 0xf0e68c}, {"beige", 0xf5f5dc}, {"ivory", 0xfffff0},
            {"linen", 0xfaf0e6}, {"lavender", 0xe6e6fa}, {"plum", 0xdda0dd},
            {"orchid", 0xda70d6}, {"skyblue", 0x87ceeb}, {"steelblue", 0x4682b4},
            {"royalblue", 0x4169e1}, {"darkgreen", 0x006400}, {"limegreen", 0x32cd32},
            {"darkgray", 0xa9a9a9}, {"darkgrey", 0xa9a9a9}, {"lightgray", 0xd3d3d3},
            {"lightgrey", 0xd3d3d3}, {"dimgray", 0x696969}, {"dimgrey", 0x696969},
            {"seagreen", 0x2e8b57}, {"darkblue", 0x00008b}, {"mediumblue", 0x0000cd},
            {"forestgreen", 0x228b22}, {"slategray", 0x708090}, {"slategrey", 0x708090},
        };
        if (s == "transparent") { out = SvgPaint::color(0, 0, 0, 0); return true; }
        for (const auto& nc : kNamed) {
            if (s == nc.name) {
                out = SvgPaint::color(((nc.rgb >> 16) & 0xff) / 255.0f,
                                      ((nc.rgb >> 8) & 0xff) / 255.0f,
                                      (nc.rgb & 0xff) / 255.0f, 1.0f);
                return true;
            }
        }
        return false;
    }

    static SvgPaint blendPaint(const SvgPaint& from, const SvgPaint& to, float t) {
        if (from.kind == SvgPaint::Color && to.kind == SvgPaint::Color) {
            SvgPaint r = from;
            r.r = from.r + (to.r - from.r) * t;
            r.g = from.g + (to.g - from.g) * t;
            r.b = from.b + (to.b - from.b) * t;
            r.a = from.a + (to.a - from.a) * t;
            return r;
        }
        return t >= 0.5f ? to : from;  // discrete flip, like browsers
    }

    static bool svgStateIsEmpty(const SvgStateStyle& st) {
        return !st.hasFill && !st.hasStroke && !st.hasFillOpacity &&
               !st.hasStrokeOpacity && !st.hasOpacity && !st.hasTransform;
    }

#ifdef MORPH_FEATURE_TRANSFORM
    static void extract2d(const MorphStyle& s, float out[6]) {
        out[0] = s.matrix[0]; out[1] = s.matrix[1];
        out[2] = s.matrix[4]; out[3] = s.matrix[5];
        out[4] = s.matrix[12]; out[5] = s.matrix[13];
    }

    // Resolve a sampled keyframe transform (op-list interpolation with
    // matrix fallback, exactly like the MorphNode sampler) to a 2D matrix.
    // Percentages resolve against the reference-box size.
    static bool resolveSvgTransform(const KeyframeValue* left,
                                    const KeyframeValue* right, float f,
                                    const float refSize[2], float out[6]) {
        if (!left || left->css.empty()) return false;
        MorphStyle tmp;
        if (right && !right->css.empty() &&
            morph::interpolateTransformCss(tmp, left->css, right->css, f,
                                           refSize[0], refSize[1])) {
            extract2d(tmp, out);
            return true;
        }
        if (morph::setCssTransform(tmp, left->css, refSize[0], refSize[1])) {
            extract2d(tmp, out);
            return true;
        }
        return false;
    }

    static bool resolveTransitionTransform(const SvgChainEntry& entry,
                                           const std::string& targetCss,
                                           float prog, const float refSize[2],
                                           float out[6]) {
        MorphStyle tmp;
        std::string base = entry.transformCss.empty() ? "none" : entry.transformCss;
        if (morph::interpolateTransformCss(tmp, base, targetCss, prog,
                                           refSize[0], refSize[1])) {
            extract2d(tmp, out);
            return true;
        }
        MorphStyle hov;
        if (!morph::setCssTransform(hov, targetCss, refSize[0], refSize[1]))
            return false;
        float hp[6];
        extract2d(hov, hp);
        for (int i = 0; i < 6; i++)
            out[i] = entry.plainMatrix[i] + (hp[i] - entry.plainMatrix[i]) * prog;
        return true;
    }
#else
    static bool resolveSvgTransform(const KeyframeValue*, const KeyframeValue*,
                                    float, const float[2], float[6]) {
        return false;
    }
    static bool resolveTransitionTransform(const SvgChainEntry&, const std::string&,
                                           float, const float[2], float[6]) {
        return false;
    }
#endif

    static CssAnimation toCssAnimation(const SvgAnimConfig& c) {
        CssAnimation a;
        a.name = c.name;
        a.duration = c.duration;
        a.delay = c.delay;
        a.iterations = c.iterations;
        a.easing = (Easing)c.easing;
        a.direction = (AnimDirection)c.direction;
        a.fillMode = (AnimFillMode)c.fillMode;
        a.running = c.running;
        return a;
    }

    static float easedProgress(float raw, const SvgElementAnim& el) {
        return morph_anim_detail::applyEasing(raw, (Easing)el.transitionEasing);
    }

    // Active style wins over hover (both target states may be in flight).
    struct TransState {
        const SvgStateStyle* st = nullptr;
        float prog = 0.0f;
    };
    TransState transitionFor(uint32_t idx) const {
        TransState out;
        if (idx >= elements.size()) return out;
        const SvgElementAnim& el = elements[idx];
        float ap = idx < svgActiveProgress.size() ? svgActiveProgress[idx] : 0.0f;
        float hp = idx < svgHoverProgress.size() ? svgHoverProgress[idx] : 0.0f;
        if (ap > 0.0f && !svgStateIsEmpty(el.active)) {
            out.st = &el.active;
            out.prog = easedProgress(ap, el);
        } else if (hp > 0.0f && !svgStateIsEmpty(el.hover)) {
            out.st = &el.hover;
            out.prog = easedProgress(hp, el);
        }
        return out;
    }

    static void samplePaintValue(const std::vector<Keyframe>& kfs,
                                 KeyframeProperty prop, float te, bool& has,
                                 SvgPaint& out) {
        auto sv = morph_anim_detail::sampleProperty(kfs, prop, te);
        if (!sv.applies || !sv.left) return;
        SvgPaint a;
        if (!sv.left->css.empty()) {
            if (!parseSvgPaintCss(sv.left->css, a)) return;
        } else {
            a = SvgPaint::color(sv.left->v[0], sv.left->v[1], sv.left->v[2], sv.left->v[3]);
        }
        if (sv.right) {
            SvgPaint b;
            bool okb = !sv.right->css.empty()
                ? parseSvgPaintCss(sv.right->css, b)
                : (b = SvgPaint::color(sv.right->v[0], sv.right->v[1], sv.right->v[2],
                                       sv.right->v[3]), true);
            out = okb ? blendPaint(a, b, sv.f) : a;
        } else {
            out = a;
        }
        has = true;
    }

    static void sampleScalarValue(const std::vector<Keyframe>& kfs,
                                  KeyframeProperty prop, float te, bool& has,
                                  float& out) {
        auto sv = morph_anim_detail::sampleProperty(kfs, prop, te);
        if (!sv.applies || !sv.left) return;
        auto valueOf = [](const KeyframeValue* kv, float& v) -> bool {
            if (!kv->css.empty()) return parseSvgScalar(kv->css, v);
            v = kv->v[0];
            return true;
        };
        float a;
        if (!valueOf(sv.left, a)) return;
        out = a;
        if (sv.right) {
            float b;
            if (valueOf(sv.right, b)) out = a + (b - a) * sv.f;
        }
        has = true;
    }

    static uint64_t hashBytes(uint64_t h, const void* data, size_t n) {
        const uint8_t* p = (const uint8_t*)data;
        for (size_t i = 0; i < n; i++) {
            h ^= (uint64_t)p[i];
            h *= 1099511628211ULL;
        }
        return h;
    }
    static uint64_t hashFloat(uint64_t h, float v) {
        return hashBytes(h, &v, sizeof(v));
    }

    bool svgPointInShape(const SvgShape& s, float px, float py) const {
        if (s.hasText || s.path.empty()) return false;
        std::vector<std::vector<std::pair<float, float>>> subs;
        std::vector<std::pair<float, float>>* cur = nullptr;
        for (const auto& c : s.path) {
            switch (c.type) {
                case SvgCmd::Move:
                    subs.push_back({});
                    cur = &subs.back();
                    cur->push_back({c.x, c.y});
                    break;
                case SvgCmd::Line:
                    if (!cur) { subs.push_back({}); cur = &subs.back(); }
                    cur->push_back({c.x, c.y});
                    break;
                case SvgCmd::Cubic:
                    if (!cur) { subs.push_back({}); cur = &subs.back(); }
                    cur->push_back({c.x1, c.y1});
                    cur->push_back({c.x2, c.y2});
                    cur->push_back({c.x, c.y});
                    break;
                case SvgCmd::Close:
                    cur = nullptr;
                    break;
            }
        }
        if (s.fill.kind != SvgPaint::None) {
            for (const auto& poly : subs) {
                if (poly.size() < 3) continue;
                bool inside = false;
                for (size_t i = 0, j = poly.size() - 1; i < poly.size(); j = i++) {
                    float xi = poly[i].first, yi = poly[i].second;
                    float xj = poly[j].first, yj = poly[j].second;
                    if ((yi > py) != (yj > py) &&
                        px < (xj - xi) * (py - yi) / (yj - yi) + xi)
                        inside = !inside;
                }
                if (inside) return true;
            }
        }
        if (s.stroke.kind != SvgPaint::None && s.strokeWidth > 0.0f) {
            float half = s.strokeWidth * 0.5f + 1e-4f;
            auto segDist = [&](float ax, float ay, float bx, float by) {
                float dx = bx - ax, dy = by - ay;
                float len2 = dx * dx + dy * dy;
                float t = len2 > 0.0f ? ((px - ax) * dx + (py - ay) * dy) / len2 : 0.0f;
                t = t < 0.0f ? 0.0f : (t > 1.0f ? 1.0f : t);
                float ex = ax + t * dx - px, ey = ay + t * dy - py;
                return std::sqrt(ex * ex + ey * ey);
            };
            for (const auto& poly : subs) {
                for (size_t i = 1; i < poly.size(); i++)
                    if (segDist(poly[i - 1].first, poly[i - 1].second,
                                poly[i].first, poly[i].second) <= half)
                        return true;
            }
        }
        return false;
    }

    void updateSvgHover(float ex, float ey, const float* accInv) {
        // SVG-as-image documents are not interactive: no per-element hover.
        if (imageContext) {
            svgHoveredShape = -1;
            return;
        }
        float lx = ex - x, ly = ey - y;
#ifdef MORPH_FEATURE_TRANSFORM
        if (accInv) {
            float ox = 0, oy = 0, oz = 0;
            morph::mat4TransformPoint(accInv, ex, ey, 0.0f, ox, oy, oz);
            lx = ox;
            ly = oy;
        }
#endif
        svgHoveredShape = -1;
        if (!(w > 0.0f) || !(h > 0.0f)) return;
        auto vt = morph_svg_detail::makeViewTransform(
            (int)std::lround(w), (int)std::lround(h), hasViewBox, viewBox,
            preserveAlign, preserveSlice);
        if (vt.sx == 0.0f || vt.sy == 0.0f) return;
        float sx = (lx - vt.tx) / vt.sx;
        float sy = (ly - vt.ty) / vt.sy;
        const std::vector<SvgShape>& list =
            (svgEffActive && svgEffBuilt) ? effShapes : shapes;
        for (int i = (int)list.size() - 1; i >= 0; i--) {
            if (svgPointInShape(list[(size_t)i], sx, sy)) {
                svgHoveredShape = i;
                return;
            }
        }
    }

    MorphNode* hitTestImpl(float ex, float ey, const float* accInv) override {
        MorphNode* r = MorphNode::hitTestImpl(ex, ey, accInv);
        if (r == this)
            updateSvgHover(ex, ey, accInv);
        else
            svgHoveredShape = -1;
        return r;
    }

    bool subtreeMayMove() const override {
        if (MorphNode::subtreeMayMove()) return true;
        return svgAnimRunning;
    }

    // The main loop blocks on input unless isAnimating() reports
    // time-driven work; without this the element sampler would freeze
    // after the first frames (the node-level flags only cover
    // MorphNode style animations).
    bool isAnimating() const override {
        return svgAnimRunning || MorphNode::isAnimating();
    }

    // Tick predicate for update() pruning: the element sampler must
    // run while keyframe animations are live (including delayed
    // starts whose clocks advance only here), while hover/active
    // element transitions are mid-flight, or while the sampler's own
    // last pass left work running. Mirrors sampleSvgAnimations'
    // gating so a pruned pass would have sampled nothing new.
    bool localTickWork() const override {
        if (MorphNode::localTickWork()) return true;
        if (svgAnimRunning) return true;
        const size_t n = elements.size();
        if (n == 0) return false;
        for (size_t i = 0; i < n; i++)
        {
            for (size_t j = 0; j < elements[i].animations.size(); j++)
            {
                const SvgAnimConfig& cfg = elements[i].animations[j];
                if (!cfg.running || cfg.duration <= 0.0f || cfg.iterations == 0.0f)
                    continue;
                // Finished-revert elements sample to a no-op in the
                // sampler; everything else (delay/before/active/hold)
                // still needs its clock advanced here.
                float elapsed = 0.0f;
                if (i < svgAnimElapsed.size() && j < svgAnimElapsed[i].size())
                    elapsed = svgAnimElapsed[i][j];
                float te = 0.0f;
                auto phase = morph_anim_detail::animationPhase(toCssAnimation(cfg), elapsed, te);
                if (phase != morph_anim_detail::AnimPhase::FinishedRevert)
                    return true;
            }
            if (elements[i].transitionDuration > 0.0f)
            {
                if (i >= svgHoverProgress.size() || i >= svgActiveProgress.size())
                    return true; // first sample initializes tracking
                bool hovered = false;
                if (svgHoveredShape >= 0 && (size_t)svgHoveredShape < shapes.size())
                {
                    for (const auto& e : shapes[(size_t)svgHoveredShape].chain)
                        if (e.element == i) { hovered = true; break; }
                }
                float ht = hovered ? 1.0f : 0.0f;
                float at = (hovered && m_activeState) ? 1.0f : 0.0f;
                if (svgHoverProgress[i] != ht || svgActiveProgress[i] != at)
                    return true;
            }
        }
        return false;
    }

    void update(float dt) override {
        MorphNode::update(dt);
        // Base update pruned the subtree (nothing ticking anywhere):
        // the sampler would compute the same quiescent result.
        if (!subtreeTickWork()) return;
        sampleSvgAnimations(dt);
    }

    void sampleSvgAnimations(float dt) {
        if (elements.empty()) return;
        const size_t n = elements.size();
        if (svgAnimElapsed.size() != n) svgAnimElapsed.assign(n, {});
        if (svgHoverProgress.size() != n) svgHoverProgress.assign(n, 0.0f);
        if (svgActiveProgress.size() != n) svgActiveProgress.assign(n, 0.0f);
        for (size_t i = 0; i < n; i++)
            if (svgAnimElapsed[i].size() != elements[i].animations.size())
                svgAnimElapsed[i].assign(elements[i].animations.size(), 0.0f);

        // Hovered element set (hovered shape's chain; :hover matches
        // ancestors of the hit element too, like browsers).
        std::vector<char> hovered(n, 0);
        const std::vector<SvgShape>& baseList = shapes;
        if (svgHoveredShape >= 0 && (size_t)svgHoveredShape < baseList.size()) {
            for (const auto& e : baseList[(size_t)svgHoveredShape].chain)
                if (e.element < n) hovered[e.element] = 1;
        }

        bool animRunning = false;
        bool moving = false;
        for (size_t i = 0; i < n; i++) {
            for (size_t j = 0; j < elements[i].animations.size(); j++)
                if (elements[i].animations[j].running) svgAnimElapsed[i][j] += dt;
            float dur = elements[i].transitionDuration;
            if (dur > 0.0f) {
                float step = dt / dur;
                float ht = hovered[i] ? 1.0f : 0.0f;
                float at = (hovered[i] && m_activeState) ? 1.0f : 0.0f;
                auto advance = [&](float& p, float target) {
                    if (p < target) { p = std::min(target, p + step); moving = true; }
                    else if (p > target) { p = std::max(target, p - step); moving = true; }
                };
                advance(svgHoverProgress[i], ht);
                advance(svgActiveProgress[i], at);
            }
        }

        std::vector<SvgElemSample> samples(n);
        bool anyActive = false;
        uint64_t hash = 1469598103934665603ULL;
        for (size_t i = 0; i < n; i++) {
            const SvgElementAnim& el = elements[i];
            SvgElemSample& smp = samples[i];
            for (size_t j = 0; j < el.animations.size(); j++) {
                const SvgAnimConfig& cfg = el.animations[j];
                CssAnimation a = toCssAnimation(cfg);
                float te = 0.0f;
                auto phase = morph_anim_detail::animationPhase(a, svgAnimElapsed[i][j], te);
                if (phase == morph_anim_detail::AnimPhase::FinishedRevert) continue;
                if (phase == morph_anim_detail::AnimPhase::Before &&
                    a.fillMode != AnimFillMode::Backwards &&
                    a.fillMode != AnimFillMode::Both) {
                    // Delayed start: keep the frame cadence alive so the
                    // animation begins when its delay elapses.
                    if (cfg.duration > 0.0f && cfg.iterations != 0.0f)
                        animRunning = true;
                    continue;
                }
                if (phase == morph_anim_detail::AnimPhase::Active) animRunning = true;
                anyActive = true;
                const auto& kfs = morphKeyframes()[cfg.name];
                if (kfs.empty()) continue;
                // The root element's transform/opacity ride the MorphNode
                // pipeline; only its paint tracks sample here.
                const bool isRootElem = (i == 0);
                samplePaintValue(kfs, KeyframeProperty::Fill, te, smp.hasFill, smp.fill);
                samplePaintValue(kfs, KeyframeProperty::Stroke, te, smp.hasStroke, smp.stroke);
                sampleScalarValue(kfs, KeyframeProperty::FillOpacity, te, smp.hasFillOpacity, smp.fillOpacity);
                sampleScalarValue(kfs, KeyframeProperty::StrokeOpacity, te, smp.hasStrokeOpacity, smp.strokeOpacity);
                if (!isRootElem) {
                    sampleScalarValue(kfs, KeyframeProperty::Opacity, te, smp.hasOpacity, smp.opacity);
                    auto sv = morph_anim_detail::sampleProperty(kfs, KeyframeProperty::Transform, te);
                    if (sv.applies && sv.left) {
                        smp.hasTransform = true;
                        smp.tLeft = sv.left;
                        smp.tRight = sv.right;
                        smp.tF = sv.f;
                    }
                }
            }
            const TransState ts = transitionFor((uint32_t)i);
            if (ts.st) anyActive = true;
            // Hash the effective inputs (not the clock): a held/paused
            // animation hashes stable and the texture cache is reused.
            hash = hashFloat(hash, svgHoverProgress[i]);
            hash = hashFloat(hash, svgActiveProgress[i]);
            if (smp.hasFill) {
                hash = hashBytes(hash, &smp.fill.kind, 1);
                hash = hashFloat(hash, smp.fill.r);
                hash = hashFloat(hash, smp.fill.g);
                hash = hashFloat(hash, smp.fill.b);
                hash = hashFloat(hash, smp.fill.a);
            }
            if (smp.hasStroke) {
                hash = hashBytes(hash, &smp.stroke.kind, 1);
                hash = hashFloat(hash, smp.stroke.r);
                hash = hashFloat(hash, smp.stroke.g);
                hash = hashFloat(hash, smp.stroke.b);
                hash = hashFloat(hash, smp.stroke.a);
            }
            if (smp.hasFillOpacity) hash = hashFloat(hash, smp.fillOpacity);
            if (smp.hasStrokeOpacity) hash = hashFloat(hash, smp.strokeOpacity);
            if (smp.hasOpacity) hash = hashFloat(hash, smp.opacity);
            if (smp.hasTransform) {
                hash = hashBytes(hash, smp.tLeft->css.data(), smp.tLeft->css.size());
                if (smp.tRight)
                    hash = hashBytes(hash, smp.tRight->css.data(), smp.tRight->css.size());
                hash = hashFloat(hash, smp.tF);
            }
        }

        svgAnimRunning = animRunning || moving;
        const bool wasActive = svgEffActive;
        svgEffActive = anyActive;
        if (!anyActive) {
            if (wasActive) markDirty(PaintDirty);
            svgEffHash = 0;
            return;
        }
        if (!svgEffBuilt || hash != svgEffHash) {
            buildEffShapes(samples);
            svgEffHash = hash;
            svgEffBuilt = true;
            markDirty(PaintDirty);
        }
    }

    void buildEffShapes(const std::vector<SvgElemSample>& samples) const {
        effShapes = shapes;
        effGradients = gradients;
        effClips = clips;
        effMasks = masks;
        effPatterns = patterns;
        effImages = images;
        std::unordered_set<uint32_t> usedGrad, usedPat, usedImg, usedClip, usedMask;
        const float kIdentity[6] = {1.0f, 0.0f, 0.0f, 1.0f, 0.0f, 0.0f};
        auto applyDeltaToPath = [](std::vector<SvgCmd>& path, const float d[6]) {
            for (auto& c : path) {
                auto applyPt = [&](float& x, float& y) {
                    float nx = d[0] * x + d[2] * y + d[4];
                    float ny = d[1] * x + d[3] * y + d[5];
                    x = nx;
                    y = ny;
                };
                switch (c.type) {
                    case SvgCmd::Move:
                    case SvgCmd::Line:
                        applyPt(c.x, c.y);
                        break;
                    case SvgCmd::Cubic:
                        applyPt(c.x1, c.y1);
                        applyPt(c.x2, c.y2);
                        applyPt(c.x, c.y);
                        break;
                    case SvgCmd::Close:
                        break;
                }
            }
        };
        auto applyDeltaToMatrix = [&](float m[6], const float d[6]) {
            float r[6];
            mul6(r, d, m);
            for (int i = 0; i < 6; i++) m[i] = r[i];
        };

        for (auto& shape : effShapes) {
            if (shape.chain.empty()) continue;
            float cumA[6] = {1.0f, 0.0f, 0.0f, 1.0f, 0.0f, 0.0f};
            float cumS[6] = {1.0f, 0.0f, 0.0f, 1.0f, 0.0f, 0.0f};
            float prodStatic = 1.0f, prodAnim = 1.0f;
            for (const auto& e : shape.chain) {
                mul6(cumS, cumS, e.ownMatrix);
                mul6(cumS, cumS, e.entryMatrix);
                float ownAnim[6];
                for (int i = 0; i < 6; i++) ownAnim[i] = e.ownMatrix[i];
                float ownOpacity = e.staticOpacity;
                if (!e.isRoot && e.element < samples.size() &&
                    e.element < elements.size()) {
                    const SvgElemSample& smp = samples[e.element];
                    const SvgElementAnim& elem = elements[e.element];
                    float plain[6];
                    bool havePlain = false;
                    if (smp.hasTransform &&
                        resolveSvgTransform(smp.tLeft, smp.tRight, smp.tF,
                                            e.refSize, plain)) {
                        havePlain = true;
                    } else {
                        TransState ts = transitionFor(e.element);
                        if (ts.st && ts.st->hasTransform && ts.prog > 0.0f &&
                            resolveTransitionTransform(e, ts.st->transformCss,
                                                       ts.prog, e.refSize, plain)) {
                            havePlain = true;
                        }
                    }
                    if (havePlain) wrapOrigin(e.origin, plain, ownAnim);
                    if (smp.hasOpacity) {
                        ownOpacity = smp.opacity;
                    } else {
                        TransState ts = transitionFor(e.element);
                        if (ts.st && ts.st->hasOpacity && ts.prog > 0.0f) {
                            ownOpacity = e.staticOpacity +
                                (ts.st->opacity - e.staticOpacity) * ts.prog;
                        }
                    }
                    (void)elem;
                }
                prodStatic *= e.staticOpacity;
                prodAnim *= ownOpacity;
                mul6(cumA, cumA, ownAnim);
                mul6(cumA, cumA, e.entryMatrix);
            }

            float invS[6];
            float delta[6];
            for (int i = 0; i < 6; i++) delta[i] = kIdentity[i];
            if (morph_svg_detail::invertMatrix(cumS, invS)) mul6(delta, cumA, invS);
            bool ident = true;
            for (int i = 0; i < 6; i++)
                if (delta[i] != kIdentity[i]) { ident = false; break; }
            if (!ident) {
                applyDeltaToPath(shape.path, delta);
                if (shape.hasText) applyDeltaToMatrix(shape.text.matrix, delta);
                float det = delta[0] * delta[3] - delta[1] * delta[2];
                float ss = std::sqrt(std::fabs(det));
                if (ss > 0.0f && ss != 1.0f) {
                    shape.strokeWidth *= ss;
                    shape.strokeDashOffset *= ss;
                    for (auto& d : shape.strokeDashArray) d *= ss;
                }
                auto adjGradPaint = [&](SvgPaint& p) {
                    if (p.kind == SvgPaint::Gradient &&
                        p.gradientIndex < effGradients.size() &&
                        usedGrad.insert(p.gradientIndex).second)
                        applyDeltaToMatrix(effGradients[p.gradientIndex].matrix, delta);
                };
                auto adjPatPaint = [&](SvgPaint& p) {
                    if (p.kind == SvgPaint::Pattern &&
                        p.patternIndex < effPatterns.size() &&
                        usedPat.insert(p.patternIndex).second)
                        applyDeltaToMatrix(effPatterns[p.patternIndex].matrix, delta);
                };
                adjGradPaint(shape.fill);
                adjGradPaint(shape.stroke);
                adjPatPaint(shape.fill);
                adjPatPaint(shape.stroke);
                if (shape.fill.kind == SvgPaint::Image &&
                    shape.fill.imageIndex < effImages.size() &&
                    usedImg.insert(shape.fill.imageIndex).second)
                    applyDeltaToMatrix(effImages[shape.fill.imageIndex].matrix, delta);
                for (uint32_t ci : shape.clips) {
                    if (ci < effClips.size() && usedClip.insert(ci).second)
                        for (auto& cs : effClips[ci]) applyDeltaToPath(cs.path, delta);
                }
                for (uint32_t mi : shape.masks) {
                    if (mi < effMasks.size() && usedMask.insert(mi).second) {
                        auto& m = effMasks[mi];
                        applyDeltaToPath(m.region, delta);
                        for (auto& ms : m.shapes) {
                            applyDeltaToPath(ms.path, delta);
                            if (ms.hasText) applyDeltaToMatrix(ms.text.matrix, delta);
                        }
                    }
                }
            }

            // Opacity: animated factors replace static own factors along
            // the chain (multiplicative like the static product).
            {
                float factor;
                if (prodStatic > 1e-9f) {
                    factor = prodAnim / prodStatic;
                    shape.opacity *= factor;
                } else if (shape.opacity > 0.0f) {
                    shape.opacity *= prodAnim;
                } else {
                    shape.opacity = prodAnim;
                }
                if (shape.opacity < 0.0f) shape.opacity = 0.0f;
                if (shape.opacity > 1.0f) shape.opacity = 1.0f;
            }

            // Paint + paint opacities: innermost animating/transitioning
            // element with no own-paint descendant below it wins.
            const size_t cn = shape.chain.size();
            auto suffixOwn = [&](size_t k, bool fillSide, bool opacitySide) {
                for (size_t j = k + 1; j < cn; j++) {
                    const auto& e = shape.chain[j];
                    bool has = opacitySide
                        ? (fillSide ? e.hasFillOpacity : e.hasStrokeOpacity)
                        : (fillSide ? e.hasFill : e.hasStroke);
                    if (has) return true;
                }
                return false;
            };
            auto resolveSide = [&](bool fillSide, bool opacitySide) {
                SvgPaint* paintSlot = fillSide ? &shape.fill : &shape.stroke;
                float* opSlot = fillSide ? &shape.fillOpacity : &shape.strokeOpacity;
                const SvgPaint basePaint = *paintSlot;
                const float baseOp = *opSlot;
                for (int k = (int)cn - 1; k >= 0; k--) {
                    const SvgChainEntry& e = shape.chain[(size_t)k];
                    if (suffixOwn((size_t)k, fillSide, opacitySide)) break;
                    if (e.element >= samples.size() || e.element >= elements.size())
                        continue;
                    const SvgElemSample& smp = samples[e.element];
                    TransState ts = transitionFor(e.element);
                    if (opacitySide) {
                        bool aHas = fillSide ? smp.hasFillOpacity : smp.hasStrokeOpacity;
                        float aVal = fillSide ? smp.fillOpacity : smp.strokeOpacity;
                        if (aHas) { *opSlot = aVal; return; }
                        if (ts.st && ts.prog > 0.0f) {
                            bool tHas = fillSide ? ts.st->hasFillOpacity
                                                 : ts.st->hasStrokeOpacity;
                            float tVal = fillSide ? ts.st->fillOpacity
                                                  : ts.st->strokeOpacity;
                            if (tHas) {
                                *opSlot = baseOp + (tVal - baseOp) * ts.prog;
                                return;
                            }
                        }
                    } else {
                        bool aHas = fillSide ? smp.hasFill : smp.hasStroke;
                        if (aHas) {
                            *paintSlot = fillSide ? smp.fill : smp.stroke;
                            return;
                        }
                        if (ts.st && ts.prog > 0.0f) {
                            bool tHas = fillSide ? ts.st->hasFill : ts.st->hasStroke;
                            if (tHas) {
                                const SvgPaint& tgt = fillSide ? ts.st->fill : ts.st->stroke;
                                *paintSlot = blendPaint(basePaint, tgt, ts.prog);
                                return;
                            }
                        }
                    }
                }
            };
            if (shape.fill.kind != SvgPaint::Image) resolveSide(true, false);
            resolveSide(false, false);
            resolveSide(true, true);
            resolveSide(false, true);
            if (shape.fillOpacity < 0.0f) shape.fillOpacity = 0.0f;
            if (shape.fillOpacity > 1.0f) shape.fillOpacity = 1.0f;
            if (shape.strokeOpacity < 0.0f) shape.strokeOpacity = 0.0f;
            if (shape.strokeOpacity > 1.0f) shape.strokeOpacity = 1.0f;
        }
    }
#endif

    // Intrinsic size floor: shapes are not layout children, so the
    // base min-content sees only padding/border (~0) and flex could
    // shrink an icon to nothing (the vanishing transport play button
    // at narrow widths). With a definite px size, that size is the
    // floor; otherwise fall back to any measured content. (Outside
    // the ANIMATE_CSS block above so it exists in every build.)
    float minContentWidth(Renderer* r) override {
        float base = MorphNode::minContentWidth(r);
        if (style.explicitWidth.isSet() && !style.explicitWidth.isPercent())
        {
            UnitEnv env = unitEnv(0.0f, r);
            float extras = resolveUnits(style.padding[3], env)
                         + resolveUnits(style.padding[1], env);
#ifdef MORPH_FEATURE_BORDER
            extras += borderOuterH(style, env);
#endif
            float spec = resolveUnits(style.explicitWidth, env);
            float outer = style.boxSizing == CSS::BoxSizing::BorderBox ? spec : spec + extras;
            return base <= extras ? outer : std::min(base, outer);
        }
        return base;
    }

    float minContentHeight() override {
        float base = MorphNode::minContentHeight();
        if (style.explicitHeight.isSet() && !style.explicitHeight.isPercent())
        {
            UnitEnv env = unitEnv(0.0f, nullptr);
            float extras = resolveUnits(style.padding[0], env)
                         + resolveUnits(style.padding[2], env);
#ifdef MORPH_FEATURE_BORDER
            extras += borderOuterV(style, env);
#endif
            float spec = resolveUnits(style.explicitHeight, env);
            float outer = style.boxSizing == CSS::BoxSizing::BorderBox ? spec : spec + extras;
            return base <= extras ? outer : std::min(base, outer);
        }
        return base;
    }

    // Replaced-element aspect derivation from the baked intrinsic size,
    // mirroring ImageNode: one declared dimension derives the other;
    // neither declared falls back to the intrinsic size. Inline scenes
    // always carry build-time style dimensions, so this is a no-op there.
    void layout(float px, float py, float parentW, float parentH,
                Renderer* r = nullptr, bool applyMargins = true) override {
        MorphNode::layout(px, py, parentW, parentH, r, applyMargins);
        if (intrinsicW > 0.0f && intrinsicH > 0.0f) {
            float aspect = intrinsicW / intrinsicH;
            bool hasExplicitW = style.explicitWidth.isSet();
            bool hasExplicitH = style.explicitHeight.isSet();
            if (hasExplicitW && !hasExplicitH) {
                h = w / aspect;
            } else if (!hasExplicitW && hasExplicitH) {
                w = h * aspect;
            } else if (!hasExplicitW && !hasExplicitH) {
                w = intrinsicW;
                h = intrinsicH;
            }
        }
        for (auto* c : children)
            c->layout(x, y, w, h, r);
    }

    void recordDisplayList(Renderer& r) override {
        m_displayList.clear();
        ensureSvgTexture(r);

        auto sc = [&](float v) { return m_hasLayoutTransition ? v : std::round(v); };
        float sx = sc(x), sy = sc(y);
        float sw = sc(w), sh = sc(h);

        if (style.bgColor[3] > 0.0f && sw > 0.0f && sh > 0.0f) {
            DrawOp bg;
#ifdef MORPH_FEATURE_RADIUS
            float radii[4];
            resolvedRadii(radii, !m_isTransitioning);
            if (maxRadius4(radii) > 0.0f) {
                bg.setRounded(sx, sy, sw, sh, radii, style.bgColor);
            } else
#endif
            {
                bg.setRect(sx, sy, sw, sh, style.bgColor);
            }
            m_displayList.push_back(bg);
        }

#ifdef MORPH_FEATURE_RADIUS
        float radii[4];
        resolvedRadii(radii, !m_isTransitioning);
        bool rounded = maxRadius4(radii) > 0.0f;
        if (rounded && sw > 0.0f && sh > 0.0f) {
            DrawOp cl;
            cl.setClip(sx, sy, sw, sh, true, radii);
            m_displayList.push_back(cl);
        }
#endif

        if (svgTexture && svgTexW > 0 && svgTexH > 0 && sw > 0.0f && sh > 0.0f) {
            DrawOp tex;
            tex.type = DrawOp::TextureQuad;
            tex.x = sx; tex.y = sy;
            tex.w = sw; tex.h = sh;
            tex.r = tex.g = tex.b = tex.a = 1.0f;
            tex.texId = svgTexture;
            m_displayList.push_back(tex);
        }

#ifdef MORPH_FEATURE_BORDER
        if (resolvedBorderWidth() > 0.0f && style.borderStyle == CSS::BorderStyle::Solid &&
            sw > 0.0f && sh > 0.0f) {
            float bw0 = resolvedBorderWidth();
            float bw = m_isTransitioning ? bw0 : snapBorderWidth(bw0);
            float radii[4];
            resolvedRadii(radii, !m_isTransitioning);
            DrawOp brr;
            brr.setBordered(sx, sy, sw, sh, radii, style.bgColor, bw, style.borderColor);
            brr.type = DrawOp::BorderRing;
            m_displayList.push_back(brr);
        }
#endif

#ifdef MORPH_FEATURE_RADIUS
        if (rounded && sw > 0.0f && sh > 0.0f) {
            DrawOp ec;
            ec.setEndClip(true);
            m_displayList.push_back(ec);
        }
#endif
    }

    void executeDisplayList(Renderer& r) override {
#ifdef MORPH_FEATURE_TRANSFORM
        auto sc = [&](float v) { return m_hasLayoutTransition ? v : std::round(v); };
        bool pushedSelf = pushSelfTransform(r, sc(x), sc(y));
#endif
        for (auto& op : m_displayList) {
            switch (op.type) {
                case DrawOp::Rect:
                    r.drawRect(op.x, op.y, op.w, op.h, &op.r);
                    break;
                case DrawOp::RoundedRect:
#ifdef MORPH_FEATURE_RADIUS
                    r.drawRoundedRect(op.x, op.y, op.w, op.h, op.radii, &op.r);
#endif
                    break;
                case DrawOp::BeginClip:
                    r.beginClip(op.x, op.y, op.w, op.h);
                    break;
                case DrawOp::EndClip:
                    r.endClip();
                    break;
                case DrawOp::BeginRoundedClip:
                    r.beginRoundedClip(op.x, op.y, op.w, op.h, op.radii);
                    break;
                case DrawOp::EndRoundedClip:
                    r.endRoundedClip();
                    break;
                case DrawOp::TextureQuad:
                    r.drawTexture(op.texId, op.x, op.y, op.w, op.h, &op.r);
                    break;
                case DrawOp::BorderRing: r.drawBorderRing(op.x, op.y, op.w, op.h, op.radii, op.data[1], &op.br); break;
                default:
                    break;
            }
        }
        for (auto* c : paintOrder()) c->executeDisplayList(r);
#ifdef MORPH_FEATURE_TRANSFORM
        if (pushedSelf) r.popTransform();
#endif
    }

    // Legacy direct-draw path mirrors executeDisplayList.
    void draw(Renderer& r) override {
        recordDisplayList(r);
        executeDisplayList(r);
    }
};
