// CSS unit resolution test (headless, no window): every length unit
// resolves against its browser-grade base — px, % (containing block),
// em/ex/ch (element font, compounding), rem (root font lookup),
// vw/vh/vmin/vmax (viewport), physical units folded at parse.
#include "../node.h"

#include <cmath>
#include <cstdio>
#include <string>

#if !defined(MORPH_FEATURE_POSITION)
#error "units_layout_test requires the POSITION feature"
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
    return std::fabs(a - b) < 1e-2f;
}

// Concrete node with rendering stripped out; layout runs for real.
struct LayoutNode : MorphNode
{
    void draw(Renderer&) override
    {
    }
};

static LayoutNode* makeBox()
{
    return new LayoutNode();
}

static void attach(MorphNode* parent, MorphNode* child)
{
    child->parent = parent;
    parent->children.push_back(child);
}

static CssLength makeLen(float v, LengthUnit u)
{
    CssLength l;
    l.value = v;
    l.unit = u;
    return l;
}

// em compounds against the parent font; % font-size too.
static void testEmCompounding()
{
    LayoutNode holder;
    LayoutNode* parent = makeBox();
    parent->style.fontSize = pxLen(20.0f);
    LayoutNode* child = makeBox();
    child->style.fontSize = makeLen(150.0f, LengthUnit::Pct); // 30
    LayoutNode* grand = makeBox();
    grand->style.explicitWidth = makeLen(2.0f, LengthUnit::Em); // 2x30 = 60
    attach(&holder, parent);
    attach(parent, child);
    attach(child, grand);
    holder.layout(0.0f, 0.0f, 1000.0f, 600.0f, nullptr);
    CHECK(near(parent->m_computedFontSize, 20.0f), "px font-size sticks");
    CHECK(near(child->m_computedFontSize, 30.0f), "pct font-size vs parent");
    CHECK(near(grand->w, 60.0f), "em width compounds through pct font");
}

// rem ignores intermediate fonts and follows the root.
static void testRemRootLookup()
{
    LayoutNode holder;
    holder.style.fontSize = pxLen(20.0f); // root font = 20
    LayoutNode* mid = makeBox();
    mid->style.fontSize = pxLen(40.0f); // must not affect rem below
    LayoutNode* leaf = makeBox();
    leaf->style.explicitWidth = makeLen(2.0f, LengthUnit::Rem); // 40
    leaf->style.explicitHeight = makeLen(3.0f, LengthUnit::Rem); // 60
    attach(&holder, mid);
    attach(mid, leaf);
    holder.layout(0.0f, 0.0f, 1000.0f, 600.0f, nullptr);
    CHECK(near(holder.m_computedFontSize, 20.0f), "root px font resolves");
    CHECK(near(leaf->w, 40.0f), "rem width vs root font");
    CHECK(near(leaf->h, 60.0f), "rem height vs root font");
}

// rem on the root itself falls back to the 16px UA default.
static void testRemOnRoot()
{
    LayoutNode holder;
    holder.style.fontSize = makeLen(2.0f, LengthUnit::Rem); // 32
    holder.layout(0.0f, 0.0f, 1000.0f, 600.0f, nullptr);
    CHECK(near(holder.m_computedFontSize, 32.0f), "root rem vs UA default");
}

// Viewport units follow the window, not the containing block.
static void testViewportUnits()
{
    LayoutNode holder;
    LayoutNode* wrap = makeBox();
    wrap->style.explicitWidth = pxLen(100.0f); // narrow CB on purpose
    LayoutNode* a = makeBox();
    a->style.explicitWidth = makeLen(50.0f, LengthUnit::Vw); // 400 of 800
    LayoutNode* b = makeBox();
    b->style.explicitHeight = makeLen(25.0f, LengthUnit::Vh); // 150 of 600
    LayoutNode* c = makeBox();
    c->style.explicitWidth = makeLen(10.0f, LengthUnit::Vmin); // 60
    LayoutNode* d = makeBox();
    d->style.explicitWidth = makeLen(10.0f, LengthUnit::Vmax); // 80
    attach(&holder, wrap);
    attach(wrap, a);
    attach(wrap, b);
    attach(wrap, c);
    attach(wrap, d);
    holder.layout(0.0f, 0.0f, 800.0f, 600.0f, nullptr);
    CHECK(near(a->w, 400.0f), "vw vs window width, not CB");
    CHECK(near(b->h, 150.0f), "vh vs window height");
    CHECK(near(c->w, 60.0f), "vmin vs smaller viewport side");
    CHECK(near(d->w, 80.0f), "vmax vs larger viewport side");
}

