#pragma once
#include "../core/node.h"
#include "../svg/svg_types.h"
#include "../svg/svg_raster.h"
#include <algorithm>
#include <cmath>
#include <cstring>
#include <vector>

// Inline `<svg>` root node. The Rust `morph-svg` frontend lowers the subtree
// into a flat list of normalized paths with resolved paints; this node owns
// the rasterized RGBA texture cache and composites it as one `TextureQuad`.
// Layout, CSS sizing, opacity, and transforms ride the standard MorphNode
// pipeline, and `currentColor` is resolved through `effectiveColor()`.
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

    // Texture cache keyed by rounded layout size + resolved effective color.
    mutable unsigned int svgTexture = 0;
    mutable int svgTexW = 0, svgTexH = 0;
    mutable float svgCachedColor[4] = {0.0f, 0.0f, 0.0f, 1.0f};
    mutable bool svgCacheValid = false;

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
        const float* color = effectiveColor();
        if (svgCacheValid && svgTexW == rw && svgTexH == rh &&
            svgCachedColor[0] == color[0] && svgCachedColor[1] == color[1] &&
            svgCachedColor[2] == color[2] && svgCachedColor[3] == color[3]) {
            return;
        }
        if (svgTexture) {
            r.releaseDynamicTexture(svgTexture);
            svgTexture = 0;
        }
        std::vector<uint8_t> pixels = morph_svg_detail::rasterizeSvg(
            rw, rh, hasViewBox, viewBox, preserveAlign, preserveSlice, shapes,
            gradients, clips, masks, patterns, color, images);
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
        svgCacheValid = true;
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
