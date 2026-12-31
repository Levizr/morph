#pragma once
#include <variant>
#include <string>
#include <string_view>
#include <functional>
#include <memory>
#include <tuple>
#include <type_traits>
#include <utility>
#include <vector>
#include <cstddef>
#include <cstdint>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <algorithm>
#include "js_number.h"
#include "js_boolean.h"
#include "js_string.h"
#include "js_array.h"
#include "js_object.h"
#include "js_constructor.h"

// ── Helper types ──

struct JsValue;

// JS function values are type-erased shared callables. A shared
// implementation pointer keeps captures alive through copies (object
// fields, array elements, spreads) and needs no RTTI. Calls pass the JS
// `this` value separately from the argument list: arrows ignore it,
// function expressions and object methods bind it to `_jsThis`.
class JsFunction {
public:
    using Args = std::vector<JsValue>;
    using Callable = std::function<JsValue(const JsValue&, const Args&)>;

    JsFunction() = default;
    explicit JsFunction(Callable fn);

    JsValue call(const JsValue& thisArg, const Args& args) const;

    /// Copies share the implementation pointer, matching JS function
    /// identity (`f === f`).
    const void* identity() const { return callable_.get(); }
    explicit operator bool() const { return callable_ && *callable_; }

private:
    std::shared_ptr<Callable> callable_;
};

struct JsUndefined {
    bool operator==(const JsUndefined&) const { return true; }
    bool operator!=(const JsUndefined&) const { return false; }
};
// An array elision (`[1, , 3]`). Holes are invisible to JS code — reads
// coerce to undefined — but array iteration algorithms must skip them
// (map/filter/forEach/reduce/indexOf) while others preserve them (slice,
// concat, sort-to-end). Keeping the marker inside the backing vector is
// the only way to express that distinction.
struct JsHole {
    bool operator==(const JsHole&) const { return true; }
    bool operator!=(const JsHole&) const { return false; }
};
struct JsNull {
    bool operator==(const JsNull&) const { return true; }
    bool operator!=(const JsNull&) const { return false; }
};

// JsString forward-declared operator+ with number:
// Implemented after JsValue is complete

// ── JsValue: top-level variant ──

// Array string keys (JS semantics, never throws): canonical all-digit
// keys are indices — a lone "0" is index 0, but "01" is a named
// property (ToString(ToUint32("01")) is "1", not "01"). Capped,
// bounds-checked by the caller. "", "-1", "1.5" are never indices.
static bool array_key_index(const std::string& key, size_t& idx) {
    if (key.empty()) return false;
    if (key.size() > 1 && key[0] == '0') return false;
    size_t v = 0;
    for (unsigned char c : key) {
        if (c < '0' || c > '9') return false;
        v = v * 10 + (size_t)(c - '0');
        if (v >= (size_t)INT64_MAX) return false;
    }
    idx = v;
    return true;
}

struct JsValue {
    std::variant<
        JsUndefined,
        JsHole,
        JsNull,
        JsBoolean,
        JsNumber,
        JsString,
        JsArray,
        JsObject,
        JsFunction,
        JsConstructor
    > inner;

    JsValue() : inner(JsUndefined{}) {}
    JsValue(JsUndefined v) : inner(v) {}
    JsValue(JsHole v) : inner(v) {}
    JsValue(JsNull v) : inner(v) {}
    JsValue(JsBoolean v) : inner(v) {}
    JsValue(JsNumber v) : inner(v) {}
    JsValue(JsString v) : inner(v) {}
    JsValue(JsArray v) : inner(v) {}
    JsValue(JsObject v) : inner(v) {}
    JsValue(JsFunction v) : inner(v) {}
    JsValue(JsConstructor v) : inner(std::move(v)) {}

    // Implicit from primitives
    JsValue(bool v) : inner(JsBoolean(v)) {}
    JsValue(int v) : inner(JsNumber(v)) {}
    JsValue(int64_t v) : inner(JsNumber(v)) {}
    JsValue(double v) : inner(JsNumber(v)) {}
    JsValue(const char* v) : inner(JsString(v)) {}
    JsValue(const std::string& v) : inner(JsString(v)) {}

    // ── Type checks ──

    bool is_undefined() const { return std::holds_alternative<JsUndefined>(inner); }
    bool is_hole() const { return std::holds_alternative<JsHole>(inner); }
    bool is_null() const { return std::holds_alternative<JsNull>(inner); }
    bool is_boolean() const { return std::holds_alternative<JsBoolean>(inner); }
    bool is_number() const { return std::holds_alternative<JsNumber>(inner); }
    bool is_string() const { return std::holds_alternative<JsString>(inner); }
    bool is_array() const { return std::holds_alternative<JsArray>(inner); }
    bool is_object() const { return std::holds_alternative<JsObject>(inner); }
    bool is_function() const { return std::holds_alternative<JsFunction>(inner); }
    bool is_constructor() const { return std::holds_alternative<JsConstructor>(inner); }

    // ── JS typeof ──

    std::string typeof_() const {
        if (is_undefined()) return "undefined";
        if (is_null()) return "object";
        if (is_boolean()) return "boolean";
        if (is_number()) return "number";
        if (is_string()) return "string";
        if (is_array()) return "object";  // JS: typeof [] === "object"
        if (is_object()) return "object";
        if (is_function()) return "function";
        if (is_constructor()) return "function";
        return "undefined";
    }

    // ── Truthy / Falsy ──

    bool truthy() const {
        if (is_undefined() || is_null()) return false;
        if (is_boolean()) return std::get<JsBoolean>(inner).value;
        if (is_number()) {
            auto& n = std::get<JsNumber>(inner);
            if (n.is_int()) return std::get<int64_t>(n.value) != 0;
            if (n.is_big()) return true;  // big non-zero string = truthy
            double d = n.as_double();
            return d != 0.0 && d == d;  // NaN is falsy
        }
        if (is_string()) return !std::get<JsString>(inner).empty();
        // Objects are always truthy in JS, empty arrays included.
        if (is_array()) return true;
        if (is_object()) return true;
        if (is_function()) return true;
        if (is_constructor()) return true;
        return false;
    }

    explicit operator bool() const { return truthy(); }
    bool operator!() const { return !truthy(); }

    // ── Total coercions (never throw; unconvertible types yield zero values)
    //
    // Numbers and booleans convert freely; strings convert only via
    // as_string (a string is never silently parsed as a number — that
    // hides caller bugs). Used by route prop extraction and any future
    // dynamic reads; copies of JsArray/JsObject share (no deep copy).

    int64_t as_int() const {
        if (is_number()) return std::get<JsNumber>(inner).as_int();
        if (is_boolean()) return std::get<JsBoolean>(inner).value ? 1 : 0;
        return 0;
    }

    double as_double() const {
        if (is_number()) return std::get<JsNumber>(inner).as_double();
        if (is_boolean()) return std::get<JsBoolean>(inner).value ? 1.0 : 0.0;
        return 0.0;
    }

    bool as_bool() const { return truthy(); }

    std::string as_string() const {
        if (is_string()) return std::get<JsString>(inner).value;
        if (is_number()) return std::get<JsNumber>(inner).as_string();
        if (is_boolean()) return std::get<JsBoolean>(inner).value ? "true" : "false";
        if (is_null()) return "null";
        if (is_constructor()) return std::get<JsConstructor>(inner).name;
        return "";
    }

    JsArray as_array() const {
        if (is_array()) return std::get<JsArray>(inner);
        return JsArray{};
    }

    JsObject as_object() const {
        if (is_object()) return std::get<JsObject>(inner);
        return JsObject{};
    }

    // ── Equality (JS == semantics simplified) ──

    bool operator==(const JsValue& o) const {
        // A hole reads as undefined; `[,][0] === undefined`.
        if (is_hole()) return o.is_undefined() || o.is_hole();
        if (o.is_hole()) return is_undefined();
        if (is_number() && o.is_number()) {
            return std::get<JsNumber>(inner) == std::get<JsNumber>(o.inner);
        }
        if (is_string() && o.is_string()) {
            return std::get<JsString>(inner) == std::get<JsString>(o.inner);
        }
        if (is_boolean() && o.is_boolean()) {
            return std::get<JsBoolean>(inner) == std::get<JsBoolean>(o.inner);
        }
        // Object/array comparison: same identity (shared_ptr comparison)
        if (is_object() && o.is_object()) {
            return std::get<JsObject>(inner).properties
                == std::get<JsObject>(o.inner).properties;
        }
        if (is_array() && o.is_array()) {
            return std::get<JsArray>(inner).elements
                == std::get<JsArray>(o.inner).elements;
        }
        if (is_function() && o.is_function()) {
            return std::get<JsFunction>(inner).identity()
                == std::get<JsFunction>(o.inner).identity();
        }
        if (is_constructor() && o.is_constructor()) {
            return std::get<JsConstructor>(inner) == std::get<JsConstructor>(o.inner);
        }
        if (is_null() && o.is_null()) return true;
        if (is_undefined() && o.is_undefined()) return true;
        return false;
    }

    bool operator!=(const JsValue& o) const { return !(*this == o); }

    // ── Strict equality (===) ──

    bool strict_eq(const JsValue& o) const {
        return operator==(o);  // simplified: same as == for now
    }

    // ── Property access (delegates to JsObject/JsArray) ──

    JsValue get(const std::string& key) const {
        if (is_object()) return std::get<JsObject>(inner).get(key);
        return JsValue(JsUndefined{});
    }

    JsValue get(int64_t idx) const {
        if (is_array()) return std::get<JsArray>(inner)[idx];
        if (is_object()) return std::get<JsObject>(inner).get(std::to_string(idx));
        return JsValue(JsUndefined{});
    }

    JsValue operator[](const std::string& key) const {
        if (is_object()) return std::get<JsObject>(inner).get(key);
        if (is_array()) return std::get<JsArray>(inner)[key];
        return JsValue(JsUndefined{});
    }

    JsValue operator[](int64_t idx) const {
        return get(idx);
    }

    // Non-const access: returns mutable reference for chained mutation (obj["a"]["b"] = v)
    JsValue& operator[](const std::string& key) {
        if (is_object()) return std::get<JsObject>(inner)[key];
        if (is_array()) return std::get<JsArray>(inner)[key];
        return get_mutable_dummy();
    }

    JsValue& operator[](int64_t idx) {
        if (is_array()) return std::get<JsArray>(inner)[idx];
        if (is_object()) return std::get<JsObject>(inner)[std::to_string(idx)];
        return get_mutable_dummy();
    }

    // ── Function call ──

