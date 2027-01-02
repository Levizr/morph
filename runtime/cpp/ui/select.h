#pragma once

#ifdef MORPH_FEATURE_SELECT

#include "../core/node.h"
#include "rect.h"
#include <algorithm>
#include <cmath>
#include <string>
#include <vector>

class SelectNode;

// Dropdown surface. An absolutely positioned, z-indexed child of the
// <select> so paint order hoists it above later siblings (browser popup).
// Created lazily on first open and hidden with `display: none` afterwards.
class SelectPopupNode : public RectNode
{
public:
    explicit SelectPopupNode(SelectNode* owner);

    void layout(float px, float py, float parentW, float parentH,
                Renderer* r = nullptr, bool applyMargins = true) override;
    void recordDisplayList(Renderer& r) override;
    int flattenExtra(RenderFrame& frame, FlatRenderNode& fn) override;
    bool onEvent(MorphEvent& e) override;

    bool isOpen() const { return style.display != CSS::Display::None; }
    void setHover(int row);
    int hovered() const { return m_hover; }
    int visibleRows() const { return m_visibleRows; }
    int scrollRow() const { return m_scrollRow; }
    void moveHover(int delta);

private:
    SelectNode* m_owner;
    float m_rowH = 20.0f;
    int m_hover = -1;
    int m_scrollRow = 0;
    int m_visibleRows = 0;
    float m_contentX = 0.0f, m_contentY = 0.0f;
    float m_contentW = 0.0f;
};

class SelectNode : public RectNode
{
public:
    struct Option
    {
        std::string value;
        std::string label;
        bool disabled = false;
    };

    std::vector<Option> options;
    int selected = -1;
    bool disabled = false;
    SelectPopupNode* m_popup = nullptr;

    SelectNode() : RectNode(0.0f, 0.0f, 0.0f, 0.0f)
    {
        type = NodeType::Select;
        style.display = CSS::Display::InlineBlock;
    }

    bool focusable() const override { return !disabled && MorphNode::focusable(); }

    AgentInfo agentInfo() const override {
        AgentInfo info;
        info.role = "combobox";
        info.disabled = disabled;
        if (selected >= 0 && selected < (int)options.size())
        {
            info.hasValue = true;
            info.value = options[(size_t)selected].value;
            info.name = options[(size_t)selected].label;
        }
        return info;
    }
    MorphNode* focusTarget() override { return focusable() ? this : nullptr; }

    void addOption(const std::string& value, const std::string& label,
                   bool isSelected, bool isDisabled)
    {
        Option o;
        o.value = value;
        o.label = label;
        o.disabled = isDisabled;
        if (isSelected) selected = (int)options.size();
        options.push_back(std::move(o));
    }

    std::string selectedValue() const
    {
        if (selected < 0 || selected >= (int)options.size()) return {};
        return options[(size_t)selected].value;
    }

    void setSelectedValue(const std::string& v)
    {
        for (size_t i = 0; i < options.size(); i++)
        {
            if (options[i].value == v)
            {
                if ((int)i != selected)
                {
                    selected = (int)i;
                    if (m_popup) m_popup->setHover(selected);
                    markDirty(PaintDirty);
                }
                return;
            }
        }
    }

    float contentWidth(Renderer* r) override
    {
        if (style.explicitWidth.isSet()) return MorphNode::contentWidth(r);
        float fs = resolvedFontSize(r);
        CSS::FontWeight fw = resolvedFontWeight();
        float best = 0.0f;
        for (const auto& o : options)
        {
            float w = r ? r->measureTextWidth(o.label, fs, fw)
                        : fs * 0.6f * (float)o.label.size();
            if (w > best) best = w;
        }
        UnitEnv env = unitEnv(0.0f, r);
        float pl = resolveUnits(style.padding[3], env);
        float pr = resolveUnits(style.padding[1], env);
        float arrow = fs * 1.1f;
        float bwH = 0.0f;
#ifdef MORPH_FEATURE_BORDER
        bwH = borderOuterH(style, env);
#endif
        return best + arrow + pl + pr + bwH;
    }

    int clampOrdinal() const
    {
        if (options.empty()) return -1;
        if (selected < 0) return 0;
        if (selected >= (int)options.size()) return (int)options.size() - 1;
        return selected;
    }

    void chooseIndex(int idx, bool fire)
    {
        if (idx < 0 || idx >= (int)options.size()) return;
        if (options[(size_t)idx].disabled) return;
        if (selected != idx)
        {
            selected = idx;
            markDirty(PaintDirty);
            if (fire) fireValueEvents();
        }
    }

