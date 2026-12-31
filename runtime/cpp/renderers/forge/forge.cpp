// renderers/forge/forge.cpp
#include "forge/forge.h"

#include "forge/damage.h"
#include "forge/layer.h"
#include "forge/scroll_shift.h"
#include "forge/tile_pool.h"
#include "../core/render_frame.h"
#include "../core/window.h"
#include "../render/gl_renderer.h"
#ifdef MORPH_SOKOL_PRESENT
#include "../gfx/backend.h" // backendIsNative() / nativeDevice()
#endif

#include <atomic>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <functional>
#include <mutex>
#include <thread>
#include <unordered_map>
#include <unordered_set>
#include <vector>

namespace forge
{

struct PrevRect
{
    DamageRect m_box;
    float m_scrollX = 0;
    float m_scrollY = 0;
    float m_contentW = 0;
    float m_contentH = 0;
};

// Per-commit present plan: everything the present side needs from
// the commit, snapshotted into a double-buffered slot paired with
// the frame at the same index (backFrames[i] <-> plans[i]). Commit
// (main thread) writes plan[i] then publishes frame i; present
// (presenter thread) reads/mutates ONLY plan[i] for the frame it
// presents, and commit backpressure (waitFrameBufferFree on the
// frame) guarantees the slot is not overwritten mid-present. This
// replaces the old single shared m_damage/m_precise/m_shifts fields
// that both threads mutated.
struct PresentPlan
{
    DamageSet damage;
    // Precise changed boxes (pre-merge, screen space): tile invalidation
    // follows these, while clear + raster follow the merged damage set.
    std::vector<DamageRect> precise;
    std::vector<ScrollShift> shifts;
    // Layer promotions decided by commit's damage walk (present applies
    // them to its LayerPool: update/prune/clear all issue GL deletes
    // and so must never run on the commit thread).
    struct Promoted { int id = 0, w = 0, h = 0; };
    std::vector<Promoted> promoted;
    std::vector<int> liveLayers;
    bool keepMover = false;
    bool fullscreen = false;
    uint64_t frameId = 0;
    float clear[4] = {1.0f, 1.0f, 1.0f, 1.0f};
};

struct ForgeWindowState
{
    // ── Commit-owned (main thread only) ──
    std::unordered_map<const MorphNode*, PrevRect> m_prevRects;
    int m_prevNodeCount = -1;
    bool m_firstFrame = true;
    uint64_t m_forceGenSeen = 0;
    uint64_t m_frameId = 0;
    // Set by present (presenter thread) when ensureSurface allocated a
    // fresh surface; the next commit reads it as a fullscreen trigger
    // (replaces the old shared m_firstFrame write from present).
    std::atomic<bool> m_surfaceFresh{false};

    // ── Present-owned (presenter thread only; also touched by the
    // synchronous fallback after drainPresenter) ──
    TilePool m_tiles;
    LayerPool m_layers;
    PresentPlan m_plans[2];
    GLuint m_fbo = 0;
    GLuint m_fboTex = 0;
    GLuint m_fboRbo = 0;
    int m_fboW = 0;
    int m_fboH = 0;
    bool m_surfaceReady = false;
    // Scroll-shift scratch surface (grow-only per window, freed with the
    // window): stages shifted tile content so overlapping copies never
    // read their own output. Sized to the largest shift seen.
    GLuint m_shiftFbo = 0;
    GLuint m_shiftTex = 0;
    int m_shiftW = 0;
    int m_shiftH = 0;
    // Saved mover-layer key (negative frame index, see tryMoverLayer) and
    // the frame index it was captured for. Lets present preserve the
    // layer across frames while its position anim runs (commit signals
    // via plan.keepMover); cleared on fullscreen like everything else.
    int m_moverKey = 0;
    int m_moverIdx = -1;
    bool m_moverHave = false;
};

static std::unordered_map<MorphWindow*, ForgeWindowState> g_states;
static std::mutex g_statesMutex;
static uint64_t g_forceGen = 0;
static constexpr int MAX_ANIMS_BEFORE_FULLSCREEN = 32;

// Find-or-create the window state. The reference stays valid until
// forgetWindow (node-based map; only the destructor erases, after
// the presenter is joined).
static ForgeWindowState& forgeStateFor(MorphWindow& win)
{
    std::lock_guard<std::mutex> lock(g_statesMutex);
    return g_states[&win];
}

static ForgeWindowState* forgeStateFind(MorphWindow& win)
{
    std::lock_guard<std::mutex> lock(g_statesMutex);
    auto it = g_states.find(&win);
    return it == g_states.end() ? nullptr : &it->second;
}

void forceFullscreen()
{
    g_forceGen++;
}

void forgetWindow(MorphWindow& win)
{
    std::lock_guard<std::mutex> lock(g_statesMutex);
    auto it = g_states.find(&win);
    if (it == g_states.end())
    {
        return;
    }
    ForgeWindowState& state = it->second;
    if (state.m_fboTex != 0)
    {
        glDeleteTextures(1, &state.m_fboTex);
    }
    if (state.m_fboRbo != 0)
    {
        glDeleteRenderbuffers(1, &state.m_fboRbo);
    }
    if (state.m_fbo != 0)
    {
        glDeleteFramebuffers(1, &state.m_fbo);
    }
    if (state.m_shiftTex != 0)
    {
        glDeleteTextures(1, &state.m_shiftTex);
    }
    if (state.m_shiftFbo != 0)
    {
        glDeleteFramebuffers(1, &state.m_shiftFbo);
    }
    state.m_layers.clear();
    g_states.erase(it);
}

static void destroySurface(ForgeWindowState& state)
{
    if (state.m_fboTex != 0)
    {
        glDeleteTextures(1, &state.m_fboTex);
        state.m_fboTex = 0;
    }
    if (state.m_fboRbo != 0)
    {
        glDeleteRenderbuffers(1, &state.m_fboRbo);
        state.m_fboRbo = 0;
    }
    if (state.m_fbo != 0)
    {
        glDeleteFramebuffers(1, &state.m_fbo);
        state.m_fbo = 0;
    }
    if (state.m_shiftTex != 0)
    {
        glDeleteTextures(1, &state.m_shiftTex);
        state.m_shiftTex = 0;
    }
    if (state.m_shiftFbo != 0)
    {
        glDeleteFramebuffers(1, &state.m_shiftFbo);
        state.m_shiftFbo = 0;
    }
    state.m_shiftW = 0;
    state.m_shiftH = 0;
    state.m_fboW = 0;
    state.m_fboH = 0;
    state.m_surfaceReady = false;
}

// Grow-only scratch FBO for scroll-shift staging (see applyScrollShift).
// Returns 0 when no GL surface is available yet.
static GLuint ensureShiftScratch(ForgeWindowState& state, int w, int h)
{
    if (w <= 0 || h <= 0)
    {
        return 0;
    }
    if (state.m_shiftFbo != 0 && state.m_shiftW >= w && state.m_shiftH >= h)
    {
        return state.m_shiftFbo;
    }
    if (state.m_shiftTex != 0)
    {
        glDeleteTextures(1, &state.m_shiftTex);
        state.m_shiftTex = 0;
    }
    if (state.m_shiftFbo != 0)
    {
        glDeleteFramebuffers(1, &state.m_shiftFbo);
        state.m_shiftFbo = 0;
    }
    glGenFramebuffers(1, &state.m_shiftFbo);
    glBindFramebuffer(GL_FRAMEBUFFER, state.m_shiftFbo);
    glGenTextures(1, &state.m_shiftTex);
    glBindTexture(GL_TEXTURE_2D, state.m_shiftTex);
    glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA8, w, h, 0, GL_RGBA, GL_UNSIGNED_BYTE, nullptr);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
    glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D,
                           state.m_shiftTex, 0);
    bool ok = glCheckFramebufferStatus(GL_FRAMEBUFFER) == GL_FRAMEBUFFER_COMPLETE;
    glBindFramebuffer(GL_FRAMEBUFFER, 0);
    if (!ok)
    {
        glDeleteTextures(1, &state.m_shiftTex);
        glDeleteFramebuffers(1, &state.m_shiftFbo);
        state.m_shiftTex = 0;
        state.m_shiftFbo = 0;
        return 0;
    }
    state.m_shiftW = w;
    state.m_shiftH = h;
    return state.m_shiftFbo;
}

