#pragma once
#include <vector>
#include <cstdint>
#include <string>
#include <atomic>
#include <chrono>
#include <mutex>
#include <condition_variable>
#include <cmath>
#include "draw_op.h"
#include "event.h"
#include "../style/css_enums.h"
#ifdef MORPH_FEATURE_GRADIENT
#include "../style/features/gradient.h"
#endif
#ifdef MORPH_FEATURE_SHADOW
#include "../style/features/shadow.h"
#endif

enum class Easing : uint8_t {
    Linear,
    EaseIn,
    EaseOut,
    EaseInOut,
};

// ── Animation property (subset that can run on compositor) ──
enum class CompositorAnimProperty : uint8_t {
    X, Y,
    BgColorR, BgColorG, BgColorB, BgColorA,
    ColorR, ColorG, ColorB, ColorA,
    BorderRadius,
    Opacity,
};

// ── Animation state (written by main thread, read by compositor) ──
struct AnimationState {
    int nodeId;
    CompositorAnimProperty prop;
    float from, to;
    double startTime;   // absolute time (steady_clock seconds)
    float duration;
    uint8_t easing;     // Easing enum as uint8
    bool running;
    bool reported = false;  // compositor sets true after pushing completion event
};

// ── Flat render node (pointer-free snapshot for compositor) ──
struct FlatRenderNode {
    int id;
    int parentId;

    // Layout-computed base position
    float x, y, w, h;

    // Animatable style fields (snapshot at paint time)
    float bgColor[4];
    float color[4];
    float borderRadius;
    // Per-corner longhands (unset entries fall back to borderRadius).
    float cornerRadii[4] = {-1.0f, -1.0f, -1.0f, -1.0f};
    float borderWidth;
    // Resolved per-side border widths (top, right, bottom, left) for
    // padding-box clip inset in renderNode (overflow clipping clips
    // descendants to the padding box, inside the border).
    float borderWidths[4] = {0.0f, 0.0f, 0.0f, 0.0f};
    float borderColor[4];
    CSS::BorderStyle borderStyle = CSS::BorderStyle::None;

#ifdef MORPH_FEATURE_GRADIENT
    // Baked background gradient (resolved against this node's box at
    // flatten time; stop alphas pre-multiplied by opacity like bgColor).
    BgGradient grad;
    // Baked border-image gradient (empty unless the border image is a
    // gradient; evaluated in the border box like the background one).
    BgGradient borderGrad;
#endif
#ifdef MORPH_FEATURE_SHADOW
    // Baked box-shadows (lengths resolved to px at flatten time; color
    // alphas pre-multiplied by opacity like bgColor).
    BoxShadow boxShadows[MORPH_SHADOW_MAX];
    int boxShadowCount = 0;
    bool boxShadowSet = false;
#endif

    CSS::Overflow overflowX = CSS::Overflow::Visible;
    CSS::Overflow overflowY = CSS::Overflow::Visible;
    CSS::BoxSizing boxSizing = CSS::BoxSizing::ContentBox;
    CSS::Display display = CSS::Display::Block;
    CSS::Position position = CSS::Position::Static;

    // True when this node is (or contains) position:fixed. Fixed subtrees
    // render viewport-locked: exempt from ancestor scroll offsets and
    // overflow clips (unless locked by a transformed ancestor).
    bool hasFixedSubtree = false;

    // True when every descendant's raw box lies inside this node's raw
    // box (computed bottom-up in flatten). renderNode uses it to skip
    // no-op rounded clips without an O(subtree) walk per present.
    bool subtreeFits = false;

    float fontSize;
    CSS::TextAlign textAlign = CSS::TextAlign::Left;
    CSS::FontWeight fontWeight = CSS::FontWeight::Normal;

    // Scroll
    float scrollX;
    float scrollY;
    float contentW;
    float contentH;
    bool scrollXEnabled;
    bool scrollYEnabled;
    float scrollbarWidth;
    float scrollbarTrackColor[4];
    float scrollbarThumbColor[4];
    float scrollbarBorderRadius;