// % margins/padding resolve against the containing-block width;
// ex/ch fall back to 0.5em headless (no renderer to measure with).
static void testBoxUnits()
{
    LayoutNode holder;
    LayoutNode* child = makeBox();
    child->style.margin[3] = makeLen(10.0f, LengthUnit::Pct); // 100 of 1000
    child->style.padding[1] = makeLen(2.0f, LengthUnit::Em); // 2x16 = 32
    child->style.explicitWidth = makeLen(4.0f, LengthUnit::Ch); // 4x8 = 32
    child->style.explicitHeight = makeLen(2.0f, LengthUnit::Ex); // 2x8 = 16
    attach(&holder, child);
    holder.layout(0.0f, 0.0f, 1000.0f, 600.0f, nullptr);
    CHECK(near(child->x, 100.0f), "pct margin vs CB width");
    CHECK(near(child->w, 32.0f + 32.0f), "ch width + em padding");
    CHECK(near(child->h, 16.0f), "ex height falls back to 0.5em");
}

// min/max clamps accept relative units too.
static void testMinMaxUnits()
{
    LayoutNode holder;
    LayoutNode* child = makeBox();
    child->style.explicitWidth = pxLen(10.0f);
    child->style.minWidth = makeLen(5.0f, LengthUnit::Em); // 80 clamps up
    attach(&holder, child);
    holder.layout(0.0f, 0.0f, 1000.0f, 600.0f, nullptr);
    CHECK(near(child->w, 80.0f), "em min-width clamps");
}

// min/max constrain the content box; a content-box element adds its
// padding/border allowance back into the border-box clamp.
static void testMinMaxWithPadding()
{
    LayoutNode holder;
    LayoutNode* minBox = makeBox();
    minBox->style.explicitWidth = pxLen(10.0f);
    minBox->style.explicitHeight = pxLen(10.0f);
    minBox->style.minWidth = pxLen(100.0f);
    minBox->style.minHeight = pxLen(100.0f);
    minBox->style.padding[0] = pxLen(20.0f);
    minBox->style.padding[1] = pxLen(20.0f);
    minBox->style.padding[2] = pxLen(20.0f);
    minBox->style.padding[3] = pxLen(20.0f);
    attach(&holder, minBox);

    LayoutNode* maxBox = makeBox();
    maxBox->style.explicitWidth = pxLen(300.0f);
    maxBox->style.explicitHeight = pxLen(300.0f);
    maxBox->style.maxWidth = pxLen(100.0f);
    maxBox->style.maxHeight = pxLen(100.0f);
    maxBox->style.padding[0] = pxLen(20.0f);
    maxBox->style.padding[1] = pxLen(20.0f);
    maxBox->style.padding[2] = pxLen(20.0f);
    maxBox->style.padding[3] = pxLen(20.0f);
    attach(&holder, maxBox);

    holder.layout(0.0f, 0.0f, 1000.0f, 600.0f, nullptr);
    CHECK(near(minBox->w, 140.0f), "content-box min-width includes padding");
    CHECK(near(minBox->h, 140.0f), "content-box min-height includes padding");
    CHECK(near(maxBox->w, 140.0f), "content-box max-width includes padding");
    CHECK(near(maxBox->h, 140.0f), "content-box max-height includes padding");
}

// The shared CSS length parser: physical folding, case, rejections.
static void testParseCssLength()
{
    CssLength l;
    CHECK(parseCssLength("1in", l) && l.unit == LengthUnit::Px && near(l.value, 96.0f), "in folds to 96px");
    CHECK(parseCssLength("2.54cm", l) && near(l.value, 96.0f), "cm folds to px");
    CHECK(parseCssLength("72pt", l) && near(l.value, 96.0f), "pt folds to px");
    CHECK(parseCssLength("10VW", l) && l.unit == LengthUnit::Vw && near(l.value, 10.0f), "units case-insensitive");
    CHECK(parseCssLength("1.5em", l) && l.unit == LengthUnit::Em, "em parses");
    CHECK(parseCssLength("50%", l) && l.unit == LengthUnit::Pct, "pct parses");
    CHECK(!parseCssLength("auto", l), "auto rejected");
    CHECK(!parseCssLength("system", l), "bare words rejected");
    CHECK(!parseCssLength("", l), "empty rejected");
}

