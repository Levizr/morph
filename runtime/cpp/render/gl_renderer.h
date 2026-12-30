#pragma once
#include "vendor/glad/glad.h"
#include <vector>
#include <memory>
#include <atomic>
#include <mutex>
#include <array>
#include <unordered_map>
#include <unordered_set>
#include <cstring>
#include <cmath>
#include "../core/renderer.h"
#include "../core/draw_op.h"
#include "shader.h"
#ifdef MORPH_FEATURE_TRANSFORM
#include "../core/mat4.h"
#endif

#ifdef MORPH_FEATURE_IMAGE
#include "../vendor/stb_image.h"
#endif

#ifdef MORPH_FEATURE_TEXT
#include <ft2build.h>
#include FT_FREETYPE_H
#ifdef MORPH_FEATURE_HARFBUZZ
#include <hb.h>
#include <hb-ft.h>
#endif
#include <cstdio>
#include <string>

#include "font_candidates.h"
#endif

class GLRenderer : public Renderer
{
public:
    struct Instance
    {
        float x, y, w, h;
        float r, g, b, a;
        // Per-corner radii, clockwise from top-left (TL TR BR BL).
        float radii[4];
        float borderWidth;
        float br, bg, bb, ba;
        float borderOnly;
        // Ring side + style packed as side * 16 + style, where side is
        // 0 = full ring, 1 = top, 2 = right, 3 = bottom, 4 = left and
        // style is the CSS::BorderStyle value (0 = none, 1 = solid,
        // 2 = dotted, 3 = dashed, ...). 0.0 keeps today's solid ring.
        float borderMode;
        // Adjacent side widths at the ring's start/end corners (pattern
        // order) for true miter diagonals. Negative resolves to the
        // ring's own width (uniform ring).
        float borderAdjS;
        float borderAdjE;
#ifdef MORPH_FEATURE_TRANSFORM
        float model[16];
#endif
    };

#ifdef MORPH_FEATURE_TEXT
    struct TextInstance
    {
        float x, y, w, h;
        float u1, v1, u2, v2;
        float r, g, b, a;
        float isColor; // 0.0 = R8 atlas, 1.0 = RGBA atlas
#ifdef MORPH_FEATURE_TRANSFORM
        float model[16];
#endif
    };

    struct FontAtlas; // forward decl

    struct ShapedGlyph
    {
        unsigned int glyphIndex; // FT glyph index from HarfBuzz
        float ax, ay;            // advance
        float dx, dy;            // offset
        unsigned int codepoint;  // original Unicode codepoint
    };

    struct GlyphInfo
    {
        float ax, ay;
        float bx, by;
        float gw, gh;
        int px = 0, py = 0; // pixel position in source atlas
        bool isColor = false;
        float emojiScale = 1.0f; // scale factor for color emoji glyphs
        // True when pixels live in the emoji atlas (never a raw pointer:
        // map inserts can rehash and move every FontAtlas).
        bool emojiRouted = false;
    };

    struct FontAtlas
    {
        GLuint textureR8 = 0;
        GLuint textureRGBA = 0;
        int w = 2048, h = 2048;
        int fontSize = 0;

        // Row-packing state for R8 atlas
        int r8CursorX = 0, r8CursorY = 0, r8RowH = 0;
        // Row-packing state for RGBA atlas
        int rgbaCursorX = 0, rgbaCursorY = 0, rgbaRowH = 0;

        // Pixel buffers for incremental upload
        std::vector<unsigned char> r8Pixels;
        std::vector<unsigned char> rgbaPixels;

        // Deferred GPU upload state (Step 1 of render-thread present):
        // CPU pixels are authoritative; rasterization (layout/draw
        // record) never touches GL for atlases. Dirty glyph rects and
        // full-upload needs (texture creation / atlas grow) are
        // recorded here and flushed by uploadPendingAtlas() from
        // flush() before the batch that binds the texture.
        struct DirtyRect { int x = 0, y = 0, w = 0, h = 0; };
        std::vector<DirtyRect> r8DirtyRects;
        std::vector<DirtyRect> rgbaDirtyRects;
        bool r8NeedsFullUpload = false;
        bool rgbaNeedsFullUpload = false;

        // Glyphs keyed by Unicode codepoint
        std::unordered_map<unsigned int, GlyphInfo> glyphs;

        // Is this a color (RGBA) atlas vs grayscale (R8)?
        bool isColor = false;

        // Actual strike height for color emoji bitmap fonts (0 if outline font)
        int actualStrikeHeight = 0;

