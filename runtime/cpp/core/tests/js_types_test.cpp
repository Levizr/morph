// JS runtime types test (headless): Number toString formatting
// (toFixed/toPrecision/toExponential), String/Number/Boolean conversions,
// parseInt/parseFloat, Number predicates, Array/Object methods, Math and
// JSON. Every expected value was produced by node v24.14.1. Object key
// enumeration follows JS OwnPropertyKeys order (array indices ascending,
// then insertion order); non-number receivers of the number formatters use
// a defensive "NaN" instead of TypeError.
#include "../../types/js_types.h"
#include "../../types/js_date.h"
#include "../../types/js_collections.h"

#include <cmath>
#include <cstdio>
#include <limits>
#include <memory>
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

// String view of a JsValue with JS interpolation semantics.
static std::string sv(const JsValue& v)
{
    return morph::js_to_string(v).value;
}

static std::string num_str(double d)
{
    return JsNumber(d).as_string();
}

static void testNumberToString()
{
    CHECK(num_str(0.1) == "0.1", "0.1 stringifies shortest");
    CHECK(num_str(1e21) == "1e+21", "1e21 uses exponential");
    CHECK(num_str(1e20) == "100000000000000000000", "1e20 stays plain");
    CHECK(num_str(5e-7) == "5e-7", "5e-7 uses exponential");
    CHECK(num_str(1e-6) == "0.000001", "1e-6 stays plain");
    CHECK(num_str(-0.0) == "0", "-0 stringifies as 0");
    CHECK(num_str(std::nan("")) == "NaN", "NaN stringifies");
    CHECK(num_str(-std::numeric_limits<double>::infinity()) == "-Infinity",
          "-Infinity stringifies");
    CHECK(num_str(123.0) == "123", "integral double stays integral");
}

static void testToFixed()
{
    CHECK(JsNumber(1.005).toFixed(2).value == "1.00", "1.005 is 1.00499.. at 2 digits");
    CHECK(JsNumber(2.5).toFixed(0).value == "3", "ties round away from zero");
    CHECK(JsNumber(-2.5).toFixed(0).value == "-3", "negative ties round away");
    CHECK(JsNumber(0.5).toFixed(0).value == "1", "0.5 rounds to 1");
    CHECK(JsNumber(1.25).toFixed(1).value == "1.3", "1.25 to 1 digit");
    CHECK(JsNumber(1.35).toFixed(1).value == "1.4", "1.35 is above the tie in binary");
    CHECK(JsNumber(1e21).toFixed(2).value == "1e+21", ">=1e21 falls back to toString");
    CHECK(JsNumber(0.0).toFixed(2).value == "0.00", "zero keeps fraction zeros");
    CHECK(JsNumber(-0.0).toFixed(2).value == "0.00", "negative zero has no sign");
    CHECK(JsNumber(-0.4).toFixed(0).value == "-0", "rounded-to-zero keeps sign");
    CHECK(JsNumber(5).toFixed().value == "5", "no-arg toFixed is 0 digits");
}

static void testPrecisionFormats()
{
    CHECK(JsNumber(123.456).toPrecision(4).value == "123.5", "toPrecision rounds");
    CHECK(JsNumber(100).toPrecision(1).value == "1e+2", "toPrecision exponential");
    CHECK(JsNumber(0).toPrecision(1).value == "0", "zero precision 1");
    CHECK(JsNumber(0).toPrecision(3).value == "0.00", "zero precision 3");
    CHECK(JsNumber(5).toPrecision().value == "5", "no-arg toPrecision is toString");
    CHECK(JsNumber(12345).toPrecision(2).value == "1.2e+4", "toPrecision e >= sig");
    CHECK(JsNumber(0.000123).toPrecision(2).value == "0.00012", "toPrecision small");
    CHECK(JsNumber(0.00000123).toPrecision(2).value == "0.0000012",
          "toPrecision e = -6 stays plain");
    CHECK(JsNumber(123456).toExponential(2).value == "1.23e+5", "toExponential frac");
    CHECK(JsNumber(0.000123).toExponential().value == "1.23e-4",
          "no-arg toExponential shortest");
    CHECK(JsNumber(0).toExponential().value == "0e+0", "zero exponential");
    CHECK(JsNumber(0).toExponential(2).value == "0.00e+0", "zero with fraction");
    CHECK(JsNumber(999).toExponential(1).value == "1.0e+3",
          "mantissa carry bumps exponent");
    CHECK(JsNumber(123.456).toExponential(0).value == "1e+2", "zero fraction digits");
    CHECK(JsNumber(123456).toExponential().value == "1.23456e+5",
          "shortest mantissa round-trips");
}

static void testRangeErrors()
{
#if defined(__cpp_exceptions)
    try
    {
        (void)JsNumber(2.5).toFixed(200);
        CHECK(false, "toFixed(200) throws");
    }
    catch (const JsValue& e)
    {
        CHECK(sv(e["name"]) == "RangeError", "toFixed(200) RangeError");
    }
    try
    {
        (void)JsNumber(0).toExponential(200);
        CHECK(false, "toExponential(200) throws even at zero");
    }
    catch (const JsValue& e)
    {
        CHECK(sv(e["name"]) == "RangeError", "toExponential(200) RangeError");
    }
    try
    {
        (void)JsNumber(5).toExponential(-1);
        CHECK(false, "toExponential(-1) throws");
    }
    catch (const JsValue& e)
    {
        CHECK(sv(e["name"]) == "RangeError", "toExponential(-1) RangeError");
    }
    try
    {
        (void)JsNumber(5).toPrecision(0);
        CHECK(false, "toPrecision(0) throws");
    }
    catch (const JsValue& e)
    {
        CHECK(sv(e["name"]) == "RangeError", "toPrecision(0) RangeError");
    }
    try
    {
        (void)JsNumber(0).toPrecision(200);
        CHECK(false, "toPrecision(200) throws");
    }
    catch (const JsValue& e)
    {
        CHECK(sv(e["name"]) == "RangeError", "toPrecision(200) RangeError");
    }
#endif
}

