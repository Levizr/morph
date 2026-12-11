// morphClipboard X11 backend test: real selection ownership and conversion
// on a live X display. The owner runs on its own X connection/thread, so this
// also exercises the path where the reader is a different connection.
//
// Set MORPH_TEST_X11=0 to skip explicitly. When DISPLAY is unavailable the
// script reports a skip instead of failing (headless CI).
#include "../clipboard_native_x11.h"

#include <cstdio>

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
    using namespace morph;
    if (!clipboard_native::x11::install())
    {
        std::printf("[clipboard-x11-test] no display; skipped\n");
        return 0;
    }

    CHECK(setClipboard("hello"), "x11 text write is accepted");
    CHECK(getClipboard() == "hello", "x11 text roundtrips");
    CHECK(!hasClipboardHtml(), "x11 plain text has no html");

    const std::string html = "<b>hello</b> &amp; <i>bye</i>";
    CHECK(setClipboardHtml(html), "x11 html write is accepted");
    CHECK(getClipboardHtml() == html, "x11 html roundtrips");
    CHECK(hasClipboardHtml(), "x11 html availability is reported");
    CHECK(getClipboard() == "hello & bye", "x11 text companion is derivable");

    CHECK(setClipboard("plain again"), "x11 text replaces html");
    CHECK(getClipboard() == "plain again", "x11 text replacement roundtrips");
    CHECK(getClipboardHtml().empty(), "x11 html is cleared by text write");
    CHECK(!hasClipboardHtml(), "x11 html availability clears");

    std::printf("[clipboard-x11-test] %d checks, %d failures\n", checks, failures);
    return failures == 0 ? 0 : 1;
}
