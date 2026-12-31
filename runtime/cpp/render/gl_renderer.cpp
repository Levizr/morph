#include "gl_renderer.h"
#include <algorithm>
#include <vector>

#if defined(MORPH_FEATURE_IMAGE) || defined(MORPH_FEATURE_SVG)
void GLRenderer::createImageBuffers()
{
    glGenVertexArrays(1, &m_imageVAO);
    glBindVertexArray(m_imageVAO);

    glBindBuffer(GL_ARRAY_BUFFER, m_vbo);
    glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 0, (void *)0);
    glEnableVertexAttribArray(0);

    glBindBuffer(GL_ELEMENT_ARRAY_BUFFER, m_ibo);

    glGenBuffers(1, &m_imageInstVBO);
    glBindBuffer(GL_ARRAY_BUFFER, m_imageInstVBO);
    glBufferData(GL_ARRAY_BUFFER, 0, nullptr, GL_DYNAMIC_DRAW);
    m_imgCap = 0;
    m_imgOff = 0;

    glEnableVertexAttribArray(1);
    glVertexAttribPointer(1, 4, GL_FLOAT, GL_FALSE, sizeof(ImageInstance), (void *)offsetof(ImageInstance, x));
    glVertexAttribDivisor(1, 1);

    glEnableVertexAttribArray(2);
    glVertexAttribPointer(2, 4, GL_FLOAT, GL_FALSE, sizeof(ImageInstance), (void *)offsetof(ImageInstance, u1));
    glVertexAttribDivisor(2, 1);

    glEnableVertexAttribArray(3);
    glVertexAttribPointer(3, 4, GL_FLOAT, GL_FALSE, sizeof(ImageInstance), (void *)offsetof(ImageInstance, tintR));
    glVertexAttribDivisor(3, 1);

#ifdef MORPH_FEATURE_TRANSFORM
    glEnableVertexAttribArray(7);
    glVertexAttribPointer(7, 4, GL_FLOAT, GL_FALSE, sizeof(ImageInstance), (void *)(offsetof(ImageInstance, model) + 0));
    glVertexAttribDivisor(7, 1);
    glEnableVertexAttribArray(8);
    glVertexAttribPointer(8, 4, GL_FLOAT, GL_FALSE, sizeof(ImageInstance), (void *)(offsetof(ImageInstance, model) + 16));
    glVertexAttribDivisor(8, 1);
    glEnableVertexAttribArray(9);
    glVertexAttribPointer(9, 4, GL_FLOAT, GL_FALSE, sizeof(ImageInstance), (void *)(offsetof(ImageInstance, model) + 32));
    glVertexAttribDivisor(9, 1);
    glEnableVertexAttribArray(10);
    glVertexAttribPointer(10, 4, GL_FLOAT, GL_FALSE, sizeof(ImageInstance), (void *)(offsetof(ImageInstance, model) + 48));
    glVertexAttribDivisor(10, 1);
#endif

    glBindVertexArray(0);
}
#endif

void GLRenderer::createQuadBuffers()
{
    glGenVertexArrays(1, &m_vao);
    glBindVertexArray(m_vao);

    glGenBuffers(1, &m_vbo);
    glBindBuffer(GL_ARRAY_BUFFER, m_vbo);
    glBufferData(GL_ARRAY_BUFFER, sizeof(kQuadVerts), kQuadVerts, GL_STATIC_DRAW);
    glEnableVertexAttribArray(0);
    glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 0, (void *)0);

    glGenBuffers(1, &m_ibo);
    glBindBuffer(GL_ELEMENT_ARRAY_BUFFER, m_ibo);
    glBufferData(GL_ELEMENT_ARRAY_BUFFER, sizeof(kQuadIndices), kQuadIndices, GL_STATIC_DRAW);

    glGenBuffers(1, &m_instVBO);
    glBindBuffer(GL_ARRAY_BUFFER, m_instVBO);
    glBufferData(GL_ARRAY_BUFFER, 0, nullptr, GL_DYNAMIC_DRAW);
    m_instCap = 0;
    m_instOff = 0;

    glEnableVertexAttribArray(1);
    glVertexAttribPointer(1, 4, GL_FLOAT, GL_FALSE, sizeof(Instance), (void *)offsetof(Instance, x));
    glVertexAttribDivisor(1, 1);

    glEnableVertexAttribArray(2);
    glVertexAttribPointer(2, 4, GL_FLOAT, GL_FALSE, sizeof(Instance), (void *)offsetof(Instance, r));
    glVertexAttribDivisor(2, 1);

    glEnableVertexAttribArray(3);
    glVertexAttribPointer(3, 4, GL_FLOAT, GL_FALSE, sizeof(Instance), (void *)offsetof(Instance, radii));
    glVertexAttribDivisor(3, 1);

    glEnableVertexAttribArray(4);
    glVertexAttribPointer(4, 1, GL_FLOAT, GL_FALSE, sizeof(Instance), (void *)offsetof(Instance, borderWidth));
    glVertexAttribDivisor(4, 1);

    glEnableVertexAttribArray(5);
    glVertexAttribPointer(5, 4, GL_FLOAT, GL_FALSE, sizeof(Instance), (void *)offsetof(Instance, br));
    glVertexAttribDivisor(5, 1);

    glEnableVertexAttribArray(6);
    glVertexAttribPointer(6, 1, GL_FLOAT, GL_FALSE, sizeof(Instance), (void *)offsetof(Instance, borderOnly));
    glVertexAttribDivisor(6, 1);

    glEnableVertexAttribArray(11);
    glVertexAttribPointer(11, 1, GL_FLOAT, GL_FALSE, sizeof(Instance), (void *)offsetof(Instance, borderMode));
    glVertexAttribDivisor(11, 1);

    glEnableVertexAttribArray(12);
    glVertexAttribPointer(12, 2, GL_FLOAT, GL_FALSE, sizeof(Instance), (void *)offsetof(Instance, borderAdjS));
    glVertexAttribDivisor(12, 1);

#ifdef MORPH_FEATURE_TRANSFORM
    glEnableVertexAttribArray(7);
    glVertexAttribPointer(7, 4, GL_FLOAT, GL_FALSE, sizeof(Instance), (void *)(offsetof(Instance, model) + 0));
    glVertexAttribDivisor(7, 1);
    glEnableVertexAttribArray(8);
    glVertexAttribPointer(8, 4, GL_FLOAT, GL_FALSE, sizeof(Instance), (void *)(offsetof(Instance, model) + 16));
    glVertexAttribDivisor(8, 1);
    glEnableVertexAttribArray(9);
    glVertexAttribPointer(9, 4, GL_FLOAT, GL_FALSE, sizeof(Instance), (void *)(offsetof(Instance, model) + 32));
    glVertexAttribDivisor(9, 1);
    glEnableVertexAttribArray(10);
    glVertexAttribPointer(10, 4, GL_FLOAT, GL_FALSE, sizeof(Instance), (void *)(offsetof(Instance, model) + 48));
    glVertexAttribDivisor(10, 1);
#endif

    glBindVertexArray(0);
}

#ifdef MORPH_FEATURE_TEXT
void GLRenderer::createTextBuffers()
{
    glGenVertexArrays(1, &m_textVAO);
    glBindVertexArray(m_textVAO);

    glBindBuffer(GL_ARRAY_BUFFER, m_vbo);
    glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 0, (void *)0);
    glEnableVertexAttribArray(0);

    glBindBuffer(GL_ELEMENT_ARRAY_BUFFER, m_ibo);

    glGenBuffers(1, &m_textInstVBO);
    glBindBuffer(GL_ARRAY_BUFFER, m_textInstVBO);
    glBufferData(GL_ARRAY_BUFFER, 0, nullptr, GL_DYNAMIC_DRAW);
    m_textCap = 0;
    m_textOff = 0;

    glEnableVertexAttribArray(1);
    glVertexAttribPointer(1, 4, GL_FLOAT, GL_FALSE, sizeof(TextInstance), (void *)offsetof(TextInstance, x));
    glVertexAttribDivisor(1, 1);

    glEnableVertexAttribArray(2);
    glVertexAttribPointer(2, 4, GL_FLOAT, GL_FALSE, sizeof(TextInstance), (void *)offsetof(TextInstance, u1));
    glVertexAttribDivisor(2, 1);

    glEnableVertexAttribArray(3);
    glVertexAttribPointer(3, 4, GL_FLOAT, GL_FALSE, sizeof(TextInstance), (void *)offsetof(TextInstance, r));
    glVertexAttribDivisor(3, 1);

    glEnableVertexAttribArray(4);
    glVertexAttribPointer(4, 1, GL_FLOAT, GL_FALSE, sizeof(TextInstance), (void *)offsetof(TextInstance, isColor));
    glVertexAttribDivisor(4, 1);

#ifdef MORPH_FEATURE_TRANSFORM
    glEnableVertexAttribArray(7);
    glVertexAttribPointer(7, 4, GL_FLOAT, GL_FALSE, sizeof(TextInstance), (void *)(offsetof(TextInstance, model) + 0));
    glVertexAttribDivisor(7, 1);
    glEnableVertexAttribArray(8);
    glVertexAttribPointer(8, 4, GL_FLOAT, GL_FALSE, sizeof(TextInstance), (void *)(offsetof(TextInstance, model) + 16));
    glVertexAttribDivisor(8, 1);
    glEnableVertexAttribArray(9);
    glVertexAttribPointer(9, 4, GL_FLOAT, GL_FALSE, sizeof(TextInstance), (void *)(offsetof(TextInstance, model) + 32));
    glVertexAttribDivisor(9, 1);
    glEnableVertexAttribArray(10);
    glVertexAttribPointer(10, 4, GL_FLOAT, GL_FALSE, sizeof(TextInstance), (void *)(offsetof(TextInstance, model) + 48));
    glVertexAttribDivisor(10, 1);
#endif

    glBindVertexArray(0);
}

const std::string &GLRenderer::fontPathForWeight(CSS::FontWeight weight)
{
    if (m_fontPath.empty())
        m_fontPath = morphResolveFont(kRegularFontCandidates);
    if (m_fontPathBold.empty())
        m_fontPathBold = morphResolveFont(kBoldFontCandidates);
    if (weight == CSS::FontWeight::Bold)
        return m_fontPathBold;
    return m_fontPath;
}

unsigned int GLRenderer::utf8ToCodepoint(const std::string &text, size_t &pos)
{
    if (pos >= text.size())
        return 0;
    unsigned char lead = (unsigned char)text[pos];
    if (lead < 0x80)
    {
        unsigned int cp = lead;
        pos += 1;
        return cp;
    }
    if ((lead & 0xE0) == 0xC0 && pos + 1 < text.size())
    {
        unsigned int cp = ((lead & 0x1F) << 6) | ((unsigned char)text[pos + 1] & 0x3F);
        pos += 2;
        return cp;
    }
    if ((lead & 0xF0) == 0xE0 && pos + 2 < text.size())
    {
        unsigned int cp = ((lead & 0x0F) << 12) | (((unsigned char)text[pos + 1] & 0x3F) << 6) | ((unsigned char)text[pos + 2] & 0x3F);
        pos += 3;
        return cp;
    }
    if ((lead & 0xF8) == 0xF0 && pos + 3 < text.size())
    {
        unsigned int cp = ((lead & 0x07) << 18) | (((unsigned char)text[pos + 1] & 0x3F) << 12) | (((unsigned char)text[pos + 2] & 0x3F) << 6) | ((unsigned char)text[pos + 3] & 0x3F);
        pos += 4;
        return cp;
    }
    pos += 1;
    return 0;
}