    void selectNext(int dir, bool fire)
    {
        if (options.empty()) return;
        int i = clampOrdinal();
        for (int step = 0; step < (int)options.size(); step++)
        {
            i += dir;
            if (i < 0) i = (int)options.size() - 1;
            if (i >= (int)options.size()) i = 0;
            if (!options[(size_t)i].disabled)
            {
                chooseIndex(i, fire);
                return;
            }
        }
    }

    void openPopup();
    void closePopup();

    void layout(float px, float py, float parentW, float parentH,
                Renderer* r = nullptr, bool applyMargins = true) override
    {
        RectNode::layout(px, py, parentW, parentH, r, applyMargins);
        m_fs = resolvedFontSize(r);
        m_fw = resolvedFontWeight();
        if (m_popup && m_fs > 0.0f) m_popup->setHover(m_popup->hovered());
    }

    int flattenExtra(RenderFrame& frame, FlatRenderNode& fn) override
    {
        int n = 0;
        float fs = m_fs > 0.0f ? m_fs : resolvedFontSize(nullptr);
        float lineH = fs * 1.4f;
        float textY = y + (h - lineH) * 0.5f;
        float left = x + m_computedPadding[3];
        float right = x + w - m_computedPadding[1];

        auto push = [&](const std::string& text, float px, const float* col) {
            FlatTextOp op;
            op.nodeId = fn.id;
            op.text = text;
            op.x = px;
            op.y = textY;
            op.color[0] = col[0]; op.color[1] = col[1];
            op.color[2] = col[2]; op.color[3] = col[3] * fn.opacity;
            op.align = CSS::TextAlign::Left;
            op.centerInk = 1;
            op.fontSize = fs;
            op.fontWeight = m_fw;
            frame.textOps.push_back(std::move(op));
            n++;
        };

        float col[4] = {style.color[0], style.color[1], style.color[2], style.color[3]};
        if (disabled)
        {
            col[3] *= 0.45f;
        }
        int idx = clampOrdinal();
        if (idx >= 0) push(options[(size_t)idx].label, left, col);

        // Disclosure triangle at the trailing edge.
        float arrow[4] = {col[0], col[1], col[2], col[3] * 0.75f};
        static const char kArrow[] = "\xE2\x96\xBE"; // ▾
        float ax = right - fs * 0.9f;
        if (ax < left) ax = left;
        push(kArrow, ax, arrow);
        return n;
    }

    bool onEvent(MorphEvent& e) override
    {
        if (disabled) return true;
        if (e.type == EventType::MouseDown)
        {
            if (m_popup && m_popup->isOpen()) closePopup();
            else openPopup();
            return true;
        }
        return MorphNode::onEvent(e);
    }

    bool onKeyEvent(const MorphEvent& e) override
    {
        if (disabled || e.type != EventType::KeyDown) return false;
        const std::string& k = e.key;
        auto is = [&](const char* a) {
            size_t n = 0;
            for (; n < k.size() && a[n]; n++)
                if (tolower((unsigned char)k[n]) != tolower((unsigned char)a[n]))
                    return false;
            return n == k.size() && a[n] == '\0';
        };
        bool open = m_popup && m_popup->isOpen();
        if (is("Escape"))
        {
            if (open) { closePopup(); return true; }
            return false;
        }
        if (is("ArrowDown") || is("Down"))
        {
            if (open) m_popup->moveHover(1);
            else selectNext(1, true);
            return true;
        }
        if (is("ArrowUp") || is("Up"))
        {
            if (open) m_popup->moveHover(-1);
            else selectNext(-1, true);
            return true;
        }
        if (is("Home"))
        {
            if (open) m_popup->setHover(0);
            else chooseIndex(0, true);
            return true;
        }
        if (is("End"))
        {
            if (open) m_popup->setHover((int)options.size() - 1);
            else chooseIndex((int)options.size() - 1, true);
            return true;
        }
        if (is("Enter") || is(" ") || is("Space"))
        {
            if (open)
            {
                int h = m_popup->hovered();
                if (h < 0) h = clampOrdinal();
                chooseIndex(h, true);
                closePopup();
            }
            else
            {
                openPopup();
            }
            return true;
        }
        return false;
    }

    // An open popup must tick so the blur safety-net in update()
    // below runs even when nothing else in the subtree is active.
    bool localTickWork() const override
    {
        return MorphNode::localTickWork() || (m_popup && m_popup->isOpen());
    }