    // True while this node has an active transition (set during flatten, no propagation)
    bool isTransitioning = false;
    // True when active transition changes layout-affecting properties
    bool hasLayoutTransition = false;

    // Accumulated opacity: product of this node's opacity and every ancestor's
    // (1.0 when the feature is off). Colors baked into the frame are already
    // pre-multiplied by this value (see flatten.cpp); text flattenExtra reads
    // it to fade glyph color.
    float opacity = 1.0f;

    // Compositor-written fields (updated each vsync tick):
    float animOffsetX = 0;
    float animOffsetY = 0;
    float animOpacity = 1.0f;

#ifdef MORPH_FEATURE_TRANSFORM
    // Resolved transform (identity when transformSet == false)
    bool transformSet = false;
    float matrix[16] = {1,0,0,0, 0,1,0,0, 0,0,1,0, 0,0,0,1};
    // transform-origin as fractions of this node's box (CSS default center).
    float originX = 0.5f, originY = 0.5f;
    // Screen-space AABB of the node's box under its full accumulated
    // transform (own + ancestor matrices + scroll offsets).
    float cullX = 0, cullY = 0, cullW = 0, cullH = 0;
#endif

    // Display list (pre-recorded paint commands)
    int dlOffset;
    int dlCount;

    // ── Input edit overlay (set by InputNode::flattenExtra) ──
    // Selection highlight + caret are drawn by renderNode between the node's
    // display-list ops and its text ops, clipped to the content box so text
    // never paints outside the field (browser behavior).
    bool clipText = false;          // clip this node's text to its content box
    float textClipPadX = 0.0f;      // horizontal padding of the content box
    // NaN = hidden sentinel: selection/caret x can legitimately be negative
    // when the text is scrolled left, so a sign-based sentinel would collide.
    float selX0 = NAN, selX1 = NAN;       // selection highlight span (NaN = none)
    // Multi-line selection spans (textarea): one rect per visual line.
    struct FlatSelRect { float x0, x1, y, h; };
    std::vector<FlatSelRect> selRects;
    float caretX = NAN;                   // caret bar x (NaN = hidden)
    float caretY = 0.0f, caretH = 0.0f;
    float selColor[4] = {0.20f, 0.56f, 1.0f, 0.35f};
    float caretColor[4] = {0.0f, 0.0f, 0.0f, 1.0f};

    // Text rendering (separate from drawOps because DrawOp is POD)
    int textOpOffset = 0;
    int textOpCount = 0;

    // Children (indices into frame's nodes array)
    std::vector<int> children;
};

// Effective corner radii of a flat node in clockwise order from
// top-left: a set longhand wins, otherwise the shorthand applies.
inline void resolveNodeRadii(const FlatRenderNode& n, float out[4])
{
    out[0] = n.cornerRadii[0] >= 0.0f ? n.cornerRadii[0] : n.borderRadius;
    out[1] = n.cornerRadii[1] >= 0.0f ? n.cornerRadii[1] : n.borderRadius;
    out[2] = n.cornerRadii[2] >= 0.0f ? n.cornerRadii[2] : n.borderRadius;
    out[3] = n.cornerRadii[3] >= 0.0f ? n.cornerRadii[3] : n.borderRadius;
}

#ifdef MORPH_FEATURE_TEXT_SHADOW
struct FlatTextShadow {
    float offsetX = 0.0f;
    float offsetY = 0.0f;
    float blur = 0.0f;
    float color[4] = {0.0f, 0.0f, 0.0f, 1.0f};
    bool hasColor = false; // false = currentColor, resolved at paint time
};
#endif

