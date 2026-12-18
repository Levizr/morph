// Per-item component state test (headless): keyed list rows own their
// state and effects through the generated shared state object.
#include "../../ui/morph_list.h"

#include <cstdio>
#include <functional>
#include <memory>
#include <string>

#if !defined(MORPH_FEATURE_REACTIVITY)
#error "list_state_test requires the REACTIVITY feature"
#endif

static int failures = 0;
static int checks = 0;
static int cleanup_runs = 0;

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

struct TestNode : public MorphNode
{
    std::string text;
    std::function<void()> onClick;
    std::weak_ptr<struct ItemState> state_ref;

    void draw(Renderer&) override {}
    void setText(const std::string& value) override { text = value; }
};

struct ItemState
{
    morph::Signal<int> count{0};
    morph::ListItemBinding* __binding = nullptr;

    void advance()
    {
        auto* __state = this;
        JsValue& __it = __binding->item;
        __state->count.set(__state->count.get() + __it["step"].as_int());
    }
};

static MorphNode* item_factory(morph::ListItemBinding& __b)
{
    auto __state = std::make_shared<ItemState>();
    __state->__binding = &__b;
    JsValue& __it = __b.item;

    auto* row = new TestNode();
    row->state_ref = __state;
    row->m_associatedEffects.push_back(morph::create_effect([__state]() -> std::function<void()> {
        (void)__state;
        return []() { ++cleanup_runs; };
    }));

    auto* text = new TestNode();
    text->m_associatedEffects.push_back(morph::create_effect([text, &__it, __state]() {
        text->setText(
            __it["label"].as_string() + ":" + std::to_string(__state->count.get()));
    }));

    auto* button = new TestNode();
    button->onClick = [__state]() { __state->advance(); };

    row->addChild(text);
    row->addChild(button);
    return row;
}

static JsValue item(int id, const char* label, int step)
{
    JsObject o;
    o.set("id", JsValue(id));
    o.set("label", JsValue(std::string(label)));
    o.set("step", JsValue(step));
    return JsValue(o);
}

int main()
{
    auto* list = new morph::ListContainer(0, 0, 0, 0);
    list->itemFactory = item_factory;
    list->keyFn = [](const JsValue& __it, int __index) {
        return morph::list_key(__it["id"], __index);
    };

    JsArray initial{};
    initial.push(item(1, "A", 2));
    initial.push(item(2, "B", 3));
    list->reconcile(initial);
    CHECK(list->children.size() == 2, "two rows created");
    CHECK(cleanup_runs == 0, "no cleanup while rows live");

    auto* rowA = static_cast<TestNode*>(list->children[0]);
    auto* rowB = static_cast<TestNode*>(list->children[1]);
    auto* textA = static_cast<TestNode*>(rowA->children[0]);
    auto* textB = static_cast<TestNode*>(rowB->children[0]);
    auto* buttonA = static_cast<TestNode*>(rowA->children[1]);
    auto* buttonB = static_cast<TestNode*>(rowB->children[1]);
    CHECK(textA->text == "A:0", "row A starts at zero");
    CHECK(textB->text == "B:0", "row B starts at zero");

    buttonA->onClick();
    morph::run_pending_effects();
    CHECK(textA->text == "A:2", "row A updates from its own state");
    CHECK(textB->text == "B:0", "row B is unaffected by row A");

    buttonB->onClick();
    morph::run_pending_effects();
    buttonB->onClick();
    morph::run_pending_effects();
    CHECK(textA->text == "A:2", "row A keeps its value");
    CHECK(textB->text == "B:6", "row B updates independently");

    JsArray reordered{};
    reordered.push(item(2, "B2", 3));
    reordered.push(item(1, "A2", 2));
    list->reconcile(reordered);
    CHECK(list->children.size() == 2, "reorder keeps both rows");
    CHECK(list->children[0] == rowB, "keyed row B reused in first slot");
    CHECK(list->children[1] == rowA, "keyed row A reused in second slot");
    CHECK(textB->text == "B2:6", "row B keeps state across reorder");
    CHECK(textA->text == "A2:2", "row A keeps state across reorder");
    CHECK(cleanup_runs == 2, "changed rows run effect cleanup before refresh");

    auto weakB = rowB->state_ref;
    JsArray one{};
    one.push(item(1, "A2", 2));
    list->reconcile(one);
    CHECK(list->children.size() == 1, "removed row dropped");
    CHECK(list->children[0] == rowA, "surviving row preserved");
    CHECK(weakB.expired(), "removed row state released");
    CHECK(cleanup_runs == 4, "removed row and refreshed survivor run cleanup");
    CHECK(textA->text == "A2:2", "surviving row state intact");

    delete list;
    CHECK(cleanup_runs == 5, "list teardown cleans remaining row");
    morph::destroy_all_effects();

    std::printf("[list-state-test] %d checks, %d failures\n", checks, failures);
    return failures == 0 ? 0 : 1;
}