        // Font handles: FreeType always; HarfBuzz only when the app
        // shapes complex content (emoji/complex scripts/dynamic text).
#ifdef MORPH_FEATURE_HARFBUZZ
        hb_font_t *hbFont = nullptr;
#endif
        FT_Face ftFace = nullptr;
    };
#endif

#if defined(MORPH_FEATURE_IMAGE) || defined(MORPH_FEATURE_SVG)
    struct ImageInstance
    {
        float x, y, w, h;
        float u1, v1, u2, v2;
        float tintR, tintG, tintB, tintA;
#ifdef MORPH_FEATURE_TRANSFORM
        float model[16];
#endif
    };
#endif

#if defined(MORPH_FEATURE_IMAGE) || defined(MORPH_FEATURE_SVG)
    // CPU-authoritative pending texture (render-thread step 2): pixels
    // live here from decode/create until flush() uploads them, so
    // loadTexture/createTextureRGBA during layout/record issue no GL.
    // Renderer-owned textures are handed out as opaque handles from a
    // reserved range (>= kTexHandleBase); `drawTexture` resolves the
    // handle to this record when the batch is created, and flush()
    // uploads + binds `tex`. Foreign GL names (forge tile pool,
    // already uploaded) pass through untouched with pending == null.
    // `kind` selects the exact legacy texture parameters: 0 = decoded
    // image (mipmaps + LOD bias), 1 = dynamic RGBA (linear, no mips).
    struct TextureRecord
    {
        std::vector<unsigned char> pixels;
        int w = 0, h = 0;
        GLuint tex = 0;
        bool uploaded = false;
        bool dead = false; // released before/after upload: flush skips it
        int kind = 0;
        uint64_t gen = 1; // bumped on every pixel replacement
    };
    static constexpr unsigned int kTexHandleBase = 0x40000000u;
#endif

    // One contiguous run of same-kind draws. The batch list is kept in
    // painter order: a quad drawn after text must not be reordered ahead of
    // it (or the text would cover a later overlay). Only consecutive draws
    // of the same kind/key merge, so instance order inside a run is the
    // caller's order.
    struct Batch
    {
        enum class Kind
        {
            Quad,
            Text,
            Image,
        };

        Kind kind = Kind::Quad;
        std::vector<Instance> quads;
#ifdef MORPH_FEATURE_TEXT
        int textSize = 0;
        CSS::FontWeight textWeight = CSS::FontWeight::Normal;
        std::vector<TextInstance> text;
#endif
#if defined(MORPH_FEATURE_IMAGE) || defined(MORPH_FEATURE_SVG)
        // Record-time key: the handle/raw name passed to drawTexture.
        // `pending` is non-null exactly when `texture` is one of this
        // renderer's handles; flush() replaces it with pending->tex.
        GLuint texture = 0;
        std::shared_ptr<TextureRecord> pending;
        std::vector<ImageInstance> images;
#endif
    };

private:
    // Quad batch
    GLuint m_vao = 0, m_vbo = 0, m_ibo = 0, m_instVBO = 0;
    GLuint m_shader = 0;
    GLint m_uProj = -1;
    GLint m_uStencilMode = -1;
    int m_stencilClipDepth = 0;
    // Draw counters are atomic: with a render-thread presenter the
    // presenting thread increments while the committing thread reads
    // (prevDraws) and resets per commit.
    std::atomic<int> m_drawCalls{0};
    // Per-kind submission counters since resetDrawCalls() (the
    // MORPH_PERF present line breaks the total down by kind so
    // flush-heavy frames are visible: gradients/shadows/clips each
    // force a flush of the batched kinds before drawing).
    std::atomic<int> m_quadDraws{0}, m_textDraws{0}, m_imageDraws{0};
    std::atomic<int> m_gradDraws{0}, m_shadowDraws{0}, m_clipDraws{0};
    std::atomic<int> m_flushCalls{0};
    // Ring-upload state per instanced VBO (capacity/offset): batches
    // upload into a large persistent storage and wrap (orphan via
    // glBufferData) only when full, instead of a fresh allocation
    // per batch. In-flight draws keep the orphaned storage alive.
    size_t m_instCap = 0, m_instOff = 0;
    size_t m_textCap = 0, m_textOff = 0;
    size_t m_imgCap = 0, m_imgOff = 0;
    // Returns the byte base the data was written at. Instance
    // attribute bases are applied per draw by the bind*InstAttribs
    // helpers (glVertexAttribPointer re-spec with the ring base):
    // glDrawElementsInstanced's offset parameter indexes the
    // ELEMENT buffer, not instance data. Specs mirror the
    // create*Buffers lists — keep in sync.
    size_t ringUpload(GLuint vbo, const void* data, size_t bytes,
                      size_t& cap, size_t& off);
    void bindQuadInstAttribs(size_t base);
    void bindTextInstAttribs(size_t base);
    void bindImageInstAttribs(size_t base);
    // Shapes pushed by beginRoundedClip (model applied), popped by
    // endRoundedClip to DECR the stencil back down. Without the DECR,
    // a finished clip's interior keeps its incremented level for the
    // rest of the frame, and later paint testing the outer level is
    // discarded exactly over the clip's rect (e.g. a z-indexed
    // playhead vanishing over rounded clips).
    std::vector<Instance> m_roundedClipStack;
    // Damage mask for retained compositing (forge partial present): when
    // set, surviving pixels carry bit 0x80 and every raster pass tests
    // for it, so paint outside the damage set is impossible no matter
    // what the damage cull decides. Clip INCRs preserve the bit (they
    // never reach 0xFF depths). Always false outside forge presents.
    bool m_damageStencil = false;
    int m_scissorClipDepth = 0;
    // GL keeps a single scissor rect, so nested clips maintain their own
    // stack and re-issue the outer rect on pop. Otherwise the inner rect
    // would keep clipping everything drawn after the inner clip ends.
    std::vector<std::array<float, 4>> m_scissorStack;
    // ensureReady may be reached from the committing thread (first
    // commit) and the presenting thread (first flush): atomic flag +
    // creation mutex keep program/buffer creation single-executed.
    std::atomic<bool> m_ready{false};
    std::mutex m_readyMutex;
    std::vector<Batch> m_batches;
    float m_proj[16] = {};

