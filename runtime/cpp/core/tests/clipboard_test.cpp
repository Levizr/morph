// morphClipboard runtime test (headless): the clipboard helpers degrade to
// empty/false with no backend, a fake backend exercises text and HTML
// write/read, and the shared HTML-to-text companion is checked independently.
// Platform backends are installed in window.cpp; macOS/Windows additionally
// verify that installation does not require a live desktop in this process.
#include "../clipboard.h"
#include "../clipboard_html.h"

#include <cstdio>
#include <string>

#if defined(__APPLE__) || defined(_WIN32)
#include "../clipboard_native.h"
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

static std::string g_clipboard;
static std::string g_html;
static std::string g_plain;
static int g_writes = 0;

static bool fakeWriteText(const std::string& text)
{
    g_clipboard = text;
    g_writes++;
    return true;
}

static std::string fakeReadText()
{
    return g_clipboard;
}

static bool fakeWriteHtml(const std::string& html, const std::string& plain)
{
    g_html = html;
    g_plain = plain;
    g_writes++;
    return true;
}

static std::string fakeReadHtml()
{
    return g_html;
}

static bool fakeHasHtml()
{
    return !g_html.empty();
}

static bool failingWrite(const std::string&)
{
    return false;
}

static void testNoBackend()
{
    morph::clipboard_detail::set_backend({});
    CHECK(morph::getClipboard().empty(), "no backend reads empty text");
    CHECK(!morph::setClipboard("ignored"), "no backend refuses text writes");
    CHECK(morph::getClipboardHtml().empty(), "no backend reads empty html");
    CHECK(!morph::setClipboardHtml("<b>ignored</b>"), "no backend refuses html writes");
    CHECK(!morph::hasClipboardHtml(), "no backend reports no html");
}

static void testRoundtrip()
{
    morph::clipboard_detail::set_backend(
        {fakeWriteText, fakeReadText, fakeWriteHtml, fakeReadHtml, fakeHasHtml});
    g_clipboard.clear();
    g_html.clear();
    g_plain.clear();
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

    CHECK(morph::setClipboardHtml("<b>hello</b>"), "html write succeeds");
    CHECK(g_html == "<b>hello</b>", "html reaches the backend");
    CHECK(g_plain == "hello", "html write derives its plain companion");
    CHECK(morph::getClipboardHtml() == "<b>hello</b>", "html read returns the payload");
    CHECK(morph::hasClipboardHtml(), "html availability is reported");

    CHECK(morph::setClipboardHtml("<i>hi</i>", "custom text"), "html with text succeeds");
    CHECK(g_plain == "custom text", "explicit plain companion is preserved");
    g_html.clear();
    CHECK(!morph::hasClipboardHtml(), "empty html is unavailable");
}

static void testFailureAndReplacement()
{
    morph::clipboard_detail::set_backend({failingWrite, fakeReadText, nullptr, nullptr, nullptr});
    CHECK(!morph::setClipboard("nope"), "backend failure is reported");
    CHECK(!morph::setClipboardHtml("<b>x</b>"), "missing html backend refuses html writes");
    CHECK(!morph::hasClipboardHtml(), "missing html backend reports no html");

    morph::clipboard_detail::set_backend(
        {fakeWriteText, fakeReadText, fakeWriteHtml, fakeReadHtml, fakeHasHtml});
    CHECK(morph::setClipboard("replaced"), "replacement backend writes");
    CHECK(morph::getClipboard() == "replaced", "replacement backend reads");

    morph::clipboard_detail::set_backend({});
    CHECK(!morph::setClipboard("gone"), "removed backend refuses writes");
    CHECK(morph::getClipboard().empty(), "removed backend reads empty");
}

static void testHtmlToText()
{
    using morph::clipboard_html::to_text;

    CHECK(to_text("") == "", "empty html becomes empty text");
    CHECK(to_text("plain") == "plain", "plain text is unchanged");
    CHECK(to_text("<b>bold</b> and <i>italic</i>") == "bold and italic",
          "inline tags are stripped");
    CHECK(to_text("<p>one</p><p>two</p>") == "one\ntwo", "paragraphs become lines");
    CHECK(to_text("one<br>two") == "one\ntwo", "br becomes a line break");
    CHECK(to_text("<li>one</li><li>two</li>") == "one\ntwo", "list items become lines");
    CHECK(to_text("<script>bad()</script>ok") == "ok", "script content is dropped");
    CHECK(to_text("<style>.x{}</style>ok") == "ok", "style content is dropped");
    CHECK(to_text("<!-- comment -->ok") == "ok", "comments are dropped");
    CHECK(to_text("a &amp; b &lt; c &gt; d") == "a & b < c > d", "named entities decode");
    CHECK(to_text("&quot;quoted&quot; &#39;single&#39;") == "\"quoted\" 'single'",
          "quote entities decode");
    CHECK(to_text("caf&#233; &#x1F600;") == "café \xF0\x9F\x98\x80", "numeric entities decode");
    CHECK(to_text("a&nbsp;&nbsp;b") == "a b", "nbsp collapses to one space");
    CHECK(to_text("  lots \n of\tspace  ") == "lots\nof space", "whitespace is normalised");
    CHECK(to_text("<div>one</div><div><div>two</div></div>") == "one\ntwo",
          "nested blocks do not add blank lines");
    CHECK(to_text("<p>a</p><p>b</p><p>c</p>") == "a\nb\nc", "three blocks stay three lines");
}

#if defined(_WIN32)
static void testCfHtml()
{
    using morph::clipboard_native::detail::build_cf_html;
    using morph::clipboard_native::detail::extract_cf_html;

    const std::string html = "<b>hello</b> &amp; bye";
    const std::string payload = build_cf_html(html);
    CHECK(payload.find("Version:0.9") == 0, "CF_HTML starts with its version");
    CHECK(payload.find("<!--StartFragment-->") != std::string::npos,
          "CF_HTML has a fragment marker");
    CHECK(payload.find(html) != std::string::npos, "CF_HTML carries the fragment");
    CHECK(extract_cf_html(payload) == html, "CF_HTML fragment roundtrips");

    CHECK(extract_cf_html("") == "", "empty CF_HTML extracts empty");
    CHECK(extract_cf_html("<!--StartFragment-->plain<!--EndFragment-->") == "plain",
          "fragment markers work without a header");
    CHECK(extract_cf_html("no markup") == "no markup", "plain payload passes through");
}
#endif

int main()
{
    testNoBackend();
    testRoundtrip();
    testFailureAndReplacement();
    testHtmlToText();
#if defined(_WIN32)
    testCfHtml();
#endif

#if defined(__APPLE__) || defined(_WIN32)
    morph::clipboard_native::install();
    CHECK(morph::clipboard_detail::backend().write_text != nullptr,
          "backend install sets the text writer");
    CHECK(morph::clipboard_detail::backend().read_text != nullptr,
          "backend install sets the text reader");
    CHECK(morph::clipboard_detail::backend().write_html != nullptr,
          "backend install sets the html writer");
    CHECK(morph::clipboard_detail::backend().read_html != nullptr,
          "backend install sets the html reader");
    CHECK(morph::clipboard_detail::backend().has_html != nullptr,
          "backend install sets the html probe");
    morph::clipboard_detail::set_backend({});
#endif

    std::printf("[clipboard-test] %d checks, %d failures\n", checks, failures);
    return failures == 0 ? 0 : 1;
}
