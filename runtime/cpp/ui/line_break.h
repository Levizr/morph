#pragma once

#ifdef MORPH_FEATURE_LINE_BREAK

#include "../core/node.h"

// `<br>`: a zero-width inline item the line positioner treats as a hard
// break. It carries the line-box height so consecutive breaks open blank
// lines.
class LineBreakNode : public MorphNode
{
public:
    LineBreakNode()
    {
        type = NodeType::LineBreak;
        style.display = CSS::Display::Inline;
    }

    bool isLineBreak() const override { return true; }
    bool isEmptyText() const override { return true; }

    void layout(float px, float py, float parentW, float parentH,
                Renderer* r = nullptr, bool applyMargins = true) override
    {
        MorphNode::layout(px, py, parentW, parentH, r, applyMargins);
        w = 0.0f;
        h = resolvedFontSize(r) * 1.4f;
        contentW = 0.0f;
        contentH = h;
    }

    void recordDisplayList(Renderer&) override {}
    void executeDisplayList(Renderer&) override {}
    void draw(Renderer&) override {}
};

#endif // MORPH_FEATURE_LINE_BREAK
