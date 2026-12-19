// morphRef handle test (headless, no window): generational slot safety,
// scroll metrics, clamping, and ancestor-walking scrollIntoView.
#include "../node.h"
#include "../node_handle.h"
#if defined(MORPH_FEATURE_INPUT) && defined(MORPH_FEATURE_TEXTAREA)
#include "../../ui/input.h"
#endif

#include <cmath>
#include <cstdio>

#if !defined(MORPH_FEATURE_REF)
#error "ref_handle_test requires the REF feature"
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

struct LayoutNode : MorphNode
{
    void draw(Renderer&) override
    {
    }
};

static LayoutNode* makeBox(float w, float h)
{
    LayoutNode* n = new LayoutNode();
    if (w >= 0.0f) n->style.explicitWidth.value = w;
    if (h >= 0.0f) n->style.explicitHeight.value = h;
    return n;
}

static void attach(MorphNode* parent, MorphNode* child)
{
    child->parent = parent;
    parent->children.push_back(child);
}

static void detach(MorphNode* parent, MorphNode* child)
{
    auto& kids = parent->children;
    kids.erase(std::remove(kids.begin(), kids.end(), child), kids.end());
    child->parent = nullptr;
}

static void testMetricsAndClamp()
{
    LayoutNode holder;
    LayoutNode* box = makeBox(200.0f, 100.0f);
    box->style.overflowY = CSS::Overflow::Auto;
    LayoutNode* tall = makeBox(-1.0f, 300.0f);
    attach(&holder, box);
    attach(box, tall);
    holder.layout(0.0f, 0.0f, 800.0f, 600.0f, nullptr);

    morph::NodeHandle handle;
    handle.attach(box);
    CHECK(handle.valid(), "attached handle resolves");
    CHECK(near(handle.clientWidth(), 200.0f), "clientWidth reads the box");
    CHECK(near(handle.clientHeight(), 100.0f), "clientHeight reads the box");
    CHECK(near(handle.scrollHeight(), 300.0f), "scrollHeight reads content");
    CHECK(near(handle.scrollTop(), 0.0f), "fresh handle starts at zero");

    handle.scrollTo(0.0f, 999.0f);
    CHECK(near(handle.scrollTop(), 200.0f), "scrollTo clamps to max");
    handle.scrollBy(0.0f, -999.0f);
    CHECK(near(handle.scrollTop(), 0.0f), "scrollBy clamps at zero");
}

static void testScrollIntoViewWalksAncestors()
{
    LayoutNode holder;
    LayoutNode* outer = makeBox(200.0f, 100.0f);
    outer->style.overflowY = CSS::Overflow::Auto;
    LayoutNode* inner = makeBox(180.0f, 80.0f);
    inner->style.overflowY = CSS::Overflow::Auto;
    LayoutNode* target = makeBox(40.0f, 20.0f);
    attach(&holder, outer);
    attach(outer, inner);
    attach(inner, target);
    // inner at y=150 inside outer; target at y=100 inside inner.
    inner->style.margin[0].value = 150.0f;
    target->style.margin[0].value = 100.0f;
    LayoutNode* tail = makeBox(10.0f, 300.0f);
    attach(outer, tail);
    holder.layout(0.0f, 0.0f, 800.0f, 600.0f, nullptr);

    morph::NodeHandle handle;
    handle.attach(target);
    handle.scrollIntoView(JsObject{{"block", "end"}});
    CHECK(inner->scrollY > 0.0f, "scrollIntoView scrolls the inner ancestor");
    CHECK(outer->scrollY > 0.0f, "scrollIntoView scrolls the outer ancestor too");

    handle.scrollIntoView();
    CHECK(inner->scrollY >= 0.0f && outer->scrollY >= 0.0f,
          "nearest default keeps offsets clamped");
}

