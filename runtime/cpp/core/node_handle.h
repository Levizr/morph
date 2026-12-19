#pragma once
// ── morphRef: scroll-only node handles ─────────────────────────────
// A handle is a stable, copyable {slot, generation} token. Nodes register
// themselves in a process-wide slot table on attach; the node destructor
// releases every slot that still points at it, bumping the generation so
// stale copies no-op instead of dereferencing freed memory.
//
// Feature-gated: without MORPH_FEATURE_REF the header is empty and the
// generated app never declares a handle.
#ifdef MORPH_FEATURE_REF

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <string>
#include <vector>

#include "node.h"

namespace morph
{

class NodeHandle
{
public:
    NodeHandle() = default;

    void attach(MorphNode* node)
    {
        releaseOwned();
        if (!node) return;
        auto& table = slots();
        auto& freeList = freeSlots();
        uint32_t index;
        if (!freeList.empty())
        {
            index = freeList.back();
            freeList.pop_back();
            table[index].node = node;
            table[index].generation += 1;
            if (table[index].generation == 0) table[index].generation = 1;
        }
        else
        {
            index = static_cast<uint32_t>(table.size());
            table.push_back(Slot{node, 1});
        }
        m_slot = index;
        m_generation = table[index].generation;
    }

    /// True while the attached node is alive. C++-only helper; the JS
    /// surface exposes only scroll members.
    bool valid() const { return resolve() != nullptr; }

    // ── Scroll metrics ────────────────────────────────────────────
    // Routed through MorphNode's virtual surface so text controls can
    // report their internal scroll range (and stay clamped to it).
    // Browser metrics are whole device pixels; layout heights are floats,
    // so expose rounded values instead of leaking 102.99999.
    float scrollTop() const { return metric(&MorphNode::scrollTopValue); }
    float scrollLeft() const { return metric(&MorphNode::scrollLeftValue); }
    float scrollWidth() const { return metric(&MorphNode::scrollWidthValue); }
    float scrollHeight() const { return metric(&MorphNode::scrollHeightValue); }
    float clientWidth() const { return metric(&MorphNode::scrollViewportWidth); }
    float clientHeight() const { return metric(&MorphNode::scrollViewportHeight); }

    // ── Scroll methods (browser clamping semantics) ───────────────
    // `(x, y)` and `(dx, dy)` take an optional trailing options object;
    // a single options object mirrors the browser `scrollTo`/`scrollBy`
    // overload with `left`, `top`, and `behavior`.
    void scrollTo(float x, float y) { scrollTo(x, y, ScrollBehavior::Auto); }

    void scrollTo(float x, float y, const JsObject& opts)
    {
        scrollTo(x, y, behaviorFrom(opts));
    }

    void scrollTo(const JsObject& opts)
    {
        auto* n = resolve();
        if (!n) return;
        float x = opts.has("left") ? static_cast<float>(opts.get("left").as_double())
                                   : n->scrollLeftValue();
        float y = opts.has("top") ? static_cast<float>(opts.get("top").as_double())
                                  : n->scrollTopValue();
        n->setScrollOffsetWithBehavior(x, y, behaviorFrom(opts));
    }

    void scrollBy(float dx, float dy) { scrollBy(dx, dy, ScrollBehavior::Auto); }

    void scrollBy(float dx, float dy, const JsObject& opts)
    {
        scrollBy(dx, dy, behaviorFrom(opts));
    }

    void scrollBy(const JsObject& opts)
    {
        auto* n = resolve();
        if (!n) return;
        float dx = opts.has("left") ? static_cast<float>(opts.get("left").as_double()) : 0.0f;
        float dy = opts.has("top") ? static_cast<float>(opts.get("top").as_double()) : 0.0f;
        n->setScrollOffsetWithBehavior(n->scrollLeftValue() + dx,
                                       n->scrollTopValue() + dy,
                                       behaviorFrom(opts));
    }