GLRenderer::FontAtlas &GLRenderer::getOrCreateAtlas(int fontSize, CSS::FontWeight fontWeight)
{
    // Held for the whole find/create: measure (commit thread) and
    // draw (presenting thread) both reach here, and FT_New_Face must
    // not race glyph rasterization on other faces sharing m_ft.
    std::lock_guard<std::mutex> lock(m_atlasMutex);
    // Native (non-GL) backends never run GLRenderer::init(), so m_ft may
    // not exist when text is first measured on the record thread.
    // Initialize lazily under the atlas lock (mirrors SokolRenderer).
    if (!m_ft && FT_Init_FreeType(&m_ft))
    {
        // leave null: FT_New_Face below reports the failure per-atlas
    }
    AtlasKey key{fontSize, fontWeight};
    auto it = m_atlases.find(key);
    if (it != m_atlases.end())
        return *it->second;

    auto owned = std::make_unique<FontAtlas>();
    FontAtlas &atlas = *owned;
    atlas.fontSize = fontSize;
    atlas.w = 256;
    atlas.h = 256;

    const char *fontPath = fontPathForWeight(fontWeight).c_str();
    FT_Face face;
    if (FT_New_Face(m_ft, fontPath, 0, &face))
    {
        fprintf(stderr, "[GLRenderer] failed to load font: %s\n", fontPath);
        FontAtlas *ptr = owned.get();
        m_atlases[key] = std::move(owned);
        return *ptr;
    }
    FT_Set_Pixel_Sizes(face, 0, fontSize);

#ifdef MORPH_FEATURE_HARFBUZZ
    // Create HarfBuzz font
    hb_font_t *hbFont = hb_ft_font_create(face, nullptr);
    hb_ft_font_changed(hbFont);
    atlas.hbFont = hbFont;
#endif
    atlas.ftFace = face;

    // R8 texture creation deferred to flush() (uploadAtlasR8): this
    // runs during measure/layout, which must stay GL-free.
    atlas.r8NeedsFullUpload = true;

    FontAtlas *ptr = owned.get();
    m_atlases[key] = std::move(owned);
    return *ptr;
}

GLRenderer::FontAtlas &GLRenderer::getOrCreateEmojiAtlas(int fontSize)
{
    std::lock_guard<std::mutex> lock(m_atlasMutex);
    if (!m_ft && FT_Init_FreeType(&m_ft))
    {
        // leave null (see getOrCreateAtlas)
    }
    auto it = m_emojiAtlases.find(fontSize);
    if (it != m_emojiAtlases.end())
        return *it->second;

    auto owned = std::make_unique<FontAtlas>();
    FontAtlas &atlas = *owned;
    atlas.fontSize = fontSize;
    atlas.w = 256;
    atlas.h = 256;
    atlas.isColor = true;

    if (m_emojiFontPath.empty())
        m_emojiFontPath = morphResolveFont(kEmojiFontCandidates);
    FT_Face face;
    if (m_emojiFontPath.empty() || FT_New_Face(m_ft, m_emojiFontPath.c_str(), 0, &face))
    {
        fprintf(stderr, "[GLRenderer] failed to load emoji font\n");
        FontAtlas *ptr = owned.get();
        m_emojiAtlases[fontSize] = std::move(owned);
        return *ptr;
    }
    if (FT_HAS_COLOR(face) && face->num_fixed_sizes > 0)
    {
        int best = 0;
        for (int i = 1; i < face->num_fixed_sizes; i++)
        {
            if (abs((int)face->available_sizes[i].height - fontSize) <
                abs((int)face->available_sizes[best].height - fontSize))
                best = i;
        }
        FT_Select_Size(face, best);
        atlas.actualStrikeHeight = face->available_sizes[best].height;
    }
    else
    {
        FT_Set_Pixel_Sizes(face, 0, fontSize);
        atlas.actualStrikeHeight = fontSize;
    }
    atlas.ftFace = face;

    // RGBA texture creation deferred to flush() (uploadAtlasRGBA).
    atlas.rgbaNeedsFullUpload = true;

    FontAtlas *ptr = owned.get();
    m_emojiAtlases[fontSize] = std::move(owned);
    return *ptr;
}

static void ensureAtlasBuffer(GLRenderer::FontAtlas &atlas, bool isColor);

bool GLRenderer::growAtlas(FontAtlas &atlas, bool isColor)
{
    int oldW = atlas.w;
    int oldH = atlas.h;
    int newW = oldW;
    int newH = oldH * 2;
    if (newH > 4096)
    {
        newW = oldW * 2;
        newH = oldH;
    }
    // Maxed out: report failure so the caller stores an empty glyph and
    // skips (a huge single glyph or a full 4096 atlas must never hang).
    if (newW > 4096)
        return false;

    // CPU pixels move to the new size; the GPU texture is reallocated
    // from them at the next flush (full upload covers any rects
    // recorded before the grow).
    if (isColor)
    {
        ensureAtlasBuffer(atlas, true);
        std::vector<unsigned char> newPixels(newW * newH * 4, 0);
        for (int y = 0; y < oldH; y++)
            memcpy(newPixels.data() + y * newW * 4, atlas.rgbaPixels.data() + y * oldW * 4, oldW * 4);
        atlas.rgbaPixels = std::move(newPixels);
        atlas.w = newW;
        atlas.h = newH;
        atlas.rgbaNeedsFullUpload = true;
        atlas.rgbaDirtyRects.clear();
    }
    else
    {
        ensureAtlasBuffer(atlas, false);
        std::vector<unsigned char> newPixels(newW * newH, 0);
        for (int y = 0; y < oldH; y++)
            memcpy(newPixels.data() + y * newW, atlas.r8Pixels.data() + y * oldW, oldW);
        atlas.r8Pixels = std::move(newPixels);
        atlas.w = newW;
        atlas.h = newH;
        atlas.r8NeedsFullUpload = true;
        atlas.r8DirtyRects.clear();
    }
    return true;
}

static void ensureAtlasBuffer(GLRenderer::FontAtlas &atlas, bool isColor)
{
    if (isColor)
    {
        if (atlas.rgbaPixels.empty())
            atlas.rgbaPixels.resize(atlas.w * atlas.h * 4, 0);
    }
    else
    {
        if (atlas.r8Pixels.empty())
            atlas.r8Pixels.resize(atlas.w * atlas.h, 0);
    }
}

void GLRenderer::uploadAtlasR8(FontAtlas &atlas)
{
    if (!atlas.r8NeedsFullUpload && atlas.r8DirtyRects.empty())
        return;
    ensureAtlasBuffer(atlas, false);
    glPixelStorei(GL_UNPACK_ALIGNMENT, 1);
    if (atlas.textureR8 == 0)
    {
        glGenTextures(1, &atlas.textureR8);
        glBindTexture(GL_TEXTURE_2D, atlas.textureR8);
        glTexImage2D(GL_TEXTURE_2D, 0, GL_R8, atlas.w, atlas.h, 0, GL_RED,
                     GL_UNSIGNED_BYTE, atlas.r8Pixels.data());
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
        glGenerateMipmap(GL_TEXTURE_2D);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR_MIPMAP_LINEAR);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
    }
    else if (atlas.r8NeedsFullUpload)
    {
        glBindTexture(GL_TEXTURE_2D, atlas.textureR8);
        glTexImage2D(GL_TEXTURE_2D, 0, GL_R8, atlas.w, atlas.h, 0, GL_RED,
                     GL_UNSIGNED_BYTE, atlas.r8Pixels.data());
    }
    else
    {
        glBindTexture(GL_TEXTURE_2D, atlas.textureR8);
        glPixelStorei(GL_UNPACK_ROW_LENGTH, atlas.w);
        for (const auto &r : atlas.r8DirtyRects)
        {
            glTexSubImage2D(GL_TEXTURE_2D, 0, r.x, r.y, r.w, r.h, GL_RED,
                            GL_UNSIGNED_BYTE,
                            atlas.r8Pixels.data() + r.y * atlas.w + r.x);
        }
        glPixelStorei(GL_UNPACK_ROW_LENGTH, 0);
    }
    glPixelStorei(GL_UNPACK_ALIGNMENT, 4);
    atlas.r8NeedsFullUpload = false;
    atlas.r8DirtyRects.clear();
}

void GLRenderer::uploadAtlasRGBA(FontAtlas &atlas)
{
    if (!atlas.rgbaNeedsFullUpload && atlas.rgbaDirtyRects.empty())
        return;
    ensureAtlasBuffer(atlas, true);
    glPixelStorei(GL_UNPACK_ALIGNMENT, 1);
    if (atlas.textureRGBA == 0)
    {
        glGenTextures(1, &atlas.textureRGBA);
        glBindTexture(GL_TEXTURE_2D, atlas.textureRGBA);
        glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA, atlas.w, atlas.h, 0, GL_BGRA,
                     GL_UNSIGNED_BYTE, atlas.rgbaPixels.data());
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
    }
    else if (atlas.rgbaNeedsFullUpload)
    {
        glBindTexture(GL_TEXTURE_2D, atlas.textureRGBA);
        glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA, atlas.w, atlas.h, 0, GL_BGRA,
                     GL_UNSIGNED_BYTE, atlas.rgbaPixels.data());
    }
    else
    {
        glBindTexture(GL_TEXTURE_2D, atlas.textureRGBA);
        glPixelStorei(GL_UNPACK_ROW_LENGTH, atlas.w);
        for (const auto &r : atlas.rgbaDirtyRects)
        {
            glTexSubImage2D(GL_TEXTURE_2D, 0, r.x, r.y, r.w, r.h, GL_BGRA,
                            GL_UNSIGNED_BYTE,
                            atlas.rgbaPixels.data() + r.y * atlas.w * 4 + r.x * 4);
        }
        glPixelStorei(GL_UNPACK_ROW_LENGTH, 0);
    }
    glPixelStorei(GL_UNPACK_ALIGNMENT, 4);
    atlas.rgbaNeedsFullUpload = false;
    atlas.rgbaDirtyRects.clear();
}

void GLRenderer::uploadPendingAtlas(FontAtlas &atlas)
{
    uploadAtlasR8(atlas);
    uploadAtlasRGBA(atlas);
}

