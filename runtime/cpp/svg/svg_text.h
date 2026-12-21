#pragma once
#include "svg_types.h"
#include "../render/font_candidates.h"
#include <cmath>
#include <cstdint>
#include <string>
#include <vector>

#ifdef MORPH_FEATURE_SVG_TEXT
#include <ft2build.h>
#include FT_FREETYPE_H
#include FT_OUTLINE_H
#ifdef MORPH_FEATURE_HARFBUZZ
#include <hb.h>
#include <hb-ft.h>
#endif
#endif

// `<text>` lowering for the software SVG rasterizer.
//
// The Rust frontend resolves attributes, inheritance, transforms, paint,
// clips, and masks, and emits a shape whose `text` payload carries the
// string plus positions. This helper shapes that string with the same
// FreeType/HarfBuzz stack and font fallback as UI text, then expands glyph
// outlines into normalized cubic path commands in scene coordinates. The
// rest of the pipeline (fill/stroke/gradient/mask/clip) treats the result
// like any other vector path, keeping text crisp at any size.

namespace morph_svg_detail {

#ifdef MORPH_FEATURE_SVG_TEXT

struct SvgGlyphPlacement {
    unsigned int glyph = 0;
    float ax = 0.0f;
    float ay = 0.0f;
    float dx = 0.0f;
    float dy = 0.0f;
};

struct SvgTextGlyphDraw {
    unsigned int glyph = 0;
    float baseX = 0.0f;
    float baseY = 0.0f;
};

struct SvgTextOutlineCtx {
    std::vector<SvgCmd>* out = nullptr;
    const float* matrix = nullptr;
    float originX = 0.0f;
    float originY = 0.0f;
    float scaleX = 1.0f;
    FT_Vector cur{0, 0};
    FT_Vector start{0, 0};
    bool active = false;

