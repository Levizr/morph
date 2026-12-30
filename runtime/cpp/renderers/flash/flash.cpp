// renderers/flash/flash.cpp
#include "flash/flash.h"
#include "../core/window.h"
#ifdef MORPH_GFX_SOKOL
#include "gfx/backend.h"
#endif

void flash::flashCommit(MorphWindow& win)
{
    if (!win.hasRoot())
        return;

    // Phase 1-2: Layout + paint. GL objects are created by the first
    // commit while main still owns the context; once the render
    // thread presenter exists it owns the context between jobs and
    // ensureReady is its job (flush calls it), so main must not touch
    // GL here (ensureReady would be a no-op anyway, but reading the
    // ready flag is the only safe cross-thread access — skip it).
    // Native sokol backends have no GL context at all: the GLRenderer
    // is measure/record-only there and must never initialize.
    bool skipGlReady = false;
#if defined(MORPH_SOKOL_PRESENT) && defined(MORPH_GFX_SOKOL)
    skipGlReady = morph::gfx::backendIsNative();
#endif
    if (!skipGlReady && !win.presenterActive())
        win.renderer().ensureReady();

    const bool perf = morphPerfEnabled();
    auto t0 = std::chrono::steady_clock::now();
    auto& stats = win.dirtyStats();
    stats.reset();
    g_morphLayoutCalls = 0;
    g_morphMeasureHits = 0;
    g_morphMeasureMisses = 0;
    g_morphMissVersion = 0;
    g_morphMissFont = 0;
    g_morphMissConstraint = 0;
    g_morphSkipHits = 0;
    g_morphSkipFailNoStamp = 0;
    g_morphSkipFailGeom = 0;
    g_morphSkipFailPin = 0;
    g_morphSkipFailSig = 0;
    win.root()->layoutIfNeeded(0.0f, 0.0f, win.contentWidth(), win.contentHeight(),
                               &win.renderer(), &stats);
    stats.fullTreeCount = win.root()->subtreeSize();
    auto tLayout = std::chrono::steady_clock::now();

    syncPaintDirtyTree(win.root());

    recordPaintTree(win.root(), win.renderer(), stats);
    auto tRecord = std::chrono::steady_clock::now();
    int prevDraws = win.renderer().drawCallCount();
    win.renderer().resetDrawCalls();

    // Phase 3: Flatten into render frame (no GL needed)
    auto& channel = win.frameChannel();
    int backIdx = channel.backIndex.load();
    RenderFrame &frame = channel.backFrames[backIdx];
    // Backpressure: the presenter may still be reading this buffer
    // (published two commits ago) — wait until it is done with it.
    // In the common case the presenter is idle or on the other
    // buffer and this returns immediately.
    win.waitFrameBufferFree(&frame);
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
                     "[perf-flash] layout=%.2fms record=%.2fms flatten=%.2fms "
                     "nodes=%d laid=%d painted=%d skipped=%d culled=%d prevDraws=%d "
                     "layCalls=%lld measHit=%lld measMiss=%lld missV=%lld missF=%lld missC=%lld "
                     "skipH=%lld skipFN=%lld skipFG=%lld skipFP=%lld skipFS=%lld\n",
                     ms(t0, tLayout), ms(tLayout, tRecord), ms(tRecord, tEnd),
                     stats.fullTreeCount, stats.layoutCount, stats.paintCount,
                     stats.skippedCount, stats.culledCount, prevDraws,
                     g_morphLayoutCalls, g_morphMeasureHits, g_morphMeasureMisses,
                     g_morphMissVersion, g_morphMissFont, g_morphMissConstraint,
                     g_morphSkipHits, g_morphSkipFailNoStamp, g_morphSkipFailGeom,
                     g_morphSkipFailPin, g_morphSkipFailSig);
    }

    // Phase 4: Atomic swap — compositor will interpolate, then main thread renders
    channel.frontFrame.store(&frame, std::memory_order_release);
    channel.backIndex.store((backIdx + 1) % 2, std::memory_order_release);
    channel.notifyFramePending();

    // This frame has been consumed; only re-render on a new dirty event.
    win.clearPendingRender();
}

void flash::flashPresent(MorphWindow& win)
{
    win.renderFrame();
}