static bool ensureSurface(ForgeWindowState& state, int w, int h)
{
    if (state.m_fbo != 0 && state.m_fboW == w && state.m_fboH == h)
    {
        return false;
    }
    destroySurface(state);

    glGenFramebuffers(1, &state.m_fbo);
    glBindFramebuffer(GL_FRAMEBUFFER, state.m_fbo);

    glGenTextures(1, &state.m_fboTex);
    glBindTexture(GL_TEXTURE_2D, state.m_fboTex);
    glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA8, w, h, 0, GL_RGBA, GL_UNSIGNED_BYTE, nullptr);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
    glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, state.m_fboTex, 0);

    glGenRenderbuffers(1, &state.m_fboRbo);
    glBindRenderbuffer(GL_RENDERBUFFER, state.m_fboRbo);
    glRenderbufferStorage(GL_RENDERBUFFER, GL_DEPTH24_STENCIL8, w, h);
    glFramebufferRenderbuffer(
        GL_FRAMEBUFFER, GL_DEPTH_STENCIL_ATTACHMENT, GL_RENDERBUFFER, state.m_fboRbo);

    GLenum status = glCheckFramebufferStatus(GL_FRAMEBUFFER);
    state.m_surfaceReady = (status == GL_FRAMEBUFFER_COMPLETE);
    if (!state.m_surfaceReady)
    {
        fprintf(stderr, "[forge] retained FBO incomplete (0x%x)\n", status);
    }

    glBindFramebuffer(GL_FRAMEBUFFER, 0);
    state.m_fboW = w;
    state.m_fboH = h;
    return true;
}

static void walkTree(MorphNode* node, const std::function<void(MorphNode*)>& fn)
{
    fn(node);
    for (auto* child : node->children)
    {
        walkTree(child, fn);
    }
}

static bool hasColorCompositorAnim(MorphNode* node)
{
    for (auto& anim : node->m_animations)
    {
        if (anim.running && !anim.finished &&
            anim.property != AnimProperty::X && anim.property != AnimProperty::Y)
        {
            return true;
        }
    }
    return false;
}

static bool hasPositionCompositorAnim(MorphNode* node)
{
    for (auto& anim : node->m_animations)
    {
        if (anim.running && !anim.finished &&
            (anim.property == AnimProperty::X || anim.property == AnimProperty::Y))
        {
            return true;
        }
    }
    return false;
}

// Scrollbar thumb rect for a scroll offset. Mirrors the draw math in
// MorphWindow::drawScrollbar (same box, same clamp) so the damage always
// covers the drawn thumb; the global 1px margin absorbs float truncation.
static DamageRect thumbRect(int x, int y, int w, int h, float scrollY, float contentH, float barW)
{
    float boxH = (float)h;
    float thumbH = (boxH / contentH) * boxH;
    float denom = contentH - boxH;
    float thumbY = (float)y;
    if (denom > 0.0f)
    {
        thumbY = (float)y + (scrollY / denom) * (boxH - thumbH);
    }
    if (thumbY < (float)y)
    {
        thumbY = (float)y;
    }
    if (thumbY + thumbH > (float)y + boxH)
    {
        thumbY = (float)y + boxH - thumbH;
    }
    int bar = (int)barW;
    return {x + w - bar, (int)thumbY, bar + 1, (int)(thumbH + 1.0f)};
}

// Screen-space X/Y of a node: root-space minus every scrolling ancestor's
// offset. This is the same rule renderNode uses when drawing (an axis
// scrolls only when its content overflows), so commit-time damage and
// present-time culling share one coordinate space. Without it, partial
// damage over scrolled content both clears and culls the wrong region.
static float screenXOf(MorphNode* node)
{
    float sx = node->x;
    for (MorphNode* p = node->parent; p; p = p->parent)
    {
        if (p->scrollXEnabled && p->contentW > p->w)
        {
            sx -= p->scrollX;
        }
    }
    return sx;
}

static float screenYOf(MorphNode* node)
{
    float sy = node->y;
    for (MorphNode* p = node->parent; p; p = p->parent)
    {
        if (p->scrollYEnabled && p->contentH > p->h)
        {
            sy -= p->scrollY;
        }
    }
    return sy;
}

// Screen-space box of a node (no ancestor expansion), widened by
// outset shadows and the node's own paint overflow (e.g. a range
// thumb taller than its track box) so partial repaints never leave
// stale overflow pixels behind.
static DamageRect nodeScreenBox(MorphNode* node)
{
    float l = 0.0f, t = 0.0f, r = 0.0f, b = 0.0f;
    node->paintOverflow(l, t, r, b);
#ifdef MORPH_FEATURE_SHADOW
    if (node->style.boxShadowSet && node->style.boxShadowCount > 0)
    {
        // Lengths resolve here like flatten (font/viewport units
        // without a renderer fall back to their raw value — same
        // convention as the paint path).
        UnitEnv env;
        env.fontSize = node->m_computedFontSize >= 0.0f
            ? node->m_computedFontSize
            : node->parentFontSize();
        env.rootFont = node->rootFontSize();
        BoxShadow tmp[MORPH_SHADOW_MAX];
        int n = morph::resolveBoxShadows(node->style, env, tmp);
        float sl, st, sr, sb;
        morph::shadowOutsetExtent(tmp, n, sl, st, sr, sb);
        l = std::max(l, sl);
        t = std::max(t, st);
        r = std::max(r, sr);
        b = std::max(b, sb);
    }
#endif
    int x0 = static_cast<int>(screenXOf(node) - l);
    int y0 = static_cast<int>(screenYOf(node) - t);
    int x1 = static_cast<int>(screenXOf(node) + node->w + r);
    int y1 = static_cast<int>(screenYOf(node) + node->h + b);
    return {x0, y0, x1 - x0, y1 - y0};
}

