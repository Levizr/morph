#pragma once
// SokolRenderer: a Renderer implementation over sokol_gfx.
//
// Phase 2 (this header): flash-style full redraw presents through this
// renderer when the compiled sokol backend is chain head
// (MORPH_GFX_SOKOL_FIRST + GLCORE — see MorphWindow::presentFrameSokol).
// Windows are still created by GLFW with a real GL context (which the
// GLCORE backend shares); Morph's own GLRenderer remains the fallback
// path in the same binary and drives layout/commit texture loading.
// Native backends (Metal/D3D11/Vulkan) still need their per-OS surface
// glue (Phase 3) before they can present like this.
//
// The whole file is inside #ifdef MORPH_GFX_SOKOL: OpenGL-only builds
// never see this class, its symbols, or its strings.
#ifdef MORPH_GFX_SOKOL

#include "sokol_select.h"
#include "vendor/sokol/sokol_gfx.h"

#include <array>
#include <cstddef>
#include <cstdint>
#include <memory>
#include <mutex>
#include <string>
#include <unordered_map>
#include <unordered_set>
#include <vector>

#include "../core/renderer.h"
struct GLFWwindow; // global fwd (native surface format probing only)
#ifdef MORPH_FEATURE_TEXT
#include <ft2build.h>
#include FT_FREETYPE_H
#endif
#ifdef MORPH_FEATURE_TRANSFORM
#include "../core/mat4.h"
#endif

namespace morph::gfx {

// Backend lifecycle lives here too (declared in backend.h): sg_setup for
// the GLCORE parity backend, graceful false for backends that still need
// their per-OS environment glue (Phase 3).

class SokolRenderer : public Renderer
{
public:
    SokolRenderer() = default;
    ~SokolRenderer();

    // GLCORE parity presents share the window context with Morph's
    // GLRenderer (which owns deferred texture records). When set,
    // imageForDraw() asks it to materialize pending handles before
    // wrapping. Null on every other backend/path.
    void setGlTextureSource(Renderer *src) { m_glSource = src; }
    // First window handle for native-environment format probing.
    void setProbeWindow(GLFWwindow *win) { m_probeWindow = win; }
    GLFWwindow *probeWindow() const { return m_probeWindow; }

    // sg_setup + pipeline/shader creation. False when the compiled
    // backend needs external environment objects (Metal/D3D11/WebGPU/
    // Vulkan glue) or has no shader source yet (Vulkan SPIR-V via
    // sokol-shdc is Phase 3).
    bool init();
    void shutdown();
    bool ready() const { return m_ready; }

    // --- Renderer interface (batched; flushed by present()) ---
    void clear() override;
    void setClearColor(float r, float g, float b, float a) override
    {
        m_clear[0] = r; m_clear[1] = g; m_clear[2] = b; m_clear[3] = a;
    }
    void drawRect(float x, float y, float w, float h, float color[4]) override;
    // v1: rounded corners fall back to a plain rect (the SDF quad shader
    // is a later phase; GLRenderer's instanced SDF path stays the
    // OpenGL-side reference).
    void drawRoundedRect(float x, float y, float w, float h,
                         const float radii[4], float color[4]) override;
    void drawBorderedRect(float x, float y, float w, float h,
                          float color[4], float borderWidth,
                          float borderColor[4]) override;
    void drawBorderedRoundedRect(float x, float y, float w, float h,
                                 const float radii[4], float color[4],
                                 float borderWidth,
                                 float borderColor[4]) override;
    void drawBorderRing(float x, float y, float w, float h,
                        const float radii[4], float borderWidth,
                        float borderColor[4], float mode = 0.0f,
                        float adjStart = -1.0f, float adjEnd = -1.0f) override;
    // Axis-aligned clip stack (CPU quad clipping at record time). Rounded
    // clips currently degrade to their rect (v1).
    void beginClip(float x, float y, float w, float h) override;
    void endClip() override;
    void beginRoundedClip(float x, float y, float w, float h, const float radii[4]) override
    {
        (void)radii;
        beginClip(x, y, w, h);
    }
    void endRoundedClip() override { endClip(); }