    Batch &quadBatch()
    {
        if (m_batches.empty() || m_batches.back().kind != Batch::Kind::Quad)
        {
            m_batches.emplace_back();
            m_batches.back().kind = Batch::Kind::Quad;
        }
        return m_batches.back();
    }

#ifdef MORPH_FEATURE_TEXT
    Batch &textBatch(int size, CSS::FontWeight weight)
    {
        if (m_batches.empty() || m_batches.back().kind != Batch::Kind::Text ||
            m_batches.back().textSize != size ||
            m_batches.back().textWeight != weight)
        {
            m_batches.emplace_back();
            m_batches.back().kind = Batch::Kind::Text;
            m_batches.back().textSize = size;
            m_batches.back().textWeight = weight;
        }
        return m_batches.back();
    }
#endif

#if defined(MORPH_FEATURE_IMAGE) || defined(MORPH_FEATURE_SVG)
    Batch &imageBatch(GLuint texture)
    {
        if (m_batches.empty() || m_batches.back().kind != Batch::Kind::Image ||
            m_batches.back().texture != texture)
        {
            m_batches.emplace_back();
            m_batches.back().kind = Batch::Kind::Image;
            m_batches.back().texture = texture;
            std::lock_guard<std::mutex> lock(m_textureMutex);
            auto it = m_recordsByHandle.find(texture);
            m_batches.back().pending =
                it != m_recordsByHandle.end() ? it->second : nullptr;
        }
        return m_batches.back();
    }
#endif

#ifdef MORPH_FEATURE_TRANSFORM
    // Model-path transform stack (see Renderer::pushTransform).
    // m_model is the accumulated absolute transform of the node currently
    // being drawn; while m_transformDepth > 0 every instance's model is
    // computed as m_model * T(-anchor) so the baked absolute instance
    // coords cancel out and the shape renders in node-local space.
    float m_model[16] = {1,0,0,0, 0,1,0,0, 0,0,1,0, 0,0,0,1};
    float m_modelStack[32][16];
    float m_anchorStackX[32], m_anchorStackY[32];
    float m_anchorX = 0.0f, m_anchorY = 0.0f;
    int m_modelDepth = 0;
    int m_transformDepth = 0;

    template <typename Inst>
    void applyModel(Inst &inst)
    {
        if (m_transformDepth <= 0)
        {
            morph::mat4Identity(inst.model);
            return;
        }
        float t[16];
        morph::mat4Identity(t);
        t[12] = -(m_anchorX + m_scrollX);
        t[13] = -(m_anchorY + m_scrollY);
        float tmp[16];
        morph::mat4Multiply(tmp, m_model, t);
        memcpy(inst.model, tmp, sizeof(float) * 16);
    }
#endif

#ifdef MORPH_FEATURE_TEXT
    // Text batch — unified VAO for both R8 and RGBA glyphs
    GLuint m_textVAO = 0, m_textInstVBO = 0;
    GLuint m_textShader = 0;
    GLint m_textUProj = -1;
    GLint m_textUAtlas = -1, m_textUColorAtlas = -1;
    // Atlas key: no heap strings on the lookup path.
    struct AtlasKey {
        int size = 0;
        CSS::FontWeight weight = CSS::FontWeight::Normal;
        bool operator==(const AtlasKey& o) const { return size == o.size && weight == o.weight; }
    };
    struct AtlasKeyHash {
        size_t operator()(const AtlasKey& k) const noexcept {
            return (std::hash<int>{}(k.size) * 31u)
                 ^ static_cast<size_t>(static_cast<uint8_t>(k.weight));
        }
    };
    FT_Library m_ft = nullptr;
    // Atlases are heap-stable (unique_ptr): FontAtlas& handed to
    // measure/present callers must survive concurrent map inserts
    // from the other thread (rehash would move value-stored atlases).
    // m_atlasMutex serializes map ops and all FreeType/HarfBuzz face
    // use (measure shaping on the commit thread vs glyph raster on
    // the presenting thread share FT_Face glyph slots).
    std::mutex m_atlasMutex;
    std::unordered_map<AtlasKey, std::unique_ptr<FontAtlas>, AtlasKeyHash>
        m_atlases;

    // Memoized measureTextWidth results. Layout measures the same words
    // on every pass (container measure + place passes re-measure whole
    // subtrees), and HarfBuzz shaping dominated frame time at scale.
    // Key packs text + size/weight/letter-spacing bits. Cleared wholesale
    // past a cap so long sessions with unbounded strings stay bounded.
    std::unordered_map<std::string, float> m_textWidthCache;

    // Emoji font atlas (shared across all sizes, re-created per size on demand)
    std::unordered_map<int, std::unique_ptr<FontAtlas>> m_emojiAtlases; // keyed by fontSize

    // Resolved font file paths (populated on first use per-OS)
    std::string m_fontPath;
    std::string m_fontPathBold;
    std::string m_emojiFontPath;