    JsValue operator()(JsValue thisArg) const;
    template <typename... Args>
    JsValue operator()(const JsValue& thisArg, Args&&... args) const;

    // ── Length ──

    size_t length() const {
        if (is_string()) return std::get<JsString>(inner).length();
        if (is_array()) return std::get<JsArray>(inner).length();
        if (is_object()) {
            // Array-like objects (RegExp.exec results) expose `length` as a
            // numeric property; absent or non-numeric values read as 0.
            JsValue value = std::get<JsObject>(inner).get("length");
            if (value.is_number()) {
                int64_t length = value.as_int();
                return length > 0 ? static_cast<size_t>(length) : 0;
            }
        }
        return 0;
    }
    size_t size() const { return length(); }

    // ── String method forwarding (fast-path: single branch, no string dispatch) ──

    JsString toUpperCase() const {
        if (is_string()) return std::get<JsString>(inner).toUpperCase();
        return JsString();
    }
    JsString toLowerCase() const {
        if (is_string()) return std::get<JsString>(inner).toLowerCase();
        return JsString();
    }
    JsString trim() const {
        if (is_string()) return std::get<JsString>(inner).trim();
        return JsString();
    }
    JsString charAt(int64_t idx) const {
        if (is_string()) return std::get<JsString>(inner).charAt(idx);
        return JsString();
    }
    int64_t indexOf(const JsString& sub, int64_t from = 0) const {
        if (is_string()) return std::get<JsString>(inner).indexOf(sub, from);
        return -1;
    }
    JsString substring(int64_t start, int64_t end = -1) const {
        if (is_string()) return std::get<JsString>(inner).substring(start, end);
        return JsString();
    }
    JsString slice(int64_t start, int64_t end = -1) const {
        if (is_string()) return std::get<JsString>(inner).slice(start, end);
        return JsString();
    }
    JsString replace(const JsString& search, const JsString& replacement) const {
        if (is_string()) return std::get<JsString>(inner).replace(search, replacement);
        return JsString();
    }
    bool startsWith(const JsString& prefix) const {
        return startsWith(prefix, 0);
    }
    bool startsWith(const JsString& prefix, int64_t position) const {
        if (!is_string()) return false;
        const auto& s = std::get<JsString>(inner).value;
        const int64_t len = morph::utf16::length(s);
        int64_t start = position < 0 ? 0 : position;
        if (start > len) start = len;
        const int64_t prefix_len = morph::utf16::length(prefix.value);
        if (start + prefix_len > len) return false;
        return morph::utf16::index_of(s, prefix.value, start) == start;
    }
    bool endsWith(const JsString& suffix) const {
        if (!is_string()) return false;
        return endsWith(suffix, morph::utf16::length(std::get<JsString>(inner).value));
    }
    bool endsWith(const JsString& suffix, int64_t end_position) const {
        if (!is_string()) return false;
        const auto& s = std::get<JsString>(inner).value;
        const int64_t len = morph::utf16::length(s);
        int64_t end = end_position < 0 ? 0 : end_position;
        if (end > len) end = len;
        const int64_t suffix_len = morph::utf16::length(suffix.value);
        if (suffix_len > end) return false;
        return morph::utf16::index_of(s, suffix.value, end - suffix_len) == end - suffix_len;
    }
    std::vector<JsString> split(const JsString& delim) const {
        if (is_string()) return std::get<JsString>(inner).split(delim);
        return {};
    }

    // ── toString: delegates to inner type ──

    JsString toString() const {
        if (is_undefined() || is_hole()) return JsString("undefined");
        if (is_null()) return JsString("null");
        if (is_boolean()) return std::get<JsBoolean>(inner).toString();
        if (is_number()) return std::get<JsNumber>(inner).toString();
        if (is_string()) return std::get<JsString>(inner).toString();
        if (is_array()) return JsString("[object Array]");
        if (is_object()) {
            const auto& obj = std::get<JsObject>(inner);
            const JsValue name = obj.get("name");
            const JsValue message = obj.get("message");
            static constexpr const char* error_names[] = {
                "Error", "TypeError", "RangeError", "SyntaxError",
                "ReferenceError", "EvalError", "URIError", "AggregateError"};
            if (name.is_string()) {
                const std::string name_text = name.as_string();
                for (const char* known : error_names) {
                    if (name_text == known) {
                        if (message.is_string() && !message.as_string().empty()) {
                            return JsString(name_text + ": " + message.as_string());
                        }
                        return JsString(name_text);
                    }
                }
            }
            return JsString("[object Object]");
        }
        return JsString("[object Object]");
    }

    // ── String conversion (JS implicit coercion) ──
    // Needed so `setErr(e.message)` / `"" + e` work when the JS value flows
    // into a std::string state. Defined after _js_to_string below.
    operator std::string() const;

    // ── Array method forwarding ──

    void push(const JsValue& item) {
        if (is_array()) std::get<JsArray>(inner).push(item);
    }
    JsValue pop() {
        if (is_array()) return std::get<JsArray>(inner).pop();
        return JsValue(JsUndefined{});
    }
    JsString join() const;
    JsString join(const JsValue& sep) const;
    JsArray concat(std::initializer_list<JsValue> items) const;
    JsArray concat(const JsArray& other) const;
    JsArray concat(const std::shared_ptr<JsArray>& other) const;
    bool includes(const JsValue& item, int64_t from = 0) const;
    bool includes(const JsValue& item, const JsValue& from) const;
    int64_t indexOf(const JsValue& item, int64_t from = 0) const;
    int64_t indexOf(const JsValue& item, const JsValue& from) const;
    int64_t lastIndexOf(const JsValue& item) const;
    int64_t lastIndexOf(const JsValue& item, int64_t from) const;
    int64_t lastIndexOf(const JsValue& item, const JsValue& from) const;
    JsValue at(int64_t idx) const;
    JsValue at(const JsValue& idx) const;
    JsValue at() const;
    JsString toFixed(int64_t digits = 0) const;
    JsString toFixed(const JsValue& digits) const;
    JsString toPrecision() const;
    JsString toPrecision(int64_t sig) const;
    JsString toPrecision(const JsValue& sig) const;
    JsString toExponential() const;
    JsString toExponential(int64_t frac) const;
    JsString toExponential(const JsValue& frac) const;
    JsValue reverse() {
        if (is_array()) {
            std::get<JsArray>(inner).reverse();
            return *this;
        }
        return JsValue(JsUndefined{});
    }

    // ── Object method forwarding ──

    bool has(const std::string& key) const {
        if (is_object()) return std::get<JsObject>(inner).has(key);
        return false;
    }
    std::vector<std::string> keys() const {
        if (is_object()) return std::get<JsObject>(inner).keys();
        return {};
    }
    JsArray values() const;
    JsArray entries() const;

private:
    static JsValue& get_mutable_dummy() {
        static JsValue dummy;
        return dummy;
    }

public:
    // Sorted keys for `for-in` (objects only; anything else enumerates
    // nothing). Same order the old std::map iteration produced.
    std::vector<std::string> sorted_keys() const {
        if (is_object()) return std::get<JsObject>(inner).sorted_keys();
        return {};
    }
};

inline JsFunction::JsFunction(Callable fn)
    : callable_(std::make_shared<Callable>(std::move(fn))) {}

inline JsValue JsFunction::call(const JsValue& thisArg, const Args& args) const {
    if (!callable_ || !*callable_) return JsValue(JsUndefined{});
    return (*callable_)(thisArg, args);
}

inline JsValue JsValue::operator()(JsValue thisArg) const {
    if (is_function()) return std::get<JsFunction>(inner).call(thisArg, {});
    return JsValue(JsUndefined{});
}

/// JS-visible window handle. A `Window` is a number WID at the native
/// boundary, but user code can observe it as a value: `let win;` reads
/// `undefined` until assigned, and later window operations resolve the
/// WID through `window_wid(...)` (see core/window_manager.h). Keeping the
/// JS value authoritative prevents a separate native slot from desyncing
/// after reassignment.
using JsWindowHandle = JsValue;

/// JS-visible late-assigned value (`let x; ... x = ...`). It is a
/// `JsValue` at runtime, so reads before the assignment are `undefined`
/// and the binding can hold any value afterwards. Codegen uses the
/// distinct spelling to pick JS operator overloads instead of the numeric
/// narrowing applied to ordinary `JsValue` locals.
using JsLateValue = JsValue;

namespace morph {

/// The active `new.target`, or `undefined` outside a constructor call.
inline JsValue js_new_target() {
    if (js_new_targets.empty()) return JsValue(JsUndefined{});
    return JsValue(js_new_targets.back());
}

/// Constructor value for class `T` used by identity checks such as
/// `new.target === Foo`. The token is shared with `js_new<T>`.
template <typename T>
JsValue js_constructor_value(const char* name) {
    return JsValue(JsConstructor{js_constructor_token<T>(), name});
}

} // namespace morph

// ── JsString methods that depend on JsValue ──

inline std::vector<JsString> JsString::split(const JsString& delim) const {
    std::vector<JsString> result;
    if (delim.value.empty()) {
        const std::u16string units = morph::utf16::decode(value);
        result.reserve(units.size());
        for (char16_t unit : units) {
            result.push_back(JsString(morph::utf16::encode(std::u16string(1, unit))));
        }
        return result;
    }
    size_t start = 0, end;
    while ((end = value.find(delim.value, start)) != std::string::npos) {
        result.push_back(value.substr(start, end - start));
        start = end + delim.value.length();
    }
    result.push_back(value.substr(start));
    return result;
}

inline JsString::JsString(const JsNumber& num) {
    value = num.as_string();
}

// Throw a catchable RangeError (the translator lowers try/catch to
// catch (JsValue&), so fixtures can assert the error name). Apps that
// call throwing helpers get -fexceptions via the build scan; under
// -fno-exceptions this still compiles (that configuration never calls it).
[[noreturn]] inline void throw_range_error(const char* what) {
#ifdef __cpp_exceptions
    throw JsValue(JsObject{{"name", JsValue("RangeError")}, {"message", JsValue(what)}});
#else
    (void)what;
    std::abort();
#endif
}

// Throw a catchable TypeError. Same contract as throw_range_error: apps
// that can observe the throw get -fexceptions from the build scan.
[[noreturn]] inline void throw_js_type_error(const char* what) {
#ifdef __cpp_exceptions
    throw JsValue(JsObject{{"name", JsValue("TypeError")}, {"message", JsValue(what)}});
#else
    (void)what;
    std::abort();
#endif
}