static void testConversions()
{
    CHECK(morph::js_to_string().value.empty(), "String() is empty");
    CHECK(sv(JsValue(42)) == "42", "String(42)");
    CHECK(morph::js_to_string(JsValue(JsArray{1, 2, 3})).value == "1,2,3",
          "String(array) joins with commas");
    CHECK(morph::js_to_string(JsValue(JsArray{1, JsArray{2, 3}})).value == "1,2,3",
          "nested arrays join flat");
    CHECK(sv(JsValue(JsArray{JsValue(JsNull{}), JsValue(JsUndefined{}), JsValue(1)})) == ",,1",
          "null/undefined elements join empty");

    CHECK(morph::js_to_number().as_string() == "0", "Number() is 0");
    CHECK(morph::js_to_number(JsValue("")).as_string() == "0", "Number('') is 0");
    CHECK(morph::js_to_number(JsValue(" ")).as_string() == "0", "Number(' ') is 0");
    CHECK(morph::js_to_number(JsValue("0x10")).as_string() == "16", "hex literal");
    CHECK(morph::js_to_number(JsValue("0b101")).as_string() == "5", "binary literal");
    CHECK(morph::js_to_number(JsValue("0o17")).as_string() == "15", "octal literal");
    CHECK(morph::js_to_number(JsValue("3.14")).as_string() == "3.14", "decimal parse");
    CHECK(std::isnan(morph::js_to_number(JsValue("abc")).as_double()), "garbage is NaN");
    CHECK(morph::js_to_number(JsValue(JsNull{})).as_string() == "0", "null is 0");
    CHECK(std::isnan(morph::js_to_number(JsValue(JsUndefined{})).as_double()),
          "undefined is NaN");
    CHECK(morph::js_to_number(JsValue(JsArray{})).as_string() == "0", "empty array is 0");
    CHECK(morph::js_to_number(JsValue(JsArray{5})).as_string() == "5", "single item array");
    CHECK(morph::js_to_number(JsValue(JsArray{JsArray{5}})).as_string() == "5",
          "nested single item array");
    CHECK(std::isnan(morph::js_to_number(JsValue(JsArray{1, 2})).as_double()),
          "multi item array is NaN");
    CHECK(morph::js_to_number(JsValue("  42  ")).as_string() == "42", "trims whitespace");
    CHECK(morph::js_to_number(JsValue("1e3")).as_string() == "1000", "exponent text");

    CHECK(morph::js_to_boolean() == false, "Boolean() is false");
    CHECK(morph::js_to_boolean(JsValue("")) == false, "empty string falsy");
    CHECK(morph::js_to_boolean(JsValue("x")) == true, "non-empty string truthy");
    CHECK(morph::js_to_boolean(JsValue(0)) == false, "zero falsy");
    CHECK(morph::js_to_boolean(morph::js_to_number(JsValue("abc"))) == false, "NaN falsy");
    CHECK(morph::js_to_boolean(JsValue(JsUndefined{})) == false, "undefined falsy");
    CHECK(morph::js_to_boolean(JsValue(JsNull{})) == false, "null falsy");
    CHECK(morph::js_to_boolean(JsValue(JsArray{})) == true, "empty array truthy");
    CHECK(morph::js_to_boolean(JsBoolean(true)) == true, "JsBoolean true");
    CHECK(morph::js_to_boolean(JsBoolean(false)) == false, "JsBoolean false");
    CHECK(morph::js_to_boolean(JsNumber(0)) == false, "JsNumber zero");
    CHECK(morph::js_to_boolean(JsString("")) == false, "JsString empty");
    CHECK(morph::js_to_boolean(JsArray{}) == true, "JsArray truthy");
    CHECK(morph::js_to_boolean(JsObject{}) == true, "JsObject truthy");
    CHECK(morph::js_to_boolean(JsNull{}) == false, "JsNull falsy");
    CHECK(morph::js_to_boolean(JsUndefined{}) == false, "JsUndefined falsy");
    CHECK(morph::js_to_boolean(std::string_view("")) == false, "empty string_view falsy");
    CHECK(morph::js_to_boolean(std::string_view("x")) == true, "string_view truthy");
    CHECK(morph::js_to_boolean(std::nan("")) == false, "native NaN falsy");
    CHECK(morph::js_to_boolean(0.5) == true, "native fraction truthy");

    struct Bare {};
    struct ExplicitBool
    {
        explicit operator bool() const { return false; }
    };
    CHECK(morph::js_to_boolean(Bare{}) == true, "bare object truthy");
    CHECK(morph::js_to_boolean(ExplicitBool{}) == false, "explicit bool conversion used");

    CHECK(morph::js_is_nullish(JsValue(JsNull{})) == true, "null is nullish");
    CHECK(morph::js_is_nullish(JsValue(JsUndefined{})) == true, "undefined is nullish");
    CHECK(morph::js_is_nullish(JsValue(0)) == false, "zero is not nullish");
    CHECK(morph::js_is_nullish(JsValue("")) == false, "empty string is not nullish");
    CHECK(morph::js_is_nullish(JsValue(JsArray{})) == false, "empty array is not nullish");
    CHECK(morph::js_is_nullish(std::string("")) == false, "native empty string is not nullish");
    CHECK(morph::js_is_nullish(0) == false, "native zero is not nullish");
}

static void testParseFunctions()
{
    CHECK(morph::js_parse_int(JsValue("42px")).as_string() == "42", "parseInt stops at junk");
    CHECK(morph::js_parse_int(JsValue("101"), 2).as_string() == "5", "parseInt radix 2");
    CHECK(morph::js_parse_int(JsValue("0x1F")).as_string() == "31", "parseInt hex prefix");
    CHECK(morph::js_parse_int(JsValue("08")).as_string() == "8", "legacy octal lookalike");
    CHECK(morph::js_parse_int(JsValue("z"), 36).as_string() == "35", "parseInt radix 36");
    CHECK(std::isnan(morph::js_parse_int(JsValue("")).as_double()), "parseInt empty is NaN");
    CHECK(morph::js_parse_int(JsValue("12.9")).as_string() == "12", "parseInt truncates");
    CHECK(morph::js_parse_int(JsValue("+5")).as_string() == "5", "parseInt plus sign");
    CHECK(morph::js_parse_int(JsValue("-7")).as_string() == "-7", "parseInt minus sign");
    CHECK(morph::js_parse_float(JsValue("3.14abc")).as_string() == "3.14",
          "parseFloat stops at junk");
    CHECK(morph::js_parse_float(JsValue(".5")).as_string() == "0.5", "parseFloat leading dot");
    CHECK(morph::js_parse_float(JsValue("1e3x")).as_string() == "1000", "parseFloat exponent");
    CHECK(morph::js_parse_float(JsValue("Infinity")).as_double() ==
              std::numeric_limits<double>::infinity(),
          "parseFloat Infinity");
    CHECK(std::isnan(morph::js_parse_float(JsValue("abc")).as_double()),
          "parseFloat garbage is NaN");
}