    void update(float dt) override
    {
        MorphNode::update(dt);
        // Clicking anywhere else blurs the select; an open popup must not
        // linger over the page.
        if (!focused && m_popup && m_popup->isOpen()) closePopup();
    }

private:
    float m_fs = 0.0f;
    CSS::FontWeight m_fw = CSS::FontWeight::Normal;

    void fireValueEvents()
    {
        MorphEvent me;
        me.type = EventType::Focus;
        JsObject evt = buildEventJs(me);
        std::string v = selectedValue();
        evt.set("value", JsString(v));
        evt.set("type", JsString("change"));
        JsObject target;
        target.set("value", JsString(v));
        target.set("id", JsString(nodeId));
        target.set("type", JsString("select"));
        evt.set("target", target);
        evt.set("currentTarget", target);
        if (onInput) onInput(evt);
        if (onChange) onChange(evt);
    }
};

// ── SelectPopupNode definitions (SelectNode is complete here) ──────────

inline SelectPopupNode::SelectPopupNode(SelectNode* owner)
    : RectNode(0.0f, 0.0f, 0.0f, 0.0f), m_owner(owner)
{
    type = NodeType::Custom;
    style.display = CSS::Display::None;
    style.bgColor[0] = 1.0f;
    style.bgColor[1] = 1.0f;
    style.bgColor[2] = 1.0f;
    style.bgColor[3] = 1.0f;
    style.padding[0] = pxLen(4.0f);
    style.padding[1] = pxLen(0.0f);
    style.padding[2] = pxLen(4.0f);
    style.padding[3] = pxLen(0.0f);
#ifdef MORPH_FEATURE_POSITION
    style.position = CSS::Position::Absolute;
    style.left = pxLen(0.0f);
    style.right = pxLen(0.0f);
    style.top = CssLength{100.0f, LengthUnit::Pct};
#endif
#ifdef MORPH_FEATURE_ZINDEX
    style.zIndex = 1000;
    style.zIndexSet = true;
#endif
#ifdef MORPH_FEATURE_BORDER
    style.borderWidth = pxLen(1.0f);
    style.borderStyle = CSS::BorderStyle::Solid;
    style.borderColor[0] = 0.46f;
    style.borderColor[1] = 0.46f;
    style.borderColor[2] = 0.46f;
    style.borderColor[3] = 1.0f;
#endif
}

inline void SelectPopupNode::layout(float px, float py, float parentW, float parentH,
                                    Renderer* r, bool applyMargins)
{
    RectNode::layout(px, py, parentW, parentH, r, applyMargins);
    float fs = resolvedFontSize(r);
    m_rowH = fs * 1.75f;
    int total = (int)m_owner->options.size();
    const int kMaxVisible = 8;
    m_visibleRows = total < kMaxVisible ? total : kMaxVisible;
    if (m_scrollRow > total - m_visibleRows) m_scrollRow = total - m_visibleRows;
    if (m_scrollRow < 0) m_scrollRow = 0;

    float pt = m_computedPadding[0];
    float pb = m_computedPadding[2];
    float bwT = 0.0f, bwB = 0.0f, bwL = 0.0f;
#ifdef MORPH_FEATURE_BORDER
    UnitEnv env = unitEnv(0.0f, r);
    bwT = getBorderWidth(style, 0, env);
    bwB = getBorderWidth(style, 2, env);
    bwL = getBorderWidth(style, 3, env);
#endif
    h = (float)m_visibleRows * m_rowH + pt + pb + bwT + bwB;
    contentH = h;
    m_contentX = x + bwL + m_computedPadding[3];
    m_contentY = y + bwT + pt;
    m_contentW = w - m_computedPadding[3] - m_computedPadding[1];
    if (m_contentW < 0.0f) m_contentW = 0.0f;
}

inline void SelectPopupNode::recordDisplayList(Renderer& r)
{
    RectNode::recordDisplayList(r);
    if (m_hover < 0) return;
    int row = m_hover - m_scrollRow;
    if (row < 0 || row >= m_visibleRows) return;
    float cr[4] = {0.20f, 0.45f, 0.95f, 1.0f};
    DrawOp op;
    op.setRect(m_contentX, m_contentY + (float)row * m_rowH, m_contentW,
               m_rowH, cr);
    m_displayList.push_back(op);
}