inline JsString JsNumber::toFixed(int64_t digits) const {
    if (digits < 0 || digits > 100) throw_range_error("toFixed() digits out of range");
    double d = as_double();
    if (!std::isfinite(d) || std::fabs(d) >= 1e21) return as_string();
    return JsString(js_format_fixed(d, (int)digits));
}

inline JsString JsNumber::toPrecision() const { return as_string(); }

inline JsString JsNumber::toPrecision(int64_t sig) const {
    if (sig < 1 || sig > 100) throw_range_error("toPrecision() precision out of range");
    double d = as_double();
    if (!std::isfinite(d)) return as_string();
    if (d == 0.0) {
        if (sig == 1) return JsString("0");
        return JsString("0." + std::string((size_t)sig - 1, '0'));
    }
    bool neg = d < 0;
    double mag = neg ? -d : d;
    int p = (int)sig;
    int64_t e = js_exp10(mag);
    std::string digits;
    if (p <= 18) {
        int64_t ee = e;
        unsigned long long s = js_significand(mag, p, ee);
        e = ee;
        digits = std::to_string(s);
        while ((int)digits.size() < p) digits = "0" + digits;
    } else {
        // Beyond double precision: shortest digits, zero-padded.
        std::string sd;
        int ex = 0;
        js_shortest(mag, sd, ex);
        e = ex;
        digits = sd;
        while ((int)digits.size() < p) digits += '0';
    }
    std::string out = neg ? "-" : "";
    if (e < -6 || e >= sig) {
        out += digits[0];
        if (p > 1) {
            out += '.';
            out += digits.substr(1);
        }
        out += 'e';
        out += e < 0 ? "-" : "+";
        out += std::to_string(e < 0 ? -e : e);
        return JsString(out);
    }
    if (e >= 0) {
        std::string head = digits.substr(0, (size_t)e + 1);
        std::string tail = digits.size() > (size_t)e + 1 ? digits.substr((size_t)e + 1) : "";
        out += head;
        if (!tail.empty()) {
            out += '.';
            out += tail;
        }
        return JsString(out);
    }
    out += "0.";
    out += std::string((size_t)(-e - 1), '0');
    out += digits;
    return JsString(out);
}

inline JsString JsNumber::toExponential() const {
    double d = as_double();
    if (!std::isfinite(d)) return as_string();
    bool neg = d < 0;
    double mag = neg ? -d : d;
    if (mag == 0.0) return JsString("0e+0");
    // Shortest mantissa that round-trips.
    std::string digits;
    int exp10 = 0;
    js_shortest(mag, digits, exp10);
    std::string out = neg ? "-" : "";
    out += digits[0];
    if (digits.size() > 1) {
        out += '.';
        out += digits.substr(1);
    }
    out += 'e';
    out += exp10 < 0 ? "-" : "+";
    out += std::to_string(exp10 < 0 ? -exp10 : exp10);
    return JsString(out);
}

inline JsString JsNumber::toExponential(int64_t frac) const {
    if (frac < 0 || frac > 100) throw_range_error("toExponential() fraction digits out of range");
    double d = as_double();
    if (!std::isfinite(d)) return as_string();
    bool neg = d < 0;
    double mag = neg ? -d : d;
    if (mag == 0.0) {
        std::string m = frac > 0 ? "0." + std::string((size_t)frac, '0') : "0";
        return JsString(std::string(neg ? "-" : "") + m + "e+0");
    }
    int64_t e = js_exp10(mag);
    std::string m = js_format_fixed(mag / std::pow(10.0, (double)e), (int)frac);
    if (m.size() > 2 && m[0] == '1' && m[1] == '0' && m[2] == '.') {
        m = "1." + std::string((size_t)frac, '0');
        ++e;
    } else if (m == "10") {
        m = "1";
        ++e;
    }
    std::string out = neg ? "-" : "";
    out += m;
    out += 'e';
    out += e < 0 ? "-" : "+";
    out += std::to_string(e < 0 ? -e : e);
    return JsString(out);
}

// ── JsNumber assignment/construction from JsValue ──

inline JsNumber& JsNumber::operator=(const JsValue& v) {
    if (v.is_number()) {
        auto& n = std::get<JsNumber>(v.inner);
        if (n.is_int()) value = std::get<int64_t>(n.value);
        else if (n.is_big()) value = std::get<std::string>(n.value);
        else value = std::get<double>(n.value);
    }
    // If not a number, leave as-is (JS allows this loosely)
    return *this;
}

inline JsNumber::JsNumber(const JsValue& v) : value(int64_t(0)) {
    *this = v;
}

// ── JsArray methods that depend on JsValue ──

// From-vector construction (declared in js_array.h): defined here, after
// JsValue is complete, so vector<JsValue>::push_back instantiates soundly
// on every STL (libc++ rejects incomplete-element instantiation eagerly).
template <typename T>
inline JsArray::JsArray(const std::vector<T>& vec) : JsArray()
{
    for (const auto& v : vec)
    {
        elements->push_back(JsValue(v));
    }
}

// Range-for iterators (declared in js_array.h; defined here so
// vector<JsValue>::begin/end instantiate with a complete element type).
inline auto JsArray::begin() const { return elements->begin(); }
inline auto JsArray::end() const { return elements->end(); }
inline auto JsArray::begin() { return elements->begin(); }
inline auto JsArray::end() { return elements->end(); }

inline void JsArray::push(const JsValue& item) {
    // Reading a hole yields undefined, so ordinary push/literal paths must
    // not smuggle the hole marker into a different array.
    elements->push_back(item.is_hole() ? JsValue(JsUndefined{}) : item);
}

inline void JsArray::push_hole() { elements->push_back(JsValue(JsHole{})); }

// JS Array.prototype.slice — copies [start, end) into a new JsArray.
// Negative indices count from the end; end may be omitted (to the end).
inline JsArray JsArray::slice(int64_t start, int64_t end) const {
    int64_t len = (int64_t)elements->size();
    if (start < 0) start = std::max<int64_t>(len + start, 0);
    if (end < 0) end = std::max<int64_t>(len + end, 0);
    end = std::min<int64_t>(end, len);
    if (start >= end) return JsArray{};
    JsArray out;
    out.elements->reserve((size_t)(end - start));
    for (int64_t i = start; i < end; ++i)
        out.elements->push_back((*elements)[(size_t)i]);
    return out;
}

inline JsValue JsArray::pop() {
    if (elements->empty()) return JsValue(JsUndefined{});
    auto back = elements->back();
    elements->pop_back();
    return back;
}

// Recursive join element: null/undefined → "", nested arrays join with
// ",", everything else uses JS string coercion. Mirrors String() on arrays.
static std::string js_join_element(const JsValue& v);

inline JsString JsArray::join(const JsValue& sep) const {
    std::string s = sep.as_string();
    std::string out;
    for (size_t i = 0; i < elements->size(); ++i) {
        if (i > 0) out += s;
        out += js_join_element((*elements)[i]);
    }
    return JsString(out);
}

inline JsString JsArray::join() const { return join(JsValue(",")); }

inline JsArray JsArray::concat(std::initializer_list<JsValue> items) const {
    JsArray out;
    for (const auto& e : *elements) out.elements->push_back(e);
    for (const auto& item : items) {
        if (item.is_array()) {
            for (const auto& e : *std::get<JsArray>(item.inner).elements)
                out.elements->push_back(e);
        } else {
            out.push(item);
        }
    }
    return out;
}

inline JsArray JsArray::concat(const JsArray& other) const {
    JsArray out;
    for (const auto& e : *elements) out.elements->push_back(e);
    for (const auto& e : *other.elements) out.elements->push_back(e);
    return out;
}

inline JsArray JsArray::concat(const std::shared_ptr<JsArray>& other) const {
    if (!other) {
        JsArray out;
        for (const auto& e : *elements) out.elements->push_back(e);
        return out;
    }
    return concat(*other);
}

// SameValueZero: strict equal, or both NaN.
static bool js_same_value_zero(const JsValue& a, const JsValue& b) {
    if (a == b) return true;
    if (a.is_number() && b.is_number()) {
        double x = std::get<JsNumber>(a.inner).as_double();
        double y = std::get<JsNumber>(b.inner).as_double();
        return x != x && y != y;
    }
    return false;
}

inline bool JsArray::includes(const JsValue& item, int64_t from) const {
    int64_t len = (int64_t)elements->size();
    int64_t start = from < 0 ? std::max<int64_t>(len + from, 0) : std::min<int64_t>(from, len);
    for (int64_t i = start; i < len; ++i) {
        if (js_same_value_zero((*elements)[(size_t)i], item)) return true;
    }
    return false;
}

inline int64_t JsArray::indexOf(const JsValue& item, int64_t from) const {
    int64_t len = (int64_t)elements->size();
    int64_t start = from < 0 ? std::max<int64_t>(len + from, 0) : std::min<int64_t>(from, len);
    for (int64_t i = start; i < len; ++i) {
        const JsValue& value = (*elements)[(size_t)i];
        if (value.is_hole()) continue;
        if (value == item) return i;
    }
    return -1;
}

inline int64_t JsArray::lastIndexOf(const JsValue& item) const {
    return lastIndexOf(item, (int64_t)elements->size() - 1);
}

inline int64_t JsArray::lastIndexOf(const JsValue& item, int64_t from) const {
    int64_t len = (int64_t)elements->size();
    if (len == 0) return -1;
    int64_t start = from < 0 ? std::max<int64_t>(len + from, 0) : std::min<int64_t>(from, len - 1);
    for (int64_t i = start; i >= 0; --i) {
        const JsValue& value = (*elements)[(size_t)i];
        if (value.is_hole()) continue;
        if (value == item) return i;
    }
    return -1;
}

inline JsValue JsArray::at(int64_t idx) const {
    int64_t len = (int64_t)elements->size();
    if (idx < 0) idx = len + idx;
    if (idx < 0 || idx >= len) return JsValue(JsUndefined{});
    return (*elements)[(size_t)idx];
}

inline JsArray& JsArray::reverse() {
    std::reverse(elements->begin(), elements->end());
    return *this;
}

inline JsString JsArray::toString() const { return join(JsValue(",")); }

namespace morph::strutil {
inline std::string to_string(const JsArray& a) {
    return a.join(JsValue(",")).value;
}
} // namespace morph::strutil

inline void JsArray::clear() { elements->clear(); }

inline JsValue JsArray::operator[](int64_t idx) const {
    if (idx < 0 || (size_t)idx >= elements->size()) return JsValue(JsUndefined{});
    return (*elements)[idx];
}

