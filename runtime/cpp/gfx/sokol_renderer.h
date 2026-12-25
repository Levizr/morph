#pragma once
// SokolRenderer: a Renderer implementation over sokol_gfx.
//
// Phase 1 (this header): backend lifecycle + batched solid/textured quad
// recording and flushing through caller-supplied sg_pass objects. It is
// NOT wired into MorphWindow yet — windows are still created and driven by
// Morph's own OpenGL (flash/forge untouched) in every build until the
// Phase 2 wiring lands. What Phase 1 proves end-to-end: the vendored
// pinned sokol builds and links for the selected backend, and only for
// sokol-selected builds (MORPH_GFX_SOKOL gates the TU; see morph-build).
//
// The whole file is inside #ifdef MORPH_GFX_SOKOL: OpenGL-only builds
// never see this class, its symbols, or its strings.
#ifdef MORPH_GFX_SOKOL

#include "sokol_select.h"
#include "vendor/sokol/sokol_gfx.h"

#include <cstddef>
#include <string>
#include <unordered_map>
#include <vector>

#include "../core/renderer.h"

namespace morph::gfx {

// Backend lifecycle lives here too (declared in backend.h): sg_setup for
// the GLCORE parity backend, graceful false for backends that still need
// their per-OS environment glue (Phase 3).

class SokolRenderer : public Renderer
{
public:
    SokolRenderer() = default;
    ~SokolRenderer();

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
                         const float radii[4], float color[4]) override
    {
        (void)radii;
        drawRect(x, y, w, h, color);
    }
    // `tex` packs an sg_image id (see createTextureRGBA/loadTexture).
    // Tint is ignored in v1 (textured pipeline has no tint uniform yet).
    void drawTexture(unsigned int tex, float x, float y, float w, float h,
                     const float tint[4] = nullptr) override;
    void drawMesh(const float *verts, const unsigned int *idx, int count,
                  float color[4], float x, float y, float size) override
    {
        (void)verts; (void)idx; (void)count; (void)color; (void)x; (void)y; (void)size;
    }

    unsigned int loadTexture(const std::string &path, int &outW, int &outH) override;
    unsigned int createTextureRGBA(int w, int h, const unsigned char *rgba) override;
    void releaseDynamicTexture(unsigned int tex) override;

    // Flush the recorded batches into a caller-owned pass (swapchain pass
    // per window is Phase 2/3 glue; offscreen passes work today).
    // (fbW, fbH) is the target size in pixels — the projection is built
    // from it (top-left origin, y-down, matching Morph's GL path).
    void present(const sg_pass &pass, int fbW, int fbH);

    // Drop recorded draws without presenting (frame discarded).
    void discardFrame()
    {
        m_quads.clear();
        m_texQuads.clear();
        m_cmds.clear();
    }

private:
    struct QuadVert { float x, y, r, g, b, a; };
    struct TexVert { float x, y, u, v; };
    struct Cmd {
        bool textured;
        sg_image image;
        int firstVert;
        int vertCount;
    };
    struct OwnedImage { sg_image image; int w, h; };

    bool ensurePipelines();
    bool ensureBuffer(sg_buffer &buf, sg_buffer &staging, size_t &capacityVerts,
                      size_t needVerts, size_t vertBytes, const char *label);
    void appendQuad(float x, float y, float w, float h, float color[4]);
    void appendTexQuad(sg_image image, float x, float y, float w, float h);
    sg_view viewFor(sg_image image);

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
    float m_clear[4] = {0.0f, 0.0f, 0.0f, 1.0f};

    std::vector<QuadVert> m_quads;
    std::vector<TexVert> m_texQuads;
    std::vector<Cmd> m_cmds; // painter-ordered runs over m_quads/m_texQuads
    std::unordered_map<std::string, OwnedImage> m_imageCache;
    std::unordered_map<unsigned int, sg_image> m_dynamicImages; // by packed id
    std::unordered_map<unsigned int, sg_view> m_views;          // texture views by packed image id
};

} // namespace morph::gfx

#endif // MORPH_GFX_SOKOL