    void drawText(const std::string &text, float x, float y, float color[4],
                  TextAlign align = TextAlign::Left, float fontSize = 16,
                  CSS::FontWeight fontWeight = CSS::FontWeight::Normal,
                  bool centerInk = true, float letterSpacing = 0.0f) override;
    float measureTextWidth(const std::string &text, float fontSize,
                           CSS::FontWeight fontWeight,
                           float letterSpacing = 0.0f) override;
    // Font-natural line height (hhea height / unitsPerEm), mirroring
    // GLRenderer::lineHeightPx exactly — layout/paint/optical-centering
    // must agree or text drifts vertically vs the GL path.
    float lineHeightPx(float fontSize,
                       CSS::FontWeight fontWeight = CSS::FontWeight::Normal) override;
    // `tex` packs an sg_image id for sokol-owned images; under the GLCORE
    // parity backend it may also be a Morph GL texture id (wrapped — see
    // imageForDraw). Tint multiplies the sample (v1: baked per-vertex).
    void drawTexture(unsigned int tex, float x, float y, float w, float h,
                     const float tint[4] = nullptr) override;
    void drawMesh(const float *verts, const unsigned int *idx, int count,
                  float color[4], float x, float y, float size) override
    {
        (void)verts; (void)idx; (void)count; (void)color; (void)x; (void)y; (void)size;
    }

    unsigned int loadTexture(const std::string &path, int &outW, int &outH) override;
    unsigned int createTextureRGBA(int w, int h, const unsigned char *rgba) override;
    // sg_images are immutable: destroy + recreate (new id returned; the
    // registry stores it). Cached views of the old id are dropped.
    unsigned int updateTextureRGBA(unsigned int tex, int w, int h,
                                   const unsigned char *rgba) override;

    void releaseDynamicTexture(unsigned int tex) override;

#ifdef MORPH_FEATURE_GRADIENT
    // Strip-approximated gradients (linear slabs / radial rings); the
    // exact SDF gradient shader is a later phase. Border gradients and
    // conic gradients fall back to the solid fill.
    void drawGradRect(float x, float y, float w, float h,
                      const float radii[4], float color[4],
                      const BgGradient *grad, float borderWidth,
                      const float borderColor[4],
                      const BgGradient *borderGrad) override;
#endif
#ifdef MORPH_FEATURE_SHADOW
    // Soft-shadow approximation: expanded/shrunk translucent rects
    // (no blur falloff — the blurred SDF shadow pass is a later phase).
    void drawBoxShadow(float x, float y, float w, float h,
                       const float shapeXY[2], const float shapeWH[2],
                       const float radii[4],
                       const BoxShadow *shadows, int count, bool inset) override;
#endif
#ifdef MORPH_FEATURE_TRANSFORM
    // Model-path transforms baked per-vertex at record time (mirrors
    // GLRenderer's instance-model math on the CPU side).
    void pushTransform(const float m[16], float anchorX, float anchorY) override;
    void popTransform() override;
    bool transformStackActive() const override { return m_transformDepth > 0; }
    void pushScrollOffset(float dx, float dy) override;
    void popScrollOffset(float dx, float dy) override;
#endif

    // Flush the recorded batches into a caller-owned pass (swapchain pass
    // per window is Phase 2/3 glue; offscreen passes work today).
    // (fbW, fbH) is the target size in pixels — the projection is built
    // from it (top-left origin, y-down, matching Morph's GL path).
    void present(const sg_pass &pass, int fbW, int fbH);

    // Phased flush for multi-pass presents (forge retained surface):
    // prepareFrame (GL drain + ortho proj) → record nodes → uploadBatches
    // → drawBatches(pass, scissor) any number of times → commitBatches()
    // → discardFrame(). present() above is exactly this sequence with a
    // clear action and a single pass.
    void prepareFrame(int fbW, int fbH);
    bool uploadBatches();
    // scissor = {x, y, w, h} in pixels, top-left origin, or null.
    void drawBatches(const sg_pass &pass, const int *scissor);
    void commitBatches() { sg_commit(); }

    // Retained offscreen surface (forge): recreated on size change.
    // `recreated` reports a fresh allocation (callers force fullscreen).
    bool ensureSurfaceImage(int w, int h, bool *recreated);
    sg_image surfaceImage() const { return m_surfImage; }
    // Pass targeting the retained surface; depth is cleared only with a
    // CLEAR load (damage passes load color, ignore depth — pipelines
    // here have depth testing off).
    sg_pass surfacePass(sg_load_action load, const float clearColor[4]);
    // Retained-surface blit into a caller pass (own staging buffers:
    // write-transient after a copy from the raster staging buffer in
    // the same frame is rejected by sokol validation).
    void presentSurfaceBlit(const sg_pass &pass, int w, int h);

