// morphStorage runtime test (headless): empty/missing files, roundtrips,
// insertion order, string coercion, process-restart reload, corrupt-file
// recovery, the 1 MiB cap, save-failure rollback, and binary-safe values.
// The JS surface lives in runtime/cpp/core/storage.h; this pins the
// contract the linter/codegen fixtures rely on.
#include "../storage.h"

#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <string>

#include <unistd.h>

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

static std::string text(const JsValue& value)
{
    return _js_to_string(value);
}

static void testEmpty()
{
    const std::string app = "empty";
    CHECK(morph::storage::length(app) == 0, "missing file is an empty store");
    CHECK(morph::storage::get_item(app, JsValue("missing")).is_null(),
          "missing key reads null");
    CHECK(morph::storage::key_at(app, JsValue(0)).is_null(), "empty store has no key 0");
}

static void testRoundtrip()
{
    const std::string app = "roundtrip";
    CHECK(morph::storage::set_item(app, JsValue("a"), JsValue("1")), "set returns true");
    CHECK(text(morph::storage::get_item(app, JsValue("a"))) == "1", "get returns value");
    CHECK(morph::storage::length(app) == 1, "length counts one entry");

    CHECK(morph::storage::set_item(app, JsValue("a"), JsValue("2")), "overwrite returns true");
    CHECK(text(morph::storage::get_item(app, JsValue("a"))) == "2", "overwrite replaces value");
    CHECK(morph::storage::length(app) == 1, "overwrite keeps length");

    CHECK(text(morph::storage::key_at(app, JsValue(0))) == "a", "key(0) is first key");
    CHECK(morph::storage::key_at(app, JsValue(1)).is_null(), "key(1) is null");
    CHECK(morph::storage::key_at(app, JsValue(-1)).is_null(), "key(-1) is null");

    CHECK(morph::storage::set_item(app, JsValue(7), JsValue(42)), "number args coerce");
    CHECK(text(morph::storage::get_item(app, JsValue("7"))) == "42", "coerced key/value match");
    CHECK(morph::storage::length(app) == 2, "coerced entry counted");

    CHECK(morph::storage::remove_item(app, JsValue("a")).is_undefined(),
          "remove returns undefined");
    CHECK(morph::storage::get_item(app, JsValue("a")).is_null(), "removed key reads null");
    CHECK(morph::storage::length(app) == 1, "remove shrinks length");

    CHECK(morph::storage::clear(app).is_undefined(), "clear returns undefined");
    CHECK(morph::storage::length(app) == 0, "clear empties the store");
    CHECK(morph::storage::key_at(app, JsValue(0)).is_null(), "clear leaves no key 0");
}

static void testCoercion()
{
    const std::string app = "coerce";
    JsArray array{JsValue(1), JsValue(2)};
    CHECK(morph::storage::set_item(app, JsValue(array), JsValue("array")),
          "array key accepted");
    CHECK(text(morph::storage::get_item(app, JsValue("[object Array]"))) == "array",
          "array key coerces to [object Array]");

    JsObject object{{"a", JsValue(1)}};
    CHECK(morph::storage::set_item(app, JsValue(object), JsValue("object")),
          "object key accepted");
    CHECK(text(morph::storage::get_item(app, JsValue("[object Object]"))) == "object",
          "object key coerces to [object Object]");

    CHECK(morph::storage::set_item(app, JsValue("value"), JsValue(array)),
          "array value accepted");
    CHECK(text(morph::storage::get_item(app, JsValue("value"))) == "[object Array]",
          "array value coerces to [object Array]");
}

static void testPersistence()
{
    const std::string app = "persist";
    CHECK(morph::storage::set_item(app, JsValue("a"), JsValue("1")), "persist set a");
    CHECK(morph::storage::set_item(app, JsValue("b"), JsValue("2")), "persist set b");
    const std::string path = morph::storage::store_path(app);
    CHECK(std::filesystem::exists(path), "store file written");

    // Drop the process cache: the next call must read the file again.
    morph::storage::stores().clear();
    CHECK(morph::storage::length(app) == 2, "reload keeps both entries");
    CHECK(text(morph::storage::get_item(app, JsValue("a"))) == "1", "reload keeps a");
    CHECK(text(morph::storage::key_at(app, JsValue(1))) == "b", "reload keeps order");
    CHECK(!std::filesystem::exists(path + ".tmp"), "atomic write leaves no temp file");
}