    // UTF-8 decode helper
    static unsigned int utf8ToCodepoint(const std::string &text, size_t &pos);
#endif

#if defined(MORPH_FEATURE_IMAGE) || defined(MORPH_FEATURE_SVG)
    GLuint m_imageVAO = 0, m_imageVBO = 0, m_imageIBO = 0, m_imageInstVBO = 0;
    GLuint m_imageShader = 0;
    GLint m_imageUProj = -1, m_imageUTexture = -1, m_imageUStencil = -1;
    // Live handles issued by createTextureRGBA, and every issued handle
    // (cache + dynamic) mapped to its pending record. GL texture
    // deletion is deferred to flush() (m_pendingDeletes) so releases
    // during record/teardown issue no GL either.
    std::unordered_set<unsigned int> m_dynamicHandles;
    std::unordered_map<unsigned int, std::shared_ptr<TextureRecord>>
        m_recordsByHandle;
    std::vector<GLuint> m_pendingDeletes;
    // Serializes records/cache maps and record fields between the
    // committing thread (load/release during layout/record) and the
    // presenting thread (batch resolution + upload at flush).
    std::mutex m_textureMutex;
    unsigned int m_nextTexHandle = kTexHandleBase;
    unsigned int allocTexHandle() { return m_nextTexHandle++; }

    std::shared_ptr<TextureRecord> makeTextureRecord(
        std::vector<unsigned char> pixels, int w, int h, int kind,
        unsigned int &outHandle)
    {
        auto rec = std::make_shared<TextureRecord>();
        rec->pixels = std::move(pixels);
        rec->w = w;
        rec->h = h;
        rec->kind = kind;
        outHandle = allocTexHandle();
        std::lock_guard<std::mutex> lock(m_textureMutex);
        m_recordsByHandle[outHandle] = rec;
        return rec;
    }

    // Retire a record: queue its GL name for deletion at flush and
    // mark it dead so any already-recorded batch skips it instead of
    // binding a deleted (possibly reused) name. Caller holds
    // m_textureMutex (see retireTextureRecord wrapper).
    void retireTextureRecordLocked(const std::shared_ptr<TextureRecord> &rec)
    {
        if (!rec)
            return;
        rec->dead = true;
        if (rec->tex)
        {
            m_pendingDeletes.push_back(rec->tex);
            rec->tex = 0;
        }
        rec->uploaded = false;
        rec->pixels.clear();
        rec->pixels.shrink_to_fit();
    }

    void retireTextureRecord(const std::shared_ptr<TextureRecord> &rec)
    {
        std::lock_guard<std::mutex> lock(m_textureMutex);
        retireTextureRecordLocked(rec);
    }

    // Upload a pending record's pixels (exact legacy params per kind)
    // and free the CPU copy. Returns false when dead/empty. flush() only.
    bool uploadPendingTexture(const std::shared_ptr<TextureRecord> &rec);
    void createImageBuffers();
#endif

#ifdef MORPH_FEATURE_IMAGE
    // One decoded image. Path entries are shared by every node using the
    // same identity and live until the renderer shuts down. Private entries
    // back `reloadKey` refreshes and are owned by a single node.
    struct TextureEntry
    {
        std::shared_ptr<TextureRecord> rec;
        unsigned int handle = 0;
        int w = 0;
        int h = 0;
        bool privateKey = false;
    };
    std::unordered_map<std::string, TextureEntry> m_textureCache;
    unsigned long long m_reloadSerial = 0;

    // Decode to CPU pixels only; the GL upload happens at flush()
    // (uploadPendingTexture, kind 0) so layout/record stay GL-free.
    // Dimensions are still known immediately for aspect layout.
    bool decodePixels(const std::string &filePath, int &outW, int &outH,
                      std::vector<unsigned char> &outPixels)
    {
        int n = 0;
        unsigned char *data = stbi_load(filePath.c_str(), &outW, &outH, &n, 4);
        if (!data)
        {
            fprintf(stderr, "[GLRenderer] failed to load: %s\n", filePath.c_str());
            return false;
        }
        outPixels.assign(data, data + (size_t)outW * (size_t)outH * 4);
        stbi_image_free(data);
        return true;
    }
#endif

#if defined(MORPH_FEATURE_GRADIENT) || defined(MORPH_FEATURE_SHADOW)
    // Immediate-mode gradient quad: rare enough that one draw call per box
    // beats carrying 8 stops through the 16-slot instanced pipeline.
    // Shadow-only builds reuse the program for box-shadow passes.
    GLuint m_gradVAO = 0;
    GLuint m_gradShader = 0;
    GLint m_gradUProj = -1, m_gradUModel = -1, m_gradURect = -1;
    GLint m_gradUDir = -1, m_gradUCount = -1, m_gradUColors = -1;
    GLint m_gradUOffsets = -1, m_gradURepeating = -1, m_gradURadii = -1;
    GLint m_gradUPeriod = -1;
    GLint m_gradUKind = -1, m_gradUCenter = -1, m_gradURadius = -1, m_gradUFrom = -1;
    GLint m_gradUBorderWidth = -1, m_gradUBorderColor = -1, m_gradUStencil = -1;
    GLint m_gradUBorderCount = -1, m_gradUBorderColors = -1, m_gradUBorderOffsets = -1;
    GLint m_gradUBorderRepeating = -1, m_gradUBorderPeriod = -1;
    GLint m_gradUBorderKind = -1, m_gradUBorderCenter = -1, m_gradUBorderRadius = -1, m_gradUBorderFrom = -1;
    GLint m_gradUBorderDir = -1, m_gradUBorderProjLen = -1;
#ifdef MORPH_FEATURE_SHADOW
    GLint m_shadowUMode = -1, m_shadowUCount = -1, m_shadowUBox = -1, m_shadowURadii = -1;
    GLint m_shadowUGeom = -1, m_shadowUColor = -1;
#endif
    void createGradBuffers();
#endif