inline JsValue& JsArray::operator[](int64_t idx) {
    // JS OOB read returns undefined (no throw, no resize to preserve length for reads).
    // Note: OOB write via `arr[i] = x` will write to a shared undefined singleton (known limitation;
    // no indexed writes in current fixtures). Future: return proxy for full JS write-extend semantics.
    static thread_local JsValue oob_undefined = JsValue(JsUndefined{});
    if (idx < 0 || (size_t)idx >= elements->size()) return oob_undefined;
    return (*elements)[idx];
}

inline JsValue JsArray::operator[](const JsNumber& idx) const {
    return (*this)[idx.as_int()];
}

inline JsValue& JsArray::operator[](const JsNumber& idx) {
    return (*this)[idx.as_int()];
}

inline JsValue JsArray::operator[](const std::string& key) const {
    if (key == "length") return JsValue(JsNumber((int64_t)length()));
    if (key == "raw" && raw_strings) return JsValue(*raw_strings);
    size_t idx = 0;
    if (array_key_index(key, idx)) return (*this)[(int64_t)idx];
    return JsValue(JsUndefined{});
}

inline JsValue& JsArray::operator[](const std::string& key) {
    static thread_local JsValue length_scratch;
    static thread_local JsValue raw_scratch;
    static thread_local JsValue missing;
    if (key == "length") {
        length_scratch = JsValue(JsNumber((int64_t)length()));
        return length_scratch;
    }
    if (key == "raw" && raw_strings) {
        raw_scratch = JsValue(*raw_strings);
        return raw_scratch;
    }
    size_t idx = 0;
    if (array_key_index(key, idx)) return (*this)[(int64_t)idx];
    return missing;
}

// Default constructors live here (not in js_array.h / js_object.h) because
// make_shared<vector<JsValue>> / make_shared<unordered_map<string, JsValue>>
// need a complete JsValue — clang rejects the instantiation from the earlier point.
inline JsArray::JsArray()
    : elements(std::make_shared<std::vector<JsValue>>()) {}

inline size_t JsArray::length() const { return elements->size(); }

inline bool JsArray::empty() const { return elements->empty(); }

inline JsArray JsArray::slice(int64_t start) const {
    return slice(start, (int64_t)elements->size());
}

inline JsArray::JsArray(std::initializer_list<JsValue> init)
    : JsArray() {
    for (const auto& val : init) {
        push(val);
    }
}

// ── JsObject methods that depend on JsValue ──

inline JsValue JsObject::get(const std::string& key) const {
    auto it = properties->find(key);
    if (it != properties->end()) return it->second;
    return JsValue(JsUndefined{});
}

inline void JsObject::set(const std::string& key, const JsValue& val) {
    if (properties->find(key) == properties->end()) order->push_back(key);
    (*properties)[key] = val;
}

inline bool JsObject::erase(const std::string& key) const {
    const bool removed = properties->erase(key) > 0;
    if (removed) {
        order->erase(std::remove(order->begin(), order->end(), key), order->end());
    }
    return removed;
}

inline void JsObject::clear() {
    properties->clear();
    order->clear();
}

inline JsObject::JsObject()
    : properties(std::make_shared<std::unordered_map<std::string, JsValue>>()),
      order(std::make_shared<std::vector<std::string>>()) {}

inline JsObject::JsObject(std::initializer_list<std::pair<const char*, JsValue>> init)
    : JsObject() {
    for (const auto& [key, val] : init) {
        set(key, val);
    }
}

inline bool JsObject::has(const std::string& key) const {
    return properties->find(key) != properties->end();
}

inline JsValue JsObject::operator[](const std::string& key) const {
    return get(key);
}

inline JsValue& JsObject::operator[](const std::string& key) {
    auto it = properties->find(key);
    if (it == properties->end()) {
        order->push_back(key);
        return (*properties)[key];
    }
    return it->second;
}

inline JsValue JsObject::operator[](int64_t key) const {
    return get(std::to_string(key));
}

inline JsValue& JsObject::operator[](int64_t key) {
    return (*this)[std::to_string(key)];
}

inline std::vector<std::string> JsObject::keys() const {
    // Return only keys still present: aliases could have erased directly.
    std::vector<std::string> k;
    k.reserve(order->size());
    for (const auto& key : *order) {
        if (properties->find(key) != properties->end()) k.push_back(key);
    }
    // JS OwnPropertyKeys: array-index keys first in ascending numeric
    // order, then the remaining string keys in insertion order. An index
    // is a canonical integer in [0, 2^32 - 1) (so "01" and "-1" are not).
    auto is_index = [](const std::string& key, uint64_t& value) {
        if (key.empty() || key.size() > 10) return false;
        if (key.size() > 1 && key[0] == '0') return false;
        uint64_t parsed = 0;
        for (char c : key) {
            if (c < '0' || c > '9') return false;
            parsed = parsed * 10 + (uint64_t)(c - '0');
        }
        if (parsed >= 4294967295ULL) return false;
        value = parsed;
        return true;
    };
    std::vector<std::pair<uint64_t, std::string>> indices;
    std::vector<std::string> others;
    for (const auto& key : k) {
        uint64_t value = 0;
        if (is_index(key, value)) {
            indices.emplace_back(value, key);
        } else {
            others.push_back(key);
        }
    }
    if (indices.empty()) return k;
    std::sort(indices.begin(), indices.end(),
              [](const auto& a, const auto& b) { return a.first < b.first; });
    std::vector<std::string> result;
    result.reserve(k.size());
    for (const auto& [_, key] : indices) result.push_back(key);
    for (auto& key : others) result.push_back(std::move(key));
    return result;
}

inline std::vector<std::string> JsObject::sorted_keys() const {
    auto k = keys();
    std::sort(k.begin(), k.end());
    return k;
}

inline JsArray JsObject::values() const {
    JsArray out;
    for (const auto& key : keys()) out.elements->push_back(get(key));
    return out;
}

inline JsArray JsObject::entries() const {
    JsArray out;
    for (const auto& key : keys()) {
        JsArray pair;
        pair.elements->push_back(JsValue(key));
        pair.elements->push_back(get(key));
        out.elements->push_back(JsValue(pair));
    }
    return out;
}

// ── JsValue array/object forwarding (defined after JsArray/JsObject) ──

inline JsString JsValue::join() const {
    if (is_array()) return std::get<JsArray>(inner).join();
    return JsString();
}

inline JsString JsValue::join(const JsValue& sep) const {
    if (is_array()) return std::get<JsArray>(inner).join(sep);
    return JsString();
}

inline JsArray JsValue::concat(std::initializer_list<JsValue> items) const {
    if (is_array()) return std::get<JsArray>(inner).concat(items);
    JsArray out;
    out.elements->push_back(*this);
    return out.concat(items);
}

inline JsArray JsValue::concat(const JsArray& other) const {
    if (is_array()) return std::get<JsArray>(inner).concat(other);
    JsArray out;
    out.elements->push_back(*this);
    for (const auto& e : other) out.elements->push_back(e);
    return out;
}

inline JsArray JsValue::concat(const std::shared_ptr<JsArray>& other) const {
    if (is_array()) return std::get<JsArray>(inner).concat(other);
    JsArray out;
    out.elements->push_back(*this);
    if (other) {
        for (const auto& e : *other) out.elements->push_back(e);
    }
    return out;
}

inline bool JsValue::includes(const JsValue& item, int64_t from) const {
    if (is_array()) return std::get<JsArray>(inner).includes(item, from);
    if (is_string()) {
        if (!item.is_string()) return false;
        if (from < 0) from = 0;
        return morph::utf16::index_of(
                   std::get<JsString>(inner).value, std::get<JsString>(item.inner).value, from)
            != -1;
    }
    return false;
}

inline int64_t JsValue::indexOf(const JsValue& item, int64_t from) const {
    if (is_array()) return std::get<JsArray>(inner).indexOf(item, from);
    if (is_string() && item.is_string()) {
        return morph::utf16::index_of(
            std::get<JsString>(inner).value, std::get<JsString>(item.inner).value, from);
    }
    return -1;
}

inline int64_t JsValue::lastIndexOf(const JsValue& item) const {
    if (is_array()) return std::get<JsArray>(inner).lastIndexOf(item);
    if (is_string() && item.is_string()) {
        return morph::utf16::last_index_of(
            std::get<JsString>(inner).value, std::get<JsString>(item.inner).value);
    }
    return -1;
}

inline int64_t JsValue::lastIndexOf(const JsValue& item, int64_t from) const {
    if (is_array()) return std::get<JsArray>(inner).lastIndexOf(item, from);
    if (is_string() && item.is_string()) {
        return morph::utf16::last_index_of(
            std::get<JsString>(inner).value, std::get<JsString>(item.inner).value, from);
    }
    return -1;
}

inline JsValue JsValue::at(int64_t idx) const {
    if (is_array()) return std::get<JsArray>(inner).at(idx);
    return JsValue(JsUndefined{});
}

inline JsArray JsValue::values() const {
    if (is_object()) return std::get<JsObject>(inner).values();
    return JsArray{};
}

inline JsArray JsValue::entries() const {
    if (is_object()) return std::get<JsObject>(inner).entries();
    return JsArray{};
}

// ── Helper: convert any JsValue to its JS string representation ──

static std::string _js_to_string(const JsValue& v) {
    if (v.is_undefined()) return "undefined";
    if (v.is_null()) return "null";
    if (v.is_boolean()) return std::get<JsBoolean>(v.inner).value ? "true" : "false";
    if (v.is_number()) return std::get<JsNumber>(v.inner).as_string();
    if (v.is_string()) return std::get<JsString>(v.inner).value;
    if (v.is_array()) return "[object Array]";
    if (v.is_object()) return v.toString().value;
    if (v.is_function()) return "function";
    if (v.is_constructor()) return std::get<JsConstructor>(v.inner).name;
    return "undefined";
}

// Recursive join element for Array join/String(array): null/undefined
// vanish, nested arrays join with ",", everything else coerces.
static std::string js_join_element(const JsValue& v) {
    if (v.is_undefined() || v.is_hole() || v.is_null()) return "";
    if (v.is_array()) {
        const auto& arr = std::get<JsArray>(v.inner);
        std::string out;
        for (size_t i = 0; i < arr.length(); ++i) {
            if (i > 0) out += ",";
            out += js_join_element(arr[(int64_t)i]);
        }
        return out;
    }
    return _js_to_string(v);
}

inline JsValue::operator std::string() const {
    return _js_to_string(*this);
}

// ── JsValue + JsValue (JS semantics: string concat if either is string) ──