inline int SelectPopupNode::flattenExtra(RenderFrame& frame, FlatRenderNode& fn)
{
    int count = 0;
    float fs = resolvedFontSize(nullptr);
    float lineH = fs * 1.4f;
    for (int row = 0; row < m_visibleRows; row++)
    {
        int idx = m_scrollRow + row;
        if (idx < 0 || idx >= (int)m_owner->options.size()) break;
        const auto& o = m_owner->options[(size_t)idx];
        bool hot = (idx == m_hover);
        float col[4];
        if (o.disabled)
        {
            col[0] = 0.55f; col[1] = 0.55f; col[2] = 0.55f; col[3] = 1.0f;
        }
        else if (hot)
        {
            col[0] = 1.0f; col[1] = 1.0f; col[2] = 1.0f; col[3] = 1.0f;
        }
        else
        {
            col[0] = style.color[0]; col[1] = style.color[1];
            col[2] = style.color[2]; col[3] = style.color[3];
        }
        float yPos = m_contentY + (float)row * m_rowH + (m_rowH - lineH) * 0.5f;
        FlatTextOp op;
        op.nodeId = fn.id;
        op.text = o.label;
        op.x = m_contentX + 8.0f;
        op.y = yPos;
        op.color[0] = col[0]; op.color[1] = col[1];
        op.color[2] = col[2]; op.color[3] = col[3] * fn.opacity;
        op.align = CSS::TextAlign::Left;
        op.centerInk = 1;
        op.fontSize = fs;
        op.fontWeight = resolvedFontWeight();
        frame.textOps.push_back(std::move(op));
        count++;
    }
    return count;
}

inline void SelectPopupNode::setHover(int row)
{
    if (row < -1) row = -1;
    if (row >= (int)m_owner->options.size()) row = (int)m_owner->options.size() - 1;
    if (row == m_hover) return;
    m_hover = row;
    if (m_hover >= 0)
    {
        if (m_hover < m_scrollRow) m_scrollRow = m_hover;
        if (m_hover >= m_scrollRow + m_visibleRows)
            m_scrollRow = m_hover - m_visibleRows + 1;
        if (m_scrollRow < 0) m_scrollRow = 0;
    }
    markDirty(PaintDirty);
}

inline void SelectPopupNode::moveHover(int delta)
{
    if (m_owner->options.empty()) return;
    int row = m_hover;
    for (int step = 0; step < (int)m_owner->options.size(); step++)
    {
        row += delta;
        if (row < 0) row = (int)m_owner->options.size() - 1;
        if (row >= (int)m_owner->options.size()) row = 0;
        if (!m_owner->options[(size_t)row].disabled)
        {
            setHover(row);
            return;
        }
    }
}

inline bool SelectPopupNode::onEvent(MorphEvent& e)
{
    if (e.type == EventType::MouseMove)
    {
        if (m_rowH > 0.0f)
        {
            int row = (int)std::floor((e.y - m_contentY) / m_rowH);
            if (row >= 0 && row < m_visibleRows)
                setHover(m_scrollRow + row);
            else
                setHover(-1);
        }
        return true;
    }
    if (e.type == EventType::MouseDown && m_rowH > 0.0f)
    {
        int row = (int)std::floor((e.y - m_contentY) / m_rowH);
        if (row >= 0 && row < m_visibleRows)
        {
            int idx = m_scrollRow + row;
            m_owner->chooseIndex(idx, true);
            m_owner->closePopup();
        }
        return true;
    }
    if (e.type == EventType::Scroll)
    {
        int maxScroll = (int)m_owner->options.size() - m_visibleRows;
        if (maxScroll < 0) maxScroll = 0;
        m_scrollRow += (e.scroll > 0.0f) ? -1 : 1;
        if (m_scrollRow < 0) m_scrollRow = 0;
        if (m_scrollRow > maxScroll) m_scrollRow = maxScroll;
        if (m_hover >= 0 && m_hover < m_scrollRow) m_hover = m_scrollRow;
        if (m_hover >= m_scrollRow + m_visibleRows)
            m_hover = m_scrollRow + m_visibleRows - 1;
        e.scroll = 0.0f;
        markDirty(PaintDirty);
        return true;
    }
    return false;
}

inline void SelectNode::openPopup()
{
    if (disabled) return;
    if (!m_popup)
    {
        m_popup = new SelectPopupNode(this);
        addChild(m_popup);
    }
    m_popup->style.display = CSS::Display::Block;
    int idx = clampOrdinal();
    m_popup->setHover(idx);
    m_popup->markDirty(LayoutDirty);
    markDirty(LayoutDirty);
    invalidatePaintOrder();
    requestFocus();
}

inline void SelectNode::closePopup()
{
    if (!m_popup || !m_popup->isOpen()) return;
    m_popup->style.display = CSS::Display::None;
    m_popup->markDirty(LayoutDirty);
    markDirty(LayoutDirty);
    invalidatePaintOrder();
}

#endif // MORPH_FEATURE_SELECT
