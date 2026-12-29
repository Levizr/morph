#pragma once
// app::viewport::* — backend-neutral texture registry for <viewport>.
//
// Handles are opaque integers. The registry keeps the CPU pixels as the
// source of truth and resolves a handle to a concrete renderer texture
// per Renderer instance on demand (GLRenderer deferred records on the
// Morph GL path; sokol images on sokol renderers), re-uploading only
// when the generation changed. User code never sees backend types.
//
// Thread rule (v1): create/upload/destroy run on the commit/main thread
// (from drivers, effects, timers). Resolves happen at paint record.

#include <cstddef>
#include <cstdint>

class Renderer;

namespace app::viewport {

using TextureHandle = int64_t; // opaque, backend-free; 0 = invalid

// RGBA8 texture, zero-filled. Returns 0 on invalid size.
TextureHandle createTexture(int w, int h);
// Copy a full RGBA frame. strideBytes is the source row pitch in bytes
// (>= w*4). Returns false for stale handles / bad args (fail-safe).
bool uploadPixels(TextureHandle tex, const void *rgba, size_t strideBytes);
// Copy a sub-rectangle. Returns false on stale handle / out-of-bounds.
bool uploadPixelsSub(TextureHandle tex, int x, int y, int w, int h,
                     const void *rgba, size_t strideBytes);
// Release the registry entry (per-renderer textures are released through
// the owning Renderer while it is alive — destroy before window teardown,
// which driver/node destruction already guarantees). Stale copies fail
// safe everywhere (draw nothing, uploads return false).
void destroyTexture(TextureHandle tex);

bool textureSize(TextureHandle tex, int &outW, int &outH);
uint64_t textureGeneration(TextureHandle tex); // 0 for stale handles

// Control (both <viewport> forms): find the node by string id inside the
// window and act on it. Unknown window/id is a no-op.
void invalidate(int wid, const char *id);          // mark dirty -> re-record next frame
void setVisible(int wid, const char *id, bool visible);

// Internal: resolve a handle to the given renderer's texture id,
// (re)uploading when the generation advanced since this renderer last
// saw it. Returns 0 when the handle is stale/empty. Used by
// ViewportNode at paint-record time.
unsigned int resolveForRenderer(Renderer &r, TextureHandle tex);

} // namespace app::viewport