void GLRenderer::ensureGlyph(FontAtlas &atlas, unsigned int codepoint)
{
    // FT glyph raster + glyph/pixel/dirty mutation: serialized vs
    // measure-time shaping sharing the same FT_Face (see m_atlasMutex).
    std::lock_guard<std::mutex> lock(m_atlasMutex);
    if (atlas.glyphs.count(codepoint))
        return;

    FT_Face face = atlas.ftFace;
    if (!face)
        return;

    // Try loading the glyph
    FT_UInt glyphIndex = FT_Get_Char_Index(face, codepoint);
    FontAtlas *renderAtlas = &atlas;
    bool isColor = false;

    // Check emoji font — prefer it for non-ASCII codepoints when available
    auto emojiIt = m_emojiAtlases.find(atlas.fontSize);
    if (emojiIt != m_emojiAtlases.end() && emojiIt->second->ftFace)
    {
        FT_UInt emojiGlyph = FT_Get_Char_Index(emojiIt->second->ftFace, codepoint);
        if (emojiGlyph != 0 && (glyphIndex == 0 || codepoint >= 0x80))
        {
            renderAtlas = emojiIt->second.get();
            face = renderAtlas->ftFace;
            glyphIndex = emojiGlyph;
            isColor = true;
        }
    }

    // Load and render the glyph
    FT_Int32 loadFlags = FT_LOAD_RENDER;
    if (isColor)
        loadFlags |= FT_LOAD_COLOR;
    if (FT_Load_Glyph(face, glyphIndex, loadFlags))
    {
        // Store empty glyph to avoid retrying
        GlyphInfo gi = {};
        gi.isColor = isColor;
        gi.emojiRouted = (renderAtlas != &atlas);
        atlas.glyphs[codepoint] = gi;
        return;
    }

    auto &bmp = face->glyph->bitmap;
    // Determine color from actual pixel mode, not from font selection
    bool isColorGlyph = (bmp.pixel_mode == FT_PIXEL_MODE_BGRA);
    GlyphInfo gi;
    gi.ax = (float)face->glyph->advance.x / 64.0f;
    gi.ay = (float)face->glyph->advance.y / 64.0f;
    gi.bx = (float)face->glyph->bitmap_left;
    gi.by = (float)face->glyph->bitmap_top;
    gi.gw = (float)bmp.width;
    gi.gh = (float)bmp.rows;
    gi.isColor = isColorGlyph;
    gi.emojiRouted = (renderAtlas != &atlas);
    if (isColorGlyph && renderAtlas->actualStrikeHeight > 0)
        gi.emojiScale = (float)atlas.fontSize / (float)renderAtlas->actualStrikeHeight;

    ensureAtlasBuffer(*renderAtlas, isColorGlyph);

    int glyphW = bmp.width > 0 ? (int)bmp.width : 1;
    int glyphH = bmp.rows > 0 ? (int)bmp.rows : 1;
    int pad = 1;

    // Row packing
    int &cursorX = isColorGlyph ? renderAtlas->rgbaCursorX : renderAtlas->r8CursorX;
    int &cursorY = isColorGlyph ? renderAtlas->rgbaCursorY : renderAtlas->r8CursorY;
    int &rowH = isColorGlyph ? renderAtlas->rgbaRowH : renderAtlas->r8RowH;

    if (cursorX + glyphW + pad > renderAtlas->w)
    {
        cursorX = 0;
        cursorY += rowH + pad;
        rowH = 0;
    }
    while (cursorY + glyphH + pad > renderAtlas->h)
    {
        // Grow the buffer actually being packed (not the routing guess)
        // and bail out as an empty glyph when the atlas is maxed out.
        if (!growAtlas(*renderAtlas, isColorGlyph))
        {
            GlyphInfo empty = {};
            empty.emojiRouted = (renderAtlas != &atlas);
            atlas.glyphs[codepoint] = empty;
            return;
        }
    }
    if (glyphH > rowH)
        rowH = glyphH;

    // Store pixel coordinates before blit (atlas dimensions are final after grow)
    gi.px = cursorX;
    gi.py = cursorY;

    // Blit glyph into the CPU pixel buffer and record the dirty rect
    // for the next flush() upload. No GL here: this runs during
    // measure/record, which must stay GL-free for the render thread.
    if (bmp.width > 0 && bmp.rows > 0)
    {
        if (isColorGlyph)
        {
            for (int row = 0; row < (int)bmp.rows; row++)
            {
                memcpy(renderAtlas->rgbaPixels.data() + (cursorY + row) * renderAtlas->w * 4 + cursorX * 4,
                       bmp.buffer + row * bmp.pitch,
                       bmp.width * 4);
            }
        }
        else
        {
            for (int row = 0; row < (int)bmp.rows; row++)
            {
                memcpy(renderAtlas->r8Pixels.data() + (cursorY + row) * renderAtlas->w + cursorX,
                       bmp.buffer + row * bmp.pitch,
                       bmp.width);
            }
        }
        auto &rects = isColorGlyph ? renderAtlas->rgbaDirtyRects
                                   : renderAtlas->r8DirtyRects;
        bool &full = isColorGlyph ? renderAtlas->rgbaNeedsFullUpload
                                  : renderAtlas->r8NeedsFullUpload;
        if (!full)
        {
            rects.push_back(FontAtlas::DirtyRect{cursorX, cursorY, glyphW, glyphH});
            if (rects.size() > 64)
            {
                // Many new glyphs in one frame: one full upload is
                // cheaper than dozens of sub-image calls.
                full = true;
                rects.clear();
            }
        }
    }

    cursorX += glyphW + pad;

    // Store glyph — always in the REQUESTING atlas, with src pointing to the
    // atlas that actually has the pixel data (same atlas or emoji atlas)
    atlas.glyphs[codepoint] = gi;
    // Also store in the render atlas if different (so emoji atlas also has it)
    if (renderAtlas != &atlas)
    {
        renderAtlas->glyphs[codepoint] = gi;
    }
}

void GLRenderer::shapeText(const std::string &text, FontAtlas &atlas,
                           std::vector<ShapedGlyph> &out)
{
    // Measure shaping (commit thread) vs glyph raster (presenting
    // thread) share this FT_Face's glyph slot (fallback path loads
    // glyphs): serialize all face use under m_atlasMutex.
    std::lock_guard<std::mutex> lock(m_atlasMutex);
    out.clear();
    if (text.empty())
        return;

#ifdef MORPH_FEATURE_HARFBUZZ
    if (!atlas.hbFont)
        return;

    hb_buffer_t *buf = hb_buffer_create();
    hb_buffer_add_utf8(buf, text.c_str(), (int)text.size(), 0, (int)text.size());
    hb_buffer_set_direction(buf, HB_DIRECTION_LTR);
    hb_buffer_set_script(buf, HB_SCRIPT_COMMON);
    hb_buffer_set_language(buf, hb_language_from_string("en", -1));
    hb_shape(atlas.hbFont, buf, nullptr, 0);

    unsigned int glyphCount = 0;
    hb_glyph_info_t *glyphInfo = hb_buffer_get_glyph_infos(buf, &glyphCount);
    hb_glyph_position_t *glyphPos = hb_buffer_get_glyph_positions(buf, &glyphCount);

    for (unsigned int i = 0; i < glyphCount; i++)
    {
        ShapedGlyph sg;
        sg.glyphIndex = glyphInfo[i].codepoint;
        sg.ax = glyphPos[i].x_advance / 64.0f;
        sg.ay = glyphPos[i].y_advance / 64.0f;
        sg.dx = glyphPos[i].x_offset / 64.0f;
        sg.dy = glyphPos[i].y_offset / 64.0f;

        // Extract original codepoint from cluster byte offset
        size_t clusterPos = glyphInfo[i].cluster;
        sg.codepoint = utf8ToCodepoint(text, clusterPos);

        out.push_back(sg);
    }

    hb_buffer_destroy(buf);
#else
    // FreeType-only shaping (no HarfBuzz in this build): 1:1 codepoint
    // mapping with native kerning. No ligatures, complex-script joining,
    // or mark positioning — those need MORPH_FEATURE_HARFBUZZ, enabled
    // automatically for emoji, complex scripts, dynamic text, or inputs.
    if (!atlas.ftFace)
        return;
    FT_Face face = atlas.ftFace;
    bool kern = FT_HAS_KERNING(face) != 0;
    FT_UInt prev = 0;
    size_t pos = 0;
    while (pos < text.size())
    {
        unsigned int cp = utf8ToCodepoint(text, pos);
        FT_UInt glyph = (cp == 0) ? 0 : FT_Get_Char_Index(face, cp);
        float ax = 0, ay = 0;
        if (FT_Load_Glyph(face, glyph, FT_LOAD_DEFAULT) == 0)
        {
            ax = (float)(face->glyph->advance.x >> 6);
            ay = (float)(face->glyph->advance.y >> 6);
            if (kern && prev != 0 && glyph != 0)
            {
                FT_Vector delta;
                if (FT_Get_Kerning(face, prev, glyph, FT_KERNING_DEFAULT, &delta) == 0)
                    ax += (float)(delta.x >> 6);
            }
        }
        ShapedGlyph sg;
        sg.glyphIndex = glyph;
        sg.ax = ax;
        sg.ay = ay;
        sg.dx = 0;
        sg.dy = 0;
        sg.codepoint = cp;
        out.push_back(sg);
        prev = glyph;
    }
#endif
}

float GLRenderer::lineHeightPx(float fontSize, CSS::FontWeight fontWeight)
{
    if (!(fontSize > 0.0f))
        return 0.0f;
    auto& atlas = getOrCreateAtlas((int)fontSize, fontWeight);
    FT_Face face = atlas.ftFace;
    if (!face || face->units_per_EM == 0)
        return fontSize * 1.4f;
    // hhea total height (ascender - descender + lineGap) in font units:
    // the face's natural CSS `line-height: normal` ratio. DejaVu Sans
    // measures 1.164 — matching browser layout of the same font, where
    // the fixed historical 1.4em inflated every text line by ~20%.
    float natural = (float)face->height / (float)face->units_per_EM;
    if (!(natural > 0.5f && natural < 3.0f))
        return fontSize * 1.4f;
    return fontSize * natural;
}

float GLRenderer::measureTextWidth(const std::string &text, float fontSize,
                                   CSS::FontWeight fontWeight,
                                   float letterSpacing)
{
    if (text.empty() || fontSize < 1)
        return 0;
    // Memoized: shaping is deterministic for (text, size, weight,
    // spacing) until the atlas/font changes, which never happens
    // mid-session. Layout re-measures the same words per pass.
    std::string cacheKey;
    cacheKey.reserve(text.size() + 16);
    cacheKey.append(text);
    cacheKey.push_back('\0');
    {
        uint32_t fsBits = 0, lsBits = 0;
        std::memcpy(&fsBits, &fontSize, sizeof(float));
        std::memcpy(&lsBits, &letterSpacing, sizeof(float));
        cacheKey.append(reinterpret_cast<const char *>(&fsBits), sizeof(uint32_t));
        cacheKey.append(reinterpret_cast<const char *>(&lsBits), sizeof(uint32_t));
        uint8_t wb = static_cast<uint8_t>(fontWeight);
        cacheKey.append(reinterpret_cast<const char *>(&wb), sizeof(uint8_t));
    }
    if (auto hit = m_textWidthCache.find(cacheKey); hit != m_textWidthCache.end())
        return hit->second;
    int fs = (int)fontSize;
    auto &atlas = getOrCreateAtlas(fs, fontWeight);

    std::vector<ShapedGlyph> shaped;
    shapeText(text, atlas, shaped);

    float w = 0;
    for (size_t i = 0; i < shaped.size(); i++) {
        w += shaped[i].ax;
        if (i + 1 < shaped.size())
            w += letterSpacing;
    }
    if (m_textWidthCache.size() > 8192)
        m_textWidthCache.clear();
    m_textWidthCache.emplace(std::move(cacheKey), w);
    return w;
}

