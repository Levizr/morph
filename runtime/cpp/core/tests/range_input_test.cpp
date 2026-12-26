// Range input test (headless): <input type="range"> semantics driven
// through the real InputNode — value sanitization (clamp/step/default),
// controlled sets, drag events, and keyboard adjustment.
#include "../../ui/input.h"

#include <cmath>
#include <cstdio>
#include <string>

#if !defined(MORPH_FEATURE_INPUT)
#error "range_input_test requires the INPUT feature"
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

static bool near(double a, double b)
{
    return std::fabs(a - b) < 1e-9;
}

static MorphEvent mouseEvent(EventType t, float x)
{
    MorphEvent e;
    e.type = t;
    e.x = x;
    e.y = 10.0f;
    return e;
}

static void sendMouse(InputNode& n, EventType t, float x)
{
    MorphEvent e = mouseEvent(t, x);
    n.onEvent(e);
}

static MorphEvent keyEvent(const char* key)
{
    MorphEvent e;
    e.type = EventType::KeyDown;
    e.key = key;
    return e;
}

int main()
{
    // ── Defaults, sanitization, controlled set ───────────────────
    {
        InputNode n;
        n.initRange(0.0, 100.0, 1.0);
        CHECK(n.isRange, "initRange marks range mode");
        CHECK(near(n.rangeValue, 50.0), "default value is the midpoint");
        CHECK(n.value == "50", "value string mirrors midpoint");

        n.setRangeValue(42.4);
        CHECK(near(n.rangeValue, 42.0), "programmatic set snaps to step");
        n.setRangeValue(150.0);
        CHECK(near(n.rangeValue, 100.0), "programmatic set clamps to max");
        n.setRangeValue(-5.0);
        CHECK(near(n.rangeValue, 0.0), "programmatic set clamps to min");
        CHECK(n.value == "0", "value string mirrors clamp");

        // setValue (the generic attr path) routes into range semantics.
        n.setValue("25");
        CHECK(near(n.rangeValue, 25.0), "setValue drives range value");
    }

    // ── Custom bounds/step, off-step max ─────────────────────────
    {
        InputNode n;
        n.initRange(10.0, 200.0, 10.0);
        CHECK(near(n.rangeValue, 110.0), "custom midpoint default (105 snaps to 110)");
        n.setRangeValue(13.0);
        CHECK(near(n.rangeValue, 10.0), "snap is anchored at min");
        n.setRangeValue(196.0);
        CHECK(near(n.rangeValue, 200.0), "snap may land exactly on max");

        InputNode m;
        m.initRange(0.0, 10.0, 3.0);
        m.setRangeValue(10.0);
        CHECK(near(m.rangeValue, 10.0), "off-step max stays valid (browser rule)");
        m.setRangeValue(99.0);
        CHECK(near(m.rangeValue, 10.0), "beyond-max clamps to max itself");
    }

    // ── Fractional step formatting ───────────────────────────────
    {
        InputNode n;
        n.initRange(0.0, 1.0, 0.1);
        n.setRangeValue(0.30000000000000004);
        CHECK(near(n.rangeValue, 0.3), "fractional snap");
        CHECK(n.value == "0.3", "value string trims float noise");
    }

    // ── Drag: down jumps, move follows, events fire per change ───
    {
        InputNode n;
        n.initRange(0.0, 100.0, 1.0);
        n.x = 100.0f;
        n.y = 0.0f;
        n.w = 200.0f; // content box 100..300, thumb travel 184
        n.h = 20.0f;

        int inputEvents = 0;
        int changeEvents = 0;
        std::string lastTargetValue;
        n.onInput = [&](JsObject evt) {
            inputEvents++;
            lastTargetValue = evt.get("target").get("value").toString().value;
        };
        n.onChange = [&](JsObject) { changeEvents++; };

        // Click at x=292: thumb center = 108 + 0.9*184 = 273.4... use the
        // midpoint instead: thumb center 200 => fraction (200-108)/184=0.5
        sendMouse(n, EventType::MouseDown, 200.0f);
        CHECK(near(n.rangeValue, 50.0), "drag start at midpoint keeps value");
        CHECK(inputEvents == 0, "no event when drag start does not change");

        sendMouse(n, EventType::MouseMove, 292.0f);
        CHECK(near(n.rangeValue, 100.0), "drag to right end clamps to max");
        CHECK(inputEvents == 1 && changeEvents == 1, "drag fires input+change");
        CHECK(lastTargetValue == "100", "e.target.value mirrors value");
        CHECK(n.value == "100", "value string mirrors drag");

        sendMouse(n, EventType::MouseMove, 108.0f);
        CHECK(near(n.rangeValue, 0.0), "drag to left end clamps to min");
        CHECK(inputEvents == 2, "second drag change fires again");

        sendMouse(n, EventType::MouseMove, 108.0f);
        CHECK(inputEvents == 2, "no event when value unchanged");

        sendMouse(n, EventType::MouseUp, 108.0f);
        sendMouse(n, EventType::MouseMove, 292.0f);
        CHECK(near(n.rangeValue, 0.0), "no drag after mouse up");
    }

    // ── Keyboard ─────────────────────────────────────────────────
    {
        InputNode n;
        n.initRange(-180.0, 180.0, 15.0);
        n.setRangeValue(0.0);
        int events = 0;
        n.onInput = [&](JsObject) { events++; };

        CHECK(n.onKeyEvent(keyEvent("ArrowRight")), "arrow right consumed");
        CHECK(near(n.rangeValue, 15.0), "arrow right steps up");
        CHECK(n.onKeyEvent(keyEvent("ArrowLeft")), "arrow left consumed");
        CHECK(near(n.rangeValue, 0.0), "arrow left steps down");
        CHECK(n.onKeyEvent(keyEvent("End")), "end consumed");
        CHECK(near(n.rangeValue, 180.0), "end jumps to max");
        CHECK(n.onKeyEvent(keyEvent("Home")), "home consumed");
        CHECK(near(n.rangeValue, -180.0), "home jumps to min");
        CHECK(n.onKeyEvent(keyEvent("PageUp")), "pageup consumed");
        CHECK(near(n.rangeValue, -150.0), "pageup adds a tenth of the span (snapped to step)");
        CHECK(!n.onKeyEvent(keyEvent("a")), "unrelated keys bubble");
        CHECK(events == 5, "keyboard changes fire input events");
    }

    // ── Disabled range ignores interaction ───────────────────────
    {
        InputNode n;
        n.initRange(0.0, 100.0, 1.0);
        n.disabled = true;
        n.x = 0.0f;
        n.w = 200.0f;
        n.h = 20.0f;
        sendMouse(n, EventType::MouseDown, 200.0f);
        CHECK(near(n.rangeValue, 50.0), "disabled range ignores drag");
        CHECK(!n.onKeyEvent(keyEvent("ArrowRight")), "disabled range ignores keys");
        CHECK(near(n.rangeValue, 50.0), "disabled range value unchanged");
    }

    std::printf("[range-input-test] %d checks, %d failures\n", checks, failures);
    return failures == 0 ? 0 : 1;
}