inline JsValue operator+(const JsValue& a, const JsValue& b) {
    if (a.is_string() || b.is_string()) {
        return JsValue(JsString(_js_to_string(a) + _js_to_string(b)));
    }
    if (a.is_number() && b.is_number()) {
        return JsValue(std::get<JsNumber>(a.inner) + std::get<JsNumber>(b.inner));
    }
    return JsValue(JsUndefined{});
}

inline JsString operator+(const JsString& a, const char* b) {
    return a.value + b;
}
inline JsString operator+(const char* a, const JsString& b) {
    return a + b.value;
}
inline JsString operator+(const JsString& a, const JsNumber& b) {
    return a.value + b.as_string();
}
inline JsString operator+(const JsNumber& a, const JsString& b) {
    return a.as_string() + b.value;
}
// int overloads to resolve ambiguity between JsNumber, JsValue, and int64_t
inline JsString operator+(const JsString& a, int b) {
    return a.value + std::to_string(b);
}
inline JsString operator+(int a, const JsString& b) {
    return std::to_string(a) + b.value;
}
// int64_t overloads — codegen emits (int64_t)(x.length()) etc.; without these,
// JsString + int64_t is ambiguous between the int and JsValue overloads
inline JsString operator+(const JsString& a, int64_t b) {
    return a.value + std::to_string(b);
}
inline JsString operator+(int64_t a, const JsString& b) {
    return std::to_string(a) + b.value;
}

// JsString + JsValue (disambiguate from JsValue+JsValue via implicit conversion)
inline JsString operator+(const JsString& a, const JsValue& b) {
    return a.value + _js_to_string(b);
}
inline JsString operator+(const JsValue& a, const JsString& b) {
    return _js_to_string(a) + b.value;
}
// string-literal + JsValue (`"" + payload.message`): without these the
// literal converts equally well to JsString and JsValue, so overload
// resolution is ambiguous and the expression does not compile.
inline JsString operator+(const char* a, const JsValue& b) {
    return std::string(a) + _js_to_string(b);
}
inline JsString operator+(const JsValue& a, const char* b) {
    return _js_to_string(a) + std::string(b);
}
inline JsString operator+(const std::string& a, const JsValue& b) {
    return a + _js_to_string(b);
}
inline JsString operator+(const JsValue& a, const std::string& b) {
    return _js_to_string(a) + b;
}

// ── JsValue arithmetic (extract numbers, fall back to undefined) ──

inline JsValue operator/(const JsValue& a, const JsValue& b) {
    if (a.is_number() && b.is_number())
        return JsValue(std::get<JsNumber>(a.inner) / std::get<JsNumber>(b.inner));
    return JsValue(JsUndefined{});
}
inline JsValue operator-(const JsValue& a, const JsValue& b) {
    if (a.is_number() && b.is_number())
        return JsValue(std::get<JsNumber>(a.inner) - std::get<JsNumber>(b.inner));
    return JsValue(JsUndefined{});
}
inline JsValue operator*(const JsValue& a, const JsValue& b) {
    if (a.is_number() && b.is_number())
        return JsValue(std::get<JsNumber>(a.inner) * std::get<JsNumber>(b.inner));
    return JsValue(JsUndefined{});
}
inline JsValue operator%(const JsValue& a, const JsValue& b) {
    if (a.is_number() && b.is_number())
        return JsValue(std::get<JsNumber>(a.inner) % std::get<JsNumber>(b.inner));
    return JsValue(JsUndefined{});
}

// ── JsValue comparison with primitives ──

inline bool operator>=(const JsValue& a, int64_t b) {
    return a.is_number() && std::get<JsNumber>(a.inner).as_int() >= b;
}
inline bool operator<=(const JsValue& a, int64_t b) {
    return a.is_number() && std::get<JsNumber>(a.inner).as_int() <= b;
}
inline bool operator>(const JsValue& a, int64_t b) {
    return a.is_number() && std::get<JsNumber>(a.inner).as_int() > b;
}
inline bool operator<(const JsValue& a, int64_t b) {
    return a.is_number() && std::get<JsNumber>(a.inner).as_int() < b;
}
inline bool operator==(const JsValue& a, int64_t b) {
    return a.is_number() && std::get<JsNumber>(a.inner).as_int() == b;
}

// ── JsValue +-*/% with primitive types ──

inline JsValue operator/(const JsValue& a, int64_t b) { return a / JsValue(b); }
inline JsValue operator*(const JsValue& a, int64_t b) { return a * JsValue(b); }
inline JsValue operator-(const JsValue& a, int64_t b) { return a - JsValue(b); }
inline JsValue operator+(const JsValue& a, int64_t b) { return a + JsValue(b); }
inline JsValue operator%(const JsValue& a, int64_t b) { return a % JsValue(b); }
inline JsValue operator+(int64_t a, const JsValue& b) { return JsValue(a) + b; }
inline JsValue operator%(int64_t a, const JsValue& b) { return JsValue(a) % b; }
// Exact `int` overloads for disambiguation
inline JsValue operator/(const JsValue& a, int b) { return a / JsValue((int64_t)b); }
inline JsValue operator*(const JsValue& a, int b) { return a * JsValue((int64_t)b); }
inline JsValue operator-(const JsValue& a, int b) { return a - JsValue((int64_t)b); }
inline JsValue operator+(const JsValue& a, int b) { return a + JsValue((int64_t)b); }
inline JsValue operator%(const JsValue& a, int b) { return a % JsValue((int64_t)b); }
inline JsValue operator+(int a, const JsValue& b) { return JsValue((int64_t)a) + b; }
inline JsValue operator-(int a, const JsValue& b) { return JsValue((int64_t)a) - b; }
inline JsValue operator*(int a, const JsValue& b) { return JsValue((int64_t)a) * b; }
inline JsValue operator/(int a, const JsValue& b) { return JsValue((int64_t)a) / b; }
inline JsValue operator%(int a, const JsValue& b) { return JsValue((int64_t)a) % b; }
// Exact `double` overloads: without them `lateValue + 1.5` is ambiguous
// between the int/int64_t forms and the JsValue/JsValue form.
inline JsValue operator+(const JsValue& a, double b) { return a + JsValue(b); }
inline JsValue operator-(const JsValue& a, double b) { return a - JsValue(b); }
inline JsValue operator*(const JsValue& a, double b) { return a * JsValue(b); }
inline JsValue operator/(const JsValue& a, double b) { return a / JsValue(b); }
inline JsValue operator%(const JsValue& a, double b) { return a % JsValue(b); }
inline JsValue operator+(double a, const JsValue& b) { return JsValue(a) + b; }
inline JsValue operator-(double a, const JsValue& b) { return JsValue(a) - b; }
inline JsValue operator*(double a, const JsValue& b) { return JsValue(a) * b; }
inline JsValue operator/(double a, const JsValue& b) { return JsValue(a) / b; }
inline JsValue operator%(double a, const JsValue& b) { return JsValue(a) % b; }

// ── JsNumber <-> JsValue interop (for arr[i] where arr[i] is JsValue) ──
inline JsNumber operator+(const JsNumber& a, const JsValue& b) {
    if (b.is_number()) return a + std::get<JsNumber>(b.inner);
    return a;
}
inline JsNumber operator+(const JsValue& a, const JsNumber& b) {
    if (a.is_number()) return std::get<JsNumber>(a.inner) + b;
    return b;
}
inline JsNumber operator-(const JsNumber& a, const JsValue& b) {
    if (b.is_number()) return a - std::get<JsNumber>(b.inner);
    return a;
}
inline JsNumber operator-(const JsValue& a, const JsNumber& b) {
    if (a.is_number()) return std::get<JsNumber>(a.inner) - b;
    return JsNumber(0) - b;
}
inline JsNumber operator*(const JsNumber& a, const JsValue& b) {
    if (b.is_number()) return a * std::get<JsNumber>(b.inner);
    return a;
}
inline JsNumber operator*(const JsValue& a, const JsNumber& b) {
    if (a.is_number()) return std::get<JsNumber>(a.inner) * b;
    return b;
}
inline JsNumber operator/(const JsNumber& a, const JsValue& b) {
    if (b.is_number()) return a / std::get<JsNumber>(b.inner);
    return a;
}
inline JsNumber operator/(const JsValue& a, const JsNumber& b) {
    if (a.is_number()) return std::get<JsNumber>(a.inner) / b;
    return JsNumber(0);
}
inline JsNumber operator%(const JsNumber& a, const JsValue& b) {
    if (b.is_number()) return a % std::get<JsNumber>(b.inner);
    return a;
}
inline JsNumber operator%(const JsValue& a, const JsNumber& b) {
    if (a.is_number()) return std::get<JsNumber>(a.inner) % b;
    return JsNumber(0);
}
inline JsNumber& operator+=(JsNumber& a, const JsValue& b) { a = a + b; return a; }
inline JsNumber& operator-=(JsNumber& a, const JsValue& b) { a = a - b; return a; }
inline JsNumber& operator*=(JsNumber& a, const JsValue& b) { a = a * b; return a; }
inline JsNumber& operator/=(JsNumber& a, const JsValue& b) { a = a / b; return a; }
inline JsNumber& operator%=(JsNumber& a, const JsValue& b) { a = a % b; return a; }
inline bool operator==(const JsNumber& a, const JsValue& b) { return b.is_number() && a == std::get<JsNumber>(b.inner); }
inline bool operator==(const JsValue& a, const JsNumber& b) { return a.is_number() && std::get<JsNumber>(a.inner) == b; }
inline bool operator!=(const JsNumber& a, const JsValue& b) { return !(a == b); }
inline bool operator!=(const JsValue& a, const JsNumber& b) { return !(a == b); }
inline bool operator<(const JsNumber& a, const JsValue& b) { return b.is_number() && a < std::get<JsNumber>(b.inner); }
inline bool operator<(const JsValue& a, const JsNumber& b) { return a.is_number() && std::get<JsNumber>(a.inner) < b; }
inline bool operator>(const JsNumber& a, const JsValue& b) { return b.is_number() && a > std::get<JsNumber>(b.inner); }
inline bool operator>(const JsValue& a, const JsNumber& b) { return a.is_number() && std::get<JsNumber>(a.inner) > b; }
inline bool operator<=(const JsNumber& a, const JsValue& b) { return b.is_number() && a <= std::get<JsNumber>(b.inner); }
inline bool operator<=(const JsValue& a, const JsNumber& b) { return a.is_number() && std::get<JsNumber>(a.inner) <= b; }
inline bool operator>=(const JsNumber& a, const JsValue& b) { return b.is_number() && a >= std::get<JsNumber>(b.inner); }
inline bool operator>=(const JsValue& a, const JsNumber& b) { return a.is_number() && std::get<JsNumber>(a.inner) >= b; }
// std::string <-> JsValue equality: generated code compares signal reads
// (`state.get()`, a std::string) against row fields (`__it["name"]`, a
// JsValue). Without these exact overloads the comparison is ambiguous
// between the JsString and JsNumber conversion paths. Same semantics as
// the JsNumber forms above: only equal when the JsValue holds a string
// with the same content.
inline bool operator==(const std::string& a, const JsValue& b) { return b.is_string() && a == b.as_string(); }
inline bool operator==(const JsValue& a, const std::string& b) { return a.is_string() && a.as_string() == b; }
inline bool operator!=(const std::string& a, const JsValue& b) { return !(a == b); }
inline bool operator!=(const JsValue& a, const std::string& b) { return !(a == b); }