    SvgCmd mapPoint(float gx26, float gy26) const {
        float lx = originX + scaleX * (gx26 / 64.0f);
        float ly = originY - (gy26 / 64.0f);
        const float* m = matrix;
        return SvgCmd::move(m[0] * lx + m[2] * ly + m[4],
                            m[1] * lx + m[3] * ly + m[5]);
    }
    SvgCmd mapPoint(const FT_Vector& v) const {
        return mapPoint((float)v.x, (float)v.y);
    }
};

static int svgTextMoveTo(const FT_Vector* to, void* user) {
    auto* c = static_cast<SvgTextOutlineCtx*>(user);
    if (c->active) c->out->push_back(SvgCmd::close());
    SvgCmd m = c->mapPoint(*to);
    c->out->push_back(SvgCmd::move(m.x, m.y));
    c->cur = *to;
    c->start = *to;
    c->active = true;
    return 0;
}

static int svgTextLineTo(const FT_Vector* to, void* user) {
    auto* c = static_cast<SvgTextOutlineCtx*>(user);
    SvgCmd l = c->mapPoint(*to);
    c->out->push_back(SvgCmd::line(l.x, l.y));
    c->cur = *to;
    return 0;
}

static int svgTextConicTo(const FT_Vector* control, const FT_Vector* to, void* user) {
    auto* c = static_cast<SvgTextOutlineCtx*>(user);
    // Quadratic -> cubic: c1 = p0 + 2/3 (q - p0), c2 = p2 + 2/3 (q - p2).
    float p0x = (float)c->cur.x, p0y = (float)c->cur.y;
    float qx = (float)control->x, qy = (float)control->y;
    float p2x = (float)to->x, p2y = (float)to->y;
    float c1x = p0x + (2.0f / 3.0f) * (qx - p0x);
    float c1y = p0y + (2.0f / 3.0f) * (qy - p0y);
    float c2x = p2x + (2.0f / 3.0f) * (qx - p2x);
    float c2y = p2y + (2.0f / 3.0f) * (qy - p2y);
    SvgCmd c1 = c->mapPoint(c1x, c1y);
    SvgCmd c2 = c->mapPoint(c2x, c2y);
    SvgCmd p = c->mapPoint(*to);
    c->out->push_back(SvgCmd::cubic(c1.x, c1.y, c2.x, c2.y, p.x, p.y));
    c->cur = *to;
    return 0;
}

static int svgTextCubicTo(const FT_Vector* cp1, const FT_Vector* cp2,
                          const FT_Vector* to, void* user) {
    auto* c = static_cast<SvgTextOutlineCtx*>(user);
    SvgCmd c1 = c->mapPoint(*cp1);
    SvgCmd c2 = c->mapPoint(*cp2);
    SvgCmd p = c->mapPoint(*to);
    c->out->push_back(SvgCmd::cubic(c1.x, c1.y, c2.x, c2.y, p.x, p.y));
    c->cur = *to;
    return 0;
}

static unsigned int svgTextUtf8Next(const std::string& text, size_t& pos) {
    if (pos >= text.size()) return 0;
    unsigned char lead = (unsigned char)text[pos];
    if (lead < 0x80) { pos += 1; return lead; }
    if ((lead & 0xE0) == 0xC0 && pos + 1 < text.size()) {
        unsigned int cp = ((lead & 0x1Fu) << 6) | ((unsigned char)text[pos + 1] & 0x3Fu);
        pos += 2;
        return cp;
    }
    if ((lead & 0xF0) == 0xE0 && pos + 2 < text.size()) {
        unsigned int cp = ((lead & 0x0Fu) << 12) |
                          (((unsigned char)text[pos + 1] & 0x3Fu) << 6) |
                          ((unsigned char)text[pos + 2] & 0x3Fu);
        pos += 3;
        return cp;
    }
    if ((lead & 0xF8) == 0xF0 && pos + 3 < text.size()) {
        unsigned int cp = ((lead & 0x07u) << 18) |
                          (((unsigned char)text[pos + 1] & 0x3Fu) << 12) |
                          (((unsigned char)text[pos + 2] & 0x3Fu) << 6) |
                          ((unsigned char)text[pos + 3] & 0x3Fu);
        pos += 4;
        return cp;
    }
    pos += 1;
    return 0;
}

inline void appendSvgTextPath(const SvgText& text, std::vector<SvgCmd>& out) {
    if (text.content.empty() || !(text.fontSize > 0.0f)) return;
    const char* const* candidates = text.bold ? kBoldFontCandidates : kRegularFontCandidates;
    std::string fontPath = morphResolveFont(candidates);
    if (fontPath.empty()) return;

    FT_Library ft = nullptr;
    if (FT_Init_FreeType(&ft)) return;
    FT_Face face = nullptr;
    if (FT_New_Face(ft, fontPath.c_str(), 0, &face)) {
        FT_Done_FreeType(ft);
        return;
    }
    FT_F26Dot6 charHeight = (FT_F26Dot6)std::lround(text.fontSize * 64.0f);
    if (charHeight <= 0) charHeight = 64;
    if (FT_Set_Char_Size(face, 0, charHeight, 72, 72)) {
        FT_Done_Face(face);
        FT_Done_FreeType(ft);
        return;
    }

    std::vector<SvgGlyphPlacement> glyphs;
#ifdef MORPH_FEATURE_HARFBUZZ
    hb_font_t* hbFont = hb_ft_font_create(face, nullptr);
    if (hbFont) {
        // Match Skia/Chrome's Linux text path (fontconfig hintstyle slight):
        // light hinting snaps vertical stems without disturbing advances.
        hb_ft_font_set_load_flags(hbFont, FT_LOAD_TARGET_LIGHT | FT_LOAD_NO_BITMAP);
        hb_ft_font_changed(hbFont);
        hb_buffer_t* buf = hb_buffer_create();
        hb_buffer_add_utf8(buf, text.content.c_str(), (int)text.content.size(), 0,
                           (int)text.content.size());
        hb_buffer_set_direction(buf, HB_DIRECTION_LTR);
        hb_buffer_set_language(buf, hb_language_from_string("en", -1));
        hb_buffer_guess_segment_properties(buf);
        hb_shape(hbFont, buf, nullptr, 0);
        unsigned int count = 0;
        hb_glyph_info_t* info = hb_buffer_get_glyph_infos(buf, &count);
        hb_glyph_position_t* pos = hb_buffer_get_glyph_positions(buf, &count);
        for (unsigned int i = 0; i < count; ++i) {
            SvgGlyphPlacement g;
            g.glyph = info[i].codepoint;
            g.ax = (float)pos[i].x_advance / 64.0f;
            g.ay = (float)pos[i].y_advance / 64.0f;
            g.dx = (float)pos[i].x_offset / 64.0f;
            g.dy = (float)pos[i].y_offset / 64.0f;
            glyphs.push_back(g);
        }
        hb_buffer_destroy(buf);
        hb_font_destroy(hbFont);
    }
#else
    // FreeType-only fallback: codepoint mapping + kerning, matching UI text.
    {
        bool kern = FT_HAS_KERNING(face) != 0;
        FT_UInt prev = 0;
        size_t p = 0;
        while (p < text.content.size()) {
            unsigned int cp = svgTextUtf8Next(text.content, p);
            FT_UInt glyph = cp == 0 ? 0 : FT_Get_Char_Index(face, cp);
            SvgGlyphPlacement g;
            g.glyph = glyph;
            if (FT_Load_Glyph(face, glyph,
                              FT_LOAD_TARGET_LIGHT | FT_LOAD_NO_BITMAP) == 0) {
                g.ax = (float)face->glyph->advance.x / 64.0f;
                g.ay = (float)face->glyph->advance.y / 64.0f;
                if (kern && prev != 0 && glyph != 0) {
                    FT_Vector delta;
                    if (FT_Get_Kerning(face, prev, glyph, FT_KERNING_DEFAULT, &delta) == 0)
                        g.ax += (float)delta.x / 64.0f;
                }
            }
            glyphs.push_back(g);
            prev = glyph;
        }
    }
#endif
    if (glyphs.empty()) {
        FT_Done_Face(face);
        FT_Done_FreeType(ft);
        return;
    }

    float naturalWidth = 0.0f;
    for (const auto& g : glyphs) naturalWidth += g.ax;
    float totalWidth = naturalWidth;
    float xScale = 1.0f;
    float extraSpacing = 0.0f;
    if (text.hasTextLength && text.textLength > 0.0f) {
        if (naturalWidth > 1e-6f) {
            if (text.adjustGlyphs) {
                xScale = text.textLength / naturalWidth;
                totalWidth = text.textLength;
            } else {
                if (glyphs.size() > 1)
                    extraSpacing = (text.textLength - naturalWidth) / (float)(glyphs.size() - 1);
                totalWidth = text.textLength;
            }
        } else {
            totalWidth = text.textLength;
        }
    }
    float anchorOffset = 0.0f;
    if (text.anchor == SvgText::Middle) anchorOffset = -totalWidth * 0.5f;
    else if (text.anchor == SvgText::End) anchorOffset = -totalWidth;

    float penX = 0.0f;
    float penY = 0.0f;
    for (size_t i = 0; i < glyphs.size(); ++i) {
        const auto& g = glyphs[i];
        float baseX = penX + g.dx + (float)i * extraSpacing;
        float baseY = penY + g.dy;
        penX += g.ax;
        penY += g.ay;
        if (g.glyph == 0) continue;
        if (FT_Load_Glyph(face, g.glyph, FT_LOAD_TARGET_LIGHT | FT_LOAD_NO_BITMAP) != 0)
            continue;
        FT_GlyphSlot slot = face->glyph;
        if (slot->format != FT_GLYPH_FORMAT_OUTLINE) continue;
        SvgTextOutlineCtx ctx;
        ctx.out = &out;
        ctx.matrix = text.matrix;
        ctx.originX = anchorOffset + xScale * baseX;
        ctx.originY = baseY;
        ctx.scaleX = xScale;
        ctx.active = false;
        FT_Outline_Funcs funcs;
        funcs.move_to = svgTextMoveTo;
        funcs.line_to = svgTextLineTo;
        funcs.conic_to = svgTextConicTo;
        funcs.cubic_to = svgTextCubicTo;
        funcs.shift = 0;
        funcs.delta = 0;
        FT_Outline_Decompose(&slot->outline, &funcs, &ctx);
        if (ctx.active) out.push_back(SvgCmd::close());
    }

    FT_Done_Face(face);
    FT_Done_FreeType(ft);
}

#else

inline void appendSvgTextPath(const SvgText&, std::vector<SvgCmd>&) {}

#endif

} // namespace morph_svg_detail