static void testPredicates()
{
    CHECK(morph::js_is_finite(morph::js_to_number(JsValue(1))) == true, "isFinite(1)");
    CHECK(morph::js_is_finite(morph::js_to_number(
              std::numeric_limits<double>::infinity())) == false,
          "isFinite(Infinity)");
    CHECK(morph::js_is_finite(JsValue("1")) == false, "isFinite does not coerce");
    CHECK(morph::js_is_nan(morph::js_to_number(JsValue("abc"))) == true, "isNaN(NaN)");
    CHECK(morph::js_is_nan(morph::js_to_number(JsValue(1))) == false, "isNaN(1)");
    CHECK(morph::js_is_nan(JsValue("x")) == false, "isNaN does not coerce");
    CHECK(morph::js_is_integer(morph::js_to_number(JsValue(1.5))) == false, "isInteger(1.5)");
    CHECK(morph::js_is_integer(morph::js_to_number(JsValue(2))) == true, "isInteger(2)");
    CHECK(morph::js_is_integer(morph::js_to_number(JsValue(-0.0))) == true, "isInteger(-0)");
}

static void testIsArray()
{
    CHECK(morph::js_is_array(JsValue(JsArray{})) == true, "isArray on JsValue array");
    CHECK(morph::js_is_array(JsArray{}) == true, "isArray on JsArray");
    std::shared_ptr<JsArray> pa = std::make_shared<JsArray>(JsArray{1});
    CHECK(morph::js_is_array(pa) == true, "isArray on shared_ptr<JsArray>");
    CHECK(morph::js_is_array(JsValue("x")) == false, "isArray on string");
    CHECK(morph::js_is_array(42) == false, "isArray on number");
}

static void testArrayMethods()
{
    JsArray a{1, 2, 3};
    CHECK(a.join(JsValue("-")).value == "1-2-3", "join with separator");
    CHECK(a.join().value == "1,2,3", "join default separator");
    CHECK((JsArray{JsValue(JsNull{}), JsValue(1)}.join(JsValue("-")).value == "-1"),
          "null joins empty");
    CHECK((JsArray{JsArray{1, 2}, 3}.join(JsValue("|")).value == "1,2|3"),
          "nested array element joins with comma");
    CHECK(a.toString().value == "1,2,3", "array toString");

    CHECK(a.slice(1).join().value == "2,3", "slice from index");
    CHECK(a.slice(-2).join().value == "2,3", "slice negative start");
    CHECK(a.slice(1, 2).join().value == "2", "slice range");
    CHECK(a.slice(5).length() == 0, "slice past end is empty");
    CHECK(a.length() == 3, "slice does not mutate");

    CHECK(a.concat(JsArray{4}).join().value == "1,2,3,4", "concat array");
    CHECK(a.concat({5, 6}).join().value == "1,2,3,5,6", "concat values");
    CHECK(a.concat(JsArray{JsArray{4, 5}}).join().value == "1,2,3,4,5",
          "concat spreads one level");
    std::shared_ptr<JsArray> pa = std::make_shared<JsArray>(JsArray{4});
    CHECK(a.concat(pa).join().value == "1,2,3,4", "concat shared_ptr array");

    CHECK(a.includes(JsValue(2)) == true, "includes found");
    CHECK(a.includes(JsValue(9)) == false, "includes missing");
    CHECK(a.includes(JsValue(2), JsValue(-2)) == true, "includes negative from");
    CHECK(a.includes(JsValue(2), JsValue(2)) == false, "includes from past hit");
    CHECK(a.includes(JsValue("2")) == false, "includes is strict");
    CHECK(a.indexOf(JsValue(3)) == 2, "indexOf found");
    CHECK(a.indexOf(JsValue(9)) == -1, "indexOf missing");
    CHECK(a.indexOf(JsValue(1), JsValue(1)) == -1, "indexOf from");
    JsArray r{1, 2, 1};
    CHECK(r.lastIndexOf(JsValue(1)) == 2, "lastIndexOf found");
    CHECK(r.lastIndexOf(JsValue(1), JsValue(1)) == 0, "lastIndexOf from");

    CHECK(sv(a.at(-1)) == "3", "at negative");
    CHECK(a.at(9).is_undefined(), "at out of range is undefined");
    CHECK(a.at(-4).is_undefined(), "at too negative is undefined");

    JsArray rev{1, 2, 3};
    rev.reverse();
    CHECK(rev.join().value == "3,2,1", "reverse mutates in place");

    CHECK(JsValue("abc").includes(JsValue("b")) == true, "JsValue string includes");
    CHECK(JsValue("abc").includes(JsValue("d")) == false, "JsValue string includes miss");
}

