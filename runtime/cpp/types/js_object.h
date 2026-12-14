#pragma once
#include <algorithm>
#include <cstdint>
#include <memory>
#include <unordered_map>
#include <string>
#include <vector>
#include <initializer_list>

struct JsValue;

struct JsObject {
    // shared_ptr for JS-like reference semantics. unordered_map: O(1)
    // hashed point lookups instead of O(log n) string tree compares.
    // `order` records insertion order, which JS exposes through
    // Object.keys/values/entries, for-in and JSON.stringify. The two
    // shared pointers are copied together, so aliases see one object.
    std::shared_ptr<std::unordered_map<std::string, JsValue>> properties;
    std::shared_ptr<std::vector<std::string>> order;

    // Defined in js_value.h AFTER JsValue is complete (clang requires it).
    JsObject();

    JsObject(std::initializer_list<std::pair<const char*, JsValue>> init);

    JsObject(const JsObject&) = default;
    JsObject& operator=(const JsObject&) = default;

    // ── Access ──

    JsValue get(const std::string& key) const;
    void set(const std::string& key, const JsValue& val);
    bool has(const std::string& key) const;
    bool erase(const std::string& key) const;

    // Drop every property. Shared ownership has no cycle collector, so a
    // reference cycle (a.self = a) lives until someone breaks an edge;
    // this is that edge-breaker. Same role as `= null` in JS runtimes.
    void clear();

    // Bracket access: obj["key"]
    JsValue operator[](const std::string& key) const;
    JsValue& operator[](const std::string& key);

    // Numeric keys follow JS: obj[0] is obj["0"]. Needed because the
    // translator emits computed access verbatim, and an object returned by
    // `Object.assign({}, array)` is indexed numerically.
    JsValue operator[](int64_t key) const;
    JsValue& operator[](int64_t key);

    std::vector<std::string> keys() const;

    // Defined in js_value.h (JsArray needs complete JsValue).
    JsArray values() const;
    JsArray entries() const;

    // Sorted keys: preserves the old std::map iteration order for
    // `for-in` and other order-sensitive enumeration.
    std::vector<std::string> sorted_keys() const;
};
