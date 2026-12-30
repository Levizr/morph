#pragma once
#include <string>

#include "../style/css_enums.h"
#ifdef MORPH_FEATURE_GRADIENT
#include "../style/features/gradient.h"
#endif
#ifdef MORPH_FEATURE_SHADOW
#include "../style/features/shadow.h"
#endif

enum class TextAlign { Left, Center, Right };

// Sharp (zero-radius) corners for call sites without rounding.
inline constexpr float kSharpRadii[4] = {0.0f, 0.0f, 0.0f, 0.0f};

// Broadcast one radius to all four corners.
inline void fillRadii(float out[4], float r)
{
    out[0] = r;
    out[1] = r;
    out[2] = r;
    out[3] = r;
}

// Local file behind a texture cache identity: `a.png?v=2` and `a.png#x`
// both read `a.png`, while the identity stays distinct for caching.
inline std::string morphTextureFilePath(const std::string &key)
{
    return key.substr(0, key.find_first_of("?#"));
}

class Renderer {
public:
    virtual void clear() = 0;
    virtual void drawRect(float x, float y, float w, float h,
                          float color[4]) = 0;
    virtual void drawRoundedRect(float x, float y, float w, float h,
                                  const float radii[4], float color[4]) {}
    virtual void drawBorderedRect(float x, float y, float w, float h,
                                  float color[4], float borderWidth,
                                  float borderColor[4]) {}
    virtual void drawBorderedRoundedRect(float x, float y, float w, float h,
                                         const float radii[4], float color[4],
                                         float borderWidth,
                                         float borderColor[4]) {}
    virtual void drawText(const std::string& text,
                          float x, float y, float color[4],
                          TextAlign align = TextAlign::Left,
                          float fontSize = 16,
                          CSS::FontWeight fontWeight = CSS::FontWeight::Normal,
                          bool centerInk = true,
                          float letterSpacing = 0.0f) {}
    virtual float measureTextWidth(const std::string& text,
                                    float fontSize,
                                    CSS::FontWeight fontWeight = CSS::FontWeight::Normal,
                                    float letterSpacing = 0.0f) { return 0; }
    // CSS `line-height: normal` for a font size: the font's natural
    // line height (hhea ascender - descender + gap, scaled). GLRenderer
    // overrides with the loaded face's metrics; the default preserves
    // the historical 1.4em for headless/test renderers without faces.
    // Layout, paint, and optical centering MUST all use this same
    // value or text drifts vertically within its line box.
    virtual float lineHeightPx(float fontSize,
                               CSS::FontWeight fontWeight = CSS::FontWeight::Normal)
    {
        (void)fontWeight;
        return fontSize * 1.4f;
    }
    virtual void beginClip(float x, float y, float w, float h) {}
    virtual void endClip() {}
    virtual void beginRoundedClip(float x, float y, float w, float h, const float radii[4]) {}
    virtual void endRoundedClip() {}

    virtual void drawTexture(unsigned int tex,
                             float x, float y, float w, float h,
                             const float tint[4] = nullptr) = 0;
    virtual void drawBorderRing(float x, float y, float w, float h,
                                const float radii[4], float borderWidth,
                                float borderColor[4], float mode = 0.0f,
                                float adjStart = -1.0f, float adjEnd = -1.0f)
    {
        (void)mode;
        (void)adjStart;
        (void)adjEnd;
    }
#ifdef MORPH_FEATURE_GRADIENT
    // Gradient fill with optional border ring (single call so fill and
    // border share one SDF edge). Renderers without gradient support fall
    // back to the solid fill; the border is dropped in that fallback.
    virtual void drawGradRect(float x, float y, float w, float h,
                              const float radii[4], float color[4],
                              const BgGradient* grad, float borderWidth,
                              const float borderColor[4],
                              const BgGradient* borderGrad)
    {
        (void)grad;
        (void)borderWidth;
        (void)borderColor;
        (void)borderGrad;
        drawRect(x, y, w, h, color);
    }
#endif
#ifdef MORPH_FEATURE_SHADOW
    // Box-shadow pass (outset xor inset subset per call). Renderers
    // without shadow support draw nothing; the box still paints.
    virtual void drawBoxShadow(float x, float y, float w, float h,
                               const float shapeXY[2], const float shapeWH[2],
                               const float radii[4],
                               const BoxShadow* shadows, int count, bool inset)
    {
        (void)x;
        (void)y;
        (void)w;
        (void)h;
        (void)shapeXY;
        (void)shapeWH;
        (void)radii;
        (void)shadows;
        (void)count;
        (void)inset;
    }
#endif
    virtual unsigned int loadTexture(const std::string& path,
                                     int& outW, int& outH) { return 0; }