static void testArrayCallbacks()
{
    JsArray a{3, 1, 2};
    CHECK(morph::js_array_map(a, [](auto x) { return x * 2; }).join().value == "6,2,4",
          "map untyped callback");
    CHECK(morph::js_array_map(a, [](auto x, auto i) { return JsValue(i) + x; }).join().value ==
              "3,2,4",
          "map callback receives index");
    CHECK(morph::js_array_map(a, [](int64_t x) { return x + 1; }).join().value == "4,2,3",
          "map typed numeric callback");
    CHECK(morph::js_array_filter(a, [](auto x) { return JsNumber(x).as_int() % 2 == 1; })
              .join()
              .value == "3,1",
          "filter keeps matching items");

    JsValue seen = JsValue(0);
    (void)morph::js_array_for_each(a, [&](auto x) { seen = seen + x; });
    CHECK(sv(seen) == "6", "forEach visits every item");
    CHECK(morph::js_array_for_each(a, [](auto) {}).is_undefined(), "forEach returns undefined");

    CHECK(sv(morph::js_array_reduce(a, [](auto acc, auto x) { return acc + x; }, 0)) == "6",
          "reduce with initial value");
    CHECK(sv(morph::js_array_reduce(a, [](auto acc, auto x) { return acc + x; })) == "6",
          "reduce without initial uses first item");
    CHECK(morph::js_array_reduce(JsArray{}, [](auto acc, auto x) { return acc + x; })
              .is_undefined(),
          "reduce empty without initial is undefined");
    CHECK(sv(morph::js_array_reduce(a, [](auto acc, auto x) { return acc + x; }, 10)) == "16",
          "reduce starts from the initial value");

    CHECK(sv(morph::js_array_find(a, [](auto x) { return JsNumber(x).as_int() > 1; })) == "3",
          "find returns first match");
    CHECK(morph::js_array_find(a, [](auto x) { return JsNumber(x).as_int() > 9; })
              .is_undefined(),
          "find miss is undefined");
    CHECK(morph::js_array_find_index(a, [](auto x) { return JsNumber(x).as_int() > 1; }) == 0,
          "findIndex returns index");
    CHECK(morph::js_array_find_index(a, [](auto x) { return JsNumber(x).as_int() > 9; }) == -1,
          "findIndex miss is -1");
    CHECK(morph::js_array_some(a, [](auto x) { return JsNumber(x).as_int() > 2; }) == true,
          "some true");
    CHECK(morph::js_array_every(a, [](auto x) { return JsNumber(x).as_int() > 2; }) == false,
          "every false");

    CHECK(morph::js_array_sort(JsArray{10, 2, 1}).join().value == "1,10,2",
          "sort default is lexicographic");
    CHECK(morph::js_array_sort(JsArray{10, 2, 1},
                               [](auto x, auto y)
                               { return JsNumber(x).as_int() - JsNumber(y).as_int(); })
              .join()
              .value == "1,2,10",
          "sort numeric comparator");
    JsArray alias = a;
    (void)morph::js_array_sort(alias, [](auto x, auto y) { return JsNumber(x).as_int() -
                                                               JsNumber(y).as_int(); });
    CHECK(a.join().value == "1,2,3", "sort mutates the shared array");

    JsArray vector_sorted = JsArray{9, 3};
    std::vector<int64_t> native{9, 3, 5};
    morph::js_array_sort(native);
    CHECK(native == std::vector<int64_t>({3, 5, 9}), "sort vector in place");
    CHECK(morph::js_array_map(native, [](auto x) { return x; }).join().value == "3,5,9",
          "map accepts a native vector");

    JsArray spliced = morph::js_array_splice(vector_sorted, 1, 1, {7, 8});
    CHECK(spliced.join().value == "3", "splice returns removed items");
    CHECK(vector_sorted.join().value == "9,7,8", "splice inserts items");
    JsArray tail = morph::js_array_splice(vector_sorted, -2);
    CHECK(tail.join().value == "7,8", "splice negative start removes to end");
    CHECK(vector_sorted.join().value == "9", "splice tail mutates");

    JsArray queue{1, 2, 3};
    CHECK(sv(morph::js_array_shift(queue)) == "1", "shift returns first");
    CHECK(queue.join().value == "2,3", "shift mutates");
    CHECK(morph::js_array_unshift(queue, {9, 8}) == 4, "unshift returns new length");
    CHECK(queue.join().value == "9,8,2,3", "unshift inserts in order");
    CHECK(morph::js_array_push(queue, {5, 4}) == 6, "push multi-arg returns length");
    CHECK(queue.join().value == "9,8,2,3,5,4", "push multi-arg appends");
    CHECK(morph::js_array_push(queue, JsArray{6, 7}) == 8, "push array overload appends");
    CHECK(sv(morph::js_array_pop(queue)) == "7", "pop returns last");

    JsArray filled = morph::js_array_fill(JsArray{1, 2, 3, 4}, 0, 1, 3);
    CHECK(filled.join().value == "1,0,0,4", "fill range");
    CHECK(morph::js_array_fill(JsArray{1, 2}, 9, -1).join().value == "1,9",
          "fill negative start");

    CHECK(morph::js_array_flat(JsArray{JsArray{1, JsArray{2}}, JsArray{3}}).join().value ==
              "1,2,3",
          "flat defaults to one level");
    CHECK(morph::js_array_flat(JsArray{JsArray{1, JsArray{2}}, JsArray{3}}, 2).join().value ==
              "1,2,3",
          "flat depth two");
    CHECK(morph::js_array_flat_map(JsArray{1, 2}, [](auto x) { return JsArray{x, x}; })
              .join()
              .value == "1,1,2,2",
          "flatMap flattens one level");
}

static void testObjectMethods()
{
    JsObject one;
    one.set("x", JsValue(9));
    CHECK(JsValue(one).keys().size() == 1 && JsValue(one).keys()[0] == "x", "Object.keys");
    CHECK(JsValue(one).values().join().value == "9", "Object.values");
    CHECK(JsValue(one).entries().join(JsValue(";")).value == "x,9", "Object.entries");

    // JS OwnPropertyKeys order: insertion order, with array-index keys
    // first in ascending numeric order.
    JsObject two{{"b", JsValue(1)}, {"a", JsValue(2)}};
    CHECK(JsValue(two).keys() == std::vector<std::string>({"b", "a"}),
          "keys keep insertion order");
    CHECK(JsValue(two).sorted_keys() == std::vector<std::string>({"a", "b"}),
          "sorted_keys sorts explicitly");
    CHECK(JsValue(two).values().join().value == "1,2", "values follow insertion order");
    CHECK(JsValue(two).entries().join(JsValue(";")).value == "b,1;a,2",
          "entries follow insertion order");
    CHECK(sv(morph::json_stringify(JsValue(two))) == "{\"b\":1,\"a\":2}",
          "stringify follows insertion order");

    JsObject ordered;

    ordered.set("b", JsValue(1));
    ordered.set("2", JsValue(2));
    ordered.set("1", JsValue(3));
    ordered.set("a", JsValue(4));
    ordered.set("01", JsValue(5));
    ordered.set("-1", JsValue(6));
    CHECK(JsValue(ordered).keys() ==
              std::vector<std::string>({"1", "2", "b", "a", "01", "-1"}),
          "array-index keys enumerate first and ascending");
    CHECK(sv(morph::json_stringify(JsValue(ordered))) ==
              "{\"1\":3,\"2\":2,\"b\":1,\"a\":4,\"01\":5,\"-1\":6}",
          "stringify uses OwnPropertyKeys order");

    // JS drops undefined-valued properties from objects but renders them
    // as null inside arrays (the array case is pinned above).
    JsObject undefined_value{{"a", JsValue(1)}, {"b", JsValue(JsUndefined{})}};
    CHECK(sv(morph::json_stringify(JsValue(undefined_value))) == "{\"a\":1}",
          "undefined object properties are omitted");
}