// Damage a node in screen space: its own screen box plus the screen boxes
// of scroll ancestors whose clip region it can affect (mirrors
// DamageSet::add(MorphNode*) one space over).
static void damageNodeScreen(DamageSet& damage, MorphNode* node)
{
    damage.add(nodeScreenBox(node));
    for (MorphNode* a = node->parent; a; a = a->parent)
    {
        if (a->scrollXEnabled || a->scrollYEnabled)
        {
            damage.add({static_cast<int>(screenXOf(a)), static_cast<int>(screenYOf(a)),
                        static_cast<int>(a->w), static_cast<int>(a->h)});
        }
    }
}

// True when a scroll-shift of node is provably safe: no ancestor remaps
// pixels with a transform, cuts them with a rounded clip or a
// non-containing rectangular clip, and no ancestor adds its own scroll
// offset (nested shifts fall back to full-container damage).
static bool shiftSafeAncestors(MorphNode* node)
{
    int contX = static_cast<int>(screenXOf(node));
    int contY = static_cast<int>(screenYOf(node));
    int contR = contX + static_cast<int>(node->w);
    int contB = contY + static_cast<int>(node->h);
    for (MorphNode* p = node->parent; p; p = p->parent)
    {
        if (!p->style.borderRadius.isZero())
        {
            return false;
        }
#ifdef MORPH_FEATURE_TRANSFORM
        if (p->style.transformSet)
        {
            return false;
        }
#endif
        if (p->scrollYEnabled && p->contentH > p->h && p->scrollY != 0.0f)
        {
            return false;
        }
        if (p->scrollXEnabled && p->contentW > p->w && p->scrollX != 0.0f)
        {
            return false;
        }
        if (p->style.overflowX != CSS::Overflow::Visible ||
            p->style.overflowY != CSS::Overflow::Visible)
        {
            int ancX = static_cast<int>(screenXOf(p));
            int ancY = static_cast<int>(screenYOf(p));
            int ancR = ancX + static_cast<int>(p->w);
            int ancB = ancY + static_cast<int>(p->h);
            if (ancX > contX || ancY > contY || ancR < contR || ancB < contB)
            {
                return false;
            }
        }
    }
    return true;
}

// Stamp-pruned subtree walks for forgeCommit: paint marks bump
// m_paintVersion up every ancestor (and animation start/tick/finish
// all paint-mark), so a subtree whose stamp is current provably has
// no paint-dirty nodes and no changed animation state since the
// last visit. Commits then cost O(dirty path), not O(tree) walks
// (×3-4 per commit before this).
static void collectPaintBefore(MorphNode* node, std::unordered_set<MorphNode*>& out)
{
    if (node->m_forgePaintSeen == node->m_paintVersion && !node->isDirty(PaintDirty))
        return;
    if (node->isDirty(PaintDirty))
        out.insert(node);
    for (auto* c : node->children)
        collectPaintBefore(c, out);
    node->m_forgePaintSeen = node->m_paintVersion;
}

static int collectRunningAnims(MorphNode* node, DamageSet& damage,
                               std::vector<DamageRect>& precise)
{
    if (node->m_forgeAnimSeen == node->m_paintVersion && !node->isDirty(PaintDirty))
        return node->m_forgeAnimCount;
    int count = 0;
    for (auto& anim : node->m_animations)
        if (anim.running && !anim.finished)
            count++;
    if (hasColorCompositorAnim(node))
    {
        damageNodeScreen(damage, node);
        precise.push_back(nodeScreenBox(node));
    }
    for (auto* c : node->children)
        count += collectRunningAnims(c, damage, precise);
    node->m_forgeAnimSeen = node->m_paintVersion;
    node->m_forgeAnimCount = count;
    return count;
}