void GLRenderer::drawText(const std::string &text, float x, float y,
                          float color[4], TextAlign align,
                          float fontSize,
                          CSS::FontWeight fontWeight,
                          bool centerInk,
                          float letterSpacing)
{
    if (text.empty() || fontSize < 1)
        return;

    int fs = (int)fontSize;
    auto &atlas = getOrCreateAtlas(fs, fontWeight);

    // Ensure emoji atlas exists if emoji font is loadable
    FontAtlas *emojiAtlas = nullptr;
    {
        auto &ea = getOrCreateEmojiAtlas(fs);
        if (ea.ftFace)
            emojiAtlas = &ea;
    }

    // Shape the text
    std::vector<ShapedGlyph> shaped;
    shapeText(text, atlas, shaped);

    if (shaped.empty())
        return;

    float penX = std::round(x + m_scrollX);

    // Measure the run's glyph ink bounds (relative to the baseline) so the
    // text is optically centered inside its line box (height = the
    // font's natural line height, matching layout's line boxes).
    // Placing the baseline at y + fontSize only centers the em box, which
    // leaves the visible ink a few px above the middle.
    float inkTop = 0.0f, inkBottom = 0.0f;
    bool haveInk = false;
    for (auto &sg : shaped)
    {
        ensureGlyph(atlas, sg.codepoint);
        auto it = atlas.glyphs.find(sg.codepoint);
        if (it == atlas.glyphs.end())
            continue;
        auto &g = it->second;
        if (g.gw <= 0.0f || g.gh <= 0.0f)
            continue;
        float es = g.emojiScale;
        float top = -g.by * es + sg.dy;
        float bottom = top + g.gh * es;
        if (!haveInk)
        {
            inkTop = top;
            inkBottom = bottom;
            haveInk = true;
        }
        else
        {
            if (top < inkTop) inkTop = top;
            if (bottom > inkBottom) inkBottom = bottom;
        }
    }

    float penY = std::round(y + m_scrollY + fontSize);
    // Optical centering aligns each run's own ink — right for a lone run,
    // wrong for runs sharing a line (siblings would each get their own
    // baseline). Shared-line runs use the content-independent em baseline.
    if (centerInk && haveInk)
        penY = std::round(y + m_scrollY + lineHeightPx(fontSize, fontWeight) * 0.5f
                          - (inkTop + inkBottom) * 0.5f);

    // Measure total width for alignment
    float totalW = 0;
    for (size_t i = 0; i < shaped.size(); i++) {
        totalW += shaped[i].ax;
        if (i + 1 < shaped.size())
            totalW += letterSpacing;
    }

    if (align == TextAlign::Center)
        penX -= totalW * 0.5f;
    else if (align == TextAlign::Right)
        penX -= totalW;

    auto &batch = textBatch(fs, fontWeight).text;

    for (size_t si = 0; si < shaped.size(); si++)
    {
        auto &sg = shaped[si];
        float advance = (si + 1 < shaped.size()) ? letterSpacing : 0.0f;
        // Ensure glyph is rendered (may route to emoji atlas)
        ensureGlyph(atlas, sg.codepoint);

        auto it = atlas.glyphs.find(sg.codepoint);
        if (it == atlas.glyphs.end())
        {
            penX += sg.ax + advance;
            continue;
        }
        auto &g = it->second;

        float es = g.emojiScale;
        float qx = std::round(penX + g.bx * es + sg.dx);
        float qy = std::round(penY - g.by * es + sg.dy);

        if (g.gw > 0 && g.gh > 0)
        {
            // Compute UVs from pixel coords + source atlas dimensions
            // (resolved per draw — stored pointers would dangle across
            // unordered_map rehashes when new sizes arrive).
            FontAtlas *src = (g.emojiRouted && emojiAtlas) ? emojiAtlas : &atlas;
            float u1 = ((float)g.px + 0.5f) / src->w;
            float v1 = ((float)g.py + 0.5f) / src->h;
            float u2 = ((float)(g.px + (int)g.gw) - 0.5f) / src->w;
            float v2 = ((float)(g.py + (int)g.gh) - 0.5f) / src->h;
            batch.push_back({qx, qy, g.gw * es, g.gh * es,
                             u1, v1, u2, v2,
                             color[0], color[1], color[2], color[3],
                             g.isColor ? 1.0f : 0.0f});
#ifdef MORPH_FEATURE_TRANSFORM
            applyModel(batch.back());
#endif
        }
        penX += (es != 1.0f ? g.ax * es : sg.ax) + advance;
    }
}
#endif

GLRenderer::~GLRenderer()
{
    shutdown();
}

// Release all GL objects. Must run while the renderer's own context is
// current: independent window contexts reuse the same small-integer
// names, so deleting on a foreign context murders the surviving
// window's VAO/shaders/atlas (white screen, alive tree). Idempotent —
// safe as both an explicit pre-destroy step and the dtor backstop.
void GLRenderer::shutdown()
{
    if (m_vao)
        glDeleteVertexArrays(1, &m_vao);
    m_vao = 0;
    if (m_vbo)
        glDeleteBuffers(1, &m_vbo);
    m_vbo = 0;
    if (m_ibo)
        glDeleteBuffers(1, &m_ibo);
    m_ibo = 0;
    if (m_instVBO)
        glDeleteBuffers(1, &m_instVBO);
    m_instVBO = 0;
    if (m_shader)
        glDeleteProgram(m_shader);
    m_shader = 0;
#if defined(MORPH_FEATURE_GRADIENT) || defined(MORPH_FEATURE_SHADOW)
    if (m_gradVAO)
        glDeleteVertexArrays(1, &m_gradVAO);
    m_gradVAO = 0;
    if (m_gradShader)
        glDeleteProgram(m_gradShader);
    m_gradShader = 0;
#endif
#ifdef MORPH_FEATURE_TEXT
    if (m_textVAO)
        glDeleteVertexArrays(1, &m_textVAO);
    m_textVAO = 0;
    if (m_textInstVBO)
        glDeleteBuffers(1, &m_textInstVBO);
    m_textInstVBO = 0;
    if (m_textShader)
        glDeleteProgram(m_textShader);
    m_textShader = 0;
    for (auto &[_, a] : m_atlases)
    {
        if (a->textureR8)
            glDeleteTextures(1, &a->textureR8);
        if (a->textureRGBA)
            glDeleteTextures(1, &a->textureRGBA);
#ifdef MORPH_FEATURE_HARFBUZZ
        if (a->hbFont)
            hb_font_destroy(a->hbFont);
#endif
        if (a->ftFace)
            FT_Done_Face(a->ftFace);
    }
    m_atlases.clear();
    for (auto &[_, a] : m_emojiAtlases)
    {
        if (a->textureRGBA)
            glDeleteTextures(1, &a->textureRGBA);
        if (a->ftFace)
            FT_Done_Face(a->ftFace);
    }
    m_emojiAtlases.clear();
    if (m_ft)
        FT_Done_FreeType(m_ft);
    m_ft = nullptr;
#endif
#if defined(MORPH_FEATURE_IMAGE) || defined(MORPH_FEATURE_SVG)
    if (m_imageVAO)
        glDeleteVertexArrays(1, &m_imageVAO);
    m_imageVAO = 0;
    if (m_imageInstVBO)
        glDeleteBuffers(1, &m_imageInstVBO);
    m_imageInstVBO = 0;
    if (m_imageShader)
        glDeleteProgram(m_imageShader);
    m_imageShader = 0;
    for (unsigned int handle : m_dynamicHandles)
    {
        auto it = m_recordsByHandle.find(handle);
        if (it != m_recordsByHandle.end() && it->second && it->second->tex)
            glDeleteTextures(1, &it->second->tex);
    }
    m_dynamicHandles.clear();
    m_recordsByHandle.clear();
    for (GLuint t : m_pendingDeletes)
        glDeleteTextures(1, &t);
    m_pendingDeletes.clear();
#endif
#ifdef MORPH_FEATURE_IMAGE
    for (auto &[_, entry] : m_textureCache)
        if (entry.rec && entry.rec->tex)
            glDeleteTextures(1, &entry.rec->tex);
    m_textureCache.clear();
#endif
    m_ready = false;
}

