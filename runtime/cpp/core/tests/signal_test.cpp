// Signal overload-resolution test (headless): a dynamic JsValue written to a
// typed signal must use the value overload, not the functional-updater
// overload. JsValue is callable, so the updater template used to win and
// recurse until the stack overflowed on the first text-input keystroke.
#include "../../reactivity/signal.h"

#include <cstdio>
#include <string>

#if !defined(MORPH_FEATURE_REACTIVITY)
#error "signal_test requires the REACTIVITY feature"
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

int main()
{
    morph::Signal<std::string> text("seed");
    text.set(JsValue("typed"));
    CHECK(text.get() == "typed", "JsValue selects the string value overload");

    // Functional updaters still work for real callables.
    text.set([](const std::string& prev) { return prev + "!"; });
    CHECK(text.get() == "typed!", "lambda updater still selected for callables");

    morph::Signal<JsValue> dynamic(JsValue("a"));
    dynamic.set(JsValue("b"));
    CHECK(dynamic.get().as_string() == "b", "JsValue signal keeps the value overload");

    morph::Signal<int> count(1);
    count.set(2);
    count.set([](int prev) { return prev + 1; });
    CHECK(count.get() == 3, "numeric value and lambda updater both work");

    // Writing a signal the current value is not a dependency change.
    morph::Signal<int> stable(1);
    int stable_runs = 0;
    auto* stable_node = morph::create_effect([&]() {
        (void)stable.get();
        ++stable_runs;
    });
    CHECK(stable_runs == 1, "effect runs once at creation");
    stable.set(1);
    morph::run_pending_effects();
    CHECK(stable_runs == 1, "equal signal write does not re-run the effect");
    stable.set(2);
    morph::run_pending_effects();
    CHECK(stable_runs == 2, "changed signal write re-runs the effect");
    morph::destroy_effect(stable_node);

    // Explicit deps subscribe only the listed signals; reads in the body
    // must not extend the dependency signature.
    morph::Signal<int> dep(1);
    morph::Signal<int> incidental(0);
    int dep_runs = 0;
    auto* dep_node = morph::create_effect_deps(
        [&]() { (void)dep.get(); },
        [&]() {
            ++dep_runs;
            (void)incidental.get();
        });
    CHECK(dep_runs == 1, "deps effect runs once at creation");
    incidental.set(7);
    morph::run_pending_effects();
    CHECK(dep_runs == 1, "body read of a non-dependency does not subscribe");
    dep.set(2);
    morph::run_pending_effects();
    CHECK(dep_runs == 2, "listed dependency re-runs the effect");
    morph::destroy_effect(dep_node);

    // A returned cleanup runs before the next body and at destroy time.
    morph::Signal<int> cleanup_signal(0);
    int cleanup_body = 0;
    int cleanup_runs = 0;
    auto* cleanup_node = morph::create_effect([&]() -> std::function<void()> {
        (void)cleanup_signal.get();
        ++cleanup_body;
        return [&]() { ++cleanup_runs; };
    });
    CHECK(cleanup_body == 1 && cleanup_runs == 0, "cleanup not run before first rerun");
    cleanup_signal.set(1);
    morph::run_pending_effects();
    CHECK(cleanup_body == 2 && cleanup_runs == 1, "cleanup runs before the next body");
    morph::destroy_effect(cleanup_node);
    CHECK(cleanup_runs == 2, "cleanup runs when the effect is destroyed");

    std::printf("[signal-test] %d checks, %d failures\n", checks, failures);
    return failures == 0 ? 0 : 1;
}