void forgeCommit(MorphWindow& win)
{
    if (!win.hasRoot())
    {
        return;
    }

    ForgeWindowState& state = forgeStateFor(win);
    if (state.m_forceGenSeen != g_forceGen)
    {
        state.m_firstFrame = true;
        state.m_forceGenSeen = g_forceGen;
    }

    // Same rule as flash: once the presenter thread owns the context
    // between jobs, GL object creation is its job (flush ensures).
    // Sokol-present builds never need GL programs for commit planning
    // (and native backends have no GL context at all to create them in).
#ifndef MORPH_SOKOL_PRESENT
    if (!win.presenterActive())
        win.renderer().ensureReady();
#endif

    auto& stats = win.dirtyStats();
    stats.reset();

    std::unordered_set<MorphNode*> paintBefore;
    collectPaintBefore(win.root(), paintBefore);

    const bool perf = morphPerfEnabled();
    auto t0 = std::chrono::steady_clock::now();
    win.root()->layoutIfNeeded(
        0.0f, 0.0f, win.contentWidth(), win.contentHeight(), &win.renderer(), &stats);
    stats.fullTreeCount = win.root()->subtreeSize();
    auto tLayout = std::chrono::steady_clock::now();

    syncPaintDirtyTree(win.root());

    int viewW = win.width();
    int viewH = win.height();
    int nodeCount = stats.fullTreeCount;
    DamageSet damage;
    std::vector<DamageRect> precise;
    int runningAnims = 0;

    runningAnims = collectRunningAnims(win.root(), damage, precise);

    // NOTE: X/Y compositor movers deliberately do NOT force fullscreen.
    // Their old position is damaged via per-tick paint dirt (see
    // updateAnimations) and their new position is added present-side
    // (moverBox), where the interpolated offsets are actually known.

    // Consume the present-side fresh-surface signal (see
    // ForgeWindowState::m_surfaceFresh): a resized/rebuilt surface
    // invalidates retained content exactly like a first frame.
    bool surfaceFresh = state.m_surfaceFresh.exchange(false, std::memory_order_acq_rel);
    bool nella = state.m_firstFrame || surfaceFresh ||
                 nodeCount != state.m_prevNodeCount ||
                 runningAnims > MAX_ANIMS_BEFORE_FULLSCREEN;

    // Plan-local results (moved into the plan slot below; never touch
    // present-owned state from this thread).
    std::vector<ScrollShift> shifts;
    std::vector<PresentPlan::Promoted> promoted;
    std::vector<int> liveLayerIds;
    bool keepMover = false;

    if (nella)
    {
        damage.setFullScreen();
        state.m_prevRects.clear();
        // Layers/tiles/mover clearing is present-side now, driven by
        // plan.fullscreen (LayerPool clear issues GL deletes).
    }
    else
    {
        std::function<void(MorphNode*)> damageWalk = [&](MorphNode* node) {
            // Stamp prune: geometry/paint inputs unchanged since the
            // last damage visit and prevRect current — nothing to
            // damage or promote in this subtree. Layer-promotion
            // inputs (transition/anim state) all paint-mark on
            // change, so pruned subtrees hold no live promoted
            // layers that prune() would wrongly drop.
            bool selfFlags = node->isDirty(PaintDirty) || node->isDirty(ScrollDirty)
                          || node->isDirty(StyleDirty) || node->isDirty(LayoutDirty)
                          || node->isDirty(SubtreeDirty);
            if (!selfFlags && node->m_forgeDmgGeom == node->m_geomVersion
                && node->m_forgeDmgPaint == node->m_paintVersion
                && state.m_prevRects.find(node) != state.m_prevRects.end())
                return;
            auto it = state.m_prevRects.find(node);
            bool boxChanged = it == state.m_prevRects.end();
            float oldScrollX = 0.0f;
            float oldScrollY = 0.0f;
            float oldContentW = 0.0f;
            float oldContentH = 0.0f;
            if (!boxChanged)
            {
                const PrevRect& prev = it->second;
                oldScrollX = prev.m_scrollX;
                oldScrollY = prev.m_scrollY;
                oldContentW = prev.m_contentW;
                oldContentH = prev.m_contentH;
                boxChanged = (static_cast<int>(node->x) != prev.m_box.x ||
                              static_cast<int>(node->y) != prev.m_box.y ||
                              static_cast<int>(node->w) != prev.m_box.w ||
                              static_cast<int>(node->h) != prev.m_box.h ||
                              static_cast<int>(node->scrollX) != static_cast<int>(prev.m_scrollX) ||
                              static_cast<int>(node->scrollY) != static_cast<int>(prev.m_scrollY) ||
                              static_cast<int>(node->contentW) != static_cast<int>(prev.m_contentW) ||
                              static_cast<int>(node->contentH) != static_cast<int>(prev.m_contentH));
            }
            if (boxChanged)
            {
                int scrX = static_cast<int>(node->x);
                int scrY = static_cast<int>(screenYOf(node));
                int scrW = static_cast<int>(node->w);
                int scrH = static_cast<int>(node->h);
                bool scrollOnly = false;
                if (it != state.m_prevRects.end() && node->scrollYEnabled &&
                    static_cast<int>(node->x) == it->second.m_box.x &&
                    static_cast<int>(node->y) == it->second.m_box.y &&
                    static_cast<int>(node->w) == it->second.m_box.w &&
                    static_cast<int>(node->h) == it->second.m_box.h &&
                    static_cast<int>(node->contentH) == static_cast<int>(oldContentH) &&
                    // The vertical shift fast path only handles pure-Y
                    // scrolls; any horizontal movement falls through to a
                    // full repaint below.
                    static_cast<int>(node->scrollX) == static_cast<int>(oldScrollX) &&
                    static_cast<int>(node->contentW) == static_cast<int>(oldContentW) &&
                    paintBefore.count(node) == 0 && shiftSafeAncestors(node))
                {
                    bool rounded = !node->style.borderRadius.isZero();
                    bool transformed = false;
#ifdef MORPH_FEATURE_TRANSFORM
                    transformed = node->style.transformSet;
#endif
                    ScrollShift shift;
                    if (detectScrollShift(
                            scrX,
                            scrY,
                            scrW,
                            scrH,
                            oldScrollY,
                            node->scrollY,
                            node->contentH,
                            transformed,
                            rounded,
                            shift))
                    {
                        float barW = 8.0f;
#ifdef MORPH_FEATURE_SCROLL
                        barW = node->style.scrollbarWidth;
#endif
                        // Shift the content area only: the scrollbar column
                        // is static (track) or fully damaged (thumbs), so
                        // moving it would smear translucent thumb pixels
                        // outside any damage rect.
                        shift.m_fullW = shift.m_w;
                        if (shift.m_w > static_cast<int>(barW) + 1)
                        {
                            shift.m_w -= static_cast<int>(barW);
                        }
                        shifts.push_back(shift);
                        DamageRect strip = exposedStrip(shift);
                        damage.add(strip);
                        precise.push_back(strip);
                        DamageRect oldThumb = thumbRect(
                            scrX,
                            scrY,
                            scrW,
                            scrH,
                            oldScrollY,
                            node->contentH,
                            barW);
                        DamageRect newThumb = thumbRect(
                            scrX,
                            scrY,
                            scrW,
                            scrH,
                            node->scrollY,
                            node->contentH,
                            barW);
                        damage.add(oldThumb);
                        damage.add(newThumb);
                        precise.push_back(oldThumb);
                        precise.push_back(newThumb);
                        node->clearDirty(PaintDirty);
                        node->clearDirty(ScrollDirty);
                        scrollOnly = true;
                    }
                }
                if (!scrollOnly)
                {
                    if (it != state.m_prevRects.end())
                    {
                        // Old pixels live at the old box under the CURRENT
                        // ancestor scrolls (shifts compose), so convert with
                        // today's offsets, not the stored ones.
                        float ancScroll = node->y - screenYOf(node);
                        DamageRect old = it->second.m_box;
                        old.y -= static_cast<int>(ancScroll);
                        damage.add(old);
                        precise.push_back(old);
                    }
                    damageNodeScreen(damage, node);
                    precise.push_back(nodeScreenBox(node));
                    node->markDirty(PaintDirty);
                }
            }
            else if (paintBefore.count(node) != 0)
            {
                damageNodeScreen(damage, node);
                precise.push_back(nodeScreenBox(node));
            }
            else
            {
                node->clearDirty(PaintDirty);
                node->clearDirty(ScrollDirty);
            }
            bool transitioning = node->m_isTransitioning;
            bool colorAnim = hasColorCompositorAnim(node);
            bool positionAnim = hasPositionCompositorAnim(node);
            int layerId =
                static_cast<int>(reinterpret_cast<uintptr_t>(node) & 0x7fffffff);
            // Promotion rule: identical conditions to
            // LayerPool::shouldPromote (pure function of these inputs),
            // evaluated here WITHOUT touching the present-owned pool;
            // present applies the update/prune (GL deletes) itself.
            int lw = static_cast<int>(node->w);
            int lh = static_cast<int>(node->h);
            if ((transitioning || colorAnim || positionAnim) && lw > 0 && lh > 0 &&
                lw <= 512 && lh <= 512 && layerId >= 0)
            {
                promoted.push_back(PresentPlan::Promoted{layerId, lw, lh});
                liveLayerIds.push_back(layerId);
            }
            // Merged prevRect update (was a separate full walk after
            // the damage walk): pruned subtrees already hold current
            // prevRects, visited nodes refresh theirs here.
            PrevRect prev;
            prev.m_box = {static_cast<int>(node->x),
                          static_cast<int>(node->y),
                          static_cast<int>(node->w),
                          static_cast<int>(node->h)};
            prev.m_scrollX = node->scrollX;
            prev.m_scrollY = node->scrollY;
            prev.m_contentW = node->contentW;
            prev.m_contentH = node->contentH;
            state.m_prevRects[node] = prev;
            node->m_forgeDmgGeom = node->m_geomVersion;
            node->m_forgeDmgPaint = node->m_paintVersion;
            for (auto* c : node->children)
                damageWalk(c);
        };
        damageWalk(win.root());
        // Preserved mover layer: the present-side fast path owns a
        // negative-keyed entry that commit's MorphNode walk never sees.
        // While any position anim still runs, signal present to keep
        // it live (plan.keepMover) so the cached raster survives
        // across commits; the anim end lets present-side prune drop
        // it. (Present owns m_moverHave/m_moverKey; commit neither
        // reads nor writes them now.)
        {
            bool positionRunning = false;
            walkTree(win.root(), [&](MorphNode* node) {
                if (!positionRunning && hasPositionCompositorAnim(node))
                {
                    positionRunning = true;
                }
            });
            keepMover = positionRunning;
        }
        // 2px safety margin past clip boundaries: commit truncates boxes
        // with (int) while render rounds them, which can disagree by ~1px
        // per edge (plus AA fringe); 2px provably covers the mismatch to a
        // sub-pixel sliver. Then clip to view.
        for (auto& rect : damage.rects)
        {
            rect.x -= 2;
            rect.y -= 2;
            rect.w += 4;
            rect.h += 4;
        }
        damage.clipTo(viewW, viewH);
    }

    if (static_cast<int>(state.m_prevRects.size()) > nodeCount * 2 + 32)
    {
        state.m_prevRects.clear();
    }

    state.m_firstFrame = false;
    state.m_prevNodeCount = nodeCount;
    // prevRects are maintained inside the damage walk now (visited
    // nodes refresh; stamp-pruned nodes already hold current rects).
    // On the fullscreen (nella) path the map stays cleared and the
    // next incremental commit repopulates it via boxChanged misses.

    stats.damageArea = damage.totalArea();

    // Publish the plan into the slot paired with the back frame.
    // Backpressure first: the presenter may still be reading this
    // slot/frame pair from two commits ago (same rule as flash).
    auto& channel = win.frameChannel();
    int backIdx = channel.backIndex.load();
    win.waitFrameBufferFree(&channel.backFrames[backIdx]);
    {
        PresentPlan& plan = state.m_plans[backIdx];
        plan.damage = std::move(damage);
        plan.precise = std::move(precise);
        plan.shifts = std::move(shifts);
        plan.promoted = std::move(promoted);
        plan.liveLayers = liveLayerIds;
        plan.keepMover = keepMover;
        plan.fullscreen = nella;
        plan.frameId = state.m_frameId;
        // Snapshot the clear color on main (presenter must not read
        // the live tree, which main may delete mid-present).
        win.bodyClearColor(plan.clear);
    }

    auto tDamage = std::chrono::steady_clock::now();
    recordPaintTree(win.root(), win.renderer(), stats);
    auto tRecord = std::chrono::steady_clock::now();
    int prevDraws = win.renderer().drawCallCount();
    win.renderer().resetDrawCalls();

    RenderFrame& frame = channel.backFrames[backIdx];
    frame.nodes.clear();
    frame.drawOps.clear();
    frame.animations.clear();
    frame.textOps.clear();
    frame.culledCount = 0;
    frame.frameId++;
    auto now = std::chrono::steady_clock::now().time_since_epoch();
    frame.timestamp = std::chrono::duration<double>(now).count();

    frame.viewW = win.contentWidth();
    frame.viewH = win.contentHeight();

    win.root()->flatten(frame, -1);
    stats.culledCount = frame.culledCount;
    if (perf)
    {
        auto tEnd = std::chrono::steady_clock::now();
        auto ms = [](std::chrono::steady_clock::time_point a,
                     std::chrono::steady_clock::time_point b) {
            return std::chrono::duration<double, std::milli>(b - a).count();
        };
        std::fprintf(stderr,
                     "[perf-forge] layout=%.2fms damage=%.2fms record=%.2fms flatten=%.2fms "
                     "nodes=%d laid=%d painted=%d skipped=%d culled=%d prevDraws=%d\n",
                     ms(t0, tLayout), ms(tLayout, tDamage), ms(tDamage, tRecord),
                     ms(tRecord, tEnd), stats.fullTreeCount, stats.layoutCount,
                     stats.paintCount, stats.skippedCount, stats.culledCount, prevDraws);
    }

    channel.frontFrame.store(&frame, std::memory_order_release);
    channel.backIndex.store((backIdx + 1) % 2, std::memory_order_release);
    channel.notifyFramePending();

    state.m_frameId++;
    win.clearPendingRender();
}

