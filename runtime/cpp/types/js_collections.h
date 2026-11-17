#pragma once
// JavaScript Map/Set subset: insertion-ordered containers keyed by
// SameValueZero. Values are JsValue, so primitives, objects, and arrays
// all work as keys/entries. Copies share storage, matching JS reference
// semantics; `delete` is exposed as `remove` because it is a C++ keyword.
#include <cstdint>
#include <cstdlib>
#include <memory>
#include <type_traits>
#include <utility>
#include <vector>
#include "js_types.h"

namespace morph
{
namespace collection_detail
{
inline JsArray pair_value(const JsValue& key, const JsValue& value)
{
    JsArray pair;
    pair.push(key);
    pair.push(value);
    return pair;
}

inline JsValue entry_key(const JsValue& entry)
{
    return entry[0];
}

inline JsValue entry_value(const JsValue& entry)
{
    return entry[1];
}

[[noreturn]] inline void throw_type_error(const char* what)
{
#ifdef __cpp_exceptions
    throw JsValue(JsObject{{"name", JsValue("TypeError")}, {"message", JsValue(what)}});
#else
    (void)what;
    std::abort();
#endif
}
} // namespace collection_detail

class Map
{
public:
    Map()
        : m_entries(std::make_shared<std::vector<JsValue>>())
    {
    }

    // `new Map([[key, value], ...])`. The checker validates the literal
    // shape; this is a defensive runtime check for hand-written C++.
    explicit Map(const JsArray& entries)
        : Map()
    {
        for (int64_t i = 0; i < static_cast<int64_t>(entries.length()); ++i)
        {
            const JsValue entry = entries[i];
            if (!entry.is_array() || entry.as_array().length() != 2)
            {
                collection_detail::throw_type_error(
                    "Map constructor expects [key, value] pairs");
            }
            set(entry[0], entry[1]);
        }
    }

    Map(const Map&) = default;
    Map& operator=(const Map&) = default;

    void set(const JsValue& key, const JsValue& value)
    {
        for (auto& entry : *m_entries)
        {
            if (js_same_value_zero(entry[0], key))
            {
                entry[1] = value;
                return;
            }
        }
        m_entries->push_back(collection_detail::pair_value(key, value));
    }

    JsValue get(const JsValue& key) const
    {
        for (const auto& entry : *m_entries)
        {
            if (js_same_value_zero(entry[0], key))
            {
                return entry[1];
            }
        }
        return JsValue(JsUndefined{});
    }

    bool has(const JsValue& key) const
    {
        for (const auto& entry : *m_entries)
        {
            if (js_same_value_zero(entry[0], key))
            {
                return true;
            }
        }
        return false;
    }

    bool remove(const JsValue& key)
    {
        for (auto it = m_entries->begin(); it != m_entries->end(); ++it)
        {
            if (js_same_value_zero((*it)[0], key))
            {
                m_entries->erase(it);
                return true;
            }
        }
        return false;
    }

    void clear()
    {
        m_entries->clear();
    }

    int64_t size() const
    {
        return static_cast<int64_t>(m_entries->size());
    }

    bool empty() const
    {
        return m_entries->empty();
    }

    JsArray keys() const
    {
        JsArray out;
        for (const auto& entry : *m_entries)
        {
            out.push(entry[0]);
        }
        return out;
    }

    JsArray values() const
    {
        JsArray out;
        for (const auto& entry : *m_entries)
        {
            out.push(entry[1]);
        }
        return out;
    }

    JsArray entries() const
    {
        JsArray out;
        for (const auto& entry : *m_entries)
        {
            out.push(entry);
        }
        return out;
    }

    template <typename F>
    void forEach(F&& callback) const
    {
        for (const auto& entry : *m_entries)
        {
            if constexpr (std::is_invocable_v<F&, JsValue, JsValue>)
            {
                (void)callback(entry[1], entry[0]);
            }
            else if constexpr (std::is_invocable_v<F&, JsValue>)
            {
                (void)callback(entry[1]);
            }
            else
            {
                (void)callback();
            }
        }
    }

    using const_iterator = std::vector<JsValue>::const_iterator;

    const_iterator begin() const
    {
        return m_entries->begin();
    }

    const_iterator end() const
    {
        return m_entries->end();
    }

private:
    std::shared_ptr<std::vector<JsValue>> m_entries;
};

class Set
{
public:
    Set()
        : m_values(std::make_shared<std::vector<JsValue>>())
    {
    }

    explicit Set(const JsArray& values)
        : Set()
    {
        for (int64_t i = 0; i < static_cast<int64_t>(values.length()); ++i)
        {
            add(values[i]);
        }
    }

    Set(const Set&) = default;
    Set& operator=(const Set&) = default;

    void add(const JsValue& value)
    {
        if (!has(value))
        {
            m_values->push_back(value);
        }
    }

    bool has(const JsValue& value) const
    {
        for (const auto& item : *m_values)
        {
            if (js_same_value_zero(item, value))
            {
                return true;
            }
        }
        return false;
    }

    bool remove(const JsValue& value)
    {
        for (auto it = m_values->begin(); it != m_values->end(); ++it)
        {
            if (js_same_value_zero(*it, value))
            {
                m_values->erase(it);
                return true;
            }
        }
        return false;
    }

    void clear()
    {
        m_values->clear();
    }

    int64_t size() const
    {
        return static_cast<int64_t>(m_values->size());
    }

    bool empty() const
    {
        return m_values->empty();
    }

    JsArray keys() const
    {
        return JsArray(*m_values);
    }

    JsArray values() const
    {
        return JsArray(*m_values);
    }

    JsArray entries() const
    {
        JsArray out;
        for (const auto& value : *m_values)
        {
            out.push(collection_detail::pair_value(value, value));
        }
        return out;
    }

    template <typename F>
    void forEach(F&& callback) const
    {
        for (const auto& value : *m_values)
        {
            if constexpr (std::is_invocable_v<F&, JsValue, JsValue>)
            {
                (void)callback(value, value);
            }
            else if constexpr (std::is_invocable_v<F&, JsValue>)
            {
                (void)callback(value);
            }
            else
            {
                (void)callback();
            }
        }
    }

    using const_iterator = std::vector<JsValue>::const_iterator;

    const_iterator begin() const
    {
        return m_values->begin();
    }

    const_iterator end() const
    {
        return m_values->end();
    }

private:
    std::shared_ptr<std::vector<JsValue>> m_values;
};
inline bool js_instanceof_builtin(const Map&, JsBuiltinTag tag)
{
    return tag == JsBuiltinTag::Object || tag == JsBuiltinTag::Map;
}

inline bool js_instanceof_builtin(const Set&, JsBuiltinTag tag)
{
    return tag == JsBuiltinTag::Object || tag == JsBuiltinTag::Set;
}
} // namespace morph