    /// Align this node inside every scrollable ancestor. `block` follows
    /// the browser spelling: start / center / end / nearest; `behavior`
    /// accepts auto / smooth / instant. Horizontal alignment is always
    /// `nearest` (direction arguments are rejected at compile time). The
    /// default argument object is `nearest` with auto behavior.
    void scrollIntoView(const JsObject& opts = JsObject{})
    {
        auto* target = resolve();
        if (!target) return;
        std::string block = "nearest";
        if (opts.has("block")) block = opts.get("block").as_string();
        ScrollBehavior behavior = behaviorFrom(opts);
        int align;
        if (block == "start")
        {
            align = 0;
        }
        else if (block == "center")
        {
            align = 1;
        }
        else if (block == "end")
        {
            align = 2;
        }
        else
        {
            align = 3;
        }
        float accX = 0.0f;
        float accY = 0.0f;
        for (MorphNode* a = target->parent; a; a = a->parent)
        {
            if (!a->scrollableY() && !a->scrollableX()) continue;
            const float padL = a->m_computedPadding[3];
            const float padT = a->m_computedPadding[0];
            const float padR = a->m_computedPadding[1];
            const float padB = a->m_computedPadding[2];
            UnitEnv env = a->unitEnv(0.0f, nullptr);
            float bwL = 0.0f, bwT = 0.0f, bwR = 0.0f, bwB = 0.0f;
#ifdef MORPH_FEATURE_BORDER
            bwL = getBorderWidth(a->style, 3, env);
            bwT = getBorderWidth(a->style, 0, env);
            bwR = getBorderWidth(a->style, 1, env);
            bwB = getBorderWidth(a->style, 2, env);
#endif
            const float originX = a->x + bwL + padL;
            const float originY = a->y + bwT + padT;
            const float viewW = std::max(0.0f, a->w - bwL - bwR - padL - padR);
            const float viewH = std::max(0.0f, a->h - bwT - bwB - padT - padB);
            float nextX = a->scrollLeftValue();
            float nextY = a->scrollTopValue();
            if (a->scrollableY() && a->scrollHeightValue() > a->h)
            {
                const float relTop = target->y - accY - originY;
                float deltaY = 0.0f;
                if (align == 0)
                {
                    deltaY = relTop;
                }
                else if (align == 1)
                {
                    deltaY = relTop - (viewH - target->h) * 0.5f;
                }
                else if (align == 2)
                {
                    deltaY = relTop - viewH + target->h;
                }
                else if (relTop < 0.0f)
                {
                    deltaY = relTop;
                }
                else if (relTop + target->h > viewH)
                {
                    deltaY = relTop + target->h - viewH;
                }
                nextY = a->scrollTopValue() + deltaY;
            }
            if (a->scrollableX() && a->scrollWidthValue() > a->w)
            {
                const float relLeft = target->x - accX - originX;
                if (relLeft < 0.0f)
                {
                    nextX = a->scrollLeftValue() + relLeft;
                }
                else if (relLeft + target->w > viewW)
                {
                    nextX = a->scrollLeftValue() + relLeft + target->w - viewW;
                }
            }
            a->setScrollOffsetWithBehavior(nextX, nextY, behavior);
            // Scroll translations compose: every scrolled ancestor shifts
            // the target in screen space, including ones already visited.
            // Accumulate the settled offset so nested smooth ancestors
            // account for each other's glide targets instead of the
            // offsets still on screen at call time.
            accX += a->scrollTargetLeftValue();
            accY += a->scrollTargetTopValue();
        }
    }

    /// Called from `MorphNode::~MorphNode`: every slot still pointing at
    /// the dying node is cleared and generation-bumped. Matching by node
    /// pointer (not just slot id) keeps a re-attached newer node safe.
    static void releaseNode(MorphNode* node)
    {
        auto& table = slots();
        for (uint32_t i = 1; i < table.size(); ++i)
        {
            if (table[i].node != node) continue;
            table[i].node = nullptr;
            table[i].generation += 1;
            if (table[i].generation == 0) table[i].generation = 1;
            freeSlots().push_back(i);
        }
    }

private:
    void scrollTo(float x, float y, ScrollBehavior behavior)
    {
        auto* n = resolve();
        if (!n) return;
        n->setScrollOffsetWithBehavior(x, y, behavior);
    }

    void scrollBy(float dx, float dy, ScrollBehavior behavior)
    {
        auto* n = resolve();
        if (!n) return;
        n->setScrollOffsetWithBehavior(n->scrollLeftValue() + dx,
                                       n->scrollTopValue() + dy,
                                       behavior);
    }

    static ScrollBehavior behaviorFrom(const JsObject& opts)
    {
        if (!opts.has("behavior")) return ScrollBehavior::Auto;
        const std::string value = opts.get("behavior").as_string();
        if (value == "smooth") return ScrollBehavior::Smooth;
        if (value == "instant") return ScrollBehavior::Instant;
        return ScrollBehavior::Auto;
    }

    struct Slot
    {
        MorphNode* node = nullptr;
        uint32_t generation = 0;
    };

    static std::vector<Slot>& slots()
    {
        // Intentionally leaked: handles declared as namespace-scope statics
        // may be destroyed after this table during process teardown.
        static auto* table = new std::vector<Slot>(1);
        return *table;
    }

    static std::vector<uint32_t>& freeSlots()
    {
        static auto* freeList = new std::vector<uint32_t>();
        return *freeList;
    }

    float metric(float (MorphNode::*getter)() const) const
    {
        auto* n = resolve();
        return n ? std::round((n->*getter)()) : 0.0f;
    }

    MorphNode* resolve() const
    {
        auto& table = slots();
        if (m_slot == 0 || m_slot >= table.size()) return nullptr;
        const Slot& slot = table[m_slot];
        if (slot.generation != m_generation) return nullptr;
        return slot.node;
    }

    void releaseOwned()
    {
        if (m_slot == 0) return;
        auto& table = slots();
        if (m_slot < table.size() && table[m_slot].generation == m_generation)
        {
            table[m_slot].node = nullptr;
            table[m_slot].generation += 1;
            if (table[m_slot].generation == 0) table[m_slot].generation = 1;
            freeSlots().push_back(m_slot);
        }
        m_slot = 0;
        m_generation = 0;
    }

    uint32_t m_slot = 0;
    uint32_t m_generation = 0;
};

} // namespace morph

#endif // MORPH_FEATURE_REF
