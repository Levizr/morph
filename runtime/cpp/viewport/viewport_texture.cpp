// app::viewport::* registry + ViewportContext recording helpers.
// See viewport_texture.h / viewport_driver.h. Feature-gated TU:
// morph-build only compiles this under MORPH_FEATURE_VIEWPORT.

#include "viewport_texture.h"
#include "viewport_driver.h"

#include "../core/draw_op.h"
#include "../core/renderer.h"

#include <algorithm>
#include <cstring>
#include <mutex>
#include <unordered_map>
#include <vector>

namespace {

struct Entry {
    int w = 0, h = 0;
    std::vector<unsigned char> pixels; // CPU source of truth, RGBA8
    uint64_t gen = 0;                  // bumped on every upload
    struct Slot {
        unsigned int tex = 0;
        uint64_t gen = 0;
    };
    std::unordered_map<Renderer *, Slot> perRenderer;
};

std::mutex g_mu;
std::unordered_map<int64_t, Entry> g_entries;
int64_t g_nextHandle = 1;

Entry *findEntry(int64_t h)
{
    auto it = g_entries.find(h);
    return it == g_entries.end() ? nullptr : &it->second;
}

} // namespace

namespace app::viewport {

TextureHandle createTexture(int w, int h)
{
    if (w <= 0 || h <= 0)
        return 0;
    std::lock_guard<std::mutex> lock(g_mu);
    TextureHandle handle = g_nextHandle++;
    Entry e;
    e.w = w;
    e.h = h;
    e.pixels.assign((size_t)w * (size_t)h * 4, 0);
    e.gen = 1;
    g_entries[handle] = std::move(e);
    return handle;
}

bool uploadPixels(TextureHandle tex, const void *rgba, size_t strideBytes)
{
    if (!tex || !rgba)
        return false;
    std::lock_guard<std::mutex> lock(g_mu);
    Entry *e = findEntry(tex);
    if (!e)
        return false;
    if (strideBytes < (size_t)e->w * 4)
        return false;
    const unsigned char *src = (const unsigned char *)rgba;
    for (int row = 0; row < e->h; row++)
    {
        memcpy(e->pixels.data() + (size_t)row * e->w * 4,
               src + (size_t)row * strideBytes, (size_t)e->w * 4);
    }
    e->gen++;
    return true;
}

bool uploadPixelsSub(TextureHandle tex, int x, int y, int w, int h,
                     const void *rgba, size_t strideBytes)
{
    if (!tex || !rgba || w <= 0 || h <= 0)
        return false;
    std::lock_guard<std::mutex> lock(g_mu);
    Entry *e = findEntry(tex);
    if (!e || x < 0 || y < 0 || x + w > e->w || y + h > e->h)
        return false;
    if (strideBytes < (size_t)w * 4)
        return false;
    const unsigned char *src = (const unsigned char *)rgba;
    for (int row = 0; row < h; row++)
    {
        memcpy(e->pixels.data() + ((size_t)(y + row) * e->w + x) * 4,
               src + (size_t)row * strideBytes, (size_t)w * 4);
    }
    e->gen++;
    return true;
}

void destroyTexture(TextureHandle tex)
{
    if (!tex)
        return;
    std::lock_guard<std::mutex> lock(g_mu);
    auto it = g_entries.find(tex);
    if (it == g_entries.end())
        return;
    // Release through each owning renderer while it is alive (drivers /
    // nodes are destroyed before their window, so this holds in-app).
    for (auto &kv : it->second.perRenderer)
    {
        if (kv.second.tex)
            kv.first->releaseDynamicTexture(kv.second.tex);
    }
    g_entries.erase(it);
}

bool textureSize(TextureHandle tex, int &outW, int &outH)
{
    std::lock_guard<std::mutex> lock(g_mu);
    Entry *e = findEntry(tex);
    if (!e)
        return false;
    outW = e->w;
    outH = e->h;
    return true;
}

uint64_t textureGeneration(TextureHandle tex)
{
    std::lock_guard<std::mutex> lock(g_mu);
    Entry *e = findEntry(tex);
    return e ? e->gen : 0;
}

unsigned int resolveForRenderer(Renderer &r, TextureHandle tex)
{
    if (!tex)
        return 0;
    std::lock_guard<std::mutex> lock(g_mu);
    Entry *e = findEntry(tex);
    if (!e || e->pixels.empty())
        return 0;
    Entry::Slot &slot = e->perRenderer[&r];
    if (slot.gen != e->gen)
    {
        if (slot.tex == 0)
            slot.tex = r.createTextureRGBA(e->w, e->h, e->pixels.data());
        else
            slot.tex = r.updateTextureRGBA(slot.tex, e->w, e->h, e->pixels.data());
        if (slot.tex == 0)
            return 0;
        slot.gen = e->gen;
    }
    return slot.tex;
}

} // namespace app::viewport

// ── ViewportContext recording ─────────────────────────────────────────

void ViewportContext::fillRect(float x, float y, float w, float h,
                               const float color[4])
{
    if (!recordOps || w <= 0.0f || h <= 0.0f)
        return;
    float c[4] = {color[0], color[1], color[2], color[3]};
    DrawOp op;
    op.setRect((float)this->x + x, (float)this->y + y, w, h, c);
    recordOps->push_back(op);
}

void ViewportContext::fillRect(float x, float y, float w, float h,
                               uint32_t colorRGBA)
{
    float c[4] = {((colorRGBA >> 24) & 0xFF) / 255.0f,
                  ((colorRGBA >> 16) & 0xFF) / 255.0f,
                  ((colorRGBA >> 8) & 0xFF) / 255.0f,
                  (colorRGBA & 0xFF) / 255.0f};
    fillRect(x, y, w, h, c);
}

void ViewportContext::fillTexture(app::viewport::TextureHandle tex, float x,
                                  float y, float w, float h)
{
    if (!recordOps || !recordRenderer || w <= 0.0f || h <= 0.0f)
        return;
    unsigned int texId = app::viewport::resolveForRenderer(*recordRenderer, tex);
    if (!texId)
        return;
    DrawOp op;
    op.type = DrawOp::TextureQuad;
    op.x = (float)this->x + x;
    op.y = (float)this->y + y;
    op.w = w;
    op.h = h;
    op.texId = texId;
    op.r = op.g = op.b = op.a = 1.0f;
    for (int i = 0; i < 6; i++)
        op.data[i] = 0.0f;
    op.br = op.bg = op.bb = op.ba = 0.0f;
    for (int i = 0; i < 4; i++)
        op.radii[i] = 0.0f;
    recordOps->push_back(op);
}

void ViewportContext::requestRedraw()
{
    if (tickFlag)
        *tickFlag = true;
}