static void testProgrammaticScrollBehavior()
{
    LayoutNode holder;
    LayoutNode* box = makeBox(200.0f, 100.0f);
    box->style.overflowY = CSS::Overflow::Auto;
    LayoutNode* tall = makeBox(-1.0f, 600.0f);
    attach(&holder, box);
    attach(box, tall);
    holder.layout(0.0f, 0.0f, 800.0f, 600.0f, nullptr);

    morph::NodeHandle handle;
    handle.attach(box);

    // Default `auto` with CSS `scroll-behavior: auto` jumps immediately.
    handle.scrollTo(0.0f, 100.0f);
    CHECK(near(handle.scrollTop(), 100.0f), "default auto scrollTo jumps");

    // CSS `scroll-behavior: smooth` makes programmatic scrollTo glide.
    box->style.scrollBehaviorSmooth = true;
    handle.scrollTo(0.0f, 200.0f);
    CHECK(near(handle.scrollTop(), 100.0f), "css smooth does not jump");
    CHECK(near(box->scrollTargetY, 200.0f), "css smooth arms the target");
    holder.update(1.0f / 60.0f);
    CHECK(box->scrollY > 100.0f && box->scrollY < 200.0f,
          "first frame glides toward the target");
    for (int i = 0; i < 600; i++) holder.update(1.0f / 60.0f);
    CHECK(near(handle.scrollTop(), 200.0f), "css smooth snaps to the target");

    // Explicit `behavior: "instant"` overrides CSS smooth.
    handle.scrollTo(0.0f, 140.0f, JsObject{{"behavior", "instant"}});
    CHECK(near(handle.scrollTop(), 140.0f), "instant option overrides css smooth");

    // Options-object overload with explicit smooth overrides CSS auto.
    box->style.scrollBehaviorSmooth = false;
    handle.scrollTo(JsObject{{"top", 300.0}, {"behavior", "smooth"}});
    CHECK(near(handle.scrollTop(), 140.0f), "smooth option overrides css auto");
    CHECK(near(box->scrollTargetY, 300.0f), "options object sets the target");
    for (int i = 0; i < 600; i++) holder.update(1.0f / 60.0f);
    CHECK(near(handle.scrollTop(), 300.0f), "smooth option lands on the target");

    // scrollBy accepts the same trailing options object.
    handle.scrollBy(0.0f, -25.0f, JsObject{{"behavior", "instant"}});
    CHECK(near(handle.scrollTop(), 275.0f), "scrollBy instant option jumps");
    handle.scrollBy(JsObject{{"top", -25.0}, {"behavior", "smooth"}});
    CHECK(near(handle.scrollTop(), 275.0f), "scrollBy options smooth does not jump");
    for (int i = 0; i < 600; i++) holder.update(1.0f / 60.0f);
    CHECK(near(handle.scrollTop(), 250.0f), "scrollBy smooth option lands");
}

static void testScrollIntoViewBehavior()
{
    LayoutNode holder;
    LayoutNode* outer = makeBox(200.0f, 100.0f);
    outer->style.overflowY = CSS::Overflow::Auto;
    outer->style.scrollBehaviorSmooth = true;
    LayoutNode* target = makeBox(40.0f, 20.0f);
    target->style.margin[0].value = 400.0f;
    attach(&holder, outer);
    attach(outer, target);
    holder.layout(0.0f, 0.0f, 800.0f, 600.0f, nullptr);

    morph::NodeHandle handle;
    handle.attach(target);
    handle.scrollIntoView(JsObject{{"block", "end"}, {"behavior", "auto"}});
    CHECK(near(outer->scrollY, 0.0f), "auto inherits css smooth and does not jump");
    CHECK(outer->scrollTargetY > 0.0f, "auto arms the smooth target");

    handle.scrollIntoView(JsObject{{"block", "end"}, {"behavior", "instant"}});
    CHECK(outer->scrollY > 0.0f, "instant overrides css smooth for scrollIntoView");

    // Nested smooth ancestors compute the same settled offsets as an
    // instant walk: each outer target accounts for the inner glide's
    // target, not just the offsets still on screen at call time.
    LayoutNode holder2;
    LayoutNode* outer2 = makeBox(200.0f, 100.0f);
    outer2->style.overflowY = CSS::Overflow::Auto;
    LayoutNode* inner2 = makeBox(180.0f, 80.0f);
    inner2->style.overflowY = CSS::Overflow::Auto;
    LayoutNode* target2 = makeBox(40.0f, 20.0f);
    inner2->style.margin[0].value = 150.0f;
    target2->style.margin[0].value = 100.0f;
    attach(&holder2, outer2);
    attach(outer2, inner2);
    attach(inner2, target2);
    attach(outer2, makeBox(10.0f, 300.0f));
    holder2.layout(0.0f, 0.0f, 800.0f, 600.0f, nullptr);

    morph::NodeHandle targetHandle;
    targetHandle.attach(target2);
    targetHandle.scrollIntoView(JsObject{{"block", "end"}, {"behavior", "smooth"}});
    float smoothInner = inner2->scrollTargetY;
    float smoothOuter = outer2->scrollTargetY;
    CHECK(smoothInner > 0.0f, "nested smooth arms the inner target");
    CHECK(smoothOuter > 0.0f, "nested smooth arms the outer target");
    CHECK(near(inner2->scrollY, 0.0f) && near(outer2->scrollY, 0.0f),
          "nested smooth leaves rendered offsets in place");
    targetHandle.scrollIntoView(JsObject{{"block", "end"}, {"behavior", "instant"}});
    CHECK(near(inner2->scrollY, smoothInner), "nested smooth inner target matches instant");
    CHECK(near(outer2->scrollY, smoothOuter), "nested smooth outer target matches instant");
}