bool GLRenderer::ensureReady()
{
    if (m_ready.load(std::memory_order_acquire))
        return true;
    // Creation is single-executed under the mutex: the committing
    // thread (first commit) and presenting thread (first flush) can
    // both arrive here; GL object creation must happen exactly once,
    // on whichever thread holds the context at that moment.
    std::lock_guard<std::mutex> lock(m_readyMutex);
    if (m_ready.load(std::memory_order_acquire))
        return true;

    createProgram(kQuadVertSrc, kQuadFragSrc, m_shader, m_uProj);
    m_uStencilMode = glGetUniformLocation(m_shader, "uStencilMode");
    createQuadBuffers();

#if defined(MORPH_FEATURE_GRADIENT) || defined(MORPH_FEATURE_SHADOW)
    createProgram(kGradQuadVertSrc, kGradQuadFragSrc, m_gradShader, m_gradUProj);
    m_gradUModel = glGetUniformLocation(m_gradShader, "uModel");
    m_gradURect = glGetUniformLocation(m_gradShader, "uRect");
    m_gradUDir = glGetUniformLocation(m_gradShader, "uGradDir");
    m_gradUCount = glGetUniformLocation(m_gradShader, "uGradCount");
    m_gradUColors = glGetUniformLocation(m_gradShader, "uGradColors");
    m_gradUOffsets = glGetUniformLocation(m_gradShader, "uGradOffsets");
    m_gradURepeating = glGetUniformLocation(m_gradShader, "uGradRepeating");
    m_gradUPeriod = glGetUniformLocation(m_gradShader, "uGradPeriod");
    m_gradUKind = glGetUniformLocation(m_gradShader, "uGradKind");
    m_gradUCenter = glGetUniformLocation(m_gradShader, "uGradCenter");
    m_gradURadius = glGetUniformLocation(m_gradShader, "uGradRadius");
    m_gradUFrom = glGetUniformLocation(m_gradShader, "uGradFrom");
    m_gradURadii = glGetUniformLocation(m_gradShader, "uRadii");
    m_gradUBorderWidth = glGetUniformLocation(m_gradShader, "uBorderWidth");
    m_gradUBorderColor = glGetUniformLocation(m_gradShader, "uBorderColor");
    m_gradUStencil = glGetUniformLocation(m_gradShader, "uStencilMode");
    m_gradUBorderCount = glGetUniformLocation(m_gradShader, "uBorderCount");
    m_gradUBorderColors = glGetUniformLocation(m_gradShader, "uBorderColors");
    m_gradUBorderOffsets = glGetUniformLocation(m_gradShader, "uBorderOffsets");
    m_gradUBorderRepeating = glGetUniformLocation(m_gradShader, "uBorderRepeating");
    m_gradUBorderPeriod = glGetUniformLocation(m_gradShader, "uBorderPeriod");
    m_gradUBorderKind = glGetUniformLocation(m_gradShader, "uBorderKind");
    m_gradUBorderCenter = glGetUniformLocation(m_gradShader, "uBorderCenter");
    m_gradUBorderRadius = glGetUniformLocation(m_gradShader, "uBorderRadius");
    m_gradUBorderFrom = glGetUniformLocation(m_gradShader, "uBorderFrom");
    m_gradUBorderDir = glGetUniformLocation(m_gradShader, "uBorderDir");
    m_gradUBorderProjLen = glGetUniformLocation(m_gradShader, "uBorderProjLen");
#ifdef MORPH_FEATURE_SHADOW
    m_shadowUMode = glGetUniformLocation(m_gradShader, "uShadowMode");
    m_shadowUCount = glGetUniformLocation(m_gradShader, "uShadowCount");
    m_shadowUGeom = glGetUniformLocation(m_gradShader, "uShadowGeom");
    m_shadowUColor = glGetUniformLocation(m_gradShader, "uShadowColor");
    m_shadowUBox = glGetUniformLocation(m_gradShader, "uShadowBox");
    m_shadowURadii = glGetUniformLocation(m_gradShader, "uShadowRadii");
#endif
    createGradBuffers();
#endif

#ifdef MORPH_FEATURE_TEXT
    if (FT_Init_FreeType(&m_ft))
    {
        fprintf(stderr, "[GLRenderer] failed to init FreeType\n");
    }
    createProgram(kTextVertSrc, kTextFragSrc, m_textShader, m_textUProj);
    m_textUAtlas = glGetUniformLocation(m_textShader, "uAtlas");
    m_textUColorAtlas = glGetUniformLocation(m_textShader, "uColorAtlas");
    createTextBuffers();
#endif

#if defined(MORPH_FEATURE_IMAGE) || defined(MORPH_FEATURE_SVG)
    createProgram(kImageVertSrc, kImageFragSrc, m_imageShader, m_imageUProj);
    m_imageUTexture = glGetUniformLocation(m_imageShader, "uTexture");
    m_imageUStencil = glGetUniformLocation(m_imageShader, "uStencilMode");
    createImageBuffers();
#endif

    m_ready = true;
#if defined(MORPH_FEATURE_TEXT) && (defined(MORPH_FEATURE_IMAGE) || defined(MORPH_FEATURE_SVG))
    return m_shader != 0 && m_textShader != 0 && m_imageShader != 0;
#elif defined(MORPH_FEATURE_TEXT)
    return m_shader != 0 && m_textShader != 0;
#elif defined(MORPH_FEATURE_IMAGE) || defined(MORPH_FEATURE_SVG)
    return m_shader != 0 && m_imageShader != 0;
#else
    return m_shader != 0;
#endif
}

void GLRenderer::clear()
{
    if (!ensureReady())
        return;
    glEnable(GL_BLEND);
    glBlendFunc(GL_SRC_ALPHA, GL_ONE_MINUS_SRC_ALPHA);
#ifdef MORPH_FEATURE_TRANSFORM
    // 3D transforms write real depth; 2D content stays at z=0 and passes
    // GL_LEQUAL, so the painter's algorithm for untransformed content is
    // unaffected while rotated/translated 3D layers occlude correctly.
    glEnable(GL_DEPTH_TEST);
    glDepthFunc(GL_LEQUAL);
#endif
    glClear(GL_COLOR_BUFFER_BIT | GL_DEPTH_BUFFER_BIT | GL_STENCIL_BUFFER_BIT);
    m_stencilClipDepth = 0;
    m_roundedClipStack.clear();
}

void GLRenderer::beginClip(float x, float y, float w, float h)
{
    // Draws are batched until flush(); anything queued before this clip must
    // hit the framebuffer unclipped, and anything queued after it must be
    // drawn while the scissor is still active — so flush on both edges,
    // mirroring the stencil-clip pattern in beginRoundedClip/endRoundedClip.
    flush(m_proj);
    float cx = x + m_scrollX;
    float cy = y + m_scrollY;
    float cw = w, ch = h;
    // Nested overflow clips intersect like in browsers: a child box that has
    // scrolled (partly) out of its parent must not paint over sibling boxes.
    // Without this the inner rect replaces the outer scissor and descendants
    // (e.g. nested scroll text) leak onto whatever is behind the scrolled box.
    if (!m_scissorStack.empty())
    {
        const auto &o = m_scissorStack.back();
        float ix = std::max(cx, o[0]);
        float iy = std::max(cy, o[1]);
        float ir = std::min(cx + cw, o[0] + o[2]);
        float ib = std::min(cy + ch, o[1] + o[3]);
        cx = ix;
        cy = iy;
        cw = std::max(0.0f, ir - ix);
        ch = std::max(0.0f, ib - iy);
    }
    glEnable(GL_SCISSOR_TEST);
    glScissor((GLint)cx, m_fbHeight - (GLint)(cy + ch), (GLsizei)cw, (GLsizei)ch);
    m_scissorStack.push_back({cx, cy, cw, ch});
    m_scissorClipDepth++;
}

void GLRenderer::endClip()
{
    flush(m_proj);
    if (!m_scissorStack.empty())
        m_scissorStack.pop_back();
    m_scissorClipDepth--;
    if (m_scissorClipDepth <= 0 || m_scissorStack.empty())
    {
        m_scissorClipDepth = 0;
        m_scissorStack.clear();
        glDisable(GL_SCISSOR_TEST);
    }
    else
    {
        const auto& outer = m_scissorStack.back();
        glScissor((GLint)outer[0], m_fbHeight - (GLint)(outer[1] + outer[3]),
                  (GLsizei)outer[2], (GLsizei)outer[3]);
    }
}

size_t GLRenderer::ringUpload(GLuint vbo, const void* data, size_t bytes,
                              size_t& cap, size_t& off)
{
    if (bytes == 0)
        return 0;
    if (bytes > cap)
    {
        size_t grown = cap * 2;
        if (grown < (size_t(1) << 20))
            grown = size_t(1) << 20;
        cap = bytes > grown ? bytes : grown;
        glBindBuffer(GL_ARRAY_BUFFER, vbo);
        glBufferData(GL_ARRAY_BUFFER, (GLsizeiptr)cap, nullptr, GL_DYNAMIC_DRAW);
        off = 0;
    }
    else if (off + bytes > cap)
    {
        // Wrap: orphan the storage — draws already submitted keep
        // reading it, new draws get the fresh allocation.
        glBindBuffer(GL_ARRAY_BUFFER, vbo);
        glBufferData(GL_ARRAY_BUFFER, (GLsizeiptr)cap, nullptr, GL_DYNAMIC_DRAW);
        off = 0;
    }
    glBufferSubData(GL_ARRAY_BUFFER, (GLintptr)off, (GLsizeiptr)bytes, data);
    size_t base = off;
    off += bytes;
    return base;
}

// Instance-attribute specs with a ring base offset. Callers must
// have the VAO bound and the instance VBO bound to ARRAY_BUFFER.
void GLRenderer::bindQuadInstAttribs(size_t base)
{
    glEnableVertexAttribArray(1);
    glVertexAttribPointer(1, 4, GL_FLOAT, GL_FALSE, sizeof(Instance), (void*)(base + offsetof(Instance, x)));
    glEnableVertexAttribArray(2);
    glVertexAttribPointer(2, 4, GL_FLOAT, GL_FALSE, sizeof(Instance), (void*)(base + offsetof(Instance, r)));
    glEnableVertexAttribArray(3);
    glVertexAttribPointer(3, 4, GL_FLOAT, GL_FALSE, sizeof(Instance), (void*)(base + offsetof(Instance, radii)));
    glEnableVertexAttribArray(4);
    glVertexAttribPointer(4, 1, GL_FLOAT, GL_FALSE, sizeof(Instance), (void*)(base + offsetof(Instance, borderWidth)));
    glEnableVertexAttribArray(5);
    glVertexAttribPointer(5, 4, GL_FLOAT, GL_FALSE, sizeof(Instance), (void*)(base + offsetof(Instance, br)));
    glEnableVertexAttribArray(6);
    glVertexAttribPointer(6, 1, GL_FLOAT, GL_FALSE, sizeof(Instance), (void*)(base + offsetof(Instance, borderOnly)));
    glEnableVertexAttribArray(11);
    glVertexAttribPointer(11, 1, GL_FLOAT, GL_FALSE, sizeof(Instance), (void*)(base + offsetof(Instance, borderMode)));
    glEnableVertexAttribArray(12);
    glVertexAttribPointer(12, 2, GL_FLOAT, GL_FALSE, sizeof(Instance), (void*)(base + offsetof(Instance, borderAdjS)));
#ifdef MORPH_FEATURE_TRANSFORM
    glEnableVertexAttribArray(7);
    glVertexAttribPointer(7, 4, GL_FLOAT, GL_FALSE, sizeof(Instance), (void*)(base + offsetof(Instance, model) + 0));
    glEnableVertexAttribArray(8);
    glVertexAttribPointer(8, 4, GL_FLOAT, GL_FALSE, sizeof(Instance), (void*)(base + offsetof(Instance, model) + 16));
    glEnableVertexAttribArray(9);
    glVertexAttribPointer(9, 4, GL_FLOAT, GL_FALSE, sizeof(Instance), (void*)(base + offsetof(Instance, model) + 32));
    glEnableVertexAttribArray(10);
    glVertexAttribPointer(10, 4, GL_FLOAT, GL_FALSE, sizeof(Instance), (void*)(base + offsetof(Instance, model) + 48));
#endif
}