    void createQuadBuffers();
#ifdef MORPH_FEATURE_TEXT
    void createTextBuffers();
    const std::string &fontPathForWeight(CSS::FontWeight weight);

    // Atlas management
    FontAtlas &getOrCreateAtlas(int fontSize, CSS::FontWeight weight = CSS::FontWeight::Normal);
    FontAtlas &getOrCreateEmojiAtlas(int fontSize);
    void ensureGlyph(FontAtlas &atlas, unsigned int codepoint);
    bool growAtlas(FontAtlas &atlas, bool isColor);
    // Upload pending atlas pixels to GL (creation, grow re-upload, or
    // accumulated glyph rects). Called from flush() only — the one
    // place allowed to touch GL for text — so layout/record stay
    // GL-free and can later move off the render thread.
    void uploadPendingAtlas(FontAtlas &atlas);
    void uploadAtlasR8(FontAtlas &atlas);
    void uploadAtlasRGBA(FontAtlas &atlas);

    // HarfBuzz shaping
    void shapeText(const std::string &text, FontAtlas &atlas,
                   std::vector<ShapedGlyph> &out);
#endif

public:
    GLRenderer() = default;
    ~GLRenderer();
    // Release GL objects on the current context (see .cpp). Idempotent.
    void shutdown();
    bool ensureReady();

    // Draw submissions since the last resetDrawCalls() (diagnostics:
    // MORPH_PERF commit logs read it to spot flush-heavy frames).
    int drawCallCount() const { return m_drawCalls.load(std::memory_order_relaxed); }
    int quadDrawCount() const { return m_quadDraws.load(std::memory_order_relaxed); }
    int textDrawCount() const { return m_textDraws.load(std::memory_order_relaxed); }
    int imageDrawCount() const { return m_imageDraws.load(std::memory_order_relaxed); }
    int gradDrawCount() const { return m_gradDraws.load(std::memory_order_relaxed); }
    int shadowDrawCount() const { return m_shadowDraws.load(std::memory_order_relaxed); }
    int clipDrawCount() const { return m_clipDraws.load(std::memory_order_relaxed); }
    int flushCallCount() const { return m_flushCalls.load(std::memory_order_relaxed); }
    void resetDrawCalls()
    {
        m_drawCalls = 0;
        m_quadDraws = m_textDraws = m_imageDraws = 0;
        m_gradDraws = m_shadowDraws = m_clipDraws = 0;
        m_flushCalls = 0;
    }

    void setProjection(const float proj[16]) { memcpy(m_proj, proj, sizeof(m_proj)); }

    void clear() override;
    void setClearColor(float r, float g, float b, float a) override { glClearColor(r, g, b, a); }
    void beginClip(float x, float y, float w, float h) override;
    void endClip() override;
    void beginRoundedClip(float x, float y, float w, float h, const float radii[4]) override;
    void endRoundedClip() override;

    // Damage-stencil protocol (forge partial present only):
    // stencilDamageMask writes bit 0x80 over the given screen-space rects
    // ({x,y,w,h} top-down origin, may be empty to just arm the test);
    // every raster pass then keeps pixels outside the mask untouched.
    // endDamageStencil tears it down. Never active outside forge.
    void stencilDamageMask(const int* rects, int count, const float proj[16]);
    void endDamageStencil();

#ifdef MORPH_FEATURE_TRANSFORM
    void pushTransform(const float m[16], float anchorX, float anchorY) override
    {
        memcpy(m_modelStack[m_modelDepth], m_model, sizeof(float) * 16);
        m_anchorStackX[m_modelDepth] = m_anchorX;
        m_anchorStackY[m_modelDepth] = m_anchorY;
        float tmp[16];
        morph::mat4Multiply(tmp, m_model, m);
        memcpy(m_model, tmp, sizeof(float) * 16);
        m_anchorX = anchorX;
        m_anchorY = anchorY;
        m_modelDepth++;
        m_transformDepth++;
    }

    void popTransform() override
    {
        if (m_modelDepth > 0)
        {
            m_modelDepth--;
            memcpy(m_model, m_modelStack[m_modelDepth], sizeof(float) * 16);
            m_anchorX = m_anchorStackX[m_modelDepth];
            m_anchorY = m_anchorStackY[m_modelDepth];
            m_transformDepth--;
        }
    }

    bool transformStackActive() const override { return m_transformDepth > 0; }

    // Scroll push composes UNDER the node's transform (scrolls move content
    // inside the node's local space). On the model path the offset becomes a
    // matrix push so the anchor (and thus the baked-coord cancellation) is
    // preserved for the children.
    void pushScrollOffset(float dx, float dy) override
    {
        if (m_transformDepth > 0)
        {
            float t[16];
            morph::mat4Identity(t);
            t[12] = dx;
            t[13] = dy;
            pushTransform(t, m_anchorX, m_anchorY);
            return;
        }
        Renderer::pushScrollOffset(dx, dy);
    }