// CSS clamps max first, then min: when min-width > max-width, min wins.
static void testMinWinsOverMax()
{
    LayoutNode holder;
    LayoutNode* child = makeBox();
    child->style.explicitWidth = pxLen(10.0f);
    child->style.explicitHeight = pxLen(10.0f);
    child->style.minWidth = pxLen(120.0f);
    child->style.maxWidth = pxLen(40.0f);
    child->style.minHeight = pxLen(120.0f);
    child->style.maxHeight = pxLen(40.0f);
    attach(&holder, child);

    holder.layout(0.0f, 0.0f, 1000.0f, 600.0f, nullptr);
    CHECK(near(child->w, 120.0f), "min-width wins over a smaller max-width");
    CHECK(near(child->h, 120.0f), "min-height wins over a smaller max-height");
}

// A zero max is a real clamp, not an absent one.
static void testZeroMaxClampsToZero()
{
    LayoutNode holder;
    LayoutNode* child = makeBox();
    child->style.explicitWidth = pxLen(50.0f);
    child->style.explicitHeight = pxLen(50.0f);
    child->style.maxWidth = pxLen(0.0f);
    child->style.maxHeight = pxLen(0.0f);
    attach(&holder, child);

    holder.layout(0.0f, 0.0f, 1000.0f, 600.0f, nullptr);
    CHECK(near(child->w, 0.0f), "max-width:0 clamps the width to zero");
    CHECK(near(child->h, 0.0f), "max-height:0 clamps the height to zero");
}

// The border box never shrinks below its padding + border, for explicit
// border-box sizes, zero max clamps, and auto widths in a narrow parent.
static void testBorderBoxFloorsAtPadding()
{
    LayoutNode holder;

    LayoutNode* explicitBox = makeBox();
    explicitBox->style.boxSizing = CSS::BoxSizing::BorderBox;
    explicitBox->style.explicitWidth = pxLen(20.0f);
    explicitBox->style.explicitHeight = pxLen(20.0f);
    explicitBox->style.padding[0] = pxLen(20.0f);
    explicitBox->style.padding[1] = pxLen(20.0f);
    explicitBox->style.padding[2] = pxLen(20.0f);
    explicitBox->style.padding[3] = pxLen(20.0f);
    attach(&holder, explicitBox);

    LayoutNode* maxBox = makeBox();
    maxBox->style.boxSizing = CSS::BoxSizing::BorderBox;
    maxBox->style.explicitWidth = pxLen(50.0f);
    maxBox->style.explicitHeight = pxLen(50.0f);
    maxBox->style.maxWidth = pxLen(0.0f);
    maxBox->style.maxHeight = pxLen(0.0f);
    maxBox->style.padding[0] = pxLen(20.0f);
    maxBox->style.padding[1] = pxLen(20.0f);
    maxBox->style.padding[2] = pxLen(20.0f);
    maxBox->style.padding[3] = pxLen(20.0f);
    attach(&holder, maxBox);

    LayoutNode* narrow = new LayoutNode();
    narrow->style.explicitWidth = pxLen(10.0f);
    LayoutNode* autoBox = makeBox();
    autoBox->style.boxSizing = CSS::BoxSizing::BorderBox;
    autoBox->style.padding[0] = pxLen(20.0f);
    autoBox->style.padding[1] = pxLen(20.0f);
    autoBox->style.padding[2] = pxLen(20.0f);
    autoBox->style.padding[3] = pxLen(20.0f);
    attach(narrow, autoBox);
    attach(&holder, narrow);

    holder.layout(0.0f, 0.0f, 1000.0f, 600.0f, nullptr);
    CHECK(near(explicitBox->w, 40.0f), "border-box width floors at padding");
    CHECK(near(explicitBox->h, 40.0f), "border-box height floors at padding");
    CHECK(near(maxBox->w, 40.0f), "zero max-width floors at padding");
    CHECK(near(maxBox->h, 40.0f), "zero max-height floors at padding");
    CHECK(near(autoBox->w, 40.0f), "narrow auto width floors at padding");
}

int main()
{
    testEmCompounding();
    testRemRootLookup();
    testRemOnRoot();
    testViewportUnits();
    testBoxUnits();
    testMinMaxUnits();
    testMinMaxWithPadding();
    testMinWinsOverMax();
    testZeroMaxClampsToZero();
    testBorderBoxFloorsAtPadding();
    testParseCssLength();
    std::printf("[units-layout-test] %d checks, %d failures\n", checks, failures);
    return failures == 0 ? 0 : 1;
}