static void testArrayHoles()
{
    JsArray holes = morph::js_array_literal({1, JsHole{}, 3});
    CHECK(holes.length() == 3, "holes keep array length");
    CHECK(holes[1].is_hole(), "elision stores a hole marker");
    CHECK(sv(holes[1]) == "undefined", "hole reads as undefined");
    CHECK(morph::js_array_map(holes, [](auto x) { return x * 2; }).join().value == "2,,6",
          "map preserves holes");
    CHECK(morph::js_array_filter(holes, [](auto) { return true; }).join().value == "1,3",
          "filter skips holes");
    int visits = 0;
    (void)morph::js_array_for_each(holes, [&](auto) { ++visits; });
    CHECK(visits == 2, "forEach skips holes");
    CHECK(sv(morph::js_array_reduce(holes, [](auto a, auto b) { return a + b; })) == "4",
          "reduce skips holes");
    CHECK(sv(morph::js_array_reduce(holes, [](auto a, auto b) { return a + b; }, 0)) == "4",
          "reduce with initial skips holes");
    CHECK(holes.indexOf(JsValue(JsUndefined{})) == -1, "indexOf skips holes");
    CHECK(holes.lastIndexOf(JsValue(JsUndefined{})) == -1, "lastIndexOf skips holes");
    CHECK(holes.includes(JsValue(JsUndefined{})) == true,
          "includes treats a hole as undefined");
    CHECK(morph::js_array_find_index(holes, [](auto x) { return x.is_undefined(); }) == 1,
          "findIndex visits holes as undefined");
    CHECK(sv(morph::json_stringify(JsValue(holes))) == "[1,null,3]",
          "JSON renders holes as null");

    JsArray sorted = morph::js_array_literal({JsHole{}, 3, JsHole{}, 1});
    CHECK(morph::js_array_sort(sorted).join().value == "1,3,,",
          "sort moves holes to the end");
    CHECK(morph::js_array_flat(holes).join().value == "1,3", "flat removes holes");
    CHECK(holes.concat(JsArray{4, JsHole{}, 6}).join().value == "1,,3,4,,6",
          "concat preserves holes");

    // `push` and iterable construction densify holes to undefined, like
    // `Array.from` and `[...arr]`.
    JsArray pushed;
    pushed.push(JsValue(JsHole{}));
    CHECK(pushed.length() == 1 && pushed[0].is_undefined(), "push densifies a hole");
    CHECK(morph::js_array_from(JsValue(holes)).join().value == "1,,3",
          "Array.from keeps length");
    CHECK(morph::js_array_map(morph::js_array_from(JsValue(holes)), [](auto, auto i) { return i; })
              .join()
              .value == "0,1,2",
          "Array.from densifies holes for iteration");

    // Object.keys/values/entries expose present indices only.
    CHECK(morph::js_object_keys(JsValue(holes)).join().value == "0,2",
          "Object.keys skips holes");
    CHECK(morph::js_object_values(JsValue(holes)).join().value == "1,3",
          "Object.values skips holes");
    CHECK(morph::js_array_map(morph::js_object_entries(JsValue(holes)), [](auto e) { return e.join(":"); })
              .join()
              .value == "0:1,2:3",
          "Object.entries skips holes");
    CHECK(morph::js_for_in_hole(holes[1]), "for-in hole predicate");
    CHECK(!morph::js_for_in_hole(holes[0]), "for-in dense predicate");
}

static void testUtf16Strings()
{
    // Lone surrogate halves survive slicing and compare equal to a
    // literal written with the same escape.
    const std::string astral = "a\xF0\x9F\x98\x80" "b"; // a😀b
    CHECK(morph::utf16::length(astral) == 4, "astral string length is UTF-16 units");
    CHECK(morph::utf16::slice(astral, 1, 2) ==
              std::string("\xED\xA0\xBD"),
          "slice can return a lone high surrogate");
    CHECK(morph::utf16::slice(astral, 2, 3) ==
              std::string("\xED\xB8\x80"),
          "slice can return a lone low surrogate");
    CHECK(morph::utf16::slice(astral, 1, 3) == std::string("\xF0\x9F\x98\x80"),
          "slice joins a surrogate pair");
}

static void testObjectHoleValues()
{
    JsArray holes = morph::js_array_literal({7, JsHole{}, 9});
    CHECK(morph::js_object_values(JsValue(holes)).join().value == "7,9",
          "Object.values skips holes");
}

static void testCollections()
{
    morph::Map map;
    map.set("a", 1).set("b", 2).set("a", 3);
    CHECK(map.size() == 2, "Map.set updates an existing key");
    CHECK(sv(map.get("a")) == "3", "Map.set returns a chainable reference");
    CHECK(map.keys().join().value == "a,b", "Map insertion order");
    CHECK(map.entries()[0].join(":").value == "a:3", "Map entries pair keys");

    std::string map_log;
    map.forEach([&](const JsValue& value, const JsValue& key)
                { map_log += sv(key) + ":" + sv(value) + ","; });
    CHECK(map_log == "a:3,b:2,", "Map.forEach receives value and key");

    // A callback that removes and adds entries must not invalidate the
    // iteration. JS visits entries present at visit time; additions seen
    // later in the live queue are visited.
    morph::Map live;
    live.set("a", 1).set("b", 2);
    std::string live_log;
    live.forEach([&](const JsValue& value, const JsValue& key) {
        live_log += sv(key) + ":" + sv(value) + ",";
        if (sv(key) == "a")
        {
            (void)live.remove("b");
            live.set("c", 3);
        }
    });
    CHECK(live_log == "a:1,c:3,", "Map.forEach survives mutation during iteration");

    morph::Set set;
    set.add(1).add(2).add(2);
    CHECK(set.size() == 2, "Set.add deduplicates and chains");
    CHECK(set.keys().join().value == "1,2", "Set insertion order");

    morph::Set live_set;
    live_set.add(1).add(2).add(3);
    std::string set_log;
    live_set.forEach([&](const JsValue& value) {
        set_log += sv(value) + ",";
        if (value == 1)
        {
            (void)live_set.remove(2);
            live_set.add(4);
        }
    });
    CHECK(set_log == "1,3,4,", "Set.forEach survives mutation during iteration");
}

