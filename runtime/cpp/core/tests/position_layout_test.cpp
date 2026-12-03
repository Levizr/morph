// Position layout test (headless, no window): real MorphNode::layout,
// flatten and keyframe sampling for static/over-constrained/auto-margin
// absolute placement, % insets and widths, viewport sticky clamps and
// fixed-subtree scroll exemption.
#include "../node.h"

#include <algorithm>
#include <cmath>
#include <cstdio>

#if !defined(MORPH_FEATURE_POSITION)
#error "position_layout_test requires the POSITION feature"
#endif

static int failures = 0;
static int checks = 0;

static void check(bool cond, const char* name, int line)
{
    checks++;
    if (!cond)
    {
        failures++;
        std::printf("FAIL %s (line %d)\n", name, line);
    }
}

#define CHECK(cond, name) check((cond), (name), __LINE__)

static bool near(float a, float b)
{
    return std::fabs(a - b) < 1e-3f;
}

// Concrete node with rendering stripped out; layout/flatten run for real.
struct LayoutNode : MorphNode
{
    void draw(Renderer&) override
    {
    }
};

// Whitespace text node (JSX newlines between blocks): must not block
// parent–child margin collapse (it generates no boxes).
struct WsNode : LayoutNode
{
    WsNode() { type = NodeType::Text; }
    bool isWhitespaceOnly() const override { return true; }
};

static LayoutNode* makeBox(float w, float h)
{
    LayoutNode* n = new LayoutNode();
    if (w >= 0.0f)
    {
        n->style.explicitWidth.value = w;
    }
    if (h >= 0.0f)
    {
        n->style.explicitHeight.value = h;
    }
    return n;
}

static void attach(MorphNode* parent, MorphNode* child)
{
    child->parent = parent;
    parent->children.push_back(child);
}

// Whitespace text runs (JSX newlines) generate no boxes: a trailing one
// inside a boundary-less parent must not block the last child's bottom
// margin collapsing through, and a leading one must not block the top.
static void testWhitespaceCollapse()
{
#ifdef MORPH_FEATURE_MARGIN_COLLAPSE
    LayoutNode holder;
    LayoutNode* parent = makeBox(-1.0f, -1.0f);
    LayoutNode* first = makeBox(-1.0f, 30.0f);
    first->style.margin[0].value = 20.0f;
    first->style.margin[2].value = 20.0f;
    LayoutNode* last = makeBox(-1.0f, 30.0f);
    last->style.margin[0].value = 30.0f;
    last->style.margin[2].value = 10.0f;
    LayoutNode* after = makeBox(-1.0f, 40.0f);
    after->style.margin[0].value = 8.0f;
    attach(&holder, parent);
    attach(parent, new WsNode());
    attach(parent, first);
    attach(parent, new WsNode());
    attach(parent, last);
    attach(parent, new WsNode());
    attach(&holder, new WsNode());
    attach(&holder, after);
    holder.layout(0.0f, 0.0f, 800.0f, 0.0f, nullptr);
    // First child's 20 collapses through the top (parent starts at 0,
    // child sits at 0 with the margin passed up).
    CHECK(near(first->y, 0.0f), "leading ws keeps top through-collapse");
    // Sibling margins collapse across the whitespace run (no line box).
    CHECK(near(last->y, 60.0f), "ws run keeps sibling collapse");
    // Last child's 10 collapses through the bottom and with `after`'s 8.
    CHECK(near(after->y, parent->y + parent->h + 10.0f), "trailing ws keeps bottom through-collapse");
#else
    (void)near;
#endif
}

// Absolute anchored offsets place against the containing block.
static void testAbsAnchored()
{
    LayoutNode root;
    root.layout(0.0f, 0.0f, 1000.0f, 0.0f, nullptr);
    (void)root;
    LayoutNode* cb = makeBox(-1.0f, 72.0f);
    cb->style.position = CSS::Position::Relative;
    LayoutNode* abs = makeBox(200.0f, 40.0f);
    abs->style.position = CSS::Position::Absolute;
    abs->style.left.value = 24.0f;
    abs->style.top.value = 8.0f;
    LayoutNode holder;
    attach(&holder, cb);
    attach(cb, abs);
    holder.layout(0.0f, 0.0f, 1000.0f, 0.0f, nullptr);
    CHECK(near(abs->x, cb->x + 24.0f), "abs left anchors to CB");
    CHECK(near(abs->y, cb->y + 8.0f), "abs top anchors to CB");
    CHECK(near(abs->w, 200.0f), "abs keeps explicit width");
}

