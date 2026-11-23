// JS global helpers test (headless): coercing isNaN/isFinite, URI
// encode/decode, atob/btoa, structuredClone (aliases + cycles), UUID
// shape, and the microtask queue. Expected values were checked against
// node v24; Unicode base64 follows Morph's documented choice: atob emits
// UTF-8 for decoded bytes 0x80-0xFF so btoa(atob(x)) round-trips text.
#include "../../types/js_globals.h"
#include "../../reactivity/microtask.h"

#include <cstdio>
#include <string>
#include <vector>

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

static bool same_props(const JsObject& a, const JsObject& b)
{
    return a.properties == b.properties;
}

static void testIsNaNIsFinite()
{
    using morph::js_global_is_finite;
    using morph::js_global_is_nan;
    CHECK(js_global_is_nan(JsValue("abc")), "isNaN(\"abc\")");
    CHECK(js_global_is_nan(JsValue(JsUndefined{})), "isNaN(undefined)");
    CHECK(!js_global_is_nan(JsValue(JsNull{})), "isNaN(null)");
    CHECK(!js_global_is_nan(JsValue("")), "isNaN(empty)");
    CHECK(!js_global_is_nan(JsValue(" ")), "isNaN(space)");
    CHECK(js_global_is_nan(JsValue("12a")), "isNaN(12a)");
    CHECK(js_global_is_nan(JsValue(JsObject{})), "isNaN(object)");
    CHECK(!js_global_is_nan(JsValue(JsArray{})), "isNaN(array)");
    CHECK(js_global_is_finite(JsValue("10")), "isFinite(10)");
    CHECK(js_global_is_finite(JsValue("")), "isFinite(empty)");
    CHECK(js_global_is_finite(JsValue(JsNull{})), "isFinite(null)");
    CHECK(!js_global_is_finite(JsValue(JsUndefined{})), "isFinite(undefined)");
    CHECK(!js_global_is_finite(JsValue(JsNumber(1.0 / 0.0))), "isFinite(Infinity)");
    CHECK(!js_global_is_finite(JsValue("12a")), "isFinite(12a)");
}

static void testUri()
{
    using morph::js_decode_uri;
    using morph::js_decode_uri_component;
    using morph::js_encode_uri;
    using morph::js_encode_uri_component;
    CHECK(js_encode_uri(JsValue("a b")).value == "a%20b", "encodeURI space");
    CHECK(js_encode_uri(JsValue(";/?:@&=+$,#")).value == ";/?:@&=+$,#", "encodeURI reserved");
    CHECK(js_encode_uri(JsValue("é")).value == "%C3%A9", "encodeURI utf8");
    CHECK(
        js_encode_uri_component(JsValue(";/?:@&=+$,#")).value
            == "%3B%2F%3F%3A%40%26%3D%2B%24%2C%23",
        "encodeURIComponent reserved");
    CHECK(js_encode_uri_component(JsValue("a-b_c.d!e~f*g'h(i)")).value
              == "a-b_c.d!e~f*g'h(i)",
          "encodeURIComponent unreserved");
    CHECK(js_decode_uri(JsValue("%3B%2F%3F")).value == "%3B%2F%3F", "decodeURI reserved");
    CHECK(js_decode_uri_component(JsValue("%3B%2F%3F")).value == ";/?", "decodeURIComponent");
    CHECK(js_decode_uri_component(JsValue("%C3%A9")).value == "é", "decodeURIComponent utf8");
    CHECK(js_decode_uri_component(JsValue("%E2%82%AC")).value == "€", "decodeURIComponent euro");
#ifdef __cpp_exceptions
    bool threw = false;
    try
    {
        js_decode_uri_component(JsValue("%"));
    }
    catch (const JsValue& error)
    {
        threw = error["name"] == JsValue("URIError");
    }
    CHECK(threw, "decodeURIComponent malformed throws URIError");
    threw = false;
    try
    {
        js_decode_uri_component(JsValue("%C3"));
    }
    catch (const JsValue& error)
    {
        threw = error["name"] == JsValue("URIError");
    }
    CHECK(threw, "decodeURIComponent truncated utf8 throws URIError");
#endif
}

