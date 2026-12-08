// morphRef handle test (headless, no window): generational slot safety,
// scroll metrics, clamping, and ancestor-walking scrollIntoView.
#include "../node.h"
#include "../node_handle.h"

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
    testStaleHandleNoOps();
    testReattachKeepsNewOwner();
    std::printf("[ref-handle-test] %d checks, %d failures\n", checks, failures);
    return failures == 0 ? 0 : 1;
}