// All-auto absolute holds its static (flow-slot) position.
static void testAbsStatic()
{
    LayoutNode holder;
    LayoutNode* cb = makeBox(-1.0f, 72.0f);
    cb->style.position = CSS::Position::Relative;
    LayoutNode* spacer = makeBox(-1.0f, 20.0f);
    LayoutNode* abs = makeBox(200.0f, 40.0f);
    abs->style.position = CSS::Position::Absolute;
    attach(&holder, cb);
    attach(cb, spacer);
    attach(cb, abs);
    holder.layout(0.0f, 0.0f, 1000.0f, 0.0f, nullptr);
    CHECK(near(abs->x, cb->x), "all-auto abs keeps CB left");
    CHECK(near(abs->y, spacer->y + spacer->h + spacer->m_computedMargin[2]), "all-auto abs keeps flow slot");
}

// Over-constrained keeps width and ignores the far offset (LTR).
static void testAbsOverConstrained()
{
    LayoutNode holder;
    LayoutNode* cb = makeBox(-1.0f, 72.0f);
    cb->style.position = CSS::Position::Relative;
    LayoutNode* abs = makeBox(100.0f, 40.0f);
    abs->style.position = CSS::Position::Absolute;
    abs->style.left.value = 10.0f;
    abs->style.right.value = 10.0f;
    abs->style.top.value = 10.0f;
    attach(&holder, cb);
    attach(cb, abs);
    holder.layout(0.0f, 0.0f, 1000.0f, 0.0f, nullptr);
    CHECK(near(abs->w, 100.0f), "over-constrained keeps width");
    CHECK(near(abs->x, cb->x + 10.0f), "over-constrained keeps near offset");
}

// left:0 + right:0 + auto margins centers; overflow left-sticks.
static void testAbsAutoMargins()
{
    LayoutNode holder;
    LayoutNode* cb = makeBox(-1.0f, 72.0f);
    cb->style.position = CSS::Position::Relative;
    LayoutNode* abs = makeBox(100.0f, 40.0f);
    abs->style.position = CSS::Position::Absolute;
    abs->style.left.value = 0.0f;
    abs->style.right.value = 0.0f;
    abs->style.marginAuto[3] = true;
    abs->style.marginAuto[1] = true;
    attach(&holder, cb);
    attach(cb, abs);
    holder.layout(0.0f, 0.0f, 1000.0f, 0.0f, nullptr);
    CHECK(near(abs->x, cb->x + (cb->w - 100.0f) * 0.5f), "auto margins center");

    LayoutNode holder2;
    LayoutNode* cb2 = makeBox(-1.0f, 72.0f);
    cb2->style.position = CSS::Position::Relative;
    LayoutNode* wide = makeBox(1200.0f, 40.0f);
    wide->style.position = CSS::Position::Absolute;
    wide->style.left.value = 0.0f;
    wide->style.right.value = 0.0f;
    wide->style.marginAuto[3] = true;
    wide->style.marginAuto[1] = true;
    attach(&holder2, cb2);
    attach(cb2, wide);
    holder2.layout(0.0f, 0.0f, 1000.0f, 0.0f, nullptr);
    CHECK(near(wide->x, cb2->x), "overflowing auto margins left-stick");
}