struct FlatTextOp {
    int nodeId;
    std::string text;
    float x, y;
    float color[4];
    CSS::TextAlign align = CSS::TextAlign::Left;
    float fontSize;
    CSS::FontWeight fontWeight = CSS::FontWeight::Normal;
    float letterSpacing = 0.0f;
    uint8_t centerInk;  // 0=shared-line em baseline, 1=optical per-run
#ifdef MORPH_FEATURE_TEXT_SHADOW
    std::vector<FlatTextShadow> shadows;
#endif
};

// ── Event struct for animation completion feedback ──
struct AnimCompletionEvent {
    int nodeId;
    CompositorAnimProperty prop;
};

// ── Texture upload job (main thread → compositor) ──
struct UploadJob {
    std::string path;
    int width, height;
    unsigned char* pixels;   // compositor must free() after upload
};

// ── One committed frame ──
struct RenderFrame {
    std::vector<FlatRenderNode> nodes;
    std::vector<DrawOp> drawOps;
    std::vector<AnimationState> animations;
    std::vector<FlatTextOp> textOps;
    uint64_t frameId = 0;
    double timestamp;

    // Scene viewport in screen space (set by the commit path before flatten;
    // used for off-screen culling at flatten time).
    float viewW = 0.0f;
    float viewH = 0.0f;
    // Nodes whose draw/text payload was skipped this frame (off-screen cull).
    int culledCount = 0;
};

// ── Per-window double-buffered frame state ──
// One channel per MorphWindow (main thread writes, that window's
// compositor thread reads). This used to be process-global, which meant
// two live windows fought over one frame and both painted black.
struct FrameChannel {
    RenderFrame backFrames[2];
    std::atomic<int> backIndex{0};
    std::atomic<RenderFrame*> frontFrame{nullptr};
    std::atomic<bool> framePending{false};
    std::atomic<bool> frameInterpolated{false};

    // The atomics carry the handshake; the mutex + condvars only park the
    // compositor and the presenting thread. Without them the compositor had
    // to poll framePending every millisecond (a permanent ~1.5% CPU wakeup
    // even for a static window).
    std::mutex wakeMutex;
    std::condition_variable frameCv;        // main -> compositor: frame ready
    std::condition_variable interpolatedCv; // compositor -> main: frame eased

    // Publish a freshly committed frame and wake the compositor.
    // The flag store must happen under `wakeMutex`: the compositor
    // evaluates its wait predicate under the same lock, so setting
    // the flag lock-free lets a notify land between the predicate
    // check and the actual park — a lost wakeup that strands the
    // presenter in `waitForInterpolation()` forever (seen as a
    // frozen, unresponsive window after rapid hide/show toggles
    // flood the channel with commits).
    void notifyFramePending()
    {
        {
            std::lock_guard<std::mutex> lock(wakeMutex);
            framePending.store(true, std::memory_order_release);
            // Clear the previous frame's completion so a presenter
            // that skipped waiting (animation-free frame) cannot
            // consume a stale flag on the next frame.
            frameInterpolated.store(false, std::memory_order_release);
        }
        frameCv.notify_one();
    }

    // Block until the compositor finished easing the published frame, then
    // consume the flag. Called on the presenting (main) thread.
    // The timed wait is belt-and-suspenders: with correctly locked
    // notifies a wakeup cannot be lost, but a lost one (or a wedged
    // compositor thread) must degrade to a recheck, never a freeze.
    void waitForInterpolation()
    {
        std::unique_lock<std::mutex> lock(wakeMutex);
        while (!frameInterpolated.load(std::memory_order_acquire))
        {
            interpolatedCv.wait_for(lock, std::chrono::milliseconds(50));
        }
        frameInterpolated.store(false, std::memory_order_release);
    }
};

// ── SPSC event queues (lock-free) ──
#include "spsc_queue.h"

// GLFW events → main thread (declared here for access by window callbacks)
inline SPSCQueue<MorphEvent, 64> g_eventQueue;

// Compositor → main thread (animation completion feedback)
inline SPSCQueue<AnimCompletionEvent, 64> g_feedbackQueue;