// std::formatter specializations for Js* types live in
// "types/js_value_format.h" and are included by default via "js_types.h".
// Define MORPH_NO_FORMAT before including js_types.h to opt-out of the
// <format> parse cost (~1.5s per TU) in hot-reload critical paths.

// ── Helper: typeof ──
// Every supported C++ representation of a JavaScript value maps to the
// same tag JavaScript's `typeof` reports. Classes and other foreign types
// are objects; callables are functions; `char` is a one-character string.
namespace morph
{
namespace type_detail
{
template <typename T>
struct is_std_function : std::false_type {};
template <typename R, typename... Args>
struct is_std_function<std::function<R(Args...)>> : std::true_type {};

template <typename T>
struct is_std_vector : std::false_type {};
template <typename T, typename Alloc>
struct is_std_vector<std::vector<T, Alloc>> : std::true_type {};

template <typename T, typename = void>
struct has_call_operator : std::false_type {};
template <typename T>
struct has_call_operator<T, std::void_t<decltype(&T::operator())>> : std::true_type {};

template <typename T>
inline constexpr bool is_character_v =
    std::is_same_v<std::remove_cv_t<T>, char> ||
    std::is_same_v<std::remove_cv_t<T>, wchar_t> ||
    std::is_same_v<std::remove_cv_t<T>, char16_t> ||
    std::is_same_v<std::remove_cv_t<T>, char32_t>;

template <typename T>
inline constexpr bool is_string_v =
    is_character_v<T> ||
    (std::is_pointer_v<T> && is_character_v<std::remove_pointer_t<T>>) ||
    (std::is_array_v<T> && is_character_v<std::remove_extent_t<T>>);
} // namespace type_detail

inline std::string js_typeof(const JsValue& value) { return value.typeof_(); }
inline std::string js_typeof(JsUndefined) { return "undefined"; }
inline std::string js_typeof(JsNull) { return "object"; }
inline std::string js_typeof(const JsBoolean&) { return "boolean"; }
inline std::string js_typeof(bool) { return "boolean"; }
inline std::string js_typeof(const JsNumber&) { return "number"; }
inline std::string js_typeof(const JsString&) { return "string"; }
inline std::string js_typeof(const JsArray&) { return "object"; }
inline std::string js_typeof(const JsObject&) { return "object"; }
inline std::string js_typeof(JsFunction) { return "function"; }
inline std::string js_typeof(const JsConstructor&) { return "function"; }
inline std::string js_typeof(const std::string&) { return "string"; }
inline std::string js_typeof(std::string_view) { return "string"; }
inline std::string js_typeof(const char*) { return "string"; }
inline std::string js_typeof(std::nullptr_t) { return "object"; }

template <typename T>
inline std::string js_typeof(const T&)
{
    using U = std::remove_cv_t<std::remove_reference_t<T>>;
    if constexpr (type_detail::is_string_v<U>)
    {
        return "string";
    }
    else if constexpr (std::is_same_v<U, bool>)
    {
        return "boolean";
    }
    else if constexpr (std::is_arithmetic_v<U> || std::is_enum_v<U>)
    {
        return "number";
    }
    else if constexpr (
        std::is_function_v<U> || std::is_member_function_pointer_v<U> ||
        (std::is_pointer_v<U> && std::is_function_v<std::remove_pointer_t<U>>) ||
        type_detail::is_std_function<U>::value ||
        type_detail::has_call_operator<U>::value)
    {
        return "function";
    }
    else
    {
        return "object";
    }
}
} // namespace morph

// ── Helper: instanceof ──
// `instanceof` is split into two paths because Morph classes carry no RTTI:
//
// * builtin constructors (`Array`, `Date`, ...) compare against the C++
//   representation or a runtime tag;
// * user classes call a virtual token method emitted on every class, which
//   checks the class's identity token and delegates to its base class.
//
// Every class-instance path is RTTI-free (`-fno-rtti` is mandatory).
namespace morph
{
enum class JsBuiltinTag
{
    Object,
    Array,
    Function,
    String,
    Number,
    Boolean,
    Date,
    RegExp,
    Map,
    Set,
    URL,
    URLSearchParams
};

inline bool js_instanceof_builtin(const JsValue& value, JsBuiltinTag tag)
{
    switch (tag)
    {
    case JsBuiltinTag::Object:
        return value.is_object() || value.is_array() || value.is_function() ||
               value.is_constructor();
    case JsBuiltinTag::Array:
        return value.is_array();
    case JsBuiltinTag::Function:
        return value.is_function() || value.is_constructor();
    default:
        // `Date`, `Map`, ... and boxed primitives are distinct native
        // types when they exist; a `JsValue` never holds one.
        return false;
    }
}

inline bool js_instanceof_builtin(const JsUndefined&, JsBuiltinTag) { return false; }
inline bool js_instanceof_builtin(const JsNull&, JsBuiltinTag) { return false; }
inline bool js_instanceof_builtin(const JsBoolean&, JsBuiltinTag) { return false; }
inline bool js_instanceof_builtin(const JsNumber&, JsBuiltinTag) { return false; }
inline bool js_instanceof_builtin(const JsString&, JsBuiltinTag) { return false; }
inline bool js_instanceof_builtin(std::nullptr_t, JsBuiltinTag) { return false; }
inline bool js_instanceof_builtin(const std::string&, JsBuiltinTag) { return false; }
inline bool js_instanceof_builtin(std::string_view, JsBuiltinTag) { return false; }
inline bool js_instanceof_builtin(const char*, JsBuiltinTag) { return false; }
inline bool js_instanceof_builtin(const JsArray&, JsBuiltinTag tag)
{
    return tag == JsBuiltinTag::Array || tag == JsBuiltinTag::Object;
}
inline bool js_instanceof_builtin(const JsObject&, JsBuiltinTag tag)
{
    return tag == JsBuiltinTag::Object;
}
inline bool js_instanceof_builtin(JsFunction, JsBuiltinTag tag)
{
    return tag == JsBuiltinTag::Function || tag == JsBuiltinTag::Object;
}
inline bool js_instanceof_builtin(const JsConstructor&, JsBuiltinTag tag)
{
    return tag == JsBuiltinTag::Function || tag == JsBuiltinTag::Object;
}

template <typename T>
inline bool js_instanceof_builtin(const T&, JsBuiltinTag tag)
{
    using U = std::remove_cv_t<std::remove_reference_t<T>>;
    if constexpr (std::is_arithmetic_v<U> || std::is_enum_v<U>)
    {
        return false;
    }
    else if constexpr (
        std::is_function_v<U> || std::is_member_function_pointer_v<U> ||
        (std::is_pointer_v<U> && std::is_function_v<std::remove_pointer_t<U>>) ||
        type_detail::is_std_function<U>::value ||
        type_detail::has_call_operator<U>::value)
    {
        return tag == JsBuiltinTag::Function || tag == JsBuiltinTag::Object;
    }
    else if constexpr (type_detail::is_std_vector<U>::value)
    {
        return tag == JsBuiltinTag::Array || tag == JsBuiltinTag::Object;
    }
    else
    {
        // Class instances and other native objects are objects.
        return tag == JsBuiltinTag::Object;
    }
}

namespace class_detail
{
template <typename T, typename = void>
struct has_instanceof_impl : std::false_type {};
template <typename T>
struct has_instanceof_impl<
    T,
    std::void_t<decltype(std::declval<const T&>().__morph_instanceof_impl(
        static_cast<const void*>(nullptr)))>> : std::true_type {};
} // namespace class_detail

template <typename T>
inline bool js_instanceof_class(const T& value, const void* token)
{
    using U = std::remove_cv_t<std::remove_reference_t<T>>;
    if constexpr (class_detail::has_instanceof_impl<U>::value)
    {
        return value.__morph_instanceof_impl(token);
    }
    else
    {
        (void)value;
        (void)token;
        return false;
    }
}

template <typename T>
inline bool js_instanceof_class(const std::shared_ptr<T>& value, const void* token)
{
    return value ? js_instanceof_class(*value, token) : false;
}

template <typename T>
inline bool js_instanceof_class(const std::unique_ptr<T>& value, const void* token)
{
    return value ? js_instanceof_class(*value, token) : false;
}

template <typename T>
inline bool js_instanceof_class(const T* value, const void* token)
{
    return value ? js_instanceof_class(*value, token) : false;
}
} // namespace morph

// ── Helper: "in" operator (JS semantics: property existence in object) ──
inline bool js_has_property(const JsValue& obj, const JsValue& key) {
    if (obj.is_object()) {
        return std::get<JsObject>(obj.inner).has(key.as_string());
    }
    if (obj.is_array()) {
        // For arrays, "0" in arr checks index existence
        if (key.is_number()) {
            int64_t idx = key.as_int();
            return idx >= 0 && idx < std::get<JsArray>(obj.inner).length();
        }
        if (key.is_string() && key.as_string() == "length") return true;
        return false;
    }
    return false;
}

namespace morph {
    inline bool js_has_property(const JsValue& obj, const JsValue& key) {
        return ::js_has_property(obj, key);
    }

    // ── `delete obj.key` on a plain object ──
    // Keys stringify like property access. Deleting a missing key is a
    // no-op that still reports success, matching JS for plain objects.
    inline bool js_delete_property(JsObject& obj, const JsValue& key) {
        obj.erase(key.as_string());
        return true;
    }
    inline bool js_delete_property(const JsObject& obj, const JsValue& key) {
        obj.erase(key.as_string());
        return true;
    }

