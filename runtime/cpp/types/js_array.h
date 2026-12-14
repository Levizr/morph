#pragma once
#include <memory>
#include <vector>
#include <cstdint>
#include <string>
#include <initializer_list>

struct JsValue;
struct JsNumber;

struct JsArray {
    // shared_ptr for JS-like reference semantics (no deep copy on assignment)
    std::shared_ptr<std::vector<JsValue>> elements;

    // Tagged-template cooked strings keep their raw source array here.
    // Null on ordinary arrays, so `.raw` stays undefined outside tags.
    std::shared_ptr<JsArray> raw_strings;

    // Defined in js_value.h AFTER JsValue is complete: the make_shared
    // instantiation requires a complete element type (clang enforces this).
    JsArray();

    JsArray(std::initializer_list<JsValue> init);

    // Construct from a native vector (spread sources, vector-typed locals).
    // Each element converts through JsValue's implicit constructors. The body
    // instantiates at the use site, where JsValue is complete.
    template <typename T>
    JsArray(const std::vector<T>& vec) : JsArray()
    {
        for (const auto& v : vec)
        {
            elements->push_back(JsValue(v));
        }
    }

    // Copy constructor / assignment — shared_ptr copies the pointer, not the data
    JsArray(const JsArray&) = default;
    JsArray& operator=(const JsArray&) = default;

    // ── Accessors ──
    // Defined in js_value.h after JsValue is complete: the inline bodies
    // instantiate vector<JsValue> members, which need a complete element
    // type (clang rejects them from this point).
    size_t length() const;
    size_t size() const { return length(); }
    bool empty() const;

    // ── JS Array methods ──

    void push(const JsValue& item);
    /// Append one JS array hole (elision). Normal `push` converts holes to
    /// undefined, so only literal lowering should call this.
    void push_hole();
    JsValue pop();

    // Drop every element. See JsObject::clear: the manual edge-breaker
    // for reference cycles, which shared ownership cannot collect.
    void clear();
    JsArray slice(int64_t start, int64_t end) const;
    JsArray slice(int64_t start) const;
    JsArray slice(const JsValue& start, const JsValue& end) const;
    JsArray slice(const JsValue& start) const;
    JsArray slice() const;

    // Defined in js_value.h (need _js_to_string for join elements).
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
    JsArray& reverse();
    JsString toString() const;

    JsValue operator[](int64_t idx) const;
    JsValue& operator[](int64_t idx);
    JsValue operator[](const JsNumber& idx) const;
    JsValue& operator[](const JsNumber& idx);

    // String keys (same routing as JsValue: digits → index, "length" →
    // length, anything else → undefined, never throws). Defined in
    // js_value.h after JsValue is complete.
    JsValue operator[](const std::string& key) const;
    JsValue& operator[](const std::string& key);

    // ── Range-for support (for...of) ──
    auto begin() const { return elements->begin(); }
    auto end() const { return elements->end(); }
    auto begin() { return elements->begin(); }
    auto end() { return elements->end(); }
};
