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

struct InkBounds {
    int minX = 1000000, maxX = -1, minY = 1000000, maxY = -1;
    int count = 0;
};

static InkBounds inkBounds(const std::vector<uint8_t>& buf, int w, int h) {
    InkBounds b;
    for (int y = 0; y < h; ++y) {
        for (int x = 0; x < w; ++x) {
            size_t i = ((size_t)y * (size_t)w + (size_t)x) * 4;
            if (buf[i + 3] > 16) {
                if (x < b.minX) b.minX = x;
                if (x > b.maxX) b.maxX = x;
                if (y < b.minY) b.minY = y;
                if (y > b.maxY) b.maxY = y;
                ++b.count;
            }
        }
    }
    return b;
}

static SvgShape textShape(const std::string& content, float x, float y, float size,
                          SvgText::Anchor anchor = SvgText::Start) {
    SvgShape s;
    s.fill = SvgPaint::color(0, 0, 0, 1);
    s.hasText = true;
    s.text.content = content;
    s.text.fontSize = size;
    s.text.matrix[4] = x;
    s.text.matrix[5] = y;
    s.text.anchor = anchor;
    return s;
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
                                                  SvgAlignXMidYMid, false, shapes, {}, {}, {}, {}, white);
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
                                                  SvgAlignXMidYMid, false, shapes, {}, {}, {}, {}, white);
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
                                                  SvgAlignXMidYMid, false, shapes, {}, {}, {}, {}, white);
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
                                             SvgAlignXMidYMid, false, shapes, {}, {}, {}, {}, white);
        px(buf, 10, 5, 5, p);
        CHECK(near(p[1], 255) && near(p[3], 255));
    }

    // 4. viewBox + preserveAspectRatio meet/slice/no alignment.
    {
        std::vector<SvgShape> shapes{rectShape(0, 0, 10, 10, SvgPaint::color(1, 0, 0, 1))};
        // 10x10 viewBox in 20x10 viewport, meet + xMidYMid -> centered 10px band.
        auto buf = morph_svg_detail::rasterizeSvg(20, 10, true, vb,
                                                  SvgAlignXMidYMid, false, shapes, {}, {}, {}, {}, white);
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
                                             SvgAlignXMinYMin, false, shapes, {}, {}, {}, {}, white);
        px(buf, 20, 0, 5, p);
        CHECK(near(p[0], 255) && near(p[3], 255));
        px(buf, 20, 10, 5, p);
        CHECK(p[3] == 0);
        // None stretches non-uniformly to fill 20x10.
        buf = morph_svg_detail::rasterizeSvg(20, 10, true, vb,
                                             SvgAlignNone, false, shapes, {}, {}, {}, {}, white);
        px(buf, 20, 19, 9, p);
        CHECK(near(p[0], 255) && near(p[3], 255));
        // Slice scales up and clips the overflow.
        buf = morph_svg_detail::rasterizeSvg(20, 10, true, vb,
                                             SvgAlignXMidYMid, true, shapes, {}, {}, {}, {}, white);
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
                                                  SvgAlignXMidYMid, false, shapes, {}, {}, {}, {}, white);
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
                                                  SvgAlignXMidYMid, false, shapes, {}, {}, {}, {}, white);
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
                                                  SvgAlignXMidYMid, false, shapes, {}, {}, {}, {}, white);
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
                                                  SvgAlignXMidYMid, false, shapes, {}, {}, {}, {}, white);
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
                                                  SvgAlignXMidYMid, false, shapes, {}, {}, {}, {}, white);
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

    // 10b. SVG-as-image context: currentColor is sealed from the host
    // page (initial color, no cache invalidation on host color change),
    // and intrinsic size derives the missing layout dimension.
    {
        FakeRenderer r;
        SvgNode sealed;
        sealed.imageContext = true;
        sealed.x = 0; sealed.y = 0; sealed.w = 10; sealed.h = 10;
        sealed.setViewBox(0, 0, 10, 10);
        sealed.shapes.push_back(rectShape(0, 0, 10, 10, SvgPaint::currentColor()));
        sealed.style.color[0] = 0.0f; sealed.style.color[1] = 0.0f;
        sealed.style.color[2] = 1.0f; sealed.style.color[3] = 1.0f; // host blue
        sealed.recordDisplayList(r);
        CHECK(r.createCalls == 1);
        px(r.lastPixels, 10, 5, 5, p);
        CHECK(near(p[0], 0) && near(p[1], 0) && near(p[2], 0) && near(p[3], 255));
        // Host color changes cannot repaint a sealed document.
        sealed.style.color[0] = 1.0f; sealed.style.color[2] = 0.0f;
        sealed.recordDisplayList(r);
        CHECK(r.createCalls == 1);

        // Intrinsic sizing: neither dimension -> intrinsic box.
        SvgNode sized;
        sized.imageContext = true;
        sized.intrinsicW = 24.0f;
        sized.intrinsicH = 12.0f;
        sized.layout(0, 0, 800, 600, &r);
        CHECK(near((int)std::lround(sized.w), 24));
        CHECK(near((int)std::lround(sized.h), 12));
        // One declared dimension -> aspect-derived counterpart.
        SvgNode half;
        half.imageContext = true;
        half.intrinsicW = 24.0f;
        half.intrinsicH = 12.0f;
        half.style.explicitWidth.value = 48.0f;
        half.style.explicitWidth.unit = LengthUnit::Px;
        half.layout(0, 0, 800, 600, &r);
        CHECK(near((int)std::lround(half.w), 48));
        CHECK(near((int)std::lround(half.h), 24));
    }

    // 11. Masks: luminance, alpha, and region clipping.
    {
        auto rectCmds = [](float x, float y, float w, float h) {
            return std::vector<SvgCmd>{
                SvgCmd::move(x, y), SvgCmd::line(x + w, y),
                SvgCmd::line(x + w, y + h), SvgCmd::line(x, y + h),
                SvgCmd::close(),
            };
        };
        SvgShape base = rectShape(0, 0, 10, 10, SvgPaint::color(1, 0, 0, 1));
        SvgMask lum;
        lum.luminance = true;
        lum.region = rectCmds(0, 0, 10, 10);
        lum.shapes = {rectShape(0, 0, 5, 10, SvgPaint::color(1, 1, 1, 1))};
        base.masks = {0};
        auto buf = morph_svg_detail::rasterizeSvg(
            10, 10, true, vb, SvgAlignXMidYMid, false, {base}, {}, {}, {lum}, {}, white);
        px(buf, 10, 2, 5, p);
        CHECK(near(p[0], 255) && near(p[3], 255));
        px(buf, 10, 7, 5, p);
        CHECK(p[3] == 0);

        // Mid-gray luminance mask yields ~50% alpha.
        SvgMask gray = lum;
        gray.shapes = {rectShape(0, 0, 10, 10, SvgPaint::color(0.5f, 0.5f, 0.5f, 1))};
        buf = morph_svg_detail::rasterizeSvg(
            10, 10, true, vb, SvgAlignXMidYMid, false, {base}, {}, {}, {gray}, {}, white);
        px(buf, 10, 5, 5, p);
        CHECK(near(p[3], 128, 4));

        // Alpha mask ignores color luminance and uses alpha only.
        SvgMask alpha;
        alpha.luminance = false;
        alpha.region = rectCmds(0, 0, 10, 10);
        alpha.shapes = {rectShape(0, 0, 10, 10, SvgPaint::color(0, 0, 0, 0.5f))};
        buf = morph_svg_detail::rasterizeSvg(
            10, 10, true, vb, SvgAlignXMidYMid, false, {base}, {}, {}, {alpha}, {}, white);
        px(buf, 10, 5, 5, p);
        CHECK(near(p[3], 128, 4));

        // Mask region clips away content outside it.
        SvgMask region = lum;
        region.region = rectCmds(0, 0, 3, 10);
        region.shapes = {rectShape(0, 0, 10, 10, SvgPaint::color(1, 1, 1, 1))};
        buf = morph_svg_detail::rasterizeSvg(
            10, 10, true, vb, SvgAlignXMidYMid, false, {base}, {}, {}, {region}, {}, white);
        px(buf, 10, 1, 5, p);
        CHECK(near(p[3], 255));
        px(buf, 10, 6, 5, p);
        CHECK(p[3] == 0);
    }

    // 12. Patterns: tile wrap and pattern matrix transform.
    {
        float patVb[4] = {0, 0, 20, 10};
        SvgPattern pat;
        pat.width = 10.0f;
        pat.height = 10.0f;
        pat.shapes = {rectShape(0, 0, 5, 10, SvgPaint::color(0, 1, 0, 1))};
        SvgShape s = rectShape(0, 0, 20, 10, SvgPaint::pattern(0));
        auto buf = morph_svg_detail::rasterizeSvg(
            20, 10, true, patVb, SvgAlignXMidYMid, false, {s}, {}, {}, {}, {pat}, white);
        px(buf, 20, 2, 5, p);
        CHECK(near(p[1], 255) && near(p[3], 255));
        px(buf, 20, 7, 5, p);
        CHECK(p[3] == 0);
        px(buf, 20, 12, 5, p);
        CHECK(near(p[1], 255) && near(p[3], 255));
        // Translate pattern tile by 5 -> green now fills second half.
        pat.matrix[4] = 5.0f;
        buf = morph_svg_detail::rasterizeSvg(
            20, 10, true, patVb, SvgAlignXMidYMid, false, {s}, {}, {}, {}, {pat}, white);
        px(buf, 20, 2, 5, p);
        CHECK(p[3] == 0);
        px(buf, 20, 7, 5, p);
        CHECK(near(p[1], 255) && near(p[3], 255));
    }

    // 13. Text: FreeType/HarfBuzz outline expansion, anchors, textLength.
    {
        float tvb[4] = {0, 0, 120, 60};
        SvgShape t = textShape("H", 10, 40, 30);
        auto buf = morph_svg_detail::rasterizeSvg(
            120, 60, true, tvb, SvgAlignXMidYMid, false, {t}, {}, {}, {}, {}, white);
        InkBounds b = inkBounds(buf, 120, 60);
        CHECK(b.count > 30);
        CHECK(b.minX >= 9 && b.maxX <= 55);
        CHECK(b.minY >= 5 && b.maxY <= 41);
        px(buf, 120, 5, 20, p);
        CHECK(p[3] == 0);
        px(buf, 120, 90, 40, p);
        CHECK(p[3] == 0);
        // Ink is opaque black on the foreground.
        px(buf, 120, b.minX + 2, (b.minY + b.maxY) / 2, p);
        CHECK(p[3] > 200);
        CHECK(near(p[0], 0) && near(p[1], 0) && near(p[2], 0));

        // Middle anchor centers the run on x=60.
        SvgShape tm = textShape("H", 60, 40, 30, SvgText::Middle);
        buf = morph_svg_detail::rasterizeSvg(
            120, 60, true, tvb, SvgAlignXMidYMid, false, {tm}, {}, {}, {}, {}, white);
        InkBounds bm = inkBounds(buf, 120, 60);
        CHECK(bm.count > 30);
        CHECK(bm.minX < 60 && bm.maxX >= 55);
        float mid = (float)(bm.minX + bm.maxX) * 0.5f;
        CHECK(std::fabs(mid - 59.5f) <= 3.0f);

        // End anchor puts the run to the left of x=110.
        SvgShape te = textShape("H", 110, 40, 30, SvgText::End);
        buf = morph_svg_detail::rasterizeSvg(
            120, 60, true, tvb, SvgAlignXMidYMid, false, {te}, {}, {}, {}, {}, white);
        InkBounds be = inkBounds(buf, 120, 60);
        CHECK(be.count > 30);
        CHECK(be.maxX <= 110 && be.minX >= 70);

        // textLength stretching: spacing keeps glyph ink size, while
        // spacingAndGlyphs scales the glyphs horizontally.
        SvgShape natural = textShape("HH", 10, 40, 30);
        buf = morph_svg_detail::rasterizeSvg(
            140, 60, true, tvb, SvgAlignXMidYMid, false, {natural}, {}, {}, {}, {}, white);
        InkBounds bn = inkBounds(buf, 140, 60);

        SvgShape spacing = textShape("HH", 10, 40, 30);
        spacing.text.hasTextLength = true;
        spacing.text.textLength = 100.0f;
        buf = morph_svg_detail::rasterizeSvg(
            140, 60, true, tvb, SvgAlignXMidYMid, false, {spacing}, {}, {}, {}, {}, white);
        InkBounds bs = inkBounds(buf, 140, 60);
        CHECK(bs.count > (int)((float)bn.count * 0.9f) &&
              bs.count < (int)((float)bn.count * 1.1f));
        CHECK(bs.maxX > bn.maxX + 30);

        SvgShape glyphs = spacing;
        glyphs.text.adjustGlyphs = true;
        buf = morph_svg_detail::rasterizeSvg(
            140, 60, true, tvb, SvgAlignXMidYMid, false, {glyphs}, {}, {}, {}, {}, white);
        InkBounds bg = inkBounds(buf, 140, 60);
        CHECK(bg.maxX > bn.maxX + 30);
        CHECK(bg.count > (int)((float)bs.count * 1.3f));

        // Bold selects the bold face and still expands to ink.
        SvgShape bold = textShape("H", 10, 40, 30);
        bold.text.bold = true;
        buf = morph_svg_detail::rasterizeSvg(
            120, 60, true, tvb, SvgAlignXMidYMid, false, {bold}, {}, {}, {}, {}, white);
        CHECK(inkBounds(buf, 120, 60).count > 30);

        // Stroke-only text paints through the normal stroke pipeline.
        SvgShape outlined = textShape("H", 10, 40, 30);
        outlined.fill = SvgPaint::none();
        outlined.stroke = SvgPaint::color(1, 0, 0, 1);
        outlined.strokeWidth = 1.0f;
        buf = morph_svg_detail::rasterizeSvg(
            120, 60, true, tvb, SvgAlignXMidYMid, false, {outlined}, {}, {}, {}, {}, white);
        InkBounds bo = inkBounds(buf, 120, 60);
        CHECK(bo.count > 20);
    }

    // 14. Raster <image>: data URI decode, preserveAspectRatio, clip, file.
    {
        const std::string png =
            "data:image/png;base64,"
            "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAEklEQVR42mP4z8DwHwyBNBgAAEnICfcD2WTxAAAAAElFTkSuQmCC";
        // Stretch (align None): 2x2 image into 4x4 -> four solid quadrants.
        SvgImage img;
        img.href = png;
        img.width = 4.0f;
        img.height = 4.0f;
        img.matrix[0] = 4.0f;
        img.matrix[3] = 4.0f;
        img.preserveAlign = SvgAlignNone;
        SvgShape ish = rectShape(0, 0, 4, 4, SvgPaint::image(0));
        float ivb[4] = {0, 0, 4, 4};
        auto buf = morph_svg_detail::rasterizeSvg(
            4, 4, true, ivb, SvgAlignXMidYMid, false, {ish}, {}, {}, {}, {}, white, {img});
        px(buf, 4, 0, 0, p);
        CHECK(near(p[0], 255) && near(p[1], 0) && near(p[2], 0) && near(p[3], 255));
        px(buf, 4, 3, 0, p);
        CHECK(near(p[0], 0) && near(p[1], 255) && near(p[2], 0) && near(p[3], 255));
        px(buf, 4, 0, 3, p);
        CHECK(near(p[0], 0) && near(p[1], 0) && near(p[2], 255) && near(p[3], 255));
        px(buf, 4, 3, 3, p);
        CHECK(near(p[0], 255) && near(p[1], 255) && near(p[2], 255) && near(p[3], 255));

        // Shape opacity applies to the decoded image.
        ish.opacity = 0.5f;
        buf = morph_svg_detail::rasterizeSvg(
            4, 4, true, ivb, SvgAlignXMidYMid, false, {ish}, {}, {}, {}, {}, white, {img});
        px(buf, 4, 0, 0, p);
        CHECK(near(p[0], 255) && near(p[1], 0) && near(p[3], 128, 4));
        ish.opacity = 1.0f;

        // Clip index masks the right half of the image shape.
        SvgClipShape half;
        half.path = rectShape(0, 0, 2, 4, SvgPaint::color(0, 0, 0, 1)).path;
        ish.clips = {0};
        buf = morph_svg_detail::rasterizeSvg(
            4, 4, true, ivb, SvgAlignXMidYMid, false, {ish}, {}, {{half}}, {}, {}, white,
            {img});
        px(buf, 4, 0, 0, p);
        CHECK(near(p[0], 255) && near(p[3], 255));
        px(buf, 4, 3, 0, p);
        CHECK(p[3] == 0);
        ish.clips.clear();

        // Meet xMidYMid letterboxes a 2x2 image into an 8x4 viewport.
        SvgImage meet;
        meet.href = png;
        meet.width = 8.0f;
        meet.height = 4.0f;
        meet.matrix[0] = 8.0f;
        meet.matrix[3] = 4.0f;
        meet.preserveAlign = SvgAlignXMidYMid;
        SvgShape msh = rectShape(0, 0, 8, 4, SvgPaint::image(0));
        float mvb[4] = {0, 0, 8, 4};
        buf = morph_svg_detail::rasterizeSvg(
            8, 4, true, mvb, SvgAlignXMidYMid, false, {msh}, {}, {}, {}, {}, white, {meet});
        px(buf, 8, 1, 1, p);
        CHECK(p[3] == 0);
        px(buf, 8, 2, 0, p);
        CHECK(near(p[0], 255) && near(p[1], 0) && near(p[3], 255));
        px(buf, 8, 5, 0, p);
        CHECK(near(p[0], 0) && near(p[1], 255) && near(p[3], 255));
        px(buf, 8, 6, 0, p);
        CHECK(p[3] == 0);
        px(buf, 8, 2, 3, p);
        CHECK(near(p[2], 255) && near(p[3], 255));
        px(buf, 8, 5, 3, p);
        CHECK(near(p[0], 255) && near(p[1], 255) && near(p[2], 255) && near(p[3], 255));

        // Slice xMinYMin fills an 8x2 viewport with the top of the image,
        // clipped to the viewport bounds.
        SvgImage slice;
        slice.href = png;
        slice.width = 8.0f;
        slice.height = 2.0f;
        slice.matrix[0] = 8.0f;
        slice.matrix[3] = 2.0f;
        slice.preserveAlign = SvgAlignXMinYMin;
        slice.preserveSlice = true;
        SvgShape ssh = rectShape(0, 0, 8, 2, SvgPaint::image(0));
        float svb[4] = {0, 0, 8, 2};
        buf = morph_svg_detail::rasterizeSvg(
            8, 2, true, svb, SvgAlignXMidYMid, false, {ssh}, {}, {}, {}, {}, white, {slice});
        px(buf, 8, 0, 0, p);
        CHECK(near(p[0], 255) && near(p[1], 0) && near(p[3], 255));
        px(buf, 8, 7, 0, p);
        CHECK(near(p[0], 0) && near(p[1], 255) && near(p[3], 255));
        px(buf, 8, 0, 1, p);
        CHECK(p[0] > 220 && p[3] == 255);
        px(buf, 8, 7, 1, p);
        CHECK(p[1] > 220 && p[3] == 255);

        // Local file href decodes through stb_image too (PPM, no data URI).
        const char* path = "/tmp/morph_svg_test_img.ppm";
        if (FILE* f = std::fopen(path, "wb")) {
            std::fputs("P6\n2 2\n255\n", f);
            const unsigned char raw[] = {255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255};
            std::fwrite(raw, 1, sizeof(raw), f);
            std::fclose(f);
            SvgImage fileImg;
            fileImg.href = path;
            fileImg.width = 2.0f;
            fileImg.height = 2.0f;
            fileImg.matrix[0] = 2.0f;
            fileImg.matrix[3] = 2.0f;
            fileImg.preserveAlign = SvgAlignNone;
            SvgShape fsh = rectShape(0, 0, 2, 2, SvgPaint::image(0));
            float fvb[4] = {0, 0, 2, 2};
            buf = morph_svg_detail::rasterizeSvg(
                2, 2, true, fvb, SvgAlignXMidYMid, false, {fsh}, {}, {}, {}, {}, white,
                {fileImg});
            px(buf, 2, 0, 0, p);
            CHECK(near(p[0], 255) && near(p[1], 0) && near(p[3], 255));
            px(buf, 2, 1, 1, p);
            CHECK(near(p[0], 255) && near(p[1], 255) && near(p[2], 255) && near(p[3], 255));
            std::remove(path);
        }
    }

    // 13. Phase 2: CSS animation of fill/opacity/transform on SVG elements.
    {
#ifdef MORPH_FEATURE_SVG_ANIMATE_CSS
        morphClearKeyframes();
        morphAddKeyframe("fadeFill", 0.0f, {{KeyframeProperty::Fill, {}, "#ff0000"}});
        morphAddKeyframe("fadeFill", 1.0f, {{KeyframeProperty::Fill, {}, "#0000ff"}});
        morphAddKeyframe("fadeOp", 0.0f, {{KeyframeProperty::Opacity, {0.0f, 0, 0, 0}, ""}});
        morphAddKeyframe("fadeOp", 1.0f, {{KeyframeProperty::Opacity, {1.0f, 0, 0, 0}, ""}});
        morphAddKeyframe("spin90", 0.0f, {{KeyframeProperty::Transform, {}, "rotate(0deg)"}});
        morphAddKeyframe("spin90", 1.0f, {{KeyframeProperty::Transform, {}, "rotate(90deg)"}});

        auto entry = [](uint32_t el, bool root) {
            SvgChainEntry e;
            e.element = el;
            e.isRoot = root;
            return e;
        };
        auto nearF = [](float a, float b) { return std::abs(a - b) < 1e-3f; };

        // Fill + opacity sampling; base shapes stay immutable.
        {
            SvgNode node;
            node.w = 100; node.h = 100;
            SvgShape s = rectShape(0, 0, 10, 10, SvgPaint::color(1, 0, 0, 1));
            s.chain = {entry(0, true), entry(1, false)};
            node.shapes = {s};
            SvgElementAnim rootEl;
            SvgElementAnim rectEl;
            SvgAnimConfig fillAnim;
            fillAnim.name = "fadeFill";
            fillAnim.duration = 2.0f;
            fillAnim.iterations = 1.0f;
            fillAnim.easing = 0;
            fillAnim.fillMode = 1;  // forwards
            SvgAnimConfig opAnim;
            opAnim.name = "fadeOp";
            opAnim.duration = 2.0f;
            opAnim.iterations = 1.0f;
            opAnim.easing = 0;
            opAnim.fillMode = 1;
            rectEl.animations = {fillAnim, opAnim};
            node.elements = {rootEl, rectEl};
            node.update(1.0f);  // halfway (linear): purple at 50% opacity
            CHECK(node.svgEffActive);
            CHECK(node.effShapes[0].fill.kind == SvgPaint::Color);
            CHECK(nearF(node.effShapes[0].fill.r, 0.5f));
            CHECK(nearF(node.effShapes[0].fill.b, 0.5f));
            CHECK(nearF(node.effShapes[0].opacity, 0.5f));
            CHECK(nearF(node.shapes[0].opacity, 1.0f));
            node.update(1.0f);  // finished, fill forwards holds blue/opaque
            CHECK(nearF(node.effShapes[0].fill.b, 1.0f));
            CHECK(nearF(node.effShapes[0].opacity, 1.0f));
            CHECK(node.shapes[0].fill.r == 1.0f && node.shapes[0].fill.b == 0.0f);
        }

        // Transform rotation about the fill-box center (origin 30,35).
        {
            SvgNode node;
            node.w = 100; node.h = 100;
            SvgShape s = rectShape(10, 20, 40, 30, SvgPaint::color(1, 0, 0, 1));
            SvgChainEntry leaf = entry(1, false);
            leaf.origin[0] = 30.0f;
            leaf.origin[1] = 35.0f;
            leaf.refSize[0] = 40.0f;
            leaf.refSize[1] = 30.0f;
            s.chain = {entry(0, true), leaf};
            node.shapes = {s};
            SvgElementAnim rootEl;
            SvgElementAnim rectEl;
            SvgAnimConfig spin;
            spin.name = "spin90";
            spin.duration = 1.0f;
            spin.iterations = 1.0f;
            spin.easing = 0;
            spin.fillMode = 1;
            rectEl.animations = {spin};
            node.elements = {rootEl, rectEl};
            node.update(1.0f);
            const SvgCmd& first = node.effShapes[0].path[0];
            CHECK(first.type == SvgCmd::Move);
            CHECK(nearF(first.x, 45.0f) && nearF(first.y, 15.0f));
            CHECK(node.shapes[0].path[0].x == 10.0f && node.shapes[0].path[0].y == 20.0f);
        }

        // Hover transition on fill via shape hit-testing.
        {
            SvgNode node;
            node.w = 100; node.h = 100;
            node.x = 0; node.y = 0;
            SvgShape s = rectShape(0, 0, 100, 100, SvgPaint::color(1, 0, 0, 1));
            s.chain = {entry(0, true), entry(1, false)};
            node.shapes = {s};
            SvgElementAnim rootEl;
            SvgElementAnim rectEl;
            rectEl.transitionDuration = 1.0f;
            rectEl.transitionEasing = 0;  // linear
            rectEl.hover.hasFill = true;
            rectEl.hover.fill = SvgPaint::color(0, 0, 1, 1);
            node.elements = {rootEl, rectEl};
            MorphNode* hit = node.hitTest(50.0f, 50.0f);
            CHECK(hit == &node);
            CHECK(node.svgHoveredShape == 0);
            node.update(0.5f);
            CHECK(node.effShapes[0].fill.r > 0.4f && node.effShapes[0].fill.r < 0.6f);
            CHECK(node.effShapes[0].fill.b > 0.4f && node.effShapes[0].fill.b < 0.6f);
            node.update(0.5f);
            CHECK(nearF(node.effShapes[0].fill.b, 1.0f));
        }
#endif // MORPH_FEATURE_SVG_ANIMATE_CSS
    }

    std::printf("[svg] %d checks, %d failures\n", s_checks, s_failures);
    return s_failures == 0 ? 0 : 1;
}