    // Create an RGBA8 texture from a straight-alpha pixel buffer (SVG
    // rasterization). Returns 0 when the renderer has no texture support.
    virtual unsigned int createTextureRGBA(int w, int h,
                                           const unsigned char* rgba)
    {
        (void)w;
        (void)h;
        (void)rgba;
        return 0;
    }

    // Delete a texture previously returned by `createTextureRGBA`.
    virtual void releaseDynamicTexture(unsigned int tex) { (void)tex; }

    // Replace a dynamic texture's pixels in place (same handle returned
    // by deferred renderers; re-uploads at the next flush). Used by the
    // <viewport> texture registry. Returns the texture id to draw.
    virtual unsigned int updateTextureRGBA(unsigned int tex, int w, int h,
                                           const unsigned char *rgba)
    {
        (void)tex; (void)w; (void)h; (void)rgba;
        return tex;
    }

    // Upload every pending deferred texture now. The sokol GLCORE
    // present wraps Morph GL textures, so they must exist as real GL
    // textures before wrapping. No-op for immediate renderers.
    virtual void flushPendingTextures() {}

    // True when `tex` is a deferred handle whose GL texture does not
    // exist yet (pending record). The sokol GLCORE present uses this to
    // ask the owning renderer to materialize it before wrapping.
    virtual bool isPendingTexture(unsigned int tex)
    {
        (void)tex;
        return false;
    }

    // Real GL texture name behind a deferred handle (after it was
    // materialized). Identity for immediate renderers. Zero when the
    // handle is unknown/still pending.
    virtual unsigned int resolvedTextureName(unsigned int tex)
    {
        return tex;
    }

    // Copy a deferred texture's CPU pixels (native-backend bridge:
    // the sokol present adopts Morph GL records by value). False when
    // the handle is unknown or its pixels were already uploaded/freed.
    // outGen bumps on every pixel replacement (adoption re-copies only
    // when it changes).
    virtual bool texturePixels(unsigned int tex,
                               std::vector<unsigned char> &outPixels, int &outW,
                               int &outH, uint64_t &outGen)
    {
        (void)tex; (void)outPixels; (void)outW; (void)outH; (void)outGen;
        return false;
    }

    // Decode `path` again even when a cached texture already exists. The
    // renderer gives the fresh texture its own cache key (returned in
    // `outKey`) so other nodes sharing the path keep their texture. When
    // `oldKey` names a private reload entry, the renderer may reuse it.
    virtual unsigned int reloadTexture(const std::string& path,
                                       const std::string& oldKey,
                                       int& outW, int& outH,
                                       std::string& outKey)
    {
        (void)oldKey;
        outKey = path;
        return loadTexture(path, outW, outH);
    }

    // Drop a private reload entry. Shared path entries stay cached for
    // later loads; the base renderer owns nothing.
    virtual void releaseTexture(const std::string& key) { (void)key; }

    virtual void drawMesh(const float* verts, const unsigned int* idx,
                          int count, float color[4],
                          float x, float y, float size) = 0;

    virtual void setClearColor(float r, float g, float b, float a) {}

    virtual void pushScrollOffset(float dx, float dy) { m_scrollX += dx; m_scrollY += dy; }
    virtual void popScrollOffset(float dx, float dy) { m_scrollX -= dx; m_scrollY -= dy; }
    float scrollX() const { return m_scrollX; }
    float scrollY() const { return m_scrollY; }

#ifdef MORPH_FEATURE_TRANSFORM
    // Model-path transform stack. pushTransform(m, ax, ay) composes the
    // current accumulated model with m and remembers the node's layout
    // anchor (ax, ay): while the stack is active every draw call computes
    // model = acc * T(-anchor) so baked absolute instance coords cancel and
    // shapes land in the node's local space under the transform.
    virtual void pushTransform(const float m[16], float anchorX, float anchorY) {}
    virtual void popTransform() {}
    virtual bool transformStackActive() const { return false; }
#endif

    int fbHeight() const { return m_fbHeight; }
    void setFBHeight(int h) { m_fbHeight = h; }

    float deltaTime() const { return m_dt; }
    float mouseX()    const { return m_mx; }
    float mouseY()    const { return m_my; }

protected:
    float m_dt = 0.0f, m_mx = 0.0f, m_my = 0.0f;
    int m_fbHeight = 0;
    float m_scrollX = 0.0f, m_scrollY = 0.0f;
};
