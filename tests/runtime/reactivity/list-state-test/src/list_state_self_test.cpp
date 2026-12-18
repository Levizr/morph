// App-level regression fixture for per-item morphState inside `.map()`.
// Runs during module init (so `--morph-self-test` exercises it headlessly):
// mounts the generated root route into a headless window, drives the real
// generated JSX handlers, and walks the generated node tree.
#include "morph/api.h"
#include "morph/routes.h"
#include "core/window_manager.h"
#include "reactivity/signal.h"

#include <cstdio>
#include <cstdlib>
#include <memory>
#include <string>
#include <vector>

namespace {

int g_checks = 0;
int g_failures = 0;

void check(bool ok, const char* name) {
    g_checks++;
    if (!ok) {
        g_failures++;
        std::printf("[list-state-test] FAIL %s\n", name);
    }
}

void collectById(MorphNode* node, const char* id, std::vector<MorphNode*>& out) {
    if (!node) return;
    if (node->nodeId == id) out.push_back(node);
    for (auto* child : node->children) collectById(child, id, out);
}

MorphNode* findById(MorphNode* root, const char* id) {
    std::vector<MorphNode*> hits;
    collectById(root, id, hits);
    check(hits.size() == 1, id);
    return hits.empty() ? nullptr : hits[0];
}

std::string textOf(MorphNode* node) {
    if (!node) return {};
    std::string out = node->textContent();
    for (auto* child : node->children) out += textOf(child);
    return out;
}

void checkValues(MorphNode* root, const char* first, const char* second) {
    std::vector<MorphNode*> values;
    collectById(root, "value", values);
    check(values.size() == 2, "two value nodes");
    if (values.size() != 2) return;
    const std::string a = textOf(values[0]);
    const std::string b = textOf(values[1]);
    if (a != first || b != second) {
        std::printf("[list-state-test] values got '%s', '%s' want '%s', '%s'\n",
                    a.c_str(), b.c_str(), first, second);
    }
    check(a == first && b == second, "row text values");
}

void click(MorphNode* button) {
    check(button != nullptr && static_cast<bool>(button->onClick), "clickable button");
    if (button && button->onClick) button->onClick(JsObject{});
    morph::run_pending_effects();
}

} // namespace

void runListStateSelfTest() {
    glfwSetErrorCallback([](int, const char*) {});

    auto win = std::make_shared<MorphWindow>("List State Test", 800, 600, false);
    constexpr WID wid = 4242;
    auto& wm = WindowManager::get();
    app::routes::root::mount_kRoot(win.get(), wid, JsObject{});
    MorphNode* root = win->root();
    check(root != nullptr, "root route mounted");

    std::vector<MorphNode*> rows;
    collectById(root, "counter", rows);
    check(rows.empty(), "list starts empty");

    click(findById(root, "load"));
    collectById(root, "counter", rows);
    check(rows.size() == 2, "load creates two keyed rows");
    checkValues(root, "A:0", "B:0");
    if (rows.size() != 2) {
        std::printf("[list-state-test] %d checks, %d failures\n", g_checks, g_failures);
        std::exit(1);
    }
    MorphNode* rowA = rows[0];
    MorphNode* rowB = rows[1];

    std::vector<MorphNode*> incs;
    collectById(root, "inc", incs);
    check(incs.size() == 2, "two increment buttons");
    if (incs.size() != 2) {
        std::printf("[list-state-test] %d checks, %d failures\n", g_checks, g_failures);
        std::exit(1);
    }

    click(incs[0]);
    checkValues(root, "A:2", "B:0");
    click(incs[1]);
    click(incs[1]);
    checkValues(root, "A:2", "B:6");

    click(findById(root, "reverse"));
    rows.clear();
    collectById(root, "counter", rows);
    check(rows.size() == 2 && rows[0] == rowB && rows[1] == rowA,
          "keyed rows reused across reorder");
    checkValues(root, "B:6", "A:2");

    click(findById(root, "reverse"));
    rows.clear();
    collectById(root, "counter", rows);
    check(rows.size() == 2 && rows[0] == rowA && rows[1] == rowB,
          "second reorder restores row order");
    checkValues(root, "A:2", "B:6");

    click(findById(root, "relabel"));
    rows.clear();
    collectById(root, "counter", rows);
    check(rows.size() == 2 && rows[0] == rowA && rows[1] == rowB,
          "relabel reuses keyed rows");
    checkValues(root, "A!:2", "B!:6");

    click(findById(root, "drop"));
    rows.clear();
    collectById(root, "counter", rows);
    check(rows.size() == 1 && rows[0] == rowA, "drop removes only row B");
    std::vector<MorphNode*> values;
    collectById(root, "value", values);
    check(values.size() == 1 && textOf(values[0]) == "A!:2", "surviving row keeps state");

    click(findById(root, "restore"));
    rows.clear();
    collectById(root, "counter", rows);
    check(rows.size() == 2 && rows[0] == rowA, "restore reuses surviving row A");
    checkValues(root, "A!:2", "B:0");

    incs.clear();
    collectById(root, "inc", incs);
    check(incs.size() == 2, "restored row has increment button");
    if (incs.size() == 2) click(incs[1]);
    checkValues(root, "A!:2", "B:3");

    wm.clearMount(wid);
    win->clearRoot();
    morph::run_pending_effects();

    std::printf("[list-state-test] %d checks, %d failures\n", g_checks, g_failures);
    if (g_failures != 0) std::exit(1);
}
