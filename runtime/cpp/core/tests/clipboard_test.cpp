// morphClipboard runtime test (headless): the clipboard helpers degrade to
// empty/false with no backend, and a fake backend exercises write/read,
// empty and multiline text, and backend replacement. The real GLFW backend
// is installed by core/window.cpp and is a thin wrapper over these hooks.
#include "../clipboard.h"

#include <cstdio>
#include <string>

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

static std::string g_clipboard;
static int g_writes = 0;

static bool fakeWrite(const std::string& text)
{
    g_clipboard = text;
    g_writes++;
    return true;
}

static std::string fakeRead()
{
    return g_clipboard;
}

static bool failingWrite(const std::string&)
{
    return false;
}

static void testNoBackend()
{
    morph::clipboard_detail::set_backend({});
    CHECK(morph::getClipboard().empty(), "no backend reads empty");
    CHECK(!morph::setClipboard("ignored"), "no backend refuses writes");
}

static void testRoundtrip()
{
    morph::clipboard_detail::set_backend({fakeWrite, fakeRead});
    g_clipboard.clear();
    g_writes = 0;

    CHECK(morph::setClipboard("hello"), "write succeeds");
    CHECK(g_writes == 1, "write reaches the backend once");
    CHECK(morph::getClipboard() == "hello", "read returns the written text");

    CHECK(morph::setClipboard(""), "empty write succeeds");
    CHECK(morph::getClipboard().empty(), "empty write reads empty");

    const std::string multiline = "line1\nline2\t3";
    CHECK(morph::setClipboard(multiline), "multiline write succeeds");
    CHECK(morph::getClipboard() == multiline, "multiline text roundtrips");

    const std::string unicode = "héllo — 世界";
    CHECK(morph::setClipboard(unicode), "unicode write succeeds");
    CHECK(morph::getClipboard() == unicode, "unicode text roundtrips");
}

static void testFailureAndReplacement()
{
    morph::clipboard_detail::set_backend({failingWrite, fakeRead});
    CHECK(!morph::setClipboard("nope"), "backend failure is reported");

    morph::clipboard_detail::set_backend({fakeWrite, fakeRead});
    CHECK(morph::setClipboard("replaced"), "replacement backend writes");
    CHECK(morph::getClipboard() == "replaced", "replacement backend reads");

    morph::clipboard_detail::set_backend({});
    CHECK(!morph::setClipboard("gone"), "removed backend refuses writes");
    CHECK(morph::getClipboard().empty(), "removed backend reads empty");
}

int main()
{
    testNoBackend();
    testRoundtrip();
    testFailureAndReplacement();
    std::printf("[clipboard-test] %d checks, %d failures\n", checks, failures);
    return failures == 0 ? 0 : 1;
}