#ifdef MORPH_FEATURE_TEXT
void GLRenderer::bindTextInstAttribs(size_t base)
{
    glEnableVertexAttribArray(1);
    glVertexAttribPointer(1, 4, GL_FLOAT, GL_FALSE, sizeof(TextInstance), (void*)(base + offsetof(TextInstance, x)));
    glEnableVertexAttribArray(2);
    glVertexAttribPointer(2, 4, GL_FLOAT, GL_FALSE, sizeof(TextInstance), (void*)(base + offsetof(TextInstance, u1)));
    glEnableVertexAttribArray(3);
    glVertexAttribPointer(3, 4, GL_FLOAT, GL_FALSE, sizeof(TextInstance), (void*)(base + offsetof(TextInstance, r)));
    glEnableVertexAttribArray(4);
    glVertexAttribPointer(4, 1, GL_FLOAT, GL_FALSE, sizeof(TextInstance), (void*)(base + offsetof(TextInstance, isColor)));
#ifdef MORPH_FEATURE_TRANSFORM
    glEnableVertexAttribArray(7);
    glVertexAttribPointer(7, 4, GL_FLOAT, GL_FALSE, sizeof(TextInstance), (void*)(base + offsetof(TextInstance, model) + 0));
    glEnableVertexAttribArray(8);
    glVertexAttribPointer(8, 4, GL_FLOAT, GL_FALSE, sizeof(TextInstance), (void*)(base + offsetof(TextInstance, model) + 16));
    glEnableVertexAttribArray(9);
    glVertexAttribPointer(9, 4, GL_FLOAT, GL_FALSE, sizeof(TextInstance), (void*)(base + offsetof(TextInstance, model) + 32));
    glEnableVertexAttribArray(10);
    glVertexAttribPointer(10, 4, GL_FLOAT, GL_FALSE, sizeof(TextInstance), (void*)(base + offsetof(TextInstance, model) + 48));
#endif
}
#endif

#if defined(MORPH_FEATURE_IMAGE) || defined(MORPH_FEATURE_SVG)
void GLRenderer::bindImageInstAttribs(size_t base)
{
    glEnableVertexAttribArray(1);
    glVertexAttribPointer(1, 4, GL_FLOAT, GL_FALSE, sizeof(ImageInstance), (void*)(base + offsetof(ImageInstance, x)));
    glEnableVertexAttribArray(2);
    glVertexAttribPointer(2, 4, GL_FLOAT, GL_FALSE, sizeof(ImageInstance), (void*)(base + offsetof(ImageInstance, u1)));
    glEnableVertexAttribArray(3);
    glVertexAttribPointer(3, 4, GL_FLOAT, GL_FALSE, sizeof(ImageInstance), (void*)(base + offsetof(ImageInstance, tintR)));
#ifdef MORPH_FEATURE_TRANSFORM
    glEnableVertexAttribArray(7);
    glVertexAttribPointer(7, 4, GL_FLOAT, GL_FALSE, sizeof(ImageInstance), (void*)(base + offsetof(ImageInstance, model) + 0));
    glEnableVertexAttribArray(8);
    glVertexAttribPointer(8, 4, GL_FLOAT, GL_FALSE, sizeof(ImageInstance), (void*)(base + offsetof(ImageInstance, model) + 16));
    glEnableVertexAttribArray(9);
    glVertexAttribPointer(9, 4, GL_FLOAT, GL_FALSE, sizeof(ImageInstance), (void*)(base + offsetof(ImageInstance, model) + 32));
    glEnableVertexAttribArray(10);
    glVertexAttribPointer(10, 4, GL_FLOAT, GL_FALSE, sizeof(ImageInstance), (void*)(base + offsetof(ImageInstance, model) + 48));
#endif
}
#endif

void GLRenderer::beginRoundedClip(float x, float y, float w, float h, const float radii[4])
{
    flush(m_proj);

    // Use GL_INCR so nested masks properly intersect:
    //   Level 1: stencil goes 0→1 for fragments inside shape 1.
    //   Level 2: stencil goes 1→2 for fragments inside BOTH shape 1 AND shape 2.
    // Because discard in the shader prevents INCR for fragments outside the shape,
    // only the intersection of all ancestor masks plus this shape passes.
    glEnable(GL_STENCIL_TEST);
    glStencilFunc(GL_EQUAL, m_stencilClipDepth | (m_damageStencil ? 0x80 : 0), 0xFF);
    glStencilOp(GL_KEEP, GL_KEEP, GL_INCR);
    glColorMask(GL_FALSE, GL_FALSE, GL_FALSE, GL_FALSE);
    glDepthMask(GL_FALSE);

    glUseProgram(m_shader);
    glUniformMatrix4fv(m_uProj, 1, GL_FALSE, m_proj);
    glUniform1i(m_uStencilMode, 1);

    Instance inst = {x + m_scrollX, y + m_scrollY,
                     w, h,
                     1.0f, 1.0f, 1.0f, 1.0f,
                     {radii[0], radii[1], radii[2], radii[3]}, 0.0f, 0.0f, 0.0f, 0.0f, 0.0f, 0.0f};
#ifdef MORPH_FEATURE_TRANSFORM
    applyModel(inst);
#endif
    // Remember the shape so endRoundedClip can DECR it back out.
    m_roundedClipStack.push_back(inst);
    glBindVertexArray(m_vao);
    glBindBuffer(GL_ARRAY_BUFFER, m_instVBO);
    size_t clipBase =
        ringUpload(m_instVBO, &inst, sizeof(Instance), m_instCap, m_instOff);
    bindQuadInstAttribs(clipBase);
    m_drawCalls++;
    m_clipDraws++;
    glDrawElementsInstanced(GL_TRIANGLES, 6, GL_UNSIGNED_INT, (void*)0, 1);

    glUniform1i(m_uStencilMode, 0);
    glColorMask(GL_TRUE, GL_TRUE, GL_TRUE, GL_TRUE);
    glDepthMask(GL_TRUE);

    int newRef = m_stencilClipDepth + 1;
    if (m_damageStencil)
    {
        newRef |= 0x80;
    }
    glStencilFunc(GL_EQUAL, newRef, 0xFF);
    glStencilOp(GL_KEEP, GL_KEEP, GL_KEEP);

    m_stencilClipDepth++;
}

void GLRenderer::endRoundedClip()
{
    flush(m_proj);
    // Undo this clip's INCR: redraw the shape testing for exactly the
    // level this clip raised it to and DECR those fragments back to
    // the outer level. Skipping this (only lowering the depth counter
    // and the test func) strands the incremented level inside the
    // clip's rect for the rest of the frame — any later paint testing
    // the outer level (a sibling overlay, a playhead, anything drawn
    // after a rounded clip over its area) is then discarded there.
    int depthBefore = m_stencilClipDepth;
    if (!m_roundedClipStack.empty())
    {
        Instance inst = m_roundedClipStack.back();
        m_roundedClipStack.pop_back();
        if (depthBefore > 0)
        {
            int ref = depthBefore | (m_damageStencil ? 0x80 : 0);
            glEnable(GL_STENCIL_TEST);
            glStencilFunc(GL_EQUAL, ref, 0xFF);
            glStencilOp(GL_KEEP, GL_KEEP, GL_DECR);
            glColorMask(GL_FALSE, GL_FALSE, GL_FALSE, GL_FALSE);
            glDepthMask(GL_FALSE);

            glUseProgram(m_shader);
            glUniformMatrix4fv(m_uProj, 1, GL_FALSE, m_proj);
            glUniform1i(m_uStencilMode, 1);
            glBindVertexArray(m_vao);
            glBindBuffer(GL_ARRAY_BUFFER, m_instVBO);
            size_t clipBase =
                ringUpload(m_instVBO, &inst, sizeof(Instance), m_instCap, m_instOff);
            bindQuadInstAttribs(clipBase);
            m_drawCalls++;
            m_clipDraws++;
            glDrawElementsInstanced(GL_TRIANGLES, 6, GL_UNSIGNED_INT, (void*)0, 1);
            glUniform1i(m_uStencilMode, 0);

            glColorMask(GL_TRUE, GL_TRUE, GL_TRUE, GL_TRUE);
            glDepthMask(GL_TRUE);
            glStencilOp(GL_KEEP, GL_KEEP, GL_KEEP);
        }
    }
    m_stencilClipDepth--;
    if (m_stencilClipDepth > 0)
    {
        int ref = m_stencilClipDepth;
        if (m_damageStencil)
        {
            ref |= 0x80;
        }
        glStencilFunc(GL_EQUAL, ref, 0xFF);
    }
    else
    {
        m_stencilClipDepth = 0;
        if (m_damageStencil)
        {
            // Damage mask still governs this raster (forge partial
            // repaint): stay enabled testing level 0 + mask bit.
            // Disabling here let later batches in the same present
            // draw UNMASKED — a panel background flushed after its
            // first child clip overpainted regions the damage cull
            // then never repainted (black timeline panels).
            glEnable(GL_STENCIL_TEST);
            glStencilFunc(GL_EQUAL, 0x80, 0xFF);
            glStencilOp(GL_KEEP, GL_KEEP, GL_KEEP);
        }
        else
        {
            glDisable(GL_STENCIL_TEST);
        }
    }
}

void GLRenderer::stencilDamageMask(const int* rects, int count, const float proj[16])
{
    if (!ensureReady())
    {
        return;
    }
    flush(proj);

    glEnable(GL_STENCIL_TEST);
    glStencilFunc(GL_ALWAYS, 0x80, 0x80);
    glStencilOp(GL_KEEP, GL_KEEP, GL_REPLACE);
    glStencilMask(0xFF);
    glColorMask(GL_FALSE, GL_FALSE, GL_FALSE, GL_FALSE);
    glDepthMask(GL_FALSE);

    glUseProgram(m_shader);
    glUniformMatrix4fv(m_uProj, 1, GL_FALSE, proj);
    glUniform1i(m_uStencilMode, 0);

    std::vector<Instance> quads;
    if (count > 0)
    {
        quads.reserve((size_t)count);
    }
    for (int i = 0; i < count; i++)
    {
        int x = rects[i * 4];
        int y = rects[i * 4 + 1];
        int w = rects[i * 4 + 2];
        int h = rects[i * 4 + 3];
        if (w <= 0 || h <= 0)
        {
            continue;
        }
        // Screen-space coords straight through the pipeline (the ortho
        // projection already maps y-down); only raw glScissor needs the
        // manual Y flip used in beginClip.
        Instance inst = {(float)x, (float)y, (float)w, (float)h,
                         1.0f, 1.0f, 1.0f, 1.0f, 0.0f, 0.0f, 0.0f, 0.0f, 0.0f,
                         0.0f, 0.0f, 0.0f, 0.0f, 0.0f};
#ifdef MORPH_FEATURE_TRANSFORM
        applyModel(inst);
#endif
        quads.push_back(inst);
    }
    if (!quads.empty())
    {
        glBindVertexArray(m_vao);
        glBindBuffer(GL_ARRAY_BUFFER, m_instVBO);
        size_t maskBase = ringUpload(m_instVBO, quads.data(),
                                     quads.size() * sizeof(Instance),
                                     m_instCap, m_instOff);
        bindQuadInstAttribs(maskBase);
        m_drawCalls++;
        m_clipDraws++;
        glDrawElementsInstanced(GL_TRIANGLES, 6, GL_UNSIGNED_INT, (void*)0,
                                (GLsizei)quads.size());
    }

    glColorMask(GL_TRUE, GL_TRUE, GL_TRUE, GL_TRUE);
    glDepthMask(GL_TRUE);
    m_damageStencil = true;
    glStencilFunc(GL_EQUAL, m_stencilClipDepth | 0x80, 0xFF);
    glStencilOp(GL_KEEP, GL_KEEP, GL_KEEP);
}