// Percentages resolve against the containing block.
static void testPercentInsets()
{
    LayoutNode holder;
    LayoutNode* cb = makeBox(-1.0f, 120.0f);
    cb->style.position = CSS::Position::Relative;
    LayoutNode* abs = makeBox(100.0f, 40.0f);
    abs->style.position = CSS::Position::Absolute;
    abs->style.left.value = 50.0f;
    abs->style.left.unit = LengthUnit::Pct;
    abs->style.top.value = 50.0f;
    abs->style.top.unit = LengthUnit::Pct;
    LayoutNode* half = makeBox(-1.0f, 40.0f);
    half->style.position = CSS::Position::Absolute;
    half->style.explicitWidth.value = 50.0f;
    half->style.explicitWidth.unit = LengthUnit::Pct;
    attach(&holder, cb);
    attach(cb, abs);
    attach(cb, half);
    holder.layout(0.0f, 0.0f, 1000.0f, 0.0f, nullptr);
    CHECK(near(abs->x, cb->x + cb->w * 0.5f), "left % resolves against CB width");
    CHECK(near(abs->y, cb->y + cb->h * 0.5f), "top % resolves against CB height");
    CHECK(near(half->w, cb->w * 0.5f), "width % resolves against CB width");
}

// Relative % offsets shift against the parent box.
static void testRelativePercent()
{
    LayoutNode holder;
    LayoutNode* rel = makeBox(-1.0f, 40.0f);
    rel->style.position = CSS::Position::Relative;
    rel->style.left.value = 10.0f;
    rel->style.left.unit = LengthUnit::Pct;
    attach(&holder, rel);
    holder.layout(0.0f, 0.0f, 1000.0f, 0.0f, nullptr);
    CHECK(near(rel->x, holder.x + 100.0f), "relative left % shifts by CB width share");
}

// Viewport sticky without a scroll ancestor clamps to the window box.
static void testStickyViewport()
{
    LayoutNode holder;
    LayoutNode* sticky = makeBox(-1.0f, 40.0f);
    sticky->style.position = CSS::Position::Sticky;
    sticky->style.top.value = 0.0f;
    attach(&holder, sticky);
    holder.layout(0.0f, 0.0f, 800.0f, 600.0f, nullptr);
    CHECK(near(sticky->y, holder.y), "viewport sticky rests at flow slot");
}

// Sticky inside a scroller clamps against scrolled content.
static void testStickyScroller()
{
    LayoutNode holder;
    LayoutNode* scroller = makeBox(-1.0f, 100.0f);
    scroller->style.overflowY = CSS::Overflow::Scroll;
    LayoutNode* sticky = makeBox(-1.0f, 40.0f);
    sticky->style.position = CSS::Position::Sticky;
    sticky->style.top.value = 0.0f;
    LayoutNode* tall = makeBox(-1.0f, 300.0f);
    attach(&holder, scroller);
    attach(scroller, sticky);
    attach(scroller, tall);
    holder.layout(0.0f, 0.0f, 800.0f, 600.0f, nullptr);
    CHECK(scroller->scrollYEnabled, "tall content enables scroll");
    CHECK(near(sticky->y, scroller->y), "sticky rests at flow slot");
    scroller->scrollY = 50.0f;
    scroller->updateStickySubtree();
    CHECK(near(sticky->y, scroller->y + 50.0f), "sticky clamps to scrolled viewport top");
}

// Fixed subtrees are flagged, flatten viewport-locked under scroll, and
// survive culling that drops equivalent scrolling content.
static void testFixedExemption()
{
    LayoutNode holder;
    LayoutNode* scroller = makeBox(-1.0f, 100.0f);
    scroller->style.overflowY = CSS::Overflow::Scroll;
    LayoutNode* tall = makeBox(-1.0f, 300.0f);
    LayoutNode* fixed = makeBox(100.0f, 40.0f);
    fixed->style.position = CSS::Position::Fixed;
    fixed->style.top.value = 10.0f;
    fixed->style.left.value = 10.0f;
    fixed->style.overflowY = CSS::Overflow::Hidden;
    attach(&holder, scroller);
    attach(scroller, tall);
    attach(scroller, fixed);
    holder.layout(0.0f, 0.0f, 800.0f, 600.0f, nullptr);
    CHECK(scroller->m_subtreeHasFixed, "fixed child flags ancestors");
    CHECK(!tall->m_subtreeHasFixed, "plain child unflagged");
    scroller->scrollY = 1000.0f;
    RenderFrame frame;
    frame.viewW = 800.0f;
    frame.viewH = 600.0f;
    holder.flatten(frame, -1, 0.0f);
    const FlatRenderNode* fixedFn = nullptr;
    for (auto& fn : frame.nodes) {
        if (near(fn.w, 100.0f) && near(fn.h, 40.0f))
            fixedFn = &fn;
    }
    CHECK(fixedFn != nullptr, "scrolled-away fixed node is not culled");
    if (fixedFn) {
        CHECK(near(fixedFn->y, fixed->y), "fixed frame keeps layout position");
        CHECK(fixedFn->hasFixedSubtree, "fixed frame flagged");
    }
    CHECK(!frame.nodes.empty() && frame.nodes[0].hasFixedSubtree, "flag propagates to ancestors");
}