    // ── Destructuring helpers ──
    // Object rest: copy own enumerable keys except the destructured ones.
    inline JsObject js_object_rest(
        const JsObject& source,
        std::initializer_list<std::string> excluded)
    {
        JsObject rest;
        for (const auto& key : source.keys())
        {
            bool skip = false;
            for (const auto& name : excluded)
            {
                if (key == name)
                {
                    skip = true;
                    break;
                }
            }
            if (!skip)
            {
                rest.set(key, source.get(key));
            }
        }
        return rest;
    }

    // Object patterns can also destructure arrays: own enumerable indices
    // become string keys, and `length` is intentionally not copied.
    inline JsObject js_object_rest(
        const JsArray& source,
        std::initializer_list<std::string> excluded)
    {
        JsObject rest;
        for (size_t i = 0; i < source.length(); ++i)
        {
            std::string key = std::to_string(i);
            bool skip = false;
            for (const auto& name : excluded)
            {
                if (key == name)
                {
                    skip = true;
                    break;
                }
            }
            if (!skip)
            {
                rest.set(key, source[static_cast<int64_t>(i)]);
            }
        }
        return rest;
    }

    inline JsObject js_object_rest(
        const JsValue& source,
        std::initializer_list<std::string> excluded)
    {
        if (source.is_array())
        {
            return js_object_rest(source.as_array(), excluded);
        }
        return js_object_rest(source.as_object(), excluded);
    }

    // Array rest: the tail after the last destructured index.
    inline JsArray js_array_rest(const JsArray& source, size_t start)
    {
        return source.slice(static_cast<int64_t>(start));
    }

    inline JsArray js_array_rest(const JsValue& source, size_t start)
    {
        return js_array_rest(source.as_array(), start);
    }

    template <typename T>
    inline std::vector<T> js_array_rest(const std::vector<T>& source, size_t start)
    {
        if (start >= source.size())
        {
            return {};
        }
        return std::vector<T>(
            source.begin() + static_cast<typename std::vector<T>::difference_type>(start),
            source.end());
    }

    // Object spread: copy own enumerable keys onto an object being built.
    // Later properties win because the emitter calls this in source order.
    inline void js_object_assign(JsObject& target, const JsObject& source)
    {
        for (const auto& key : source.keys())
        {
            target.set(key, source.get(key));
        }
    }

    inline void js_object_assign(JsObject& target, const JsArray& source)
    {
        for (size_t i = 0; i < source.length(); ++i)
        {
            target.set(std::to_string(i), source[static_cast<int64_t>(i)]);
        }
    }

    inline void js_object_assign(JsObject& target, const std::shared_ptr<JsObject>& source)
    {
        if (source)
        {
            js_object_assign(target, *source);
        }
    }

    inline void js_object_assign(JsObject& target, const std::shared_ptr<JsArray>& source)
    {
        if (source)
        {
            js_object_assign(target, *source);
        }
    }

    inline void js_object_assign(JsObject& target, const JsValue& source)
    {
        if (source.is_object())
        {
            js_object_assign(target, std::get<JsObject>(source.inner));
        }
        else if (source.is_array())
        {
            js_object_assign(target, std::get<JsArray>(source.inner));
        }
    }

    // `Object.assign(target, ...sources)`: copy the sources onto a copy of
    // the target and return it. A plain function rather than a lambda so
    // module-scope initializers (which cannot capture locals) lower the
    // same way as function locals.
    template <typename... Sources>
    inline JsObject js_object_assign_to(const JsObject& target, const Sources&... sources)
    {
        JsObject out = target;
        (js_object_assign(out, sources), ...);
        return out;
    }

    // ── Object/Array statics (Part 4D) ──

    // Convert a value from a native container into the matching JsValue.
    // Nested vectors become JsArray, which is what an array literal of
    // pairs looks like after the fast-path type inference.
    inline JsValue js_value_from(const JsValue& value) { return value; }
    inline JsValue js_value_from(const JsArray& value) { return JsValue(value); }
    inline JsValue js_value_from(const JsObject& value) { return JsValue(value); }
    inline JsValue js_value_from(const std::string& value) { return JsValue(value); }
    inline JsValue js_value_from(std::string_view value) { return JsValue(std::string(value)); }
    inline JsValue js_value_from(const char* value) { return JsValue(value); }
    inline JsValue js_value_from(bool value) { return JsValue(value); }
    inline JsValue js_value_from(int value) { return JsValue(value); }
    inline JsValue js_value_from(int64_t value) { return JsValue(value); }
    inline JsValue js_value_from(double value) { return JsValue(value); }
    template <typename T>
    inline JsValue js_value_from(const std::vector<T>& value)
    {
        return JsValue(JsArray(value));
    }

    // Fallback: JsValue's own constructors cover every other native type
    // (JsString, JsNumber, JsBoolean, morph::Date, ...). The vector
    // overload above stays more specialized, so arrays still box whole.
    template <typename T>
    inline JsValue js_value_from(const T& value)
    {
        return JsValue(value);
    }

    template <typename T>
    inline void js_object_assign(JsObject& target, const std::vector<T>& source)
    {
        for (size_t i = 0; i < source.size(); ++i)
        {
            target.set(std::to_string(i), js_value_from(source[i]));
        }
    }

    // Length of a UTF-8 string in UTF-16 code units (JavaScript's
    // `String.prototype.length`). Invalid sequences count as U+FFFD.
    inline size_t js_string_length_utf16(const std::string& text)
    {
        size_t units = 0;
        size_t i = 0;
        while (i < text.size())
        {
            const auto lead = static_cast<unsigned char>(text[i]);
            size_t width = 1;
            uint32_t code_point = lead;
            if ((lead & 0xE0) == 0xC0)
            {
                width = 2;
                code_point = lead & 0x1Fu;
            }
            else if ((lead & 0xF0) == 0xE0)
            {
                width = 3;
                code_point = lead & 0x0Fu;
            }
            else if ((lead & 0xF8) == 0xF0)
            {
                width = 4;
                code_point = lead & 0x07u;
            }
            if (i + width > text.size())
            {
                width = 1;
                code_point = 0xFFFD;
            }
            else
            {
                for (size_t k = 1; k < width; ++k)
                {
                    code_point =
                        (code_point << 6) | (static_cast<unsigned char>(text[i + k]) & 0x3F);
                }
            }
            units += code_point >= 0x10000 ? 2 : 1;
            i += width;
        }
        return units;
    }

    inline bool js_object_has_own(const JsObject& target, const JsValue& key)
    {
        return target.has(_js_to_string(key));
    }

    inline bool js_object_has_own(const JsArray& target, const JsValue& key)
    {
        const std::string name = _js_to_string(key);
        if (name == "length")
        {
            return true;
        }
        size_t index = 0;
        return array_key_index(name, index) && index < target.length();
    }

    template <typename T>
    inline bool js_object_has_own(const std::vector<T>& target, const JsValue& key)
    {
        const std::string name = _js_to_string(key);
        if (name == "length")
        {
            return true;
        }
        size_t index = 0;
        return array_key_index(name, index) && index < target.size();
    }

    inline bool js_object_has_own(const JsValue& target, const JsValue& key)
    {
        if (target.is_object())
        {
            return js_object_has_own(std::get<JsObject>(target.inner), key);
        }
        if (target.is_array())
        {
            return js_object_has_own(std::get<JsArray>(target.inner), key);
        }
        if (target.is_string())
        {
            // Strings expose own index properties plus `length`. Indices
            // count UTF-16 code units, so an astral character occupies two
            // slots even though it is four UTF-8 bytes here.
            const std::string name = _js_to_string(key);
            if (name == "length")
            {
                return true;
            }
            size_t index = 0;
            return array_key_index(name, index)
                && index < js_string_length_utf16(std::get<JsString>(target.inner).value);
        }
        return false;
    }

    // Split a UTF-8 string into code points. JavaScript iterates strings
    // by code point in `Array.from`, so an astral character stays one
    // element even though it is four bytes here.
    inline JsArray js_array_from_string(const std::string& source)
    {
        JsArray out;
        size_t i = 0;
        while (i < source.size())
        {
            const auto lead = static_cast<unsigned char>(source[i]);
            size_t width = 1;
            if ((lead & 0xE0) == 0xC0)
            {
                width = 2;
            }
            else if ((lead & 0xF0) == 0xE0)
            {
                width = 3;
            }
            else if ((lead & 0xF8) == 0xF0)
            {
                width = 4;
            }
            if (i + width > source.size())
            {
                width = 1;
            }
            out.push(JsString(source.substr(i, width)));
            i += width;
        }
        return out;
    }

    inline JsArray js_array_from(const JsArray& source)
    {
        JsArray out;
        out.elements->reserve(source.length());
        for (size_t i = 0; i < source.length(); ++i)
        {
            out.push(source[static_cast<int64_t>(i)]);
        }
        return out;
    }

    template <typename T>
    inline JsArray js_array_from(const std::vector<T>& source)
    {
        JsArray out;
        out.elements->reserve(source.size());
        for (const auto& item : source)
        {
            out.push(js_value_from(item));
        }
        return out;
    }

    inline JsArray js_array_from(const JsObject& source)
    {
        JsArray out;
        const JsValue length = source.get("length");
        int64_t count = length.is_number() ? length.as_int() : 0;
        if (count < 0)
        {
            count = 0;
        }
        for (int64_t i = 0; i < count; ++i)
        {
            out.push(source.get(std::to_string(i)));
        }
        return out;
    }

    inline JsArray js_array_from(const JsValue& source)
    {
        if (source.is_array())
        {
            return js_array_from(std::get<JsArray>(source.inner));
        }
        if (source.is_string())
        {
            return js_array_from_string(std::get<JsString>(source.inner).value);
        }
        if (source.is_object())
        {
            return js_array_from(std::get<JsObject>(source.inner));
        }
        return JsArray{};
    }

    inline JsArray js_array_from(const JsString& source)
    {
        return js_array_from_string(source.value);
    }

    /// Object.keys/values/entries share JS's key model: objects use own
    /// property order, arrays expose present indices (holes are skipped by
    /// Object.keys), strings expose UTF-16 code-unit indices.
    inline void js_own_keys_into(JsArray& out, const JsValue& value)
    {
        if (value.is_object())
        {
            for (const auto& key : std::get<JsObject>(value.inner).keys())
            {
                out.push(JsString(key));
            }
        }
        else if (value.is_array())
        {
            const auto& array = std::get<JsArray>(value.inner);
            for (size_t i = 0; i < array.length(); ++i)
            {
                if (array[static_cast<int64_t>(i)].is_hole()) continue;
                out.push(JsString(std::to_string(i)));
            }
        }
        else if (value.is_string())
        {
            const auto units = morph::utf16::decode(std::get<JsString>(value.inner).value);
            for (size_t i = 0; i < units.size(); ++i)
            {
                out.push(JsString(std::to_string(i)));
            }
        }
    }

