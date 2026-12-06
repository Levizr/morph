#include "../node.h"
#include <algorithm>
#include <functional>

const std::vector<MorphNode*>& MorphNode::paintOrder() {
#ifdef MORPH_FEATURE_ZINDEX
    if (!m_paintOrderValid) ensurePaintOrder();
    return m_paintOrder;
#else
    return children;
#endif
}

#ifdef MORPH_FEATURE_ZINDEX

bool MorphNode::createsStackingContext() const {
    // The root (window container) always establishes the initial context.
    if (!parent) return true;
    bool positioned = style.position != CSS::Position::Static;
    bool itemZ = style.zIndexSet && parent &&
                 (parent->style.display == CSS::Display::Flex ||
                  parent->style.display == CSS::Display::Grid);
#ifdef MORPH_FEATURE_POSITION
    // Fixed and sticky boxes create a context even at z-index:auto.
    if (style.position == CSS::Position::Fixed ||
        style.position == CSS::Position::Sticky)
        return true;
#endif
    if (style.zIndexSet && (positioned || itemZ)) return true;
#ifdef MORPH_FEATURE_OPACITY
    if (style.opacity < 1.0f) return true;
#endif
#ifdef MORPH_FEATURE_TRANSFORM
    if (style.transformSet) return true;
#endif
    return false;
}

// CSS paints positioned descendants in the nearest stacking context, not in
// their immediate parent's subtree. A menu nested in a non-positioned header
// therefore competes with the header's siblings. Mirror that by letting a
// participant paint under the stacking-context ancestor — but only when every
// ancestor in between is a plain, non-clipping, non-scrolling box, so the
// node never escapes a clip or scroll offset that should apply to it.
MorphNode* MorphNode::paintParent() const {
    MorphNode* domParent = parent;
    if (!domParent) return nullptr;

    bool positioned = style.position != CSS::Position::Static;
    bool itemZ = style.zIndexSet &&
                 (domParent->style.display == CSS::Display::Flex ||
                  domParent->style.display == CSS::Display::Grid);
    if (!positioned && !itemZ) return domParent;

    MorphNode* sc = domParent;
    while (sc && !sc->createsStackingContext()) sc = sc->parent;
    if (!sc || sc == domParent) return domParent;

    // Fixed boxes escape ancestor scroll and overflow clips by definition.
    // (A transformed ancestor would have become their containing block and
    // is itself the nearest stacking context, handled above.)
    bool escapesClip = false;
#ifdef MORPH_FEATURE_POSITION
    escapesClip = style.position == CSS::Position::Fixed;
#endif
    if (!escapesClip) {
        for (MorphNode* a = domParent; a && a != sc; a = a->parent) {
            if (a->createsStackingContext()) return domParent;
            if (a->scrollXEnabled || a->scrollYEnabled) return domParent;
            if (CSS::clipsOverflow(a->style.overflowX) ||
                CSS::clipsOverflow(a->style.overflowY))
                return domParent;
        }
    }
    return sc;
}

// CSS 2.1 Appendix E paint order within a stacking context, mapped to a
// single flat list. Direct children that participate (positioned boxes,
// flex/grid items) are layered by z-index; plain in-flow siblings paint in
// DOM order between the negative and non-negative participant layers.
// Positioned descendants of non-stacking ancestors are hoisted into this
// list too, so a nested popup can paint above a later sibling's subtree.
void MorphNode::ensurePaintOrder() {
    m_paintOrder.clear();

    std::vector<MorphNode*> neg, blockFlow, inlineFlow, autoLayer, pos;
    bool itemParent = (style.display == CSS::Display::Flex ||
                       style.display == CSS::Display::Grid);
    // Only a stacking context owns hoisted descendants; other nodes just
    // list their direct children (some of which paint further up).
    bool isStackingContext = createsStackingContext();

    auto addEntry = [&](MorphNode* n, bool forceParticipant) {
        bool positioned = n->style.position != CSS::Position::Static;
        bool participant = forceParticipant || positioned || itemParent;
        if (participant) {
            if (n->style.zIndexSet && n->style.zIndex < 0) {
                neg.push_back(n);
            } else if (n->style.zIndexSet && n->style.zIndex > 0) {
                pos.push_back(n);
            } else {
                autoLayer.push_back(n);  // z-index: auto / 0
            }
        } else {
            bool isInline = (n->style.display == CSS::Display::Inline ||
                             n->style.display == CSS::Display::InlineBlock ||
                             n->type == NodeType::Text || n->type == NodeType::Expr);
            if (isInline)
                inlineFlow.push_back(n);
            else
                blockFlow.push_back(n);
        }
    };

    // Collect participants that belong to this stacking context from below
    // a direct child. Stop at nested stacking contexts: their own subtree
    // paints atomically with them.
    std::function<void(MorphNode*)> collectHoisted = [&](MorphNode* n) {
        for (auto* d : n->children) {
#ifdef MORPH_FEATURE_DISPLAY_NONE
            if (d->style.display == CSS::Display::None) continue;
#endif
            bool here = (d->paintParent() == this);
            if (here) addEntry(d, true);
            if (!d->createsStackingContext()) collectHoisted(d);
        }
    };

    for (auto* c : children) {
#ifdef MORPH_FEATURE_DISPLAY_NONE
        if (c->style.display == CSS::Display::None) continue;
#endif
        if (c->paintParent() == this) addEntry(c, false);
        if (isStackingContext && !c->createsStackingContext()) collectHoisted(c);
    }

    auto byZ = [](const MorphNode* a, const MorphNode* b) {
        return a->style.zIndex < b->style.zIndex;
    };
    std::stable_sort(neg.begin(), neg.end(), byZ);
    std::stable_sort(pos.begin(), pos.end(), byZ);

    m_paintOrder.insert(m_paintOrder.end(), neg.begin(), neg.end());
    m_paintOrder.insert(m_paintOrder.end(), blockFlow.begin(), blockFlow.end());
    m_paintOrder.insert(m_paintOrder.end(), inlineFlow.begin(), inlineFlow.end());
    m_paintOrder.insert(m_paintOrder.end(), autoLayer.begin(), autoLayer.end());
    m_paintOrder.insert(m_paintOrder.end(), pos.begin(), pos.end());

    m_paintOrderValid = true;
}

#endif
