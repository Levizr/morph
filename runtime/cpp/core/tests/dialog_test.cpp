// morphDialog runtime test (headless): no-backend fallback, native backend
// installation, argument forwarding, cancel behavior, and confirm/message
// results. The native backend is exercised through a fake `zenity` helper so
// the test needs no display or user interaction.
#include "../dialog.h"
#include "../dialog_native.h"

#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <iterator>
#include <string>

static int failures = 0;
static int checks = 0;

static void check(bool condition, const char* name, int line)
{
    checks++;
    if (!condition)
    {
        failures++;
        std::printf("FAIL %s (line %d)\n", name, line);
    }
}

#define CHECK(condition, name) check((condition), (name), __LINE__)

static std::string read_file(const std::filesystem::path& path)
{
    std::ifstream input(path);
    return std::string(std::istreambuf_iterator<char>(input), std::istreambuf_iterator<char>());
}

int main()
{
    // No backend: every method degrades instead of crashing.
    morph::dialog::set_backend({});
    CHECK(!morph::dialog::available(), "no backend reports unavailable");
    CHECK(morph::dialog::show_open(JsValue{}).empty(), "no backend open returns empty");
    CHECK(morph::dialog::show_save(JsValue{}).empty(), "no backend save returns empty");
    CHECK(!morph::dialog::show_message(JsValue{}), "no backend message reports false");
    CHECK(!morph::dialog::show_confirm(JsValue{}), "no backend confirm reports false");
    CHECK(morph::dialog::show_prompt(JsValue{}).empty(), "no backend prompt returns empty");

    const std::filesystem::path dir =
        std::filesystem::temp_directory_path() /
        ("morph-dialog-test-" + std::to_string(static_cast<long long>(getpid())));
    std::filesystem::create_directories(dir);
    const std::filesystem::path zenity = dir / "zenity";
    {
        std::ofstream script(zenity);
        script << "#!/bin/sh\n"
                  "if [ -n \"$MORPH_FAKE_LOG\" ]; then printf '%s\\n' \"$*\" >> \"$MORPH_FAKE_LOG\"; fi\n"
                  "case \"$*\" in\n"
                  "  *--question*) exit \"${MORPH_FAKE_CONFIRM:-0}\" ;;\n"
                  "  *--entry*) if [ \"${MORPH_FAKE_CANCEL_PROMPT:-0}\" = 1 ]; then exit 1; fi; "
                  "printf '%s\\n' \"${MORPH_FAKE_ENTRY:-typed value}\"; exit 0 ;;\n"
                  "  *--info*) exit \"${MORPH_FAKE_MESSAGE:-0}\" ;;\n"
                  "  *--save*) if [ \"${MORPH_FAKE_CANCEL_SAVE:-0}\" = 1 ]; then exit 1; fi; "
                  "printf '/tmp/saved.md\\n'; exit 0 ;;\n"
                  "  *--file-selection*) if [ \"${MORPH_FAKE_CANCEL_OPEN:-0}\" = 1 ]; then exit 1; fi; "
                  "printf '/tmp/opened.md\\n'; exit 0 ;;\n"
                  "esac\n"
                  "exit 2\n";
    }
    std::filesystem::permissions(zenity, std::filesystem::perms::owner_all);
    const std::filesystem::path log = dir / "args.log";

    const char* old_path = std::getenv("PATH");
    const std::string saved_path = old_path ? old_path : "";
    const std::string fake_path = dir.string() + ":" + saved_path;
    setenv("PATH", fake_path.c_str(), 1);
    setenv("DISPLAY", ":99", 1);
    setenv("MORPH_FAKE_LOG", log.c_str(), 1);

    morph::dialog_native::install();
    CHECK(morph::dialog::available(), "fake zenity backend reports available");
    unsetenv("DISPLAY");
    unsetenv("WAYLAND_DISPLAY");
    CHECK(!morph::dialog::available(), "no display reports unavailable");
    setenv("DISPLAY", ":99", 1);

    const JsValue open_options =
        JsValue(JsObject{{"title", "Open files"}, {"filter", "Markdown | *.md"}});
    CHECK(morph::dialog::show_open(open_options) == "/tmp/opened.md",
          "open returns the selected path");

    const JsValue save_options =
        JsValue(JsObject{{"title", "Save note"}, {"defaultName", "note.md"}});
    CHECK(morph::dialog::show_save(save_options) == "/tmp/saved.md",
          "save returns the selected path");

    const JsValue message_options =
        JsValue(JsObject{{"title", "Saved"}, {"message", "The note was saved."}});
    CHECK(morph::dialog::show_message(message_options), "message reports acknowledged");
    setenv("MORPH_FAKE_MESSAGE", "1", 1);
    CHECK(!morph::dialog::show_message(message_options), "message reports dismissed");
    unsetenv("MORPH_FAKE_MESSAGE");

    const JsValue confirm_options =
        JsValue(JsObject{{"title", "Delete"}, {"message", "Delete this note?"}});
    CHECK(morph::dialog::show_confirm(confirm_options), "confirm reports yes");
    setenv("MORPH_FAKE_CONFIRM", "1", 1);
    CHECK(!morph::dialog::show_confirm(confirm_options), "confirm reports no");
    unsetenv("MORPH_FAKE_CONFIRM");

    const JsValue prompt_options = JsValue(
        JsObject{{"title", "Rename"}, {"message", "New name"}, {"defaultValue", "note"}});
    CHECK(morph::dialog::show_prompt(prompt_options) == "typed value",
          "prompt returns the entered text");
    setenv("MORPH_FAKE_CANCEL_PROMPT", "1", 1);
    CHECK(morph::dialog::show_prompt(prompt_options).empty(), "prompt cancellation is empty");
    unsetenv("MORPH_FAKE_CANCEL_PROMPT");

    setenv("MORPH_FAKE_CANCEL_OPEN", "1", 1);
    CHECK(morph::dialog::show_open(open_options).empty(), "open cancellation is empty");
    unsetenv("MORPH_FAKE_CANCEL_OPEN");

    const std::string args = read_file(log);
    CHECK(args.find("--title=Open files") != std::string::npos, "open forwards the title");
    CHECK(args.find("--file-filter=Markdown | *.md") != std::string::npos,
          "open forwards the filter");
    CHECK(args.find("--filename=note.md") != std::string::npos, "save forwards the default name");
    CHECK(args.find("--text=Delete this note?") != std::string::npos,
          "confirm forwards the message");
    CHECK(args.find("--entry-text=note") != std::string::npos,
          "prompt forwards the default value");

    morph::dialog::set_backend({});
    CHECK(!morph::dialog::available(), "clearing the backend restores the fallback");

    if (old_path)
    {
        setenv("PATH", saved_path.c_str(), 1);
    }
    else
    {
        unsetenv("PATH");
    }
    std::filesystem::remove_all(dir);

    std::printf("[dialog-test] %d checks, %d failures\n", checks, failures);
    return failures == 0 ? 0 : 1;
}