// Present body shared by the synchronous forgePresent (main thread,
// after drain+acquire) and the render-thread presenter entry
// (forgePresentFrame). `frame` is already interpolation-ready: the
// synchronous entry does the wait+reload dance; the presenter waits
// inside its job before calling in. All state touched here is
// present-owned (tiles/layers/surface/mover) plus the frame's plan
// slot (written by commit, protected by backpressure).
static void forgePresentImpl(MorphWindow& win, RenderFrame* frame,
                             const std::function<void(GLRenderer&, DirtyStats&)>& overlayFn)
{
    ForgeWindowState& state = forgeStateFor(win);
    auto& channel = win.frameChannel();
    int planIdx = static_cast<int>(frame - channel.backFrames);
    PresentPlan& plan = state.m_plans[planIdx];
    int w = win.width();
    int h = win.height();
    GLRenderer& renderer = win.renderer();

    float proj[16];
    {
        proj[0] = 2.0f / static_cast<float>(w);
        proj[4] = 0;
        proj[8] = 0;
        proj[12] = -1.0f;
        proj[1] = 0;
        proj[5] = -2.0f / static_cast<float>(h);
        proj[9] = 0;
        proj[13] = 1.0f;
        proj[2] = 0;
        proj[6] = 0;
        proj[10] = 1.0f;
        proj[14] = 0;
        proj[3] = 0;
        proj[7] = 0;
        proj[11] = 0;
        proj[15] = 1.0f;
    }

    bool fresh = ensureSurface(state, w, h);

    auto& stats = win.dirtyStats();
    bool fullscreen = plan.damage.fullScreen || fresh;

    if (fresh)
    {
        // Next commit must repaint fullscreen (retained surface was
        // rebuilt under existing tiles/layers).
        state.m_surfaceFresh.store(true, std::memory_order_release);
        fullscreen = true;
    }

    // Layer-pool maintenance (present-owned; commit only planned it):
    // fullscreen invalidates every retained layer; otherwise apply
    // this commit's promotions, preserve the mover layer while its
    // position anim runs, and prune the rest.
    if (fullscreen)
    {
        state.m_layers.clear();
        state.m_moverHave = false;
        state.m_moverIdx = -1;
    }
    else
    {
        for (const auto& p : plan.promoted)
            state.m_layers.update(p.id, p.w, p.h, plan.frameId);
        std::vector<int> live = plan.liveLayers;
        if (plan.keepMover && state.m_moverHave)
        {
            live.push_back(state.m_moverKey);
            state.m_layers.refresh(state.m_moverKey, plan.frameId);
        }
        else
        {
            state.m_moverHave = false;
            state.m_moverIdx = -1;
        }
        state.m_layers.prune(live, plan.frameId);
    }

    // Mover extension: compositor X/Y offsets are known only here
    // (post-interpolation), so each mover's new-position box joins the
    // damage now. Commit already damaged the old (base) boxes via
    // per-tick paint dirt; clear + raster below then cover both, and the
    // normal path draws the leaf at its offset position. Transformed
    // movers escalate to fullscreen (stale cull boxes) instead.
    if (!fullscreen)
    {
        for (const auto& node : frame->nodes)
        {
            float dx = node.animOffsetX;
            float dy = node.animOffsetY;
            if (dx == 0.0f && dy == 0.0f)
            {
                continue;
            }
            float screenY = node.y;
            bool transformed = false;
#ifdef MORPH_FEATURE_TRANSFORM
            transformed = node.transformSet;
#endif
            for (int p = node.parentId; p >= 0 && !transformed;)
            {
                if (p >= static_cast<int>(frame->nodes.size()))
                {
                    break;
                }
                const auto& parent = frame->nodes[static_cast<size_t>(p)];
                if (parent.scrollYEnabled && parent.contentH > parent.h)
                {
                    screenY -= parent.scrollY;
                }
#ifdef MORPH_FEATURE_TRANSFORM
                transformed = parent.transformSet;
#endif
                p = parent.parentId;
            }
            if (transformed)
            {
                fullscreen = true;
                break;
            }
            DamageRect base{
                static_cast<int>(node.x), static_cast<int>(screenY),
                static_cast<int>(node.w), static_cast<int>(node.h)};
            plan.damage.add(moverBox(base, dx, dy));
        }
        if (fullscreen)
        {
            state.m_tiles.clear();
            plan.shifts.clear();
            plan.precise.clear();
        }
    }

    if (fullscreen)
    {
        state.m_tiles.clear();
        plan.shifts.clear();
        plan.precise.clear();
    }
    else
    {
        // Precise invalidation: only tiles overlapping boxes that actually
        // changed lose residency. Coarse merged rects (ancestor expansion,
        // bounding unions) still drive clear + raster below, but no longer
        // nuke tiles in merely-adjacent regions — stable tiles persist.
        for (const auto& exact : plan.precise)
        {
            state.m_tiles.invalidateOverlapping(exact.x, exact.y, exact.w, exact.h);
        }
        for (const auto& dmg : plan.damage.rects)
        {
            state.m_tiles.acquire({0, dmg.x, dmg.y, dmg.w, dmg.h});
        }
    }
    stats.tileCount = static_cast<int>(state.m_tiles.tileCount());
    stats.tileBytes = static_cast<int>(state.m_tiles.bytesUsed());

    // Mover-layer fast path (v1): a single eligible position-only leaf
    // reuses its cached raster (blended textured quad) instead of
    // re-rastering. The travel span joins the damage so every
    // intermediate position is repainted even when offsets jump; the
    // raster below restores the background excluding the leaf, then the
    // cached layer composites home with correct AA fringe blending.
    int moverIdx = -1;
    DamageRect moverNewBox{0, 0, 0, 0};
    GLuint moverTex = 0;
    bool useMoverLayer = false;
    if (!fullscreen)
    {
        MoverLayerGates gates;
        DamageRect baseBox{0, 0, 0, 0};
        DamageRect newBox{0, 0, 0, 0};
        int candidate = -1;
        if (tryMoverLayer(frame, candidate, gates, baseBox, newBox))
        {
            int key = -(candidate + 1);
            if (state.m_moverHave && state.m_moverIdx != candidate)
            {
                state.m_layers.drop(state.m_moverKey);
                state.m_moverHave = false;
                state.m_moverIdx = -1;
            }
            state.m_layers.update(key, gates.m_w + 2, gates.m_h + 2, plan.frameId);
            int padW = gates.m_w + 2;
            int padH = gates.m_h + 2;
            GLuint fbo = state.m_layers.ensureSurface(key, padW, padH);
            RetainedLayer* layer = state.m_layers.find(key);
            const auto& fnode = frame->nodes[(size_t)candidate];
            const auto& op = frame->drawOps[(size_t)fnode.dlOffset];
            if (fbo != 0 && layer != nullptr)
            {
                bool fresh = !layer->m_captured || layer->m_capR != op.r ||
                             layer->m_capG != op.g || layer->m_capB != op.b ||
                             layer->m_capA != op.a;
                bool captured = !fresh;
                if (fresh)
                {
                    renderer.flush(proj);
                    if (win.captureNodeLayer(candidate, fbo, padW, padH))
                    {
                        layer->m_capR = op.r;
                        layer->m_capG = op.g;
                        layer->m_capB = op.b;
                        layer->m_capA = op.a;
                        layer->m_captured = true;
                        captured = true;
                    }
                    glBindFramebuffer(GL_FRAMEBUFFER, state.m_fbo);
                    glViewport(0, 0, w, h);
                    renderer.setFBHeight(h);
                    renderer.setProjection(proj);
                }
                if (captured)
                {
                    moverIdx = candidate;
                    moverNewBox = newBox;
                    moverTex = layer->m_texture;
                    useMoverLayer = true;
                    state.m_moverKey = key;
                    state.m_moverIdx = candidate;
                    state.m_moverHave = true;
                    plan.damage.add(moverSpan(baseBox, fnode.animOffsetX,
                                                 fnode.animOffsetY));
                }
                else
                {
                    state.m_layers.drop(key);
                }
            }
            else
            {
                state.m_layers.drop(key);
            }
        }
    }
    stats.layerCount = static_cast<int>(state.m_layers.realCount());
    stats.layerBytes = static_cast<int>(state.m_layers.realBytes());

    if (!fullscreen && plan.damage.empty() && plan.shifts.empty())
    {
        if (!overlayFn)
        {
            stats.presentBytes = 0;
            return;
        }
        glBindFramebuffer(GL_READ_FRAMEBUFFER, state.m_fbo);
        glBindFramebuffer(GL_DRAW_FRAMEBUFFER, 0);
        glReadBuffer(GL_COLOR_ATTACHMENT0);
        glDrawBuffer(GL_BACK);
        glBlitFramebuffer(0, 0, w, h, 0, 0, w, h, GL_COLOR_BUFFER_BIT, GL_NEAREST);
        glBindFramebuffer(GL_READ_FRAMEBUFFER, 0);
        glBindFramebuffer(GL_DRAW_FRAMEBUFFER, 0);

        overlayFn(renderer, stats);
        renderer.flush(proj);
        win.maybeScreenshot();
        glfwSwapBuffers(win.handle());
        return;
    }

    renderer.setFBHeight(h);
    glBindFramebuffer(GL_FRAMEBUFFER, state.m_fbo);
    glViewport(0, 0, w, h);
    glEnable(GL_BLEND);
    glBlendFunc(GL_SRC_ALPHA, GL_ONE_MINUS_SRC_ALPHA);

    if (fullscreen)
    {
        renderer.setClearColor(plan.clear[0], plan.clear[1], plan.clear[2], plan.clear[3]);
        renderer.clear();
        renderer.setProjection(proj);
        win.drawFrameNodes();
        stats.damageArea = w * h;
    }
    else
    {
        for (const auto& shift : plan.shifts)
        {
            GLuint scratch = ensureShiftScratch(state, shift.m_w, shift.m_h);
            if (scratch != 0)
            {
                applyScrollShift(state.m_fbo, h, shift, scratch);
            }
            else
            {
                // No scratch surface: fall back to full-container damage
                // for this shift (always correct, just repaints more).
                int fullW = shift.m_fullW > 0 ? shift.m_fullW : shift.m_w;
                plan.damage.add({shift.m_x, shift.m_y, fullW, shift.m_h});
            }
        }

        glColorMask(GL_FALSE, GL_FALSE, GL_FALSE, GL_FALSE);
        glClear(GL_DEPTH_BUFFER_BIT | GL_STENCIL_BUFFER_BIT);
        glColorMask(GL_TRUE, GL_TRUE, GL_TRUE, GL_TRUE);

        renderer.setClearColor(plan.clear[0], plan.clear[1], plan.clear[2], plan.clear[3]);
        glEnable(GL_SCISSOR_TEST);
        for (const auto& dmg : plan.damage.rects)
        {
            glScissor(dmg.x, h - (dmg.y + dmg.h), dmg.w, dmg.h);
            glClear(GL_COLOR_BUFFER_BIT);
        }
        glDisable(GL_SCISSOR_TEST);

        renderer.setProjection(proj);
        if (useMoverLayer)
        {
            win.drawFrameNodesExcluding(moverIdx, &plan.damage);
            renderer.drawTexture(moverTex, (float)moverNewBox.x - 1.0f,
                                 (float)moverNewBox.y - 1.0f,
                                 (float)moverNewBox.w + 2.0f,
                                 (float)moverNewBox.h + 2.0f);
            renderer.flush(proj);
        }
        else
        {
            win.drawFrameNodes(&plan.damage);
        }

        stats.damageArea = plan.damage.totalArea();
    }

    plan.shifts.clear();

    glBindFramebuffer(GL_FRAMEBUFFER, 0);

    glBindFramebuffer(GL_READ_FRAMEBUFFER, state.m_fbo);
    glBindFramebuffer(GL_DRAW_FRAMEBUFFER, 0);
    glReadBuffer(GL_COLOR_ATTACHMENT0);
    glDrawBuffer(GL_BACK);
    glBlitFramebuffer(0, 0, w, h, 0, 0, w, h, GL_COLOR_BUFFER_BIT, GL_NEAREST);
    glBindFramebuffer(GL_READ_FRAMEBUFFER, 0);
    glBindFramebuffer(GL_DRAW_FRAMEBUFFER, 0);

    stats.presentBytes = w * h * 4;

    if (overlayFn)
    {
        overlayFn(renderer, stats);
        renderer.flush(proj);
    }

    win.maybeScreenshot();
    glfwSwapBuffers(win.handle());
}