// Bottom-only boxes with auto height count back from the far edge using
// the final (content-grown) height, keeping content glued (CSS 2.1 §10.6.7).
static void testAbsBottomAutoHeight()
{
    LayoutNode holder;
    LayoutNode* cb = makeBox(-1.0f, 200.0f);
    cb->style.position = CSS::Position::Relative;
    LayoutNode* abs = makeBox(100.0f, -1.0f);
    abs->style.position = CSS::Position::Absolute;
    abs->style.bottom.value = 24.0f;
    LayoutNode* inner = makeBox(-1.0f, 40.0f);
    attach(&holder, cb);
    attach(cb, abs);
    attach(abs, inner);
    holder.layout(0.0f, 0.0f, 1000.0f, 600.0f, nullptr);
    CHECK(near(abs->h, 40.0f), "bottom-anchored auto height grows from content");
    CHECK(near(abs->y, cb->y + cb->h - 24.0f - abs->h), "bottom-only counts back with final height");
    CHECK(near(inner->y, abs->y), "bottom fix keeps content glued");
}

// Same rule for viewport-anchored fixed boxes (the fixed-badge case).
static void testFixedBottomAutoHeight()
{
    LayoutNode holder;
    LayoutNode* fixed = makeBox(100.0f, -1.0f);
    fixed->style.position = CSS::Position::Fixed;
    fixed->style.right.value = 24.0f;
    fixed->style.bottom.value = 24.0f;
    LayoutNode* inner = makeBox(-1.0f, 40.0f);
    attach(&holder, fixed);
    attach(fixed, inner);
    holder.layout(0.0f, 0.0f, 800.0f, 600.0f, nullptr);
    CHECK(near(fixed->h, 40.0f), "fixed auto height grows from content");
    CHECK(near(fixed->y, 600.0f - 24.0f - fixed->h), "fixed bottom counts back with final height");
    CHECK(near(fixed->x, 800.0f - 24.0f - fixed->w), "fixed right counts back from viewport");
    CHECK(near(inner->y, fixed->y), "fixed bottom fix keeps content glued");
}

// Bottom-only with an explicit height still moves when a min-height clamp
// grows the box afterwards.
#ifdef MORPH_FEATURE_MIN_MAX
static void testAbsBottomMinHeight()
{
    LayoutNode holder;
    LayoutNode* cb = makeBox(-1.0f, 200.0f);
    cb->style.position = CSS::Position::Relative;
    LayoutNode* abs = makeBox(100.0f, 10.0f);
    abs->style.position = CSS::Position::Absolute;
    abs->style.bottom.value = 24.0f;
    abs->style.minHeight.value = 60.0f;
    attach(&holder, cb);
    attach(cb, abs);
    holder.layout(0.0f, 0.0f, 1000.0f, 600.0f, nullptr);
    CHECK(near(abs->h, 60.0f), "min-height clamp grows bottom-anchored box");
    CHECK(near(abs->y, cb->y + cb->h - 24.0f - 60.0f), "bottom-only follows min-height growth");
}
#endif