static void testJson()
{
    JsValue parsed = morph::json_parse("{\"x\":1,\"y\":[2,3]}");
    CHECK(sv(morph::json_stringify(parsed)) == "{\"x\":1,\"y\":[2,3]}", "round trip");
    CHECK(sv(morph::json_stringify(JsValue(0.1))) == "0.1", "shortest number text");
    CHECK(sv(morph::json_stringify(JsValue(1e21))) == "1e+21", "exponent number text");
    CHECK(sv(morph::json_stringify(JsValue(-0.0))) == "0", "-0 stringifies as 0");
    CHECK((sv(morph::json_stringify(JsValue(JsArray{JsValue(1), JsValue(JsUndefined{})}))) ==
              "[1,null]"),
          "undefined array element is null");
    CHECK(morph::json_stringify(JsValue(JsUndefined{})).is_undefined(),
          "top-level undefined yields undefined");
    CHECK(sv(morph::json_stringify(JsValue("a\"b\n"))) == "\"a\\\"b\\n\"", "escapes");
    CHECK(sv(morph::json_stringify(JsValue(true))) == "true", "booleans");
    CHECK(sv(morph::json_stringify(JsValue(JsNull{}))) == "null", "null");

    CHECK(morph::json_parse("true").truthy() == true, "parse true");
    CHECK(sv(morph::json_parse("1.5e3")) == "1500", "parse exponent number");
    CHECK(sv(morph::json_parse("\"hi\"")) == "hi", "parse string");
    CHECK(sv(morph::json_parse("-3")) == "-3", "parse negative int");
    CHECK(morph::json_parse("null").is_null(), "parse null");
    CHECK(sv(morph::json_parse("\"\\u0041\"")) == "A", "parse unicode escape");
    CHECK(sv(morph::json_parse("\"\\ud83d\\ude00\"")) == "\xF0\x9F\x98\x80",
          "parse surrogate pair to UTF-8");
    CHECK(sv(morph::json_parse("[1] ")) == "1", "trailing whitespace ok");

#if defined(__cpp_exceptions)
    try
    {
        (void)morph::json_parse("{bad}");
        CHECK(false, "parse {bad} throws");
    }
    catch (const JsValue& e)
    {
        CHECK(sv(e["name"]) == "SyntaxError", "parse {bad} SyntaxError");
    }
    try
    {
        (void)morph::json_parse("01");
        CHECK(false, "parse 01 throws");
    }
    catch (const JsValue& e)
    {
        CHECK(sv(e["name"]) == "SyntaxError", "parse 01 SyntaxError");
    }
    try
    {
        (void)morph::json_parse("[1,");
        CHECK(false, "parse [1, throws");
    }
    catch (const JsValue& e)
    {
        CHECK(sv(e["name"]) == "SyntaxError", "parse [1, SyntaxError");
    }
#endif
}

static void testMath()
{
    using namespace morph::js_math;
    CHECK(sv(max({1, 9, 3})) == "9", "max over list");
    CHECK(sv(min({1, 9, 3})) == "1", "min over list");
    CHECK(sv(max({})) == "-Infinity", "empty max");
    CHECK(sv(min({})) == "Infinity", "empty min");
    CHECK(sv(max({1, std::nan("")})) == "NaN", "NaN poisons max");
    CHECK(sv(abs(JsValue(-5))) == "5", "abs int");
    CHECK(sv(abs(JsValue(-5.5))) == "5.5", "abs double");
    CHECK(sv(abs(JsValue("-3"))) == "3", "abs coerces strings");
    CHECK(sv(abs(JsValue("x"))) == "NaN", "abs garbage is NaN");
    CHECK(sv(floor(JsValue(2.9))) == "2", "floor");
    CHECK(sv(floor(JsValue(-2.1))) == "-3", "floor negative");
    CHECK(sv(ceil(JsValue(2.1))) == "3", "ceil");
    CHECK(sv(ceil(JsValue(-2.9))) == "-2", "ceil negative");
    CHECK(sv(round(JsValue(2.5))) == "3", "round half up");
    CHECK(sv(round(JsValue(-2.5))) == "-2", "round half toward +inf");
    CHECK(sv(round(JsValue(-0.5))) == "0", "round -0.5 is zero");
    CHECK(sv(pow(JsValue(2), JsValue(10))) == "1024", "pow");
    CHECK(sv(pow(JsValue(2), JsValue(-1))) == "0.5", "pow negative exponent");
    CHECK(sv(pow(JsValue(-1), JsValue(0.5))) == "NaN", "pow fractional NaN");
    CHECK(sv(sqrt(JsValue(2))) == "1.4142135623730951", "sqrt shortest form");
    CHECK(sv(sqrt(JsValue(-1))) == "NaN", "sqrt negative is NaN");
    CHECK(sv(sqrt(JsValue(16))) == "4", "sqrt perfect square");

    CHECK(sv(trunc(JsValue(1.9))) == "1", "trunc positive");
    CHECK(sv(trunc(JsValue(-1.9))) == "-1", "trunc negative");
    CHECK(sv(trunc(JsValue("x"))) == "NaN", "trunc garbage is NaN");
    CHECK(sv(sign(JsValue(-3))) == "-1", "sign negative");
    CHECK(sv(sign(JsValue(0))) == "0", "sign zero");
    CHECK(std::signbit(sign(JsValue(-0.0)).as_double()), "sign preserves -0");
    CHECK(sv(sign(JsValue(std::nan("")))) == "NaN", "sign NaN");
    CHECK(sv(cbrt(JsValue(27))) == "3", "cbrt");
    CHECK(sv(cbrt(JsValue(-8))) == "-2", "cbrt negative");
    CHECK(sv(exp(JsValue(0))) == "1", "exp zero");
    CHECK(sv(expm1(JsValue(0))) == "0", "expm1 zero");
    CHECK(sv(log(JsValue(1))) == "0", "log one");
    CHECK(sv(log(JsValue(0))) == "-Infinity", "log zero");
    CHECK(sv(log2(JsValue(8))) == "3", "log2");
    CHECK(sv(log10(JsValue(1000))) == "3", "log10");
    CHECK(sv(log1p(JsValue(0))) == "0", "log1p zero");
    CHECK(sv(sin(JsValue(0))) == "0", "sin zero");
    CHECK(sv(cos(JsValue(0))) == "1", "cos zero");
    CHECK(sv(tan(JsValue(0))) == "0", "tan zero");
    CHECK(sv(asin(JsValue(1))) == "1.5707963267948966", "asin one");
    CHECK(sv(acos(JsValue(1))) == "0", "acos one");
    CHECK(sv(atan(JsValue(1))) == "0.7853981633974483", "atan one");
    CHECK(sv(sinh(JsValue(0))) == "0", "sinh zero");
    CHECK(sv(cosh(JsValue(0))) == "1", "cosh zero");
    CHECK(sv(tanh(JsValue(0))) == "0", "tanh zero");
    CHECK(sv(fround(JsValue(1.1))) == "1.100000023841858", "fround float32");
    CHECK(sv(atan2(JsValue(1), JsValue(1))) == "0.7853981633974483", "atan2");
    CHECK(sv(atan2(JsValue(0), JsValue(-0.0))) == "3.141592653589793", "atan2 signed zero");
    CHECK(sv(hypot({})) == "0", "hypot empty");
    CHECK(sv(hypot({3, 4})) == "5", "hypot 3-4-5");
    CHECK(sv(hypot({3, 4, 12})) == "13", "hypot three args");
    CHECK(sv(hypot({std::numeric_limits<double>::infinity(), std::nan("")})) == "Infinity",
          "hypot infinity beats NaN");
    CHECK(sv(hypot({std::nan(""), 1})) == "NaN", "hypot NaN");

    const double r = morph::js_math::random().as_double();
    CHECK(r >= 0.0 && r < 1.0, "random in [0,1)");
    CHECK(num_str(PI) == "3.141592653589793", "PI constant");
    CHECK(num_str(E) == "2.718281828459045", "E constant");
    CHECK(num_str(LN2) == "0.6931471805599453", "LN2 constant");
    CHECK(num_str(LN10) == "2.302585092994046", "LN10 constant");
    CHECK(num_str(LOG2E) == "1.4426950408889634", "LOG2E constant");
    CHECK(num_str(LOG10E) == "0.4342944819032518", "LOG10E constant");
    CHECK(num_str(SQRT1_2) == "0.7071067811865476", "SQRT1_2 constant");
    CHECK(num_str(SQRT2) == "1.4142135623730951", "SQRT2 constant");

    // Spread lowerings: Math.max(...arr) and mutated (shared_ptr) bindings.
    CHECK(sv(max(JsArray{4, 1, 7})) == "7", "max single-spread form");
    std::shared_ptr<JsArray> sp = std::make_shared<JsArray>(JsArray{4, 1, 7});
    CHECK(sv(max(sp)) == "7", "max spread over shared_ptr array");
    CHECK(sv(min(sp)) == "1", "min spread over shared_ptr array");
}

