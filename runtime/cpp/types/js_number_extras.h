#pragma once
// Number extras for Morph's JS runtime: safe-integer bounds and the
// `Number.isSafeInteger` predicate. Values stay in `JsNumber`/`JsValue`
// so the existing number semantics (int64 fast path plus double fallback)
// apply unchanged.
#include <cmath>
#include <cstdint>
#include <limits>

#include "js_types.h"

namespace morph
{
namespace js_number
{
inline constexpr double MAX_SAFE_INTEGER = 9007199254740991.0;
inline constexpr double MIN_SAFE_INTEGER = -9007199254740991.0;
inline constexpr double EPSILON = 2.220446049250313e-16;
inline constexpr double MAX_VALUE = 1.7976931348623157e308;
inline constexpr double MIN_VALUE = 5e-324;
inline constexpr double POSITIVE_INFINITY = std::numeric_limits<double>::infinity();
inline constexpr double NEGATIVE_INFINITY = -std::numeric_limits<double>::infinity();
inline constexpr double NaN = std::numeric_limits<double>::quiet_NaN();
} // namespace js_number

inline bool js_is_safe_integer(const JsValue& value)
{
    if (!value.is_number())
    {
        return false;
    }
    const double number = value.as_double();
    return std::isfinite(number) && std::trunc(number) == number
        && number >= js_number::MIN_SAFE_INTEGER && number <= js_number::MAX_SAFE_INTEGER;
}

inline bool js_is_safe_integer(const JsNumber& value)
{
    return js_is_safe_integer(JsValue(value));
}

inline bool js_is_safe_integer(double value)
{
    return js_is_safe_integer(JsValue(value));
}

inline bool js_is_safe_integer(int64_t value)
{
    return js_is_safe_integer(JsValue(value));
}
} // namespace morph