    // Drop recorded draws without presenting (frame discarded). Also
    // resets clip/transform stacks so a discarded frame can't leak
    // state into the next one.
    void discardFrame()
    {
        m_quads.clear();
        m_texQuads.clear();
        m_cmds.clear();
        m_clipStack.clear();
        m_clipStackHas.clear();
        m_hasClip = false;
#ifdef MORPH_FEATURE_TRANSFORM
        morph::mat4Identity(m_model);
        m_modelDepth = 0;
        m_transformDepth = 0;
        m_anchorX = 0.0f;
        m_anchorY = 0.0f;
#endif
    }

private:
    struct QuadVert { float x, y, r, g, b, a; };
    struct TexVert { float x, y, u, v, r, g, b, a; };
    struct Cmd {
        bool textured;
        sg_image image;
        int firstVert;
        int vertCount;
    };
    struct OwnedImage { sg_image image; int w, h; };

#ifdef MORPH_FEATURE_TEXT
    struct GlyphKey {
        uint32_t cp;
        int size;
        uint8_t weight;
        bool operator==(const GlyphKey &o) const
        {
            return cp == o.cp && size == o.size && weight == o.weight;
        }
    };
    struct GlyphKeyHash {
        size_t operator()(const GlyphKey &k) const noexcept
        {
            return (size_t(k.cp) * 1315423911u) ^ (size_t(k.size) << 8) ^ k.weight;
        }
    };
    struct Glyph {
        sg_image image{};
        float advance = 0.0f;
        int bearingX = 0, bearingY = 0, w = 0, h = 0;
        bool loaded = false;
    };
#endif

    bool ensurePipelines();
    bool ensureBuffer(sg_buffer &buf, sg_buffer &staging, size_t &capacityVerts,
                      size_t needVerts, size_t vertBytes, const char *label);
    // Deferred image records (mirrors GLRenderer's TextureRecord):
    // create/update/release run on the record thread and only touch CPU
    // state; the sg_image is materialized at present (flushPendingTextures
    // / first draw). Handles live above kSokolTexHandleBase so they can
    // never collide with packed sg_image ids or foreign GL names.
    struct ImageRecord
    {
        std::vector<unsigned char> pixels;
        int w = 0, h = 0;
        sg_image image{};
        bool uploaded = false;
        bool dead = false;
    };
    // Native-backend adoption of foreign (GLRenderer) records by value.
    // `gen` is the source's upload generation: same-size content updates
    // bump it, and adoption re-copies only then.
    bool materializeAdopted(unsigned int foreignTex, uint64_t gen,
                            const std::vector<unsigned char> &pixels, int w, int h);
    struct AdoptedEntry { std::shared_ptr<ImageRecord> rec; uint64_t gen = 0; };
    std::unordered_map<unsigned int, AdoptedEntry> m_adopted;
    static constexpr unsigned int kSokolTexHandleBase = 0x50000000u;
    bool materialize(unsigned int handle); // present thread only
    void flushPendingTextures() override;  // present thread only (no-op pre-init)
    void appendQuad(float x, float y, float w, float h, float color[4]);
    // Rounded-rect fill (polygon fan; the SDF shader is a later phase)
    // and ring strip between outer/inner rounded perimeters. Coords are
    // final (scroll already applied by callers, like drawRect).
    void appendRoundedRect(float x, float y, float w, float h,
                           const float radii[4], float color[4]);
    void appendRoundedRing(float x, float y, float w, float h,
                           const float radii[4], float borderWidth,
                           float color[4]);
    void pushSolidPoint(float x, float y, const float color[4]);
    void appendTexQuad(sg_image image, float x, float y, float w, float h,
                       const float tint[4]);
    sg_view viewFor(sg_image image);
    // Resolve a drawTexture() id to a drawable sg_image: sokol-owned ids
    // pass through; under GLCORE, Morph GL texture ids are wrapped once.
    sg_image imageForDraw(unsigned int tex);
#ifdef MORPH_FEATURE_TEXT
    FT_Face faceFor(int size, CSS::FontWeight weight);
    Glyph &glyphFor(uint32_t cp, int size, CSS::FontWeight weight);
    float advanceOf(uint32_t cp, int size, CSS::FontWeight weight);
    static std::vector<uint32_t> decodeUtf8(const std::string &text);
#endif
#ifdef MORPH_FEATURE_TRANSFORM
    void bakeVertex(float &x, float &y) const; // apply active model (if any)
#endif