    void popScrollOffset(float dx, float dy) override
    {
        if (m_transformDepth > 0)
        {
            popTransform();
            return;
        }
        Renderer::popScrollOffset(dx, dy);
    }
#endif

    void drawRect(float x, float y, float w, float h, float color[4]) override
    {
        auto &batch = quadBatch();
        batch.quads.push_back({x + m_scrollX, y + m_scrollY, w, h,
                               color[0], color[1], color[2], color[3],
                               {0.0f, 0.0f, 0.0f, 0.0f}, 0.0f, 0.0f, 0.0f, 0.0f, 0.0f, 0.0f,
                               0.0f});
#ifdef MORPH_FEATURE_TRANSFORM
        applyModel(batch.quads.back());
#endif
    }

    // Always compiled: a renderer primitive, not a CSS feature. The
    // RADIUS feature gates radius *styling*; scrollbar thumbs and other
    // chrome always need rounded rects regardless of page content.
    void drawRoundedRect(float x, float y, float w, float h,
                          const float radii[4], float color[4]) override
    {
        auto &batch = quadBatch();
        batch.quads.push_back({x + m_scrollX, y + m_scrollY, w, h,
                               color[0], color[1], color[2], color[3],
                               {radii[0], radii[1], radii[2], radii[3]}, 0.0f, 0.0f, 0.0f, 0.0f, 0.0f, 0.0f,
                               0.0f});
#ifdef MORPH_FEATURE_TRANSFORM
        applyModel(batch.quads.back());
#endif
    }

    void drawBorderedRect(float x, float y, float w, float h,
                          float color[4], float borderWidth,
                          float borderColor[4]) override
    {
        auto &batch = quadBatch();
        // Fill then ring in the same ordered run: the shader's borderOnly
        // instance paints over its own fill without jumping ahead of later
        // text or overlays.
        batch.quads.push_back({x + m_scrollX, y + m_scrollY, w, h,
                               color[0], color[1], color[2], color[3],
                               {0.0f, 0.0f, 0.0f, 0.0f}, 0.0f, 0.0f, 0.0f, 0.0f, 0.0f, 0.0f,
                               0.0f});
        batch.quads.push_back({x + m_scrollX, y + m_scrollY, w, h,
                               0.0f, 0.0f, 0.0f, 0.0f,
                               {0.0f, 0.0f, 0.0f, 0.0f}, borderWidth,
                               borderColor[0], borderColor[1],
                               borderColor[2], borderColor[3],
                               1.0f, 0.0f, -1.0f, -1.0f});
#ifdef MORPH_FEATURE_TRANSFORM
        applyModel(batch.quads[batch.quads.size() - 2]);
        applyModel(batch.quads.back());
#endif
    }

    void drawBorderedRoundedRect(float x, float y, float w, float h,
                                 const float radii[4], float color[4],
                                 float borderWidth,
                                 float borderColor[4]) override
    {
        auto &batch = quadBatch();
        // Fill then ring in the same ordered run (see drawBorderedRect).
        batch.quads.push_back({x + m_scrollX, y + m_scrollY, w, h,
                               color[0], color[1], color[2], color[3],
                               {radii[0], radii[1], radii[2], radii[3]}, 0.0f, 0.0f, 0.0f, 0.0f, 0.0f, 0.0f,
                               0.0f});
        batch.quads.push_back({x + m_scrollX, y + m_scrollY, w, h,
                               0.0f, 0.0f, 0.0f, 0.0f,
                               {radii[0], radii[1], radii[2], radii[3]}, borderWidth,
                               borderColor[0], borderColor[1],
                               borderColor[2], borderColor[3],
                               1.0f, 0.0f, -1.0f, -1.0f});
#ifdef MORPH_FEATURE_TRANSFORM
        applyModel(batch.quads[batch.quads.size() - 2]);
        applyModel(batch.quads.back());
#endif
    }

    void drawBorderRing(float x, float y, float w, float h,
                        const float radii[4], float borderWidth,
                        float borderColor[4], float mode = 0.0f,
                        float adjStart = -1.0f, float adjEnd = -1.0f) override
    {
        float adjS = (adjStart < 0.0f) ? borderWidth : adjStart;
        float adjE = (adjEnd < 0.0f) ? borderWidth : adjEnd;
        auto &batch = quadBatch();
        batch.quads.push_back({x + m_scrollX, y + m_scrollY, w, h,
                               0.0f, 0.0f, 0.0f, 0.0f,
                               {radii[0], radii[1], radii[2], radii[3]}, borderWidth,
                               borderColor[0], borderColor[1],
                               borderColor[2], borderColor[3],
                               1.0f, mode, adjS, adjE});
#ifdef MORPH_FEATURE_TRANSFORM
        applyModel(batch.quads.back());
#endif
    }

#ifdef MORPH_FEATURE_GRADIENT
    void drawGradRect(float x, float y, float w, float h, const float radii[4],
                      float color[4], const BgGradient* grad,
                      float borderWidth, const float borderColor[4],
                      const BgGradient* borderGrad = nullptr) override;
#endif
#ifdef MORPH_FEATURE_SHADOW
    void drawBoxShadow(float x, float y, float w, float h,
                       const float shapeXY[2], const float shapeWH[2],
                       const float radii[4], const BoxShadow* shadows,
                       int count, bool inset) override;
#endif

#ifdef MORPH_FEATURE_TEXT
    float measureTextWidth(const std::string &text, float fontSize,
                           CSS::FontWeight fontWeight,
                           float letterSpacing = 0.0f) override;
    float lineHeightPx(float fontSize,
                       CSS::FontWeight fontWeight = CSS::FontWeight::Normal) override;
    void drawText(const std::string &text, float x, float y,
                  float color[4], TextAlign align,
                  float fontSize,
                  CSS::FontWeight fontWeight,
                  bool centerInk = true,
                  float letterSpacing = 0.0f) override;
#endif

