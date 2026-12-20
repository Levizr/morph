// Phase-0 SVG runtime test: canonical scene rasterization + SvgNode cache.

#include "../../ui/svg.h"

#include <cmath>
#include <cstdio>
#include <vector>

static int s_checks = 0;
static int s_failures = 0;

#define CHECK(cond)                                                        \
    do                                                                     \
    {                                                                      \
        ++s_checks;                                                        \
        if (!(cond))                                                       \
        {                                                                  \
            ++s_failures;                                                  \
            std::printf("[svg] FAIL %s:%d: %s\n", __FILE__, __LINE__,      \
                        #cond);                                            \
        }                                                                  \
    } while (0)

static void px(const std::vector<uint8_t>& buf, int w, int x, int y,
               uint8_t out[4]) {
    size_t i = ((size_t)y * (size_t)w + (size_t)x) * 4;
    out[0] = buf[i + 0];
    out[1] = buf[i + 1];
    out[2] = buf[i + 2];
    out[3] = buf[i + 3];
}

static bool near(int a, int b, int tol = 3) {
    return std::abs(a - b) <= tol;
}

static SvgShape rectShape(float x, float y, float w, float h, SvgPaint fill) {
    SvgShape s;
    s.fill = fill;
    s.path = {
        SvgCmd::move(x, y),
        SvgCmd::line(x + w, y),
        SvgCmd::line(x + w, y + h),
        SvgCmd::line(x, y + h),
        SvgCmd::close(),
    };
    return s;
}

class FakeRenderer : public Renderer {
public:
    int createCalls = 0;
    int releaseCalls = 0;
    int drawCalls = 0;
    unsigned int nextId = 1;
    unsigned int lastTex = 0;
    int lastW = 0, lastH = 0;
    std::vector<uint8_t> lastPixels;
    unsigned int lastReleased = 0;
    unsigned int drawnTex = 0;
    float drawX = 0, drawY = 0, drawW = 0, drawH = 0;
    float drawTint[4] = {1, 1, 1, 1};

    void clear() override {}
    void drawRect(float, float, float, float, float[4]) override {}
    void drawMesh(const float*, const unsigned int*, int, float[4], float,
                  float, float) override {}
    void drawTexture(unsigned int tex, float x, float y, float w, float h,
                     const float* tint = nullptr) override {
        ++drawCalls;
        drawnTex = tex;
        drawX = x; drawY = y; drawW = w; drawH = h;
        for (int i = 0; i < 4; ++i) drawTint[i] = tint ? tint[i] : 1.0f;
    }
    unsigned int createTextureRGBA(int w, int h,
                                   const unsigned char* rgba) override {
        ++createCalls;
        lastW = w;
        lastH = h;
        lastPixels.assign(rgba, rgba + (size_t)w * (size_t)h * 4);
        lastTex = nextId++;
        return lastTex;
    }
    void releaseDynamicTexture(unsigned int tex) override {
        ++releaseCalls;
        lastReleased = tex;
    }
};

int main() {
    const float white[4] = {1, 1, 1, 1};
    float vb[4] = {0, 0, 10, 10};
    uint8_t p[4];

    // 1. Full-viewport rect fill: opaque red everywhere, center = (255,0,0,255).
    {
        std::vector<SvgShape> shapes{rectShape(0, 0, 10, 10, SvgPaint::color(1, 0, 0, 1))};
        auto buf = morph_svg_detail::rasterizeSvg(10, 10, true, vb,
                                                  SvgAlignXMidYMid, false, shapes, white);
        CHECK(buf.size() == 10 * 10 * 4);
        px(buf, 10, 5, 5, p);
        CHECK(near(p[0], 255) && near(p[1], 0) && near(p[2], 0) && near(p[3], 255));
        px(buf, 10, 0, 0, p);
        CHECK(near(p[0], 255) && near(p[3], 255));
    }

    // 2. Partial rect gives AA at its right edge (x=5.5 on 10x10).
    {
        std::vector<SvgShape> shapes{rectShape(0, 0, 5.5f, 10, SvgPaint::color(0, 0, 1, 1))};
        auto buf = morph_svg_detail::rasterizeSvg(10, 10, true, vb,
                                                  SvgAlignXMidYMid, false, shapes, white);
        px(buf, 10, 4, 5, p);
        CHECK(near(p[3], 255) && near(p[2], 255));
        px(buf, 10, 5, 5, p);
        CHECK(near(p[3], 128, 4));
        px(buf, 10, 6, 5, p);
        CHECK(p[3] == 0);
    }

    // 3. Even-odd donut: center transparent, ring opaque.
    {
        SvgShape s;
        s.fill = SvgPaint::color(0, 1, 0, 1);
        s.evenOdd = true;
        s.path = {
            SvgCmd::move(0, 0), SvgCmd::line(10, 0), SvgCmd::line(10, 10),
            SvgCmd::line(0, 10), SvgCmd::close(),
            SvgCmd::move(3, 3), SvgCmd::line(3, 7), SvgCmd::line(7, 7),
            SvgCmd::line(7, 3), SvgCmd::close(),
        };
        std::vector<SvgShape> shapes{s};
        auto buf = morph_svg_detail::rasterizeSvg(10, 10, true, vb,
                                                  SvgAlignXMidYMid, false, shapes, white);
        px(buf, 10, 5, 5, p);
        CHECK(p[3] == 0);
        px(buf, 10, 1, 1, p);
        CHECK(near(p[1], 255) && near(p[3], 255));
        // Same-orientation inner subpath under nonzero fills the hole.
        s.evenOdd = false;
        s.path = {
            SvgCmd::move(0, 0), SvgCmd::line(10, 0), SvgCmd::line(10, 10),
            SvgCmd::line(0, 10), SvgCmd::close(),
            SvgCmd::move(3, 3), SvgCmd::line(7, 3), SvgCmd::line(7, 7),
            SvgCmd::line(3, 7), SvgCmd::close(),
        };
        shapes = {s};
        buf = morph_svg_detail::rasterizeSvg(10, 10, true, vb,
                                             SvgAlignXMidYMid, false, shapes, white);
        px(buf, 10, 5, 5, p);
        CHECK(near(p[1], 255) && near(p[3], 255));
    }

    // 4. viewBox + preserveAspectRatio meet/slice/no alignment.
    {
        std::vector<SvgShape> shapes{rectShape(0, 0, 10, 10, SvgPaint::color(1, 0, 0, 1))};
        // 10x10 viewBox in 20x10 viewport, meet + xMidYMid -> centered 10px band.
        auto buf = morph_svg_detail::rasterizeSvg(20, 10, true, vb,
                                                  SvgAlignXMidYMid, false, shapes, white);
        px(buf, 20, 4, 5, p);
        CHECK(p[3] == 0);
        px(buf, 20, 5, 5, p);
        CHECK(near(p[0], 255) && near(p[3], 255));
        px(buf, 20, 14, 5, p);
        CHECK(near(p[0], 255) && near(p[3], 255));
        px(buf, 20, 15, 5, p);
        CHECK(p[3] == 0);
        // xMinYMin shifts to the left edge.
        buf = morph_svg_detail::rasterizeSvg(20, 10, true, vb,
                                             SvgAlignXMinYMin, false, shapes, white);
        px(buf, 20, 0, 5, p);
        CHECK(near(p[0], 255) && near(p[3], 255));
        px(buf, 20, 10, 5, p);
        CHECK(p[3] == 0);
        // None stretches non-uniformly to fill 20x10.
        buf = morph_svg_detail::rasterizeSvg(20, 10, true, vb,
                                             SvgAlignNone, false, shapes, white);
        px(buf, 20, 19, 9, p);
        CHECK(near(p[0], 255) && near(p[3], 255));
        // Slice scales up and clips the overflow.
        buf = morph_svg_detail::rasterizeSvg(20, 10, true, vb,
                                             SvgAlignXMidYMid, true, shapes, white);
        px(buf, 20, 0, 0, p);
        CHECK(near(p[0], 255) && near(p[3], 255));
        px(buf, 20, 19, 9, p);
        CHECK(near(p[0], 255) && near(p[3], 255));
    }

    // 5. Stroke: horizontal line at y=5, width 2 -> rows 4 and 5 filled.
    {
        SvgShape s;
        s.fill = SvgPaint::none();
        s.stroke = SvgPaint::color(1, 1, 1, 1);
        s.strokeWidth = 2.0f;
        s.path = {SvgCmd::move(0, 5), SvgCmd::line(10, 5)};
        std::vector<SvgShape> shapes{s};
        auto buf = morph_svg_detail::rasterizeSvg(10, 10, true, vb,
                                                  SvgAlignXMidYMid, false, shapes, white);
        px(buf, 10, 5, 1, p);
        CHECK(p[3] == 0);
        px(buf, 10, 5, 4, p);
        CHECK(near(p[3], 255));
        px(buf, 10, 5, 6, p);
        CHECK(p[3] == 0);
        px(buf, 10, 5, 5, p);
        CHECK(near(p[3], 255));
        // Butt caps stop at the path endpoint (x=0..10 inclusive fill).
        px(buf, 10, 0, 4, p);
        CHECK(near(p[3], 255));
    }

    // 6. Stroke under viewBox scaling: width 2 user in 2x viewport -> 4px band.
    {
        SvgShape s;
        s.fill = SvgPaint::none();
        s.stroke = SvgPaint::color(1, 1, 1, 1);
        s.strokeWidth = 2.0f;
        s.path = {SvgCmd::move(0, 5), SvgCmd::line(10, 5)};
        std::vector<SvgShape> shapes{s};
        auto buf = morph_svg_detail::rasterizeSvg(20, 20, true, vb,
                                                  SvgAlignXMidYMid, false, shapes, white);
        px(buf, 20, 10, 7, p);
        CHECK(p[3] == 0);
        px(buf, 20, 10, 8, p);
        CHECK(near(p[3], 255));
        px(buf, 20, 10, 11, p);
        CHECK(near(p[3], 255));
        px(buf, 20, 10, 12, p);
        CHECK(p[3] == 0);
    }

    // 7. Fill opacity + shape opacity compose to a single alpha.
    {
        SvgShape s = rectShape(0, 0, 10, 10, SvgPaint::color(1, 0, 0, 1));
        s.fillOpacity = 0.5f;
        s.opacity = 0.5f;
        std::vector<SvgShape> shapes{s};
        auto buf = morph_svg_detail::rasterizeSvg(10, 10, true, vb,
                                                  SvgAlignXMidYMid, false, shapes, white);
        px(buf, 10, 5, 5, p);
        CHECK(near(p[0], 255) && near(p[1], 0) && near(p[3], 64, 4));
    }

    // 8. Shape opacity with overlapping fill+stroke doesn't double-darken.
    {
        SvgShape s = rectShape(2, 2, 6, 6, SvgPaint::color(1, 0, 0, 1));
        s.stroke = SvgPaint::color(0, 0, 1, 1);
        s.strokeWidth = 2.0f;
        s.opacity = 0.5f;
        std::vector<SvgShape> shapes{s};
        auto buf = morph_svg_detail::rasterizeSvg(10, 10, true, vb,
                                                  SvgAlignXMidYMid, false, shapes, white);
        px(buf, 10, 2, 5, p); // stroke edge over fill -> still 50% overall
        CHECK(near(p[3], 128, 4));
    }

    // 9. Cubic curve renders (circle-ish path) with non-empty interior.
    {
        SvgShape s;
        s.fill = SvgPaint::color(0, 0, 1, 1);
        s.path = {
            SvgCmd::move(5, 0),
            SvgCmd::cubic(7.761f, 0, 10, 2.239f, 10, 5),
            SvgCmd::cubic(10, 7.761f, 7.761f, 10, 5, 10),
            SvgCmd::cubic(2.239f, 10, 0, 7.761f, 0, 5),
            SvgCmd::cubic(0, 2.239f, 2.239f, 0, 5, 0),
            SvgCmd::close(),
        };
        std::vector<SvgShape> shapes{s};
        auto buf = morph_svg_detail::rasterizeSvg(10, 10, true, vb,
                                                  SvgAlignXMidYMid, false, shapes, white);
        px(buf, 10, 5, 5, p);
        CHECK(near(p[2], 255) && near(p[3], 255));
        px(buf, 10, 0, 0, p);
        CHECK(p[3] == 0);
    }

    // 10. SvgNode: currentColor resolution, texture cache, invalidation,
    //     and TextureQuad display-list op.
    {
        FakeRenderer r;
        SvgNode node;
        node.x = 0; node.y = 0; node.w = 10; node.h = 10;
        node.setViewBox(0, 0, 10, 10);
        SvgShape s = rectShape(0, 0, 10, 10, SvgPaint::currentColor());
        node.shapes.push_back(s);
        node.style.color[0] = 0.0f; node.style.color[1] = 0.0f;
        node.style.color[2] = 1.0f; node.style.color[3] = 1.0f; // blue
        node.recordDisplayList(r);
        CHECK(r.createCalls == 1);
        CHECK(r.lastW == 10 && r.lastH == 10);
        CHECK(node.svgTexture != 0);
        px(r.lastPixels, 10, 5, 5, p);
        CHECK(near(p[0], 0) && near(p[1], 0) && near(p[2], 255) && near(p[3], 255));
        // Texture op carries white tint (node opacity is applied by flatten).
        bool hasTex = false;
        for (const auto& op : node.m_displayList) {
            if (op.type == DrawOp::TextureQuad) {
                hasTex = true;
                CHECK(op.texId == node.svgTexture);
                CHECK(op.r == 1.0f && op.g == 1.0f && op.b == 1.0f && op.a == 1.0f);
            }
        }
        CHECK(hasTex);
        // Same size + same effective color -> cache hit, no new texture.
        node.recordDisplayList(r);
        CHECK(r.createCalls == 1);
        CHECK(r.releaseCalls == 0);
        // Color change invalidates and releases the old texture.
        node.style.color[0] = 1.0f; node.style.color[1] = 0.0f;
        node.style.color[2] = 0.0f;
        node.recordDisplayList(r);
        CHECK(r.createCalls == 2);
        CHECK(r.releaseCalls == 1);
        px(r.lastPixels, 10, 5, 5, p);
        CHECK(near(p[0], 255) && near(p[1], 0) && near(p[2], 0) && near(p[3], 255));
        // Size change invalidates too.
        node.w = 20; node.h = 20;
        node.recordDisplayList(r);
        CHECK(r.createCalls == 3);
        CHECK(r.lastW == 20 && r.lastH == 20);
        // Executing the display list draws the cached texture with its tint.
        node.executeDisplayList(r);
        CHECK(r.drawCalls == 1);
        CHECK(r.drawnTex == node.svgTexture);
        CHECK(r.drawW == 20.0f && r.drawH == 20.0f);
        CHECK(r.drawTint[0] == 1.0f && r.drawTint[1] == 1.0f &&
              r.drawTint[2] == 1.0f && r.drawTint[3] == 1.0f);
    }

    std::printf("[svg] %d checks, %d failures\n", s_checks, s_failures);
    return s_failures == 0 ? 0 : 1;
}