static void testDate()
{
    // Construction and TimeClip. The test script runs with TZ=UTC so local
    // getters and multi-argument construction are deterministic.
    CHECK(morph::Date().getTime().as_double() > 0.0, "Date() is now");
    CHECK(morph::Date(JsValue(0)).getTime().as_double() == 0.0, "epoch milliseconds");
    CHECK(morph::Date(JsValue(1.9)).getTime().as_double() == 1.0, "positive ms truncates");
    CHECK(morph::Date(JsValue(-1.9)).getTime().as_double() == -1.0, "negative ms truncates");
    CHECK(
        morph::Date(JsValue(-1)).toISOString().value == "1969-12-31T23:59:59.999Z",
        "negative time ISO");
    CHECK(
        morph::Date(JsValue(86400000)).toISOString().value == "1970-01-02T00:00:00.000Z",
        "one day ISO");
    CHECK(
        morph::Date(JsValue(8.64e15)).toISOString().value == "+275760-09-13T00:00:00.000Z",
        "expanded positive year ISO");
    CHECK(
        morph::Date(JsValue(-8.64e15)).toISOString().value == "-271821-04-20T00:00:00.000Z",
        "expanded negative year ISO");
    CHECK(std::isnan(morph::Date(JsValue(8.64e15 + 1.0)).getTime().as_double()), "time clip max");
    CHECK(
        std::isnan(morph::Date(JsValue(JsUndefined{})).getTime().as_double()),
        "undefined invalid");
    CHECK(morph::Date(JsValue(JsNull{})).getTime().as_double() == 0.0, "null is epoch");
    CHECK(morph::Date(JsValue(true)).getTime().as_double() == 1.0, "true is 1ms");

    // ISO parsing: date-only is UTC; datetime without an offset is local.
    CHECK(
        morph::Date::parse(JsValue("2020-01-02")).as_double() == 1577923200000.0,
        "parse date-only UTC");
    CHECK(
        morph::Date::parse(JsValue("2020-01-02T03:04:05.006Z")).as_double() == 1577934245006.0,
        "parse zoned datetime");
    CHECK(
        morph::Date::parse(JsValue("2020-01-02T03:04:05.006+02:30")).as_double() ==
            1577925245006.0,
        "parse offset datetime");
    CHECK(
        morph::Date::parse(JsValue("2020-01-02T03:04:05.006")).as_double() == 1577934245006.0,
        "parse local datetime");
    CHECK(
        morph::Date::parse(JsValue("2019-02-29")).as_double() == 1551398400000.0,
        "day overflow normalizes");
    CHECK(
        morph::Date::parse(JsValue("2020-04-31")).as_double() == 1588291200000.0,
        "month-end overflow normalizes");
    CHECK(std::isnan(morph::Date::parse(JsValue("2020-13-01")).as_double()), "bad month");
    CHECK(std::isnan(morph::Date::parse(JsValue("2020-01-32")).as_double()), "bad day");
    CHECK(std::isnan(morph::Date::parse(JsValue("nope")).as_double()), "bad text");

    const morph::Date parsed = morph::Date(JsValue("2020-01-02T03:04:05.006Z"));
    CHECK(parsed.getTime().as_double() == 1577934245006.0, "getTime");
    CHECK(parsed.valueOf().as_double() == 1577934245006.0, "valueOf");
    CHECK(parsed.getUTCFullYear().as_double() == 2020.0, "getUTCFullYear");
    CHECK(parsed.getUTCMonth().as_double() == 0.0, "getUTCMonth");
    CHECK(parsed.getUTCDate().as_double() == 2.0, "getUTCDate");
    CHECK(parsed.getUTCDay().as_double() == 4.0, "getUTCDay");
    CHECK(parsed.getUTCHours().as_double() == 3.0, "getUTCHours");
    CHECK(parsed.getUTCMinutes().as_double() == 4.0, "getUTCMinutes");
    CHECK(parsed.getUTCSeconds().as_double() == 5.0, "getUTCSeconds");
    CHECK(parsed.getUTCMilliseconds().as_double() == 6.0, "getUTCMilliseconds");
    CHECK(parsed.getFullYear().as_double() == 2020.0, "getFullYear");
    CHECK(parsed.getMonth().as_double() == 0.0, "getMonth");
    CHECK(parsed.getDate().as_double() == 2.0, "getDate");
    CHECK(parsed.getDay().as_double() == 4.0, "getDay");
    CHECK(parsed.getHours().as_double() == 3.0, "getHours");
    CHECK(parsed.getMinutes().as_double() == 4.0, "getMinutes");
    CHECK(parsed.getSeconds().as_double() == 5.0, "getSeconds");
    CHECK(parsed.getMilliseconds().as_double() == 6.0, "getMilliseconds");

    const morph::Date invalid = morph::Date(JsValue("nope"));
    CHECK(std::isnan(invalid.getTime().as_double()), "invalid getTime NaN");
    CHECK(std::isnan(invalid.getFullYear().as_double()), "invalid local getter NaN");
    CHECK(std::isnan(invalid.getUTCDay().as_double()), "invalid UTC getter NaN");

    // Multi-argument construction is local time; 0-99 maps to 1900-1999.
    CHECK(
        morph::Date({JsValue(2021), JsValue(5), JsValue(15), JsValue(10), JsValue(20),
                     JsValue(30), JsValue(400)})
                .toISOString()
                .value == "2021-06-15T10:20:30.400Z",
        "multi-argument local construction");
    CHECK(
        morph::Date({JsValue(99), JsValue(0), JsValue(1)}).getUTCFullYear().as_double() == 1999.0,
        "two-digit year maps to 1900s");
    CHECK(
        morph::Date({JsValue(2021), JsValue(12), JsValue(1)}).toISOString().value ==
            "2022-01-01T00:00:00.000Z",
        "month rollover");
    CHECK(
        morph::Date({JsValue(2021), JsValue(-1), JsValue(1)}).toISOString().value ==
            "2020-12-01T00:00:00.000Z",
        "negative month rollover");
    CHECK(
        morph::Date({JsValue(2021), JsValue(0), JsValue(32)}).toISOString().value ==
            "2021-02-01T00:00:00.000Z",
        "day rollover");
    CHECK(
        morph::Date({JsValue(2021), JsValue(0), JsValue(1), JsValue(25)}).toISOString().value ==
            "2021-01-02T01:00:00.000Z",
        "hour rollover");
    CHECK(
        std::isnan(morph::Date({JsValue(2021), JsValue(0), JsValue(1),
                                JsValue(std::numeric_limits<double>::quiet_NaN())})
                       .getTime()
                       .as_double()),
        "NaN part invalid");

    const double now = morph::Date::now().as_double();
    CHECK(now > 0.0, "Date.now positive");
    CHECK(now == std::trunc(now), "Date.now integral");

#if defined(__cpp_exceptions)
    try
    {
        (void)invalid.toISOString();
        CHECK(false, "invalid toISOString throws");
    }
    catch (const JsValue& e)
    {
        CHECK(sv(e["name"]) == "RangeError", "invalid toISOString RangeError");
    }
#endif
}