static void testCorrupt()
{
    const std::string app = "corrupt";
    const std::string path = morph::storage::store_path(app);
    std::filesystem::create_directories(std::filesystem::path(path).parent_path());
    {
        std::FILE* file = std::fopen(path.c_str(), "wb");
        CHECK(file != nullptr, "corrupt fixture file created");
        if (file)
        {
            const char garbage[] = {'g', 'a', 'r', 'b', 'a', 'g', 'e', '\0', '\xff'};
            std::fwrite(garbage, 1, sizeof(garbage), file);
            std::fclose(file);
        }
    }
    morph::storage::stores().clear();
    CHECK(morph::storage::length(app) == 0, "corrupt file degrades to empty");
    CHECK(morph::storage::get_item(app, JsValue("x")).is_null(), "corrupt file has no keys");
    CHECK(morph::storage::set_item(app, JsValue("x"), JsValue("y")), "write over corrupt file");
    morph::storage::stores().clear();
    CHECK(text(morph::storage::get_item(app, JsValue("x"))) == "y", "rewritten file loads");
}

static void testCap()
{
    const std::string app = "cap";
    const std::string near(morph::storage::MAX_BYTES - 8, 'x');
    CHECK(morph::storage::set_item(app, JsValue("k"), JsValue(near)), "near-cap value fits");
    CHECK(morph::storage::length(app) == 1, "near-cap entry counted");

    const std::string over(morph::storage::MAX_BYTES, 'y');
    CHECK(!morph::storage::set_item(app, JsValue("o"), JsValue(over)), "over-cap value refused");
    CHECK(morph::storage::get_item(app, JsValue("o")).is_null(), "refused value not stored");
    CHECK(morph::storage::length(app) == 1, "refused value leaves length");
}

static void testSaveFailure()
{
    const std::string app = "blocked";
    // A regular file where the app directory should be makes every save fail.
    const std::string path = morph::storage::store_path(app);
    std::filesystem::create_directories(std::filesystem::path(path).parent_path().parent_path());
    {
        std::FILE* file = std::fopen(std::filesystem::path(path).parent_path().c_str(), "wb");
        CHECK(file != nullptr, "blocking file created");
        if (file)
        {
            std::fputc('x', file);
            std::fclose(file);
        }
    }
    morph::storage::stores().clear();
    CHECK(!morph::storage::set_item(app, JsValue("a"), JsValue("b")), "failed save returns false");
    CHECK(morph::storage::length(app) == 0, "failed save rolls back the entry");
    CHECK(morph::storage::get_item(app, JsValue("a")).is_null(), "failed save leaves no value");
}

static void testBinaryValue()
{
    const std::string app = "binary";
    const std::string value("a\0b\nc", 5);
    CHECK(morph::storage::set_item(app, JsValue("bin"), JsValue(value)), "binary value set");
    morph::storage::stores().clear();
    CHECK(text(morph::storage::get_item(app, JsValue("bin"))) == value,
          "binary value roundtrips");
}

int main()
{
    const std::filesystem::path base =
        std::filesystem::temp_directory_path() / ("morph-storage-test-" + std::to_string(::getpid()));
    std::filesystem::remove_all(base);
    setenv("MORPH_STORAGE_DIR", base.c_str(), 1);

    testEmpty();
    testRoundtrip();
    testCoercion();
    testPersistence();
    testCorrupt();
    testCap();
    testSaveFailure();
    testBinaryValue();

    std::filesystem::remove_all(base);
    std::printf("[storage-test] %d checks, %d failures\n", checks, failures);
    return failures == 0 ? 0 : 1;
}