    void drawTexture(unsigned int tex, float x, float y, float w, float h,
                     const float tint[4] = nullptr) override
    {
#if defined(MORPH_FEATURE_IMAGE) || defined(MORPH_FEATURE_SVG)
        auto &batch = imageBatch(tex);
        batch.images.push_back({x + m_scrollX, y + m_scrollY, w, h,
                                0.0f, 0.0f, 1.0f, 1.0f,
                                tint ? tint[0] : 1.0f,
                                tint ? tint[1] : 1.0f,
                                tint ? tint[2] : 1.0f,
                                tint ? tint[3] : 1.0f});
#ifdef MORPH_FEATURE_TRANSFORM
        applyModel(batch.images.back());
#endif
#else
        (void)tex;
        (void)x;
        (void)y;
        (void)w;
        (void)h;
        (void)tint;
#endif
    }

    unsigned int createTextureRGBA(int w, int h, const unsigned char *rgba) override
    {
#if defined(MORPH_FEATURE_IMAGE) || defined(MORPH_FEATURE_SVG)
        if (w <= 0 || h <= 0 || !rgba)
            return 0;
        // Copy pixels into a pending record; flush() uploads (kind 1).
        std::vector<unsigned char> pixels(rgba, rgba + (size_t)w * (size_t)h * 4);
        unsigned int handle = 0;
        makeTextureRecord(std::move(pixels), w, h, 1, handle);
        {
            std::lock_guard<std::mutex> lock(m_textureMutex);
            m_dynamicHandles.insert(handle);
        }
        return handle;
#else
        (void)w;
        (void)h;
        (void)rgba;
        return 0;
#endif
    }

    void releaseDynamicTexture(unsigned int tex) override
    {
#if defined(MORPH_FEATURE_IMAGE) || defined(MORPH_FEATURE_SVG)
        if (!tex)
            return;
        std::lock_guard<std::mutex> lock(m_textureMutex);
        if (m_dynamicHandles.erase(tex))
        {
            auto it = m_recordsByHandle.find(tex);
            if (it != m_recordsByHandle.end())
            {
                auto rec = it->second;
                m_recordsByHandle.erase(it);
                retireTextureRecordLocked(rec);
            }
        }
#else
        (void)tex;
#endif
    }

    // Pixel replacement for <viewport> registry textures: same record
    // swap as reloadTexture's private-slot path (old GL name deferred-
    // deleted, new pixels upload at flush). Dynamic handles only.
    unsigned int updateTextureRGBA(unsigned int tex, int w, int h,
                                   const unsigned char *rgba) override
    {
#if defined(MORPH_FEATURE_IMAGE) || defined(MORPH_FEATURE_SVG)
        if (!tex || w <= 0 || h <= 0 || !rgba)
            return 0;
        std::lock_guard<std::mutex> lock(m_textureMutex);
        if (!m_dynamicHandles.count(tex))
            return 0;
        auto it = m_recordsByHandle.find(tex);
        if (it == m_recordsByHandle.end())
            return 0;
        auto rec = it->second;
        if (rec->tex)
        {
            m_pendingDeletes.push_back(rec->tex);
            rec->tex = 0;
        }
        rec->pixels.assign(rgba, rgba + (size_t)w * (size_t)h * 4);
        rec->w = w;
        rec->h = h;
        rec->uploaded = false;
        rec->dead = false;
        rec->gen++;
        return tex;
#else
        (void)tex; (void)w; (void)h; (void)rgba;
        return 0;
#endif
    }

    bool isPendingTexture(unsigned int tex) override
    {
#if defined(MORPH_FEATURE_IMAGE) || defined(MORPH_FEATURE_SVG)
        if (tex < kTexHandleBase)
            return false;
        std::lock_guard<std::mutex> lock(m_textureMutex);
        auto it = m_recordsByHandle.find(tex);
        return it != m_recordsByHandle.end() && it->second && !it->second->uploaded;
#else
        (void)tex;
        return false;
#endif
    }

    unsigned int resolvedTextureName(unsigned int tex) override
    {
#if defined(MORPH_FEATURE_IMAGE) || defined(MORPH_FEATURE_SVG)
        if (tex < kTexHandleBase)
            return tex;
        std::lock_guard<std::mutex> lock(m_textureMutex);
        auto it = m_recordsByHandle.find(tex);
        if (it == m_recordsByHandle.end() || !it->second || !it->second->uploaded)
            return 0;
        return it->second->tex;
#else
        return tex;
#endif
    }