// Lengths interpolate per unit; unset or mixed px/% snaps to target.
static void testLengthLerp()
{
    MorphStyle a;
    MorphStyle b;
    b.left.value = 100.0f;
    b.explicitWidth.value = 50.0f;
    b.explicitWidth.unit = LengthUnit::Pct;
    MorphStyle out;
    MorphNode::interpolateStyles(out, a, b, 0.5f);
    CHECK(out.left.isSet() && !out.left.isPercent(), "unset left snaps to target");
    CHECK(near(out.left.value, 100.0f), "snapped left takes target value");
    CHECK(out.explicitWidth.isSet() && out.explicitWidth.isPercent(), "unset width snaps to target");
    CHECK(near(out.explicitWidth.value, 50.0f), "snapped width keeps target value");
    MorphStyle c;
    c.left.value = 0.0f;
    MorphStyle d;
    d.left.value = 100.0f;
    MorphNode::interpolateStyles(out, c, d, 0.5f);
    CHECK(!out.left.isPercent() && near(out.left.value, 50.0f), "px insets lerp");
}

// Negative margins collapse as max(positive) + min(negative), not max().
static void testNegativeMarginCollapse()
{
#ifdef MORPH_FEATURE_MARGIN_COLLAPSE
    LayoutNode holder;
    LayoutNode* a = makeBox(-1.0f, 10.0f);
    LayoutNode* b = makeBox(-1.0f, 10.0f);
    a->style.margin[2].value = -10.0f;
    b->style.margin[0].value = 20.0f;
    attach(&holder, a);
    attach(&holder, b);
    holder.layout(0.0f, 0.0f, 800.0f, 0.0f, nullptr);
    CHECK(near(a->y + a->h + 10.0f, b->y), "opposite sibling margins collapse to 10");

    LayoutNode holder2;
    LayoutNode* c = makeBox(-1.0f, 10.0f);
    LayoutNode* d = makeBox(-1.0f, 10.0f);
    c->style.margin[2].value = -10.0f;
    d->style.margin[0].value = -5.0f;
    attach(&holder2, c);
    attach(&holder2, d);
    holder2.layout(0.0f, 0.0f, 800.0f, 0.0f, nullptr);
    CHECK(near(d->y, 0.0f), "negative sibling margins use the most negative");
#else
    (void)makeBox;
#endif
}

// A formatting-context root keeps its child's margin inside instead of
// passing it through to the parent.
static void testBfcContainsChildMargin()
{
#ifdef MORPH_FEATURE_MARGIN_COLLAPSE
    LayoutNode holder;
    LayoutNode* parent = makeBox(-1.0f, -1.0f);
    parent->style.overflowY = CSS::Overflow::Hidden;
    LayoutNode* child = makeBox(-1.0f, 10.0f);
    child->style.margin[0].value = 20.0f;
    attach(&holder, parent);
    attach(parent, child);
    holder.layout(0.0f, 0.0f, 800.0f, 0.0f, nullptr);
    CHECK(near(parent->y, 0.0f), "BFC parent starts at its container top");
    CHECK(near(child->y, 20.0f), "BFC keeps the child margin inside");
    CHECK(near(parent->h, 30.0f), "BFC height includes the child margin");

    // overflow:clip clips paint but does not establish a formatting
    // context, so the child margin still collapses through the parent.
    LayoutNode holder2;
    LayoutNode* clipParent = makeBox(-1.0f, -1.0f);
    clipParent->style.overflowY = CSS::Overflow::Clip;
    LayoutNode* clipChild = makeBox(-1.0f, 10.0f);
    clipChild->style.margin[0].value = 20.0f;
    attach(&holder2, clipParent);
    attach(clipParent, clipChild);
    holder2.layout(0.0f, 0.0f, 800.0f, 0.0f, nullptr);
    CHECK(near(clipParent->h, 10.0f), "clip parent height excludes the collapsed margin");
    CHECK(near(holder2.m_computedMargin[0], 20.0f), "clip parent passes the collapsed margin up");
    CHECK(near(clipChild->y, 0.0f), "clip child sits at the parent's collapsed top");
#else
    (void)makeBox;
#endif
}