#ifdef MORPH_SOKOL_PRESENT
// Forge present through SokolRenderer (retained sokol surface).
// Mirrors forgePresentImpl's planning (mover damage extension, tile
// bookkeeping) but rasterizes into a sokol offscreen image and blits
// it to the window pass. F1 scope: no mover-layer capture and no
// scroll-shift blits (shifts fall back to full-container damage,
// exactly like the GL impl's missing-scratch path); layer pool is
// untouched (it owns GL objects).
static void forgePresentSokolImpl(MorphWindow& win, RenderFrame* frame)
{
    ForgeWindowState& state = forgeStateFor(win);
    auto& channel = win.frameChannel();
    int planIdx = static_cast<int>(frame - channel.backFrames);
    PresentPlan& plan = state.m_plans[planIdx];
    const int w = win.width();
    const int h = win.height();
    auto& sr = win.sokolRenderer();
    const bool nativeBackend = morph::gfx::backendIsNative();

    bool fresh = false;
    if (!sr.ensureSurfaceImage(w, h, &fresh))
        return;

    auto& stats = win.dirtyStats();
    bool fullscreen = plan.damage.fullScreen || fresh;
    if (fresh)
        state.m_surfaceFresh.store(true, std::memory_order_release);

    // Mover damage extension (CPU-only, identical to the GL impl).
    if (!fullscreen)
    {
        for (const auto& node : frame->nodes)
        {
            float dx = node.animOffsetX;
            float dy = node.animOffsetY;
            if (dx == 0.0f && dy == 0.0f)
                continue;
            float screenY = node.y;
            bool transformed = false;
#ifdef MORPH_FEATURE_TRANSFORM
            transformed = node.transformSet;
#endif
            for (int p = node.parentId; p >= 0 && !transformed;)
            {
                if (p >= static_cast<int>(frame->nodes.size()))
                    break;
                const auto& parent = frame->nodes[static_cast<size_t>(p)];
                if (parent.scrollYEnabled && parent.contentH > parent.h)
                    screenY -= parent.scrollY;
#ifdef MORPH_FEATURE_TRANSFORM
                transformed = parent.transformSet;
#endif
                p = parent.parentId;
            }
            if (transformed)
            {
                fullscreen = true;
                break;
            }
            DamageRect base{static_cast<int>(node.x), static_cast<int>(screenY),
                            static_cast<int>(node.w), static_cast<int>(node.h)};
            plan.damage.add(moverBox(base, dx, dy));
        }
        if (fullscreen)
        {
            state.m_tiles.clear();
            plan.shifts.clear();
            plan.precise.clear();
        }
    }

    if (fullscreen)
    {
        state.m_tiles.clear();
        plan.shifts.clear();
        plan.precise.clear();
    }
    else
    {
        for (const auto& exact : plan.precise)
            state.m_tiles.invalidateOverlapping(exact.x, exact.y, exact.w, exact.h);
        for (const auto& dmg : plan.damage.rects)
            state.m_tiles.acquire({0, dmg.x, dmg.y, dmg.w, dmg.h});
        // No scroll-shift blit on sokol yet: repaint the full container
        // (the GL impl's missing-scratch fallback).
        for (const auto& shift : plan.shifts)
        {
            int fullW = shift.m_fullW > 0 ? shift.m_fullW : shift.m_w;
            plan.damage.add({shift.m_x, shift.m_y, fullW, shift.m_h});
        }
        plan.shifts.clear();
    }
    stats.tileCount = static_cast<int>(state.m_tiles.tileCount());
    stats.tileBytes = static_cast<int>(state.m_tiles.bytesUsed());
    stats.layerCount = 0;
    stats.layerBytes = 0;

    const bool noDamage = !fullscreen && plan.damage.empty();

    morph::gfx::NativeDevice* dev = nullptr;
    morph::gfx::NativeSurface* surf = nullptr;
    if (nativeBackend)
    {
        dev = morph::gfx::nativeDevice();
        surf = &win.sokolSurface();
        if (!dev || !win.sokolSurfaceLive())
            return;
        if (surf->width != w || surf->height != h)
            return; // resize recreates the surface on its callback
        if (!morph::gfx::acquireNextImage(*dev, *surf))
            return;
    }
    // On failure paths past acquire, present the (unrendered) image so
    // the acquire is released instead of stranding the swapchain.
    auto releaseAcquired = [&]() {
        if (nativeBackend)
            morph::gfx::presentNativeSurface(*dev, *surf);
    };

    sr.setGlTextureSource(&win.renderer());
    if (!nativeBackend)
        win.renderer().flushPendingTextures();
    sr.setClearColor(plan.clear[0], plan.clear[1], plan.clear[2], plan.clear[3]);
    sr.setFBHeight(h);
    sr.prepareFrame(w, h);

    if (!noDamage)
    {
        if (fullscreen)
        {
            win.drawFrameNodesSokol(nullptr);
        }
        else
        {
            // Clear quad first (clipped to each damage rect by the
            // per-rect scissor passes below), then damage-culled raster.
            float cc[4] = {plan.clear[0], plan.clear[1], plan.clear[2], plan.clear[3]};
            sr.drawRect(0.0f, 0.0f, static_cast<float>(w), static_cast<float>(h), cc);
            win.drawFrameNodesSokol(&plan.damage);
        }
        if (!sr.uploadBatches())
        {
            sr.discardFrame();
            releaseAcquired();
            return;
        }
        if (fullscreen)
        {
            sr.drawBatches(sr.surfacePass(SG_LOADACTION_CLEAR, plan.clear), nullptr);
            stats.damageArea = w * h;
        }
        else
        {
            for (const auto& dmg : plan.damage.rects)
            {
                const int sc[4] = {dmg.x, dmg.y, dmg.w, dmg.h};
                sr.drawBatches(sr.surfacePass(SG_LOADACTION_LOAD, plan.clear), sc);
            }
            stats.damageArea = plan.damage.totalArea();
        }
        sr.discardFrame();
    }

    // Blit the retained surface to the window pass (dedicated buffers:
    // a second transient write on the raster staging buffer in the same
    // frame would be rejected by sokol validation).
    sg_pass blit{};
    if (nativeBackend)
    {
        blit.swapchain = surf->swapchain;
    }
    else
    {
        sg_swapchain sc{};
        sc.invalid = false;
        sc.width = w;
        sc.height = h;
        sc.sample_count = 1;
        sc.color_format = SG_PIXELFORMAT_RGBA8;
        sc.depth_format = SG_PIXELFORMAT_DEPTH_STENCIL;
        sc.gl.framebuffer = 0;
        blit.swapchain = sc;
    }
    blit.action.colors[0].load_action = SG_LOADACTION_CLEAR;
    blit.action.colors[0].clear_value = sg_color{plan.clear[0], plan.clear[1],
                                                 plan.clear[2], plan.clear[3]};
    sr.presentSurfaceBlit(blit, w, h);
    sr.commitBatches();
    sr.discardFrame();
    stats.presentBytes = w * h * 4;

    if (nativeBackend)
    {
        morph::gfx::presentNativeSurface(*dev, *surf);
    }
    else
    {
        win.maybeScreenshot();
        glfwSwapBuffers(win.handle());
    }
}
#endif // MORPH_SOKOL_PRESENT