static void testLateValueOperators()
{
    // `let x;` starts as undefined, then holds any JS value.
    JsValue x;
    CHECK(sv(x) == "undefined", "late value starts undefined");
    CHECK(sv(morph::js_late_add(x, JsValue(1.0))) == "NaN", "undefined + 1 is NaN");
    CHECK(sv(morph::js_late_sub(x, JsValue(1.0))) == "NaN", "undefined - 1 is NaN");

    x = 5;
    CHECK(sv(morph::js_late_add(x, JsValue(1.0))) == "6", "late number add");
    CHECK(sv(morph::js_late_sub(x, JsValue(2.0))) == "3", "late number subtract");
    CHECK(sv(morph::js_late_mul(x, JsValue(3.0))) == "15", "late number multiply");
    CHECK(sv(morph::js_late_div(x, JsValue(2.0))) == "2.5", "late number divide");
    CHECK(sv(morph::js_late_mod(x, JsValue(2.0))) == "1", "late number mod");

    // Strings keep concat for `+` and coerce with ToNumber for arithmetic.
    JsValue s = JsString("hi");
    CHECK(sv(morph::js_late_add(s, JsValue("!"))) == "hi!", "late string concat");
    CHECK(sv(morph::js_late_add(JsValue("5"), JsValue(2))) == "52", "numeric string + number concatenates");
    CHECK(sv(morph::js_late_sub(JsValue("5"), JsValue(2))) == "3", "numeric string - number");
    CHECK(sv(morph::js_late_mul(JsValue("5"), JsValue(2))) == "10", "numeric string * number");
    CHECK(sv(morph::js_late_div(JsValue("5"), JsValue(2))) == "2.5", "numeric string / number");
    CHECK(sv(morph::js_late_add(JsValue(true), JsValue(1))) == "2", "boolean + number");
    CHECK(sv(morph::js_late_add(JsValue(JsNull{}), JsValue(1))) == "1", "null + number");

    // Operator overloads generated for late-value expressions.
    JsValue y = 5;
    y++;
    CHECK(sv(y) == "6", "postfix increment");
    ++y;
    CHECK(sv(y) == "7", "prefix increment");
    y += JsValue(3);
    CHECK(sv(y) == "10", "compound add");
    y *= JsValue(2);
    CHECK(sv(y) == "20", "compound multiply");
    y -= JsValue(5);
    CHECK(sv(y) == "15", "compound subtract");
    y /= JsValue(3);
    CHECK(sv(y) == "5", "compound divide");
    y %= JsValue(3);
    CHECK(sv(y) == "2", "compound mod");
    CHECK(sv(-y) == "-2", "unary minus");
    CHECK(sv(~y) == "-3", "bitwise not");
    CHECK(sv(y & 1) == "0", "bitwise and with literal");
    CHECK(sv(y | 8) == "10", "bitwise or with literal");
    CHECK(sv(y ^ 3) == "1", "bitwise xor with literal");
    CHECK(sv(y << 2) == "8", "shift left");

    JsValue str = JsString("hello");
    CHECK(str.toUpperCase().value == "HELLO", "string method on late value");
    CHECK(str.startsWith(JsString("he")), "startsWith on late value");
    CHECK(str.endsWith(JsString("lo")), "endsWith on late value");
    CHECK(!str.startsWith(JsString("x")), "startsWith false on late value");
    JsValue arr = JsArray{1, 2, 3};
    CHECK(arr.includes(JsValue(2)), "includes on late array");
    CHECK(arr.length() == 3, "length on late array");
}

int main()
{
    testNumberToString();
    testToFixed();
    testPrecisionFormats();
    testRangeErrors();
    testConversions();
    testParseFunctions();
    testPredicates();
    testIsArray();
    testArrayMethods();
    testArrayCallbacks();
    testObjectMethods();
    testArrayHoles();
    testUtf16Strings();
    testObjectHoleValues();
    testCollections();
    testJson();
    testMath();
    testLateValueOperators();
    std::printf("[js-types-test] %d checks, %d failures\n", checks, failures);
    return failures == 0 ? 0 : 1;
}