    inline JsArray js_object_keys(const JsValue& value)
    {
        JsArray out;
        js_own_keys_into(out, value);
        return out;
    }

    inline JsArray js_object_values(const JsValue& value)
    {
        JsArray out;
        if (value.is_object())
        {
            const auto& object = std::get<JsObject>(value.inner);
            for (const auto& key : object.keys())
            {
                out.push(object.get(key));
            }
        }
        else if (value.is_array())
        {
            const auto& array = std::get<JsArray>(value.inner);
            for (size_t i = 0; i < array.length(); ++i)
            {
                // Holes are not own enumerable properties, so Object.values
                // skips them (unlike `for-of`, which reads undefined).
                if (array[static_cast<int64_t>(i)].is_hole()) continue;
                out.push(array[static_cast<int64_t>(i)]);
            }
        }
        else if (value.is_string())
        {
            const auto units = morph::utf16::decode(std::get<JsString>(value.inner).value);
            for (char16_t unit : units)
            {
                out.push(JsString(morph::utf16::encode(std::u16string(1, unit))));
            }
        }
        return out;
    }

    inline JsArray js_object_entries(const JsValue& value)
    {
        JsArray out;
        if (value.is_object())
        {
            const auto& object = std::get<JsObject>(value.inner);
            for (const auto& key : object.keys())
            {
                out.push(JsArray{JsString(key), object.get(key)});
            }
        }
        else if (value.is_array())
        {
            const auto& array = std::get<JsArray>(value.inner);
            for (size_t i = 0; i < array.length(); ++i)
            {
                if (array[static_cast<int64_t>(i)].is_hole()) continue;
                out.push(JsArray{JsString(std::to_string(i)),
                                 array[static_cast<int64_t>(i)]});
            }
        }
        else if (value.is_string())
        {
            const auto units = morph::utf16::decode(std::get<JsString>(value.inner).value);
            for (size_t i = 0; i < units.size(); ++i)
            {
                out.push(JsArray{JsString(std::to_string(i)),
                                 JsString(morph::utf16::encode(std::u16string(1, units[i])))});
            }
        }
        return out;
    }

    inline void js_object_add_entry(JsObject& target, const JsValue& entry)
    {
        if (!entry.is_array())
        {
            throw_js_type_error("Object.fromEntries entries must be arrays");
        }
        const JsArray pair = std::get<JsArray>(entry.inner);
        if (pair.length() < 2)
        {
            throw_js_type_error("Object.fromEntries entries must have two elements");
        }
        target.set(_js_to_string(pair[static_cast<int64_t>(0)]),
                   pair[static_cast<int64_t>(1)]);
    }

    inline JsObject js_object_from_entries(const JsArray& entries)
    {
        JsObject out;
        for (size_t i = 0; i < entries.length(); ++i)
        {
            js_object_add_entry(out, entries[static_cast<int64_t>(i)]);
        }
        return out;
    }

    template <typename T>
    inline JsObject js_object_from_entries(const std::vector<T>& entries)
    {
        JsObject out;
        for (const auto& entry : entries)
        {
            js_object_add_entry(out, js_value_from(entry));
        }
        return out;
    }

    inline JsObject js_object_from_entries(const JsValue& entries)
    {
        if (entries.is_array())
        {
            return js_object_from_entries(std::get<JsArray>(entries.inner));
        }
        throw_js_type_error("Object.fromEntries requires an array of entries");
    }

    // ── Function value conversion (Part 5E) ──

    namespace fn_detail {

    template <typename T>
    inline constexpr bool always_false_v = false;

    template <typename F, typename = void>
    struct callable_traits {
        static constexpr bool valid = false;
    };

    template <typename R, typename... Args>
    struct callable_traits<R(Args...)> {
        static constexpr bool valid = true;
        using return_type = R;
        static constexpr std::size_t arity = sizeof...(Args);
        using args = std::tuple<Args...>;
    };

    template <typename R, typename... Args>
    struct callable_traits<R (*)(Args...)> : callable_traits<R(Args...)> {};

    template <typename C, typename R, typename... Args>
    struct callable_traits<R (C::*)(Args...) const> : callable_traits<R(Args...)> {};

    template <typename C, typename R, typename... Args>
    struct callable_traits<R (C::*)(Args...)> : callable_traits<R(Args...)> {};

    template <typename F>
    struct callable_traits<F, std::void_t<decltype(&F::operator())>>
        : callable_traits<decltype(&F::operator())> {};

    inline const JsValue& arg_at(const std::vector<JsValue>& args, std::size_t index)
    {
        static const JsValue undefined;
        return index < args.size() ? args[index] : undefined;
    }

    /// Native parameter value for one dynamic JS argument. String views
    /// are returned as owning `std::string` values: the temporary lives
    /// through the call, so the callee never sees a dangling view.
    template <typename T>
    using arg_value_t = std::remove_cv_t<std::remove_reference_t<T>>;

    template <typename T>
    using js_arg_t = std::conditional_t<
        std::is_same_v<arg_value_t<T>, std::string_view>,
        std::string,
        arg_value_t<T>>;

    template <typename T>
    js_arg_t<T> from_js(const JsValue& value)
    {
        using U = arg_value_t<T>;
        if constexpr (std::is_same_v<U, JsValue>) {
            return value;
        } else if constexpr (std::is_same_v<U, JsString>) {
            if (value.is_string()) return std::get<JsString>(value.inner);
            return JsString(_js_to_string(value));
        } else if constexpr (
            std::is_same_v<U, std::string> || std::is_same_v<U, std::string_view>) {
            return std::string(_js_to_string(value));
        } else if constexpr (std::is_same_v<U, JsArray>) {
            return value.as_array();
        } else if constexpr (std::is_same_v<U, JsObject>) {
            return value.as_object();
        } else if constexpr (std::is_same_v<U, JsNumber>) {
            if (value.is_number()) return std::get<JsNumber>(value.inner);
            return JsNumber(value.as_double());
        } else if constexpr (std::is_same_v<U, JsBoolean>) {
            return JsBoolean(value.truthy());
        } else if constexpr (std::is_same_v<U, JsUndefined>) {
            return JsUndefined{};
        } else if constexpr (std::is_same_v<U, JsNull>) {
            return JsNull{};
        } else if constexpr (std::is_same_v<U, bool>) {
            return value.truthy();
        } else if constexpr (std::is_integral_v<U>) {
            return static_cast<U>(value.as_int());
        } else if constexpr (std::is_floating_point_v<U>) {
            return static_cast<U>(value.as_double());
        } else {
            static_assert(
                always_false_v<U>,
                "Morph: this function-value parameter type cannot be built from a JS value");
        }
    }

    template <typename F, typename Tuple, std::size_t... I>
    JsValue invoke(F& fn, const std::vector<JsValue>& args, std::index_sequence<I...>)
    {
        using R = typename callable_traits<F>::return_type;
        if constexpr (std::is_void_v<R>) {
            fn(from_js<std::tuple_element_t<I, Tuple>>(arg_at(args, I))...);
            return JsValue(JsUndefined{});
        } else {
            return js_value_from(fn(from_js<std::tuple_element_t<I, Tuple>>(arg_at(args, I))...));
        }
    }

    template <typename F, typename Tuple, std::size_t... I>
    JsValue invoke_method(
        F& fn,
        const JsValue& thisArg,
        const std::vector<JsValue>& args,
        std::index_sequence<I...>)
    {
        using R = typename callable_traits<F>::return_type;
        using ThisArg = std::tuple_element_t<sizeof...(I), Tuple>;
        if constexpr (std::is_void_v<R>) {
            fn(from_js<std::tuple_element_t<I, Tuple>>(arg_at(args, I))...,
               from_js<ThisArg>(thisArg));
            return JsValue(JsUndefined{});
        } else {
            return js_value_from(fn(
                from_js<std::tuple_element_t<I, Tuple>>(arg_at(args, I))...,
                from_js<ThisArg>(thisArg)));
        }
    }

    } // namespace fn_detail

    /// Store an arrow/ordinary closure as a JS function value. Arrows keep
    /// their lexical `this`; this wrapper never passes the call-site
    /// receiver into the native callable.
    template <typename F>
    JsFunction js_function(F&& fn)
    {
        using G = std::decay_t<F>;
        using Traits = fn_detail::callable_traits<G>;
        G callable(std::forward<F>(fn));
        if constexpr (Traits::valid) {
            return JsFunction(
                [callable = std::move(callable)](
                    const JsValue&, const JsFunction::Args& args) mutable -> JsValue {
                    return fn_detail::invoke<G, typename Traits::args>(
                        callable, args, std::make_index_sequence<Traits::arity>{});
                });
        } else {
            // Zero-parameter generic lambda: the only untyped shape codegen
            // can still call without knowing its parameter list.
            return JsFunction(
                [callable = std::move(callable)](
                    const JsValue&, const JsFunction::Args&) mutable -> JsValue {
                    if constexpr (std::is_void_v<decltype(callable())>) {
                        callable();
                        return JsValue(JsUndefined{});
                    } else {
                        return js_value_from(callable());
                    }
                });
        }
    }

    /// Store a function expression or object method. The native callable
    /// carries `_jsThis` as its last parameter; the call-site receiver is
    /// converted to that parameter's type.
    template <typename F>
    JsFunction js_method(F&& fn)
    {
        using G = std::decay_t<F>;
        using Traits = fn_detail::callable_traits<G>;
        static_assert(Traits::valid, "Morph: object method signature is not inspectable");
        static_assert(Traits::arity >= 1, "Morph: object method must declare `_jsThis`");
        G callable(std::forward<F>(fn));
        return JsFunction(
            [callable = std::move(callable)](
                const JsValue& thisArg, const JsFunction::Args& args) mutable -> JsValue {
                return fn_detail::invoke_method<G, typename Traits::args>(
                    callable,
                    thisArg,
                    args,
                    std::make_index_sequence<Traits::arity - 1>{});
            });
    }
}

template <typename... Args>
inline JsValue JsValue::operator()(const JsValue& thisArg, Args&&... args) const {
    if (is_function()) {
        std::vector<JsValue> values{morph::js_value_from(std::forward<Args>(args))...};
        return std::get<JsFunction>(inner).call(thisArg, values);
    }
    return JsValue(JsUndefined{});
}
// Codegen adds <format> only when `${}` is used.
