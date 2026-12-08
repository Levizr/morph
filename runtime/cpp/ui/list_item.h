#pragma once

#ifdef MORPH_FEATURE_LIST_ITEM

#include "../core/node.h"
#include "rect.h"
#include <cctype>
#include <string>

// `<li>` with a CSS list marker. Marker ordinals follow `<ol start>` and
// `<li value>`; the marker itself paints in the list container's padding
// (outside) or in a first-line inset (inside).
class ListItemNode : public RectNode
{
public:
    int explicitValue = -1;

    ListItemNode() : RectNode(0.0f, 0.0f, 0.0f, 0.0f) { type = NodeType::ListItem; }

    float contentInsetLeft(Renderer*) override { return m_insideInset; }

    void layout(float px, float py, float parentW, float parentH,
                Renderer* r = nullptr, bool applyMargins = true) override
    {
        m_insideInset = 0.0f;
        if (effectivePosition() == CSS::ListStylePosition::Inside)
        {
            Marker m = computeMarker(r);
            if (!m.text.empty())
                m_insideInset = m.width + m.gap;
        }
        RectNode::layout(px, py, parentW, parentH, r, applyMargins);
    }

    int ordinal() const
    {
        MorphNode* container = parent;
        while (container && !container->listStartSet) container = container->parent;
        int cur = container ? container->listStart : 1;
        if (!parent)
            return explicitValue >= 0 ? explicitValue : cur;
        for (auto* c : parent->children)
        {
            if (c == this)
                break;
            if (c->type != NodeType::ListItem)
                continue;
            auto* li = static_cast<ListItemNode*>(c);
            if (li->explicitValue >= 0)
                cur = li->explicitValue;
            cur++;
        }
        return explicitValue >= 0 ? explicitValue : cur;
    }

    void recordDisplayList(Renderer& r) override
    {
        m_marker = computeMarker(&r);
        m_markerValid = true;
        RectNode::recordDisplayList(r);
    }

    int flattenExtra(RenderFrame& frame, FlatRenderNode& fn) override
    {
        Marker m = m_markerValid ? m_marker : computeMarker(nullptr);
        if (m.text.empty())
            return 0;
        FlatTextOp op;
        op.nodeId = fn.id;
        op.text = m.text;
        op.x = m.x;
        op.y = m.y;
        const float* c = effectiveColor();
        op.color[0] = c[0];
        op.color[1] = c[1];
        op.color[2] = c[2];
        op.color[3] = c[3] * fn.opacity;
        op.align = CSS::TextAlign::Left;
        op.centerInk = 1;
        op.fontSize = m.fontSize;
        op.fontWeight = m.fontWeight;
        frame.textOps.push_back(std::move(op));
        return 1;
    }

    void executeDisplayList(Renderer& r) override
    {
        RectNode::executeDisplayList(r);
        drawMarker(r);
    }

    void draw(Renderer& r) override
    {
        RectNode::draw(r);
        drawMarker(r);
    }

private:
    struct Marker
    {
        std::string text;
        float x = 0.0f;
        float y = 0.0f;
        float width = 0.0f;
        float gap = 0.0f;
        float fontSize = 16.0f;
        CSS::FontWeight fontWeight = CSS::FontWeight::Normal;
    };

    float m_insideInset = 0.0f;
    Marker m_marker;
    bool m_markerValid = false;

    CSS::ListStyleType effectiveType() const
    {
        for (const MorphNode* n = this; n; n = n->parent)
            if (n->style.listStyleType != CSS::ListStyleType::Unset)
                return n->style.listStyleType;
        return CSS::ListStyleType::Disc;
    }

    CSS::ListStylePosition effectivePosition() const
    {
        for (const MorphNode* n = this; n; n = n->parent)
            if (n->style.listStylePosition != CSS::ListStylePosition::Unset)
                return n->style.listStylePosition;
        return CSS::ListStylePosition::Outside;
    }

    static std::string alphaOrdinal(int n, bool upper)
    {
        if (n <= 0)
            return std::to_string(n);
        std::string out;
        while (n > 0)
        {
            n--;
            out.insert(out.begin(), (char)((upper ? 'A' : 'a') + n % 26));
            n /= 26;
        }
        return out;
    }

    static std::string romanOrdinal(int n, bool upper)
    {
        if (n <= 0 || n > 3999)
            return std::to_string(n);
        static const struct
        {
            int value;
            const char* text;
        } table[] = {
            {1000, "m"}, {900, "cm"}, {500, "d"}, {400, "cd"}, {100, "c"},
            {90, "xc"},  {50, "l"},   {40, "xl"}, {10, "x"},  {9, "ix"},
            {5, "v"},    {4, "iv"},   {1, "i"},
        };
        std::string out;
        for (auto& e : table)
        {
            while (n >= e.value)
            {
                out += e.text;
                n -= e.value;
            }
        }
        if (upper)
            for (auto& ch : out)
                ch = (char)toupper((unsigned char)ch);
        return out;
    }

    std::string markerText() const
    {
        int n = ordinal();
        switch (effectiveType())
        {
        case CSS::ListStyleType::None:
            return "";
        case CSS::ListStyleType::Disc:
            return "\xE2\x80\xA2"; // •
        case CSS::ListStyleType::Circle:
            // Hollow geometric circle; scaled down in computeMarker so it
            // matches the browser marker box instead of a full-width glyph.
            return "\xE2\x97\x8B"; // ○
        case CSS::ListStyleType::Square:
            return "\xE2\x96\xA0"; // ■
        case CSS::ListStyleType::Decimal:
            return std::to_string(n) + ".";
        case CSS::ListStyleType::LowerAlpha:
            return alphaOrdinal(n, false) + ".";
        case CSS::ListStyleType::UpperAlpha:
            return alphaOrdinal(n, true) + ".";
        case CSS::ListStyleType::LowerRoman:
            return romanOrdinal(n, false) + ".";
        case CSS::ListStyleType::UpperRoman:
            return romanOrdinal(n, true) + ".";
        default:
            return "";
        }
    }

    Marker computeMarker(Renderer* r) const
    {
        Marker m;
        m.text = markerText();
        if (m.text.empty())
            return m;
        m.fontSize = resolvedFontSize(r);
        // Geometric bullets (○/■) are full-width glyphs; browsers size
        // circle/square markers at roughly 0.35em, so shrink the glyph.
        CSS::ListStyleType t = effectiveType();
        if (t == CSS::ListStyleType::Circle || t == CSS::ListStyleType::Square)
            m.fontSize *= 0.62f;
        m.fontWeight = resolvedFontWeight();
        m.gap = resolvedFontSize(r) * 0.4f;
        m.width = r ? r->measureTextWidth(m.text, m.fontSize, m.fontWeight)
                    : m.fontSize * 0.6f * (float)m.text.size();
        float contentLeft = x + m_computedPadding[3];
        if (effectivePosition() == CSS::ListStylePosition::Inside)
            m.x = contentLeft - m_insideInset;
        else
            m.x = contentLeft - m.width - m.gap;
        m.y = y + m_computedPadding[0];
        return m;
    }

    void drawMarker(Renderer& r)
    {
        Marker m = m_markerValid ? m_marker : computeMarker(&r);
        if (m.text.empty())
            return;
        const float* c = effectiveColor();
        r.drawText(m.text, m.x, m.y, const_cast<float*>(c), TextAlign::Left,
                   m.fontSize, m.fontWeight);
    }
};

#endif // MORPH_FEATURE_LIST_ITEM