#if defined(MORPH_FEATURE_INPUT) && defined(MORPH_FEATURE_TEXTAREA)
static void testTextareaScrollBehavior()
{
    LayoutNode holder;
    InputNode* input = new InputNode();
    input->multiline = true;
    input->m_viewH = 100.0f;
    input->m_maxScrollY = 400.0f;
    input->style.overflowY = CSS::Overflow::Auto;
    attach(&holder, input);

    morph::NodeHandle handle;
    handle.attach(input);

    CHECK(near(handle.scrollHeight(), 500.0f),
          "textarea scrollHeight reads internal scroller");
    CHECK(near(handle.clientHeight(), 100.0f),
          "textarea clientHeight reads internal viewport");

    input->style.scrollBehaviorSmooth = true;
    handle.scrollTo(0.0f, 200.0f);
    CHECK(near(handle.scrollTop(), 0.0f), "textarea css smooth does not jump");
    CHECK(near(input->scrollTargetTopValue(), 200.0f),
          "textarea css smooth arms target");
    CHECK(input->isAnimating(), "textarea glide reports animating");
    for (int i = 0; i < 600; i++) holder.update(1.0f / 60.0f);
    CHECK(near(handle.scrollTop(), 200.0f), "textarea css smooth lands");
    CHECK(!input->isAnimating(), "textarea glide goes quiet after landing");

    handle.scrollTo(0.0f, 150.0f, JsObject{{"behavior", "instant"}});
    CHECK(near(handle.scrollTop(), 150.0f),
          "textarea instant overrides css smooth");

    input->style.scrollBehaviorSmooth = false;
    handle.scrollBy(JsObject{{"top", 100.0}, {"behavior", "smooth"}});
    CHECK(near(handle.scrollTop(), 150.0f),
          "textarea smooth option does not jump");
    CHECK(near(input->scrollTargetTopValue(), 250.0f),
          "textarea smooth scrollBy arms target");
    for (int i = 0; i < 600; i++) holder.update(1.0f / 60.0f);
    CHECK(near(handle.scrollTop(), 250.0f), "textarea smooth scrollBy lands");
}
#endif

static void testStaleHandleNoOps()
{
    LayoutNode holder;
    LayoutNode* box = makeBox(100.0f, 100.0f);
    box->style.overflowY = CSS::Overflow::Auto;
    LayoutNode* tall = makeBox(-1.0f, 400.0f);
    attach(&holder, box);
    attach(box, tall);
    holder.layout(0.0f, 0.0f, 800.0f, 600.0f, nullptr);

    morph::NodeHandle handle;
    handle.attach(box);
    handle.scrollTo(0.0f, 50.0f);
    CHECK(near(handle.scrollTop(), 50.0f), "live handle scrolls");

    detach(&holder, box);
    delete box;
    CHECK(!handle.valid(), "destructor clears the slot");    CHECK(near(handle.scrollTop(), 0.0f), "stale handle reads zero");
    handle.scrollTo(0.0f, 10.0f);
    CHECK(near(handle.scrollTop(), 0.0f), "stale handle ignores calls");
}

static void testReattachKeepsNewOwner()
{
    LayoutNode holder;
    LayoutNode* first = makeBox(100.0f, 100.0f);
    LayoutNode* second = makeBox(120.0f, 120.0f);
    first->style.overflowY = CSS::Overflow::Auto;
    second->style.overflowY = CSS::Overflow::Auto;
    LayoutNode* tall1 = makeBox(-1.0f, 300.0f);
    LayoutNode* tall2 = makeBox(-1.0f, 500.0f);
    attach(&holder, first);
    attach(first, tall1);
    attach(&holder, second);
    attach(second, tall2);
    holder.layout(0.0f, 0.0f, 800.0f, 600.0f, nullptr);

    morph::NodeHandle handle;
    handle.attach(first);
    handle.attach(second);
    CHECK(handle.valid(), "reattach moves the handle to the new node");
    CHECK(near(handle.clientWidth(), 120.0f), "handle points at the new node");
    detach(&holder, first);
    delete first;
    CHECK(handle.valid(), "old node destructor leaves the new owner alone");
    CHECK(near(handle.clientWidth(), 120.0f), "reused slot still resolves to the new node");
}

int main()
{
    testMetricsAndClamp();
    testScrollIntoViewWalksAncestors();
    testProgrammaticScrollBehavior();
    testScrollIntoViewBehavior();
#if defined(MORPH_FEATURE_INPUT) && defined(MORPH_FEATURE_TEXTAREA)
    testTextareaScrollBehavior();
#endif
    testStaleHandleNoOps();
    testReattachKeepsNewOwner();
    std::printf("[ref-handle-test] %d checks, %d failures\n", checks, failures);
    return failures == 0 ? 0 : 1;
}