void GLRenderer::endDamageStencil()
{
    m_damageStencil = false;
    glDisable(GL_STENCIL_TEST);
}

#if defined(MORPH_FEATURE_IMAGE) || defined(MORPH_FEATURE_SVG)
bool GLRenderer::uploadPendingTexture(
    const std::shared_ptr<TextureRecord> &rec)
{
    // Whole upload under the texture mutex: a commit-thread retire/
    // reload of this record must not interleave with TexImage.
    std::lock_guard<std::mutex> lock(m_textureMutex);
    if (!rec || rec->dead)
        return false;
    if (rec->uploaded)
        return rec->tex != 0;
    if (rec->w <= 0 || rec->h <= 0 || rec->pixels.empty())
        return false;

    GLuint tex = 0;
    glGenTextures(1, &tex);
    glBindTexture(GL_TEXTURE_2D, tex);
    if (rec->kind == 1)
    {
        // Dynamic RGBA: exact legacy params from createTextureRGBA.
        glPixelStorei(GL_UNPACK_ALIGNMENT, 1);
        glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA, rec->w, rec->h, 0, GL_RGBA,
                     GL_UNSIGNED_BYTE, rec->pixels.data());
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
        glPixelStorei(GL_UNPACK_ALIGNMENT, 4);
    }
    else
    {
        // Decoded image: exact legacy params from decodeTexture.
        glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA, rec->w, rec->h, 0, GL_RGBA,
                     GL_UNSIGNED_BYTE, rec->pixels.data());
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
        glGenerateMipmap(GL_TEXTURE_2D);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR_MIPMAP_LINEAR);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
        glTexParameterf(GL_TEXTURE_2D, GL_TEXTURE_LOD_BIAS, -1.0f);
    }
    rec->tex = tex;
    rec->uploaded = true;
    rec->pixels.clear();
    rec->pixels.shrink_to_fit();
    return true;
}
#endif

void GLRenderer::flush(const float proj[16])
{
    if (!ensureReady())
        return;
    m_flushCalls++;

    memcpy(m_proj, proj, sizeof(m_proj));

#if defined(MORPH_FEATURE_IMAGE) || defined(MORPH_FEATURE_SVG)
    // Deferred texture deletions (retired records). Processed before
    // any upload below so a just-freed name may be reused by gen —
    // batches referencing retired records are dead and skip first.
    // Swapped out under the texture mutex (commit thread retires
    // concurrently), GL deletes happen lock-free here.
    {
        std::vector<GLuint> deletes;
        {
            std::lock_guard<std::mutex> lock(m_textureMutex);
            deletes.swap(m_pendingDeletes);
        }
        for (GLuint t : deletes)
            glDeleteTextures(1, &t);
    }
#endif

    // Damage-stencil re-arm (forge partial raster): clip edges above set
    // their own func — and endRoundedClip may have disabled the test
    // entirely at depth 0 — so re-enable + retest the mask per flush.
    if (m_damageStencil)
    {
        glEnable(GL_STENCIL_TEST);
        glStencilFunc(GL_EQUAL, m_stencilClipDepth | 0x80, 0xFF);
    }

    // Emit in recorded order. Batches group only *consecutive* same-kind
    // draws, so a quad queued after text still rasterizes after it — the
    // painter's order of the node walk survives batching.
    for (auto &batch : m_batches)
    {
        switch (batch.kind)
        {
        case Batch::Kind::Quad:
        {
            if (batch.quads.empty())
                break;
            glUseProgram(m_shader);
            glUniformMatrix4fv(m_uProj, 1, GL_FALSE, proj);
            glUniform1i(m_uStencilMode, 0);
            glBindVertexArray(m_vao);

            glBindBuffer(GL_ARRAY_BUFFER, m_instVBO);
            size_t quadBase =
                ringUpload(m_instVBO, batch.quads.data(),
                           batch.quads.size() * sizeof(Instance),
                           m_instCap, m_instOff);
            bindQuadInstAttribs(quadBase);

            m_drawCalls++;
            m_quadDraws++;
            glDrawElementsInstanced(GL_TRIANGLES, 6, GL_UNSIGNED_INT,
                                    (void*)0, (GLsizei)batch.quads.size());
            break;
        }
#ifdef MORPH_FEATURE_TEXT
        case Batch::Kind::Text:
        {
            if (batch.text.empty())
                break;

            AtlasKey key{batch.textSize, batch.textWeight};
            FontAtlas *atlasPtr = nullptr;
            FontAtlas *emojiPtr = nullptr;
            {
                std::lock_guard<std::mutex> lock(m_atlasMutex);
                auto it = m_atlases.find(key);
                if (it == m_atlases.end())
                    break;
                atlasPtr = it->second.get();
                auto emojiPending = m_emojiAtlases.find(atlasPtr->fontSize);
                if (emojiPending != m_emojiAtlases.end())
                    emojiPtr = emojiPending->second.get();
            }

            // Upload any glyphs rasterized since the last flush
            // (creation / grow / dirty rects) before binding. This is
            // the only place atlas GL work happens now; measure and
            // draw-record are GL-free. (Atlas pointers are heap-stable;
            // upload fields are presenting-thread owned.)
            uploadPendingAtlas(*atlasPtr);
            if (emojiPtr)
                uploadPendingAtlas(*emojiPtr);

            glUseProgram(m_textShader);
            glUniformMatrix4fv(m_textUProj, 1, GL_FALSE, proj);
            glUniform1i(m_textUAtlas, 0);
            glUniform1i(m_textUColorAtlas, 1);
            glBindVertexArray(m_textVAO);

            // Bind R8 atlas to unit 0
            glActiveTexture(GL_TEXTURE0);
            glBindTexture(GL_TEXTURE_2D, atlasPtr->textureR8);

            // Bind RGBA atlas: use emoji atlas if available, else same atlas
            GLuint colorTex = 0;
            if (emojiPtr && emojiPtr->textureRGBA)
                colorTex = emojiPtr->textureRGBA;
            else if (atlasPtr->textureRGBA)
                colorTex = atlasPtr->textureRGBA;

            glActiveTexture(GL_TEXTURE1);
            glBindTexture(GL_TEXTURE_2D, colorTex);

            glBindBuffer(GL_ARRAY_BUFFER, m_textInstVBO);
            size_t textBase =
                ringUpload(m_textInstVBO, batch.text.data(),
                           batch.text.size() * sizeof(TextInstance),
                           m_textCap, m_textOff);
            bindTextInstAttribs(textBase);

            m_drawCalls++;
            m_textDraws++;
            glDrawElementsInstanced(GL_TRIANGLES, 6, GL_UNSIGNED_INT,
                                    (void*)0, (GLsizei)batch.text.size());
            break;
        }
#endif
#if defined(MORPH_FEATURE_IMAGE) || defined(MORPH_FEATURE_SVG)
        case Batch::Kind::Image:
        {
            if (batch.images.empty() || !batch.texture)
                break;

            // Renderer-owned handle: upload pending pixels now and
            // bind the real GL name. Foreign names bind directly.
            GLuint bindTex = batch.texture;
            if (batch.pending)
            {
                if (!uploadPendingTexture(batch.pending))
                    break;
                bindTex = batch.pending->tex;
            }
            if (!bindTex)
                break;

            glUseProgram(m_imageShader);
            glUniformMatrix4fv(m_imageUProj, 1, GL_FALSE, proj);
            glUniform1i(m_imageUTexture, 0);
            glUniform1i(m_imageUStencil, 0);
            glBindVertexArray(m_imageVAO);

            glActiveTexture(GL_TEXTURE0);
            glBindTexture(GL_TEXTURE_2D, bindTex);

            glBindBuffer(GL_ARRAY_BUFFER, m_imageInstVBO);
            size_t imgBase =
                ringUpload(m_imageInstVBO, batch.images.data(),
                           batch.images.size() * sizeof(ImageInstance),
                           m_imgCap, m_imgOff);
            bindImageInstAttribs(imgBase);

            m_drawCalls++;
            m_imageDraws++;
            glDrawElementsInstanced(GL_TRIANGLES, 6, GL_UNSIGNED_INT,
                                    (void*)0, (GLsizei)batch.images.size());
            break;
        }
#endif
        default:
            break;
        }
    }
    m_batches.clear();

    glBindVertexArray(0);

#ifdef MORPH_FEATURE_TEXT
    // NOTE: atlas CPU pixels are intentionally kept, not freed: growAtlas
    // re-uploads the whole texture from them, so freeing here would wipe
    // previously rasterized glyphs off the GPU on the next grow.
#endif
}

#if defined(MORPH_FEATURE_GRADIENT) || defined(MORPH_FEATURE_SHADOW)
void GLRenderer::createGradBuffers()
{
    glGenVertexArrays(1, &m_gradVAO);
    glBindVertexArray(m_gradVAO);

    // Shared unit-quad buffers; this VAO only binds the position attribute.
    glBindBuffer(GL_ARRAY_BUFFER, m_vbo);
    glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 0, (void *)0);
    glEnableVertexAttribArray(0);

    glBindBuffer(GL_ELEMENT_ARRAY_BUFFER, m_ibo);

    glBindVertexArray(0);
}
#endif