    bool texturePixels(unsigned int tex, std::vector<unsigned char> &outPixels,
                       int &outW, int &outH, uint64_t &outGen) override
    {
#if defined(MORPH_FEATURE_IMAGE) || defined(MORPH_FEATURE_SVG)
        std::lock_guard<std::mutex> lock(m_textureMutex);
        auto it = m_recordsByHandle.find(tex);
        if (it == m_recordsByHandle.end() || !it->second || it->second->dead ||
            it->second->pixels.empty())
            return false;
        outPixels = it->second->pixels;
        outW = it->second->w;
        outH = it->second->h;
        outGen = it->second->gen;
        return outW > 0 && outH > 0;
#else
        (void)tex; (void)outPixels; (void)outW; (void)outH; (void)outGen;
        return false;
#endif
    }

    // Upload all pending records now (presenting thread, context
    // current). Used by the sokol GLCORE present before wrapping.
    void flushPendingTextures() override
    {
#if defined(MORPH_FEATURE_IMAGE) || defined(MORPH_FEATURE_SVG)
        std::vector<std::shared_ptr<TextureRecord>> recs;
        {
            std::lock_guard<std::mutex> lock(m_textureMutex);
            recs.reserve(m_recordsByHandle.size());
            for (auto &kv : m_recordsByHandle)
                recs.push_back(kv.second);
        }
        for (auto &rec : recs)
            uploadPendingTexture(rec);
#endif
    }

    unsigned int loadTexture(const std::string &path, int &outW, int &outH) override
    {
#ifdef MORPH_FEATURE_IMAGE
        {
            std::lock_guard<std::mutex> lock(m_textureMutex);
            auto it = m_textureCache.find(path);
            if (it != m_textureCache.end())
            {
                outW = it->second.w;
                outH = it->second.h;
                return it->second.handle;
            }
        }
        std::string filePath = morphTextureFilePath(path);
        int w = 0, h = 0;
        std::vector<unsigned char> pixels;
        if (!decodePixels(filePath, w, h, pixels))
            return 0;
        unsigned int handle = 0;
        auto rec = makeTextureRecord(std::move(pixels), w, h, 0, handle);
        outW = w;
        outH = h;
        {
            std::lock_guard<std::mutex> lock(m_textureMutex);
            m_textureCache[path] = TextureEntry{rec, handle, w, h, false};
        }
        return handle;
#else
        (void)path;
        (void)outW;
        (void)outH;
        return 0;
#endif
    }

    unsigned int reloadTexture(const std::string &path, const std::string &oldKey,
                               int &outW, int &outH,
                               std::string &outKey) override
    {
#ifdef MORPH_FEATURE_IMAGE
        std::string filePath = morphTextureFilePath(path);
        int w = 0, h = 0;
        std::vector<unsigned char> pixels;
        if (!decodePixels(filePath, w, h, pixels))
            return 0;

        {
            std::lock_guard<std::mutex> lock(m_textureMutex);
            auto old = m_textureCache.find(oldKey);
            if (old != m_textureCache.end() && old->second.privateKey)
            {
                // This node already owns a private slot: replace it in
                // place. Same record/handle (the node's textureId is
                // unchanged); the old GL name is retired to the
                // deferred-delete queue and the new pixels upload at
                // the next flush. Only the owning node draws a private
                // entry, and ensureLoaded runs before its draw, so no
                // recorded batch can observe the swap. The lock also
                // serializes against a concurrent flush() upload of
                // this record on the presenting thread.
                auto rec = old->second.rec;
                if (rec->tex)
                {
                    m_pendingDeletes.push_back(rec->tex);
                    rec->tex = 0;
                }
                rec->pixels = std::move(pixels);
                rec->w = w;
                rec->h = h;
                rec->uploaded = false;
                rec->dead = false;
                rec->gen++;
                old->second.w = w;
                old->second.h = h;
                outW = w;
                outH = h;
                outKey = oldKey;
                return old->second.handle;
            }
        }

        // The public entry stays cached for every other node; this node
        // gets a private slot for the fresh decode.
        unsigned int handle = 0;
        auto rec = makeTextureRecord(std::move(pixels), w, h, 0, handle);
        std::string key;
        {
            std::lock_guard<std::mutex> lock(m_textureMutex);
            key = std::string(1, '\x1f') + "reload:" + path + ":" +
                  std::to_string(++m_reloadSerial);
            m_textureCache[key] = TextureEntry{rec, handle, w, h, true};
        }
        outW = w;
        outH = h;
        outKey = std::move(key);
        return handle;
#else
        (void)path;
        (void)oldKey;
        (void)outW;
        (void)outH;
        (void)outKey;
        return 0;
#endif
    }

    void releaseTexture(const std::string &key) override
    {
#ifdef MORPH_FEATURE_IMAGE
        std::lock_guard<std::mutex> lock(m_textureMutex);
        auto it = m_textureCache.find(key);
        if (it == m_textureCache.end() || !it->second.privateKey)
            return;
        auto rec = it->second.rec;
        m_recordsByHandle.erase(it->second.handle);
        retireTextureRecordLocked(rec);
        m_textureCache.erase(it);
#else
        (void)key;
#endif
    }

    void drawMesh(const float *verts, const unsigned int *idx,
                  int count, float color[4],
                  float x, float y, float size) override
    {
        (void)verts;
        (void)idx;
        (void)count;
        (void)color;
        (void)x;
        (void)y;
        (void)size;
    }

    void flush(const float proj[16]);
};
