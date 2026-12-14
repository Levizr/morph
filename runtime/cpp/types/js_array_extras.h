#pragma once
// Array extras for Morph's JS runtime: `findLast`, `findLastIndex`,
// `reduceRight`, `toSorted`, `toReversed`, `toSpliced`, `with`, and
// `copyWithin`. Non-mutating methods copy the backing vector first so the
// caller's array keeps JS's copy-on-write behavior.
#include <algorithm>
#include <cstdint>
#include <initializer_list>
#include <utility>
#include <vector>

#include "js_array_ops.h"

namespace morph
{
inline JsArray js_array_clone(const JsArray& source)
{
    JsArray out;
    out.elements->reserve(source.elements->size());
    *out.elements = *source.elements;
    return out;
}

template <typename Arr, typename F>
inline JsValue js_array_find_last(const Arr& receiver, F&& callback)
{
    const JsArray source = js_array_view(receiver);
    for (int64_t i = static_cast<int64_t>(source.length()) - 1; i >= 0; --i)
    {
        if (js_array_truthy(js_array_call(callback, source[i], i, source)))
        {
            return source[i];
        }
    }
    return JsValue(JsUndefined{});
}

template <typename Arr, typename F>
inline int64_t js_array_find_last_index(const Arr& receiver, F&& callback)
{
    const JsArray source = js_array_view(receiver);
    for (int64_t i = static_cast<int64_t>(source.length()) - 1; i >= 0; --i)
    {
        if (js_array_truthy(js_array_call(callback, source[i], i, source)))
        {
            return i;
        }
    }
    return -1;
}

template <typename Arr, typename F>
inline JsValue js_array_reduce_right(const Arr& receiver, F&& callback)
{
    const JsArray source = js_array_view(receiver);
    int64_t last = static_cast<int64_t>(source.length()) - 1;
    while (last >= 0 && source[last].is_hole()) --last;
    if (last < 0)
    {
        return JsValue(JsUndefined{});
    }
    JsValue accumulator = source[last];
    for (int64_t i = last - 1; i >= 0; --i)
    {
        if (source[i].is_hole()) continue;
        accumulator = js_array_reduce_call(callback, accumulator, source[i], i, source);
    }
    return accumulator;
}

template <typename Arr, typename F, typename Init>
inline JsValue js_array_reduce_right(const Arr& receiver, F&& callback, Init&& initial)
{
    const JsArray source = js_array_view(receiver);
    JsValue accumulator = js_array_value(std::forward<Init>(initial));
    for (int64_t i = static_cast<int64_t>(source.length()) - 1; i >= 0; --i)
    {
        if (source[i].is_hole()) continue;
        accumulator = js_array_reduce_call(callback, accumulator, source[i], i, source);
    }
    return accumulator;
}

template <typename Arr>
inline JsArray js_array_to_sorted(const Arr& receiver)
{
    return js_array_sort(js_array_clone(js_array_view(receiver)));
}

template <typename Arr, typename F>
inline JsArray js_array_to_sorted(const Arr& receiver, F&& callback)
{
    return js_array_sort(js_array_clone(js_array_view(receiver)), std::forward<F>(callback));
}

template <typename Arr>
inline JsArray js_array_to_reversed(const Arr& receiver)
{
    JsArray out = js_array_clone(js_array_view(receiver));
    std::reverse(out.elements->begin(), out.elements->end());
    return out;
}

inline JsArray js_array_to_spliced(JsArray source, int64_t start)
{
    source = js_array_clone(source);
    (void)js_array_splice(source, start);
    return source;
}

inline JsArray js_array_to_spliced(JsArray source, int64_t start, int64_t delete_count)
{
    source = js_array_clone(source);
    (void)js_array_splice(source, start, delete_count);
    return source;
}

inline JsArray js_array_to_spliced(
    JsArray source,
    int64_t start,
    int64_t delete_count,
    std::initializer_list<JsValue> items)
{
    source = js_array_clone(source);
    (void)js_array_splice(source, start, delete_count, items);
    return source;
}

inline JsArray js_array_to_spliced(
    JsArray source, int64_t start, int64_t delete_count, const JsArray& items)
{
    source = js_array_clone(source);
    (void)js_array_splice(source, start, delete_count, items);
    return source;
}

inline JsArray js_array_with(JsArray source, int64_t index, const JsValue& value)
{
    source = js_array_clone(source);
    const int64_t length = static_cast<int64_t>(source.length());
    int64_t position = index < 0 ? length + index : index;
    if (position < 0 || position >= length)
    {
        throw_range_error("Invalid index");
    }
    (*source.elements)[size_t(position)] = value;
    return source;
}

inline JsArray js_array_copy_within_range(
    JsArray array,
    int64_t target,
    int64_t start,
    int64_t end)
{
    auto& elements = *array.elements;
    const int64_t length = static_cast<int64_t>(elements.size());
    int64_t to = target < 0 ? std::max<int64_t>(length + target, 0) : std::min(target, length);
    int64_t from = start < 0 ? std::max<int64_t>(length + start, 0) : std::min(start, length);
    int64_t last = end < 0 ? std::max<int64_t>(length + end, 0) : std::min(end, length);
    const int64_t count = std::min(last - from, length - to);
    if (count <= 0)
    {
        return array;
    }
    std::vector<JsValue> temp(
        elements.begin() + from,
        elements.begin() + from + count);
    for (int64_t i = 0; i < count; ++i)
    {
        elements[size_t(to + i)] = temp[size_t(i)];
    }
    return array;
}

inline JsArray js_array_copy_within(JsArray array, int64_t target)
{
    return js_array_copy_within_range(array, target, 0, INT64_MAX);
}

inline JsArray js_array_copy_within(JsArray array, int64_t target, int64_t start)
{
    return js_array_copy_within_range(array, target, start, INT64_MAX);
}

inline JsArray js_array_copy_within(
    JsArray array, int64_t target, int64_t start, int64_t end)
{
    return js_array_copy_within_range(array, target, start, end);
}

template <typename T>
inline std::vector<T>& js_array_copy_within_vector_range(
    std::vector<T>& array,
    int64_t target,
    int64_t start,
    int64_t end)
{
    const int64_t length = static_cast<int64_t>(array.size());
    int64_t to = target < 0 ? std::max<int64_t>(length + target, 0) : std::min(target, length);
    int64_t from = start < 0 ? std::max<int64_t>(length + start, 0) : std::min(start, length);
    int64_t last = end < 0 ? std::max<int64_t>(length + end, 0) : std::min(end, length);
    const int64_t count = std::min(last - from, length - to);
    if (count <= 0)
    {
        return array;
    }
    std::vector<T> temp(array.begin() + from, array.begin() + from + count);
    for (int64_t i = 0; i < count; ++i)
    {
        array[size_t(to + i)] = temp[size_t(i)];
    }
    return array;
}

template <typename T>
inline std::vector<T>& js_array_copy_within(std::vector<T>& array, int64_t target)
{
    return js_array_copy_within_vector_range(array, target, 0, INT64_MAX);
}

template <typename T>
inline std::vector<T>& js_array_copy_within(
    std::vector<T>& array, int64_t target, int64_t start)
{
    return js_array_copy_within_vector_range(array, target, start, INT64_MAX);
}

template <typename T>
inline std::vector<T>& js_array_copy_within(
    std::vector<T>& array, int64_t target, int64_t start, int64_t end)
{
    return js_array_copy_within_vector_range(array, target, start, end);
}
} // namespace morph