    Renderer *m_glSource = nullptr;
    GLFWwindow *m_probeWindow = nullptr;
    bool m_ready = false;
    bool m_ownSetup = false; // this instance called sg_setup
    sg_shader m_solidShader{};
    sg_shader m_texShader{};
    sg_pipeline m_solidPipe{};
    sg_pipeline m_texPipe{};
    sg_sampler m_sampler{};
    sg_buffer m_solidBuf{};
    sg_buffer m_texBuf{};
    // Staging buffers for the write-transient + copy upload pattern
    // (the pinned sokol has no sg_update_buffer; see present()).
    sg_buffer m_solidStage{};
    sg_buffer m_texStage{};
    size_t m_solidCap = 0, m_texCap = 0; // in vertices
    float m_proj[16] = {1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1};
    // Uploaded projection (transposed copy on D3D11 — see prepareFrame).
    float m_projUpload[16] = {1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1};
    const float *m_projUploadPtr = m_proj;
    // Retained forge surface (color + depth), sized by ensureSurfaceImage.
    sg_image m_surfImage{};
    sg_image m_surfDepth{};
    sg_view m_surfColorView{};
    sg_view m_surfDepthView{};
    sg_buffer m_blitBuf{};
    sg_buffer m_blitStage{};
    sg_sampler m_blitSampler{}; // NEAREST: exact texel copy like glBlitFramebuffer
    int m_surfW = 0, m_surfH = 0;
    float m_clear[4] = {0.0f, 0.0f, 0.0f, 1.0f};

    std::vector<QuadVert> m_quads;
    std::vector<TexVert> m_texQuads;
    std::vector<Cmd> m_cmds; // painter-ordered runs over m_quads/m_texQuads
    std::unordered_map<std::string, OwnedImage> m_imageCache;
    std::unordered_map<unsigned int, sg_image> m_dynamicImages; // by packed id
    std::unordered_map<unsigned int, sg_view> m_views;          // texture views by packed image id
    struct GlWrapper { unsigned int glName = 0; sg_image image{}; };
    std::unordered_map<unsigned int, GlWrapper> m_glWrapped; // GLCORE: Morph handle -> {GL name, wrapper}

    // Deferred records (record thread creates/updates; present thread
    // materializes). Serialized by m_imageMutex.
    std::mutex m_imageMutex;
    std::unordered_map<unsigned int, std::shared_ptr<ImageRecord>> m_records;
    std::unordered_set<unsigned int> m_dynamicHandles;
    unsigned int m_nextHandle = kSokolTexHandleBase;

    // Current CPU clip rect (intersection of the beginClip stack; empty
    // stack = unclipped). Applied to quads at record time.
    bool m_hasClip = false;
    std::array<float, 4> m_clip{0.0f, 0.0f, 0.0f, 0.0f}; // x, y, w, h
    std::vector<std::array<float, 4>> m_clipStack;
    std::vector<char> m_clipStackHas;

#ifdef MORPH_FEATURE_TEXT
    FT_Library m_ft = nullptr;
    std::unordered_map<long long, FT_Face> m_faces; // (size,weight) -> face
    std::unordered_map<GlyphKey, Glyph, GlyphKeyHash> m_glyphs;
#endif

#ifdef MORPH_FEATURE_TRANSFORM
    // Mirrors GLRenderer's model stack (see gl_renderer.h applyModel).
    float m_model[16] = {1,0,0,0, 0,1,0,0, 0,0,1,0, 0,0,0,1};
    float m_modelStack[32][16];
    float m_anchorStackX[32], m_anchorStackY[32];
    float m_anchorX = 0.0f, m_anchorY = 0.0f;
    int m_modelDepth = 0;
    int m_transformDepth = 0;
#endif
};

} // namespace morph::gfx

#endif // MORPH_GFX_SOKOL