#ifdef MORPH_FEATURE_GRADIENT
void GLRenderer::drawGradRect(float x, float y, float w, float h,
                              const float radii[4], float color[4],
                              const BgGradient* grad, float borderWidth,
                              const float borderColor[4],
                              const BgGradient* borderGrad)
{
    bool haveFill = (grad != nullptr && grad->enabled && grad->stopCount >= 2);
    bool haveBorderGrad = (borderGrad != nullptr && borderGrad->enabled &&
        borderGrad->stopCount >= 2);
    if ((!haveFill && !haveBorderGrad) || w <= 0.0f || h <= 0.0f)
    {
        drawRect(x, y, w, h, color);
        return;
    }
    // Border-image gradient without a background gradient: synthesize a
    // solid fill from the flat color so the ring still resolves.
    BgGradient solidFill;
    if (!haveFill)
    {
        solidFill.enabled = true;
        solidFill.stopCount = 2;
        for (int i = 0; i < 2; i++)
        {
            std::memcpy(solidFill.stops[i].color, color, sizeof(float) * 4);
        }
        grad = &solidFill;
    }
    // Ordering with the batched quads matters — flush first like clips do.
    flush(m_proj);
    if (!ensureReady())
    {
        return;
    }
    // Axis in y-down box space (vUV origin is the top-left corner). A
    // border-only gradient resolves along its own axis, not the
    // synthesized solid fill's.
    const BgGradient* axisGrad = (haveFill || !haveBorderGrad) ? grad : borderGrad;
    float dx = 0.0f, dy = 1.0f;
    if (axisGrad->isCorner)
    {
        dx = axisGrad->cornerX * w;
        dy = axisGrad->cornerY * h;
    }
    else
    {
        float rad = axisGrad->angleDeg * 3.14159265f / 180.0f;
        dx = std::sin(rad);
        dy = -std::cos(rad);
    }
    float len = std::sqrt(dx * dx + dy * dy);
    if (len < 1e-6f)
    {
        drawRect(x, y, w, h, color);
        return;
    }
    dx /= len;
    dy /= len;
    float projLen = std::fabs(w * dx) + std::fabs(h * dy);
    // Kind-space geometry (pure CPU): center in UV, radii in px.
    // Radial/conic stop offsets resolve against the ending radius
    // (circle) or the larger axis (ellipse); conic dial stops are
    // already 0..1 fractions.
    float gcX = grad->centerXPx ? grad->centerX / w : grad->centerX / 100.0f;
    float gcY = grad->centerYPx ? grad->centerY / h : grad->centerY / 100.0f;
    float grX = 0.0f, grY = 0.0f;
    if (grad->kind == 1)
    {
        morph::resolveRadialRadii(*grad, w, h, gcX * w, gcY * h, grX, grY);
    }
    float gradLineLen = projLen;
    if (grad->kind == 1)
    {
        gradLineLen = (grad->radialShape == 0) ? grX : ((grX > grY) ? grX : grY);
    }
    else if (grad->kind == 2)
    {
        gradLineLen = 1.0f;
    }
    float offsets[MORPH_GRADIENT_MAX_STOPS] = {0};
    morph::resolveGradientOffsets(*grad, gradLineLen, offsets);    // CSS fixup: ill-ordered positions clamp to the previous one.
    for (int i = 1; i < grad->stopCount; i++)
    {
        if (offsets[i] < offsets[i - 1])
        {
            offsets[i] = offsets[i - 1];
        }
    }
    float colors[MORPH_GRADIENT_MAX_STOPS][4] = {{0}};
    for (int i = 0; i < grad->stopCount; i++)
    {
        std::memcpy(colors[i], grad->stops[i].color, sizeof(float) * 4);
    }

    float model[16] = {1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1};
#ifdef MORPH_FEATURE_TRANSFORM
    if (m_transformDepth > 0)
    {
        // Mirror applyModel(): baked coords already include the scroll
        // offset, so cancel anchor + scroll exactly like instances do.
        float t[16] = {1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1};
        t[12] = -(m_anchorX + m_scrollX);
        t[13] = -(m_anchorY + m_scrollY);
        morph::mat4Multiply(model, m_model, t);
    }
#endif

    glUseProgram(m_gradShader);
    glUniformMatrix4fv(m_gradUProj, 1, GL_FALSE, m_proj);
    glUniformMatrix4fv(m_gradUModel, 1, GL_FALSE, model);
    float rect[4] = {x + m_scrollX, y + m_scrollY, w, h};
    glUniform4fv(m_gradURect, 1, rect);
    float dir[2] = {dx, dy};
    glUniform2fv(m_gradUDir, 1, dir);
    // Kind uniforms ride with the rest: uploads only land on the bound
    // program, so everything lives past glUseProgram above.
    glUniform1i(m_gradUKind, grad->kind);
    glUniform2f(m_gradUCenter, gcX, gcY);
    glUniform2f(m_gradURadius, grX, grY);
    glUniform1f(m_gradUFrom, grad->conicFrom * 3.14159265f / 180.0f);
    glUniform1i(m_gradUCount, grad->stopCount);
    glUniform4fv(m_gradUColors, grad->stopCount, &colors[0][0]);
    glUniform1fv(m_gradUOffsets, grad->stopCount, offsets);
    glUniform1i(m_gradURepeating, grad->repeating ? 1 : 0);
    // Precompute the wrap period on the CPU: the shader must not index
    // uGradOffsets by a variable (dynamic uniform indexing miscompiles on
    // some drivers), so the last offset never crosses the wire.
    float period = 0.0f;
    if (grad->stopCount >= 2)
    {
        period = offsets[grad->stopCount - 1] - offsets[0];
    }
    glUniform1f(m_gradUPeriod, period);
    glUniform4f(m_gradURadii, radii[0], radii[1], radii[2], radii[3]);
    glUniform1f(m_gradUBorderWidth, borderWidth);
    float bc[4] = {0, 0, 0, 0};
    if (borderColor != nullptr)
    {
        std::memcpy(bc, borderColor, sizeof(float) * 4);
    }
    glUniform4fv(m_gradUBorderColor, 1, bc);

    // Border gradient
    if (borderGrad != nullptr && borderGrad->enabled && borderGrad->stopCount >= 2)
    {
        float bcx = borderGrad->centerXPx ? borderGrad->centerX / w : borderGrad->centerX / 100.0f;
        float bcy = borderGrad->centerYPx ? borderGrad->centerY / h : borderGrad->centerY / 100.0f;
        float brx = 0.0f, bry = 0.0f;
        if (borderGrad->kind == 1)
        {
            morph::resolveRadialRadii(*borderGrad, w, h, bcx * w, bcy * h, brx, bry);
        }
        glUniform1i(m_gradUBorderKind, borderGrad->kind);
        glUniform2f(m_gradUBorderCenter, bcx, bcy);
        glUniform2f(m_gradUBorderRadius, brx, bry);
        glUniform1f(m_gradUBorderFrom, borderGrad->conicFrom * 3.14159265f / 180.0f);
        // Border linear axis resolves from its own angle — never the
        // fill's (mixed fill/border angles are legal CSS).
        float bdx = 0.0f, bdy = 1.0f;
        if (borderGrad->isCorner)
        {
            bdx = borderGrad->cornerX * w;
            bdy = borderGrad->cornerY * h;
        }
        else
        {
            float brad = borderGrad->angleDeg * 3.14159265f / 180.0f;
            bdx = std::sin(brad);
            bdy = -std::cos(brad);
        }
        float blen = std::sqrt(bdx * bdx + bdy * bdy);
        if (blen > 1e-6f)
        {
            bdx /= blen;
            bdy /= blen;
        }
        glUniform2f(m_gradUBorderDir, bdx, bdy);
        glUniform1f(m_gradUBorderProjLen, std::fabs(w * bdx) + std::fabs(h * bdy));
        float bcolors[MORPH_GRADIENT_MAX_STOPS][4] = {{0}};
        for (int i = 0; i < borderGrad->stopCount; i++)
        {
            std::memcpy(bcolors[i], borderGrad->stops[i].color, sizeof(float) * 4);
        }
        float boffsets[MORPH_GRADIENT_MAX_STOPS] = {0};
        float borderLineLen = std::fabs(w * bdx) + std::fabs(h * bdy);
        if (borderGrad->kind == 1)
        {
            borderLineLen = (borderGrad->radialShape == 0)
                ? brx
                : ((brx > bry) ? brx : bry);
        }
        else if (borderGrad->kind == 2)
        {
            borderLineLen = 1.0f;
        }
        morph::resolveGradientOffsets(*borderGrad, borderLineLen, boffsets);
        for (int i = 1; i < borderGrad->stopCount; i++)
        {
            if (boffsets[i] < boffsets[i - 1])
            {
                boffsets[i] = boffsets[i - 1];
            }
        }
        float bperiod = 0.0f;
        if (borderGrad->stopCount >= 2)
        {
            bperiod = boffsets[borderGrad->stopCount - 1] - boffsets[0];
        }
        glUniform1i(m_gradUBorderCount, borderGrad->stopCount);
        glUniform4fv(m_gradUBorderColors, borderGrad->stopCount, &bcolors[0][0]);
        glUniform1fv(m_gradUBorderOffsets, borderGrad->stopCount, boffsets);
        glUniform1i(m_gradUBorderRepeating, borderGrad->repeating ? 1 : 0);
        glUniform1f(m_gradUBorderPeriod, bperiod);
    }
    else
    {
        glUniform1i(m_gradUBorderCount, 0);
    }

    glUniform1i(m_gradUStencil, 0);
    glBindVertexArray(m_gradVAO);
    m_drawCalls++;
    m_gradDraws++;
    glDrawElements(GL_TRIANGLES, 6, GL_UNSIGNED_INT, (void *)0);
    glBindVertexArray(0);
}
#endif
#ifdef MORPH_FEATURE_SHADOW
void GLRenderer::drawBoxShadow(float x, float y, float w, float h,
                               const float shapeXY[2], const float shapeWH[2],
                               const float radii[4],
                               const BoxShadow* shadows, int count, bool inset)
{
    if (shadows == nullptr || count <= 0 || w <= 0.0f || h <= 0.0f)
    {
        return;
    }
    if (count > MORPH_SHADOW_MAX)
    {
        count = MORPH_SHADOW_MAX;
    }
    // Ordering with the batched quads matters — flush first like clips do.
    flush(m_proj);
    if (!ensureReady())
    {
        return;
    }
    float model[16] = {1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1};
#ifdef MORPH_FEATURE_TRANSFORM
    if (m_transformDepth > 0)
    {
        // Mirror applyModel(): baked coords already include the scroll
        // offset, so cancel anchor + scroll exactly like instances do.
        float t[16] = {1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1};
        t[12] = -(m_anchorX + m_scrollX);
        t[13] = -(m_anchorY + m_scrollY);
        morph::mat4Multiply(model, m_model, t);
    }
#endif

    glUseProgram(m_gradShader);
    glUniformMatrix4fv(m_gradUProj, 1, GL_FALSE, m_proj);
    glUniformMatrix4fv(m_gradUModel, 1, GL_FALSE, model);
    float rect[4] = {x + m_scrollX, y + m_scrollY, w, h};
    glUniform4fv(m_gradURect, 1, rect);
    glUniform1i(m_gradUStencil, 0);
    // The shader branch keys off the mode; gradient/border state is
    // untouched (shadow draws never interleave mid-rect).
    glUniform1i(m_shadowUMode, inset ? 2 : 1);
    glUniform1i(m_shadowUCount, count);
    float geom[MORPH_SHADOW_MAX][4] = {{0}};
    float cols[MORPH_SHADOW_MAX][4] = {{0}};
    for (int i = 0; i < count; i++)
    {
        geom[i][0] = shadows[i].offsetX.value;
        geom[i][1] = shadows[i].offsetY.value;
        geom[i][2] = shadows[i].blur.value;
        geom[i][3] = shadows[i].spread.value;
        std::memcpy(cols[i], shadows[i].color, sizeof(float) * 4);
    }
    glUniform4fv(m_shadowUGeom, count, &geom[0][0]);
    glUniform4fv(m_shadowUColor, count, &cols[0][0]);
    // Shape box in drawn-quad px (drawn origin already scroll-baked).
    float sbox[4] = {shapeXY[0] - x, shapeXY[1] - y, shapeWH[0], shapeWH[1]};
    glUniform4fv(m_shadowUBox, 1, sbox);
    glUniform4f(m_shadowURadii, radii[0], radii[1], radii[2], radii[3]);
    glBindVertexArray(m_gradVAO);
    m_drawCalls++;
    m_shadowDraws++;
    glDrawElements(GL_TRIANGLES, 6, GL_UNSIGNED_INT, (void *)0);
    glBindVertexArray(0);
    // Reset after the draw so later gradient fills using this program
    // never take the shadow branch on a stale mode.
    glUniform1i(m_shadowUMode, 0);
}
#endif