void forgePresent(MorphWindow& win, std::function<void(GLRenderer&, DirtyStats&)> overlayFn)
{
    if (!win.handle())
    {
        return;
    }

    auto& channel = win.frameChannel();
    RenderFrame* frame = channel.frontFrame.load(std::memory_order_acquire);

    // Animation-free frames need no interpolation round-trip.
    if (!frame || !frame->animations.empty())
        channel.waitForInterpolation();
    frame = channel.frontFrame.load(std::memory_order_acquire);
    if (frame == nullptr)
    {
        return;
    }

#ifdef MORPH_SOKOL_PRESENT
    if (win.sokolPresentReady())
    {
        // Dev overlay has no GL draw target on this path (dev-only).
        forgePresentSokolImpl(win, frame);
        return;
    }
#endif
    forgePresentImpl(win, frame, overlayFn);
}

void forgePresentFrame(MorphWindow& win, RenderFrame* frame)
{
    if (!win.handle() || !frame)
    {
        return;
    }
#ifdef MORPH_SOKOL_PRESENT
    if (win.sokolPresentReady())
    {
        forgePresentSokolImpl(win, frame);
        return;
    }
#endif
    forgePresentImpl(win, frame, {});
}

void drawDamageOverlay(MorphWindow& win, GLRenderer& r)
{
    ForgeWindowState* state = forgeStateFind(win);
    if (!state)
    {
        return;
    }
    auto& channel = win.frameChannel();
    RenderFrame* frame = channel.frontFrame.load(std::memory_order_acquire);
    if (!frame)
    {
        return;
    }
    int planIdx = static_cast<int>(frame - channel.backFrames);
    const DamageSet& damage = state->m_plans[planIdx].damage;
    float col[4] = {1.0f, 0.25f, 0.25f, 0.22f};
    if (damage.fullScreen)
    {
        r.drawRect(0.0f, 0.0f, (float)win.width(), (float)win.height(), col);
        return;
    }
    for (const auto& rect : damage.rects)
    {
        r.drawRect((float)rect.x, (float)rect.y, (float)rect.w, (float)rect.h, col);
    }
}

} // namespace forge