// An inline element's vertical padding paints outside the line box, so the
// line height and the element's own padded border box diverge.
static void testInlineVerticalPadding()
{
#ifdef MORPH_FEATURE_INLINE
    LayoutNode holder;
    LayoutNode* line = makeBox(-1.0f, -1.0f);
    LayoutNode* span = makeBox(20.0f, 10.0f);
    span->style.display = CSS::Display::Inline;
    span->style.padding[0].value = 20.0f;
    span->style.padding[2].value = 20.0f;
    attach(&holder, line);
    attach(line, span);
    holder.layout(0.0f, 0.0f, 800.0f, 0.0f, nullptr);
    CHECK(near(line->h, 10.0f), "inline padding does not grow the line box");
    CHECK(near(span->h, 50.0f), "inline box keeps its padded height");
    CHECK(near(span->y, -20.0f), "inline padding paints above the line");
#else
    (void)makeBox;
#endif
}

// Absolutely positioned children are out of flow: they must not contribute
// to a parent's intrinsic width. A conditional wrapper whose only child is a
// viewport-anchored menu otherwise measures the menu's fixed width and steals
// space from its in-flow flex siblings.
static void testAbsChildDoesNotSizeParent()
{
#ifdef MORPH_FEATURE_FLEX
    LayoutNode holder;
    LayoutNode* row = makeBox(-1.0f, -1.0f);
    row->style.display = CSS::Display::Flex;
    row->style.flexDirection = CSS::FlexDirection::Row;
    LayoutNode* a = makeBox(40.0f, 20.0f);
    LayoutNode* b = makeBox(60.0f, 20.0f);
    LayoutNode* abs = makeBox(220.0f, 120.0f);
    abs->style.position = CSS::Position::Absolute;
    LayoutNode* fixed = makeBox(90.0f, 40.0f);
    fixed->style.position = CSS::Position::Fixed;
    attach(&holder, row);
    attach(row, a);
    attach(row, b);
    attach(row, abs);
    attach(row, fixed);
    CHECK(near(row->contentWidth(nullptr), 100.0f), "out-of-flow children excluded from content width");
    holder.layout(0.0f, 0.0f, 800.0f, 0.0f, nullptr);
    CHECK(near(a->x, 0.0f) && near(b->x, 40.0f), "in-flow siblings keep their positions");
#else
    (void)makeBox;
    (void)near;
#endif
}

// A conditional child flips display:none → visible at runtime. That must
// invalidate the parent's cached paint order, or the parent keeps painting
// the snapshot taken while the child was hidden and the new subtree never
// appears (the streaming reply bubble hit exactly this).
static void testRevealedChildReentersPaintOrder()
{
#ifdef MORPH_FEATURE_ZINDEX
    LayoutNode parent;
    parent.style.display = CSS::Display::Flex;
    LayoutNode* hidden = makeBox(30.0f, 10.0f);
    hidden->style.display = CSS::Display::None;
    LayoutNode* visible = makeBox(30.0f, 10.0f);
    attach(&parent, hidden);
    attach(&parent, visible);

    const auto& before = parent.paintOrder();
    CHECK(before.size() == 1 && before[0] == visible, "hidden child absent from paint order");

    hidden->style.display = CSS::Display::Flex;
    hidden->markDirty(LayoutDirty);
    const auto& after = parent.paintOrder();
    CHECK(after.size() == 2, "revealed child re-enters paint order");
    CHECK(std::find(after.begin(), after.end(), hidden) != after.end(), "revealed child painted");
#else
    (void)makeBox;
#endif
}

int main()
{
    testWhitespaceCollapse();
    testAbsAnchored();
    testAbsStatic();
    testAbsOverConstrained();
    testAbsAutoMargins();
    testPercentInsets();
    testRelativePercent();
    testStickyViewport();
    testStickyScroller();
    testFixedExemption();
    testAbsBottomAutoHeight();
    testFixedBottomAutoHeight();
#ifdef MORPH_FEATURE_MIN_MAX
    testAbsBottomMinHeight();
#endif
    testNegativeMarginCollapse();
    testBfcContainsChildMargin();
    testInlineVerticalPadding();
    testAbsChildDoesNotSizeParent();
    testRevealedChildReentersPaintOrder();
    testLengthLerp();
    std::printf("[position-layout-test] %d checks, %d failures\n", checks, failures);
    return failures == 0 ? 0 : 1;
}
