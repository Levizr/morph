#pragma once

#ifdef MORPH_FEATURE_LABEL

#include "../core/node.h"
#include "rect.h"
#include <string>

// `<label for="...">` / wrapping label. The press-focus path asks the
// closest node with a focus target, so clicking label text focuses the
// associated control.
class LabelNode : public RectNode
{
public:
    std::string htmlFor;

    LabelNode() : RectNode(0.0f, 0.0f, 0.0f, 0.0f) { type = NodeType::Custom; }

    MorphNode* focusTarget() override { return control(); }

private:
    MorphNode* root()
    {
        MorphNode* n = this;
        while (n->parent)
            n = n->parent;
        return n;
    }

    static MorphNode* findById(MorphNode* n, const std::string& id)
    {
        if (n->nodeId == id)
            return n;
        for (auto* c : n->children)
            if (auto* hit = findById(c, id))
                return hit;
        return nullptr;
    }

    static MorphNode* firstFocusable(MorphNode* n)
    {
        if (n->focusTarget())
            return n;
        for (auto* c : n->children)
            if (auto* hit = firstFocusable(c))
                return hit;
        return nullptr;
    }

    MorphNode* control()
    {
        if (!htmlFor.empty())
        {
            MorphNode* hit = findById(root(), htmlFor);
            return hit ? hit->focusTarget() : nullptr;
        }
        for (auto* c : children)
            if (auto* hit = firstFocusable(c))
                return hit;
        return nullptr;
    }
};

#endif // MORPH_FEATURE_LABEL