static void testBase64()
{
    CHECK(morph::js_btoa(JsValue("")).value == "", "btoa empty");
    CHECK(morph::js_btoa(JsValue("a")).value == "YQ==", "btoa a");
    CHECK(morph::js_btoa(JsValue("ab")).value == "YWI=", "btoa ab");
    CHECK(morph::js_btoa(JsValue("abc")).value == "YWJj", "btoa abc");
    CHECK(morph::js_atob(JsValue("YWJj")).value == "abc", "atob abc");
    CHECK(morph::js_atob(JsValue("YQ==")).value == "a", "atob padded");
    CHECK(morph::js_atob(JsValue("YQ")).value == "a", "atob omitted padding");
    CHECK(morph::js_atob(JsValue("Y Q =\n=")).value == "a", "atob forgiving whitespace");
    CHECK(morph::js_btoa(JsValue("é")).value == "6Q==", "btoa latin1");
    CHECK(morph::js_atob(JsValue("6Q==")).value == "é", "atob utf8 emit");
    CHECK(morph::js_btoa(morph::js_atob(JsValue("w6k="))).value == "w6k=", "base64 roundtrip");
#ifdef __cpp_exceptions
    bool threw = false;
    try
    {
        morph::js_atob(JsValue("!!!!"));
    }
    catch (const JsValue& error)
    {
        threw = error["name"] == JsValue("InvalidCharacterError");
    }
    CHECK(threw, "atob invalid throws InvalidCharacterError");
    threw = false;
    try
    {
        morph::js_btoa(JsValue("€"));
    }
    catch (const JsValue& error)
    {
        threw = error["name"] == JsValue("InvalidCharacterError");
    }
    CHECK(threw, "btoa non-latin1 throws InvalidCharacterError");
#endif
}

static void testStructuredClone()
{
    using morph::js_structured_clone;
    CHECK(js_structured_clone(JsValue((int64_t)3)).as_int() == 3, "clone number");
    CHECK(js_structured_clone(JsValue("text")).as_string() == "text", "clone string");
    CHECK(js_structured_clone(JsValue(JsUndefined{})).is_undefined(), "clone undefined");

    JsArray list{JsValue((int64_t)1), JsValue((int64_t)2)};
    JsObject shared{{"x", JsValue((int64_t)7)}};
    JsObject root{
        {"list", JsValue(list)},
        {"a", JsValue(shared)},
        {"b", JsValue(shared)},
    };
    root.set("self", JsValue(root));

    JsValue cloned = js_structured_clone(JsValue(root));
    JsObject copy = cloned.as_object();
    CHECK(!same_props(copy, root), "clone root is distinct");
    CHECK(copy.get("list").as_array().length() == 2, "clone array length");
    CHECK(copy.get("list").as_array()[0].as_int() == 1, "clone array element");
    CHECK(
        copy.get("a").as_object().properties == copy.get("b").as_object().properties,
        "clone preserves aliases");
    CHECK(
        copy.get("a").as_object().properties != shared.properties,
        "clone alias is not the source");
    CHECK(same_props(copy.get("self").as_object(), copy), "clone preserves cycles");
    copy.get("list").as_array().push(JsValue((int64_t)3));
    CHECK(list.length() == 2, "clone array is independent");
#ifdef __cpp_exceptions
    bool threw = false;
    try
    {
        js_structured_clone([]() { return JsUndefined{}; });
    }
    catch (const JsValue& error)
    {
        threw = error["name"] == JsValue("DataCloneError");
    }
    CHECK(threw, "clone function value throws DataCloneError");
#endif
}

static void testUuid()
{
    const std::string first = morph::js_random_uuid().value;
    const std::string second = morph::js_random_uuid().value;
    CHECK(first.size() == 36, "uuid length");
    CHECK(first[8] == '-' && first[13] == '-' && first[18] == '-' && first[23] == '-', "uuid dashes");
    CHECK(first[14] == '4', "uuid version 4");
    CHECK(first[19] == '8' || first[19] == '9' || first[19] == 'a' || first[19] == 'b', "uuid variant");
    CHECK(first != second, "uuid values differ");
}

static void testMicrotasks()
{
    std::vector<int> order;
    morph::queue_microtask(
        [&order]()
        {
            order.push_back(1);
            morph::queue_microtask([&order]() { order.push_back(3); });
        });
    morph::queue_microtask([&order]() { order.push_back(2); });
    morph::run_microtasks();
    CHECK(order == (std::vector<int>{1, 2, 3}), "microtasks FIFO and nested drain");
    order.clear();
    morph::run_microtasks();
    CHECK(order.empty(), "empty microtask drain is a no-op");
}

int main()
{
    testIsNaNIsFinite();
    testUri();
    testBase64();
    testStructuredClone();
    testUuid();
    testMicrotasks();
    if (failures == 0)
    {
        std::printf("js globals: %d checks, 0 failures\n", checks);
    }
    else
    {
        std::printf("js globals: %d checks, %d failures\n", checks, failures);
    }
    return failures == 0 ? 0 : 1;
}
