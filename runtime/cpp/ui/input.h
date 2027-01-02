#pragma once
#include "../core/node.h"
#include "../core/event.h"
#include "../core/clipboard.h"
#include "radius.h"
#include "border_paint.h"
#ifdef MORPH_FEATURE_SHADOW
#include "shadow_paint.h"
#endif
#include <unordered_set>
#include <algorithm>
#include <chrono>
#include <cstring>
#include <cmath>
#include <cstdio>
#include <cstdlib>

class InputNode : public MorphNode {
public:
    // ── Browser-parity attributes (always present — a few bytes) ──
    std::string value;
    std::string placeholder;
    // HTML spec: maxlength counts UTF-16 code units; when absent the
    // browser hard cap applies (524288 = 512K code units).
    int maxLength = 524288;
    int minLength = -1;          // -1 = unset; validation-only, never blocks typing
    bool disabled = false;
    std::string inputType = "text";   // "text" | "password" | "range"
    // ── <input type="range"> ──────────────────────────────────────
    // Browser semantics: value sanitizes (clamp to [min,max], snap to
    // step from min, default = midpoint), the `value` string mirrors
    // the numeric value so `e.target.value` works for handlers, drags
    // and arrow keys fire input/change like text edits.
    bool isRange = false;
    double rangeMin = 0.0;
    double rangeMax = 100.0;
    double rangeStep = 1.0;
    double rangeValue = 50.0;

    double sanitizeRangeValue(double v) const {
        double lo = rangeMin, hi = rangeMax;
        if (hi < lo) hi = lo;
        if (std::isnan(v)) return lo;
        v = std::clamp(v, lo, hi);
        // The maximum is always a valid value, even off the step grid.
        if (v >= hi) return hi;
        double st = (rangeStep > 0.0 && !std::isnan(rangeStep)) ? rangeStep : 1.0;
        double snapped = lo + std::round((v - lo) / st) * st;
        if (snapped < lo) snapped = lo;
        if (snapped > hi) snapped = hi;
        return snapped;
    }
    std::string formatRangeValue() const {
        double v = rangeValue == 0.0 ? 0.0 : rangeValue; // fold -0
        char buf[40];
        std::snprintf(buf, sizeof(buf), "%.10g", v);
        return buf;
    }
    void syncRangeValueString() { value = formatRangeValue(); }
    void initRange(double mn, double mx, double st) {
        rangeMin = std::isnan(mn) ? 0.0 : mn;
        rangeMax = std::isnan(mx) ? 100.0 : mx;
        if (rangeMax < rangeMin) rangeMax = rangeMin;
        rangeStep = (st > 0.0 && !std::isnan(st)) ? st : 1.0;
        isRange = true;
        inputType = "range";
        rangeValue = sanitizeRangeValue(rangeMin + (rangeMax - rangeMin) * 0.5);
        syncRangeValueString();
        markDirty(PaintDirty);
    }
    // Programmatic set (controlled components): sanitizes like the DOM
    // value IDL setter and never fires events.
    void setRangeValue(double v) {
        if (!isRange) return;
        double s = sanitizeRangeValue(v);
        bool changed = s != rangeValue;
        rangeValue = s;
        syncRangeValueString();
        if (changed) markDirty(PaintDirty);
    }
    // The thumb (kRangeThumbD tall) is painted centered on the track
    // and routinely overflows a short track box vertically; damage
    // tracking must cover it or retained renderers ghost the thumb.
    void paintOverflow(float& l, float& t, float& r, float& b) const override
    {
        l = r = 0.0f;
        if (isRange)
        {
            float over = (kRangeThumbD - h) * 0.5f;
            t = b = over > 0.0f ? over : 0.0f;
        }
        else
        {
            t = b = 0.0f;
        }
    }
    // ── Range geometry/paint ──────────────────────────────────────
    static constexpr float kRangeThumbD = 16.0f;
    static constexpr float kRangeTrackH = 4.0f;
    struct RangeGeom {
        float left = 0, right = 0, centerY = 0, thumbCX = 0;
        float travel() const { return right - left - kRangeThumbD; }
    };
    RangeGeom rangeGeometry() const {
        RangeGeom g;
        float bwL = 0.0f, bwR = 0.0f, bwT = 0.0f, bwB = 0.0f;
#ifdef MORPH_FEATURE_BORDER
        UnitEnv env = const_cast<InputNode*>(this)->unitEnv(0.0f, nullptr);
        bwL = getBorderWidth(style, 3, env);
        bwR = getBorderWidth(style, 1, env);
        bwT = getBorderWidth(style, 0, env);
        bwB = getBorderWidth(style, 2, env);
#endif
        g.left = x + bwL + m_computedPadding[3];
        g.right = x + w - bwR - m_computedPadding[1];
        float top = y + bwT + m_computedPadding[0];
        float bottom = y + h - bwB - m_computedPadding[2];
        g.centerY = (top + bottom) * 0.5f;
        float frac = (rangeMax > rangeMin)
                         ? (float)((rangeValue - rangeMin) / (rangeMax - rangeMin))
                         : 0.0f;
        frac = std::clamp(frac, 0.0f, 1.0f);
        float travel = g.travel() > 0.0f ? g.travel() : 0.0f;
        g.thumbCX = g.left + kRangeThumbD * 0.5f + frac * travel;
        return g;
    }
    double rangeValueFromX(float mx) const {
        RangeGeom g = rangeGeometry();
        float travel = g.travel();
        double frac = 0.0;
        if (travel > 0.0f)
            frac = (double)((mx - (g.left + kRangeThumbD * 0.5f)) / travel);
        else
            frac = mx < g.thumbCX ? 0.0 : 1.0;
        frac = std::clamp(frac, 0.0, 1.0);
        return rangeMin + frac * (rangeMax - rangeMin);
    }
    void rangeColors(float track[4], float fill[4], float thumb[4]) const {
        float dim = disabled ? 0.45f : 1.0f;
        if (style.accentColorSet) {
            for (int i = 0; i < 4; i++) {
                fill[i] = style.accentColor[i];
                thumb[i] = style.accentColor[i];
                track[i] = style.accentColor[i];
            }
            track[3] *= 0.30f;
        } else {
            float tc[4] = {0.72f, 0.72f, 0.72f, 1.0f};
            float fc[4] = {0.42f, 0.42f, 0.42f, 1.0f};
            float uc[4] = {0.94f, 0.94f, 0.94f, 1.0f};
            memcpy(track, tc, sizeof(float) * 4);
            memcpy(fill, fc, sizeof(float) * 4);
            memcpy(thumb, uc, sizeof(float) * 4);
        }
        track[3] *= dim;
        fill[3] *= dim;
        thumb[3] *= dim;
    }
    void appendRangeOps(float sx, float sy, float sw, float sh) {
        (void)sx; (void)sy; (void)sw; (void)sh;
        RangeGeom g = rangeGeometry();
        float track[4], fill[4], thumb[4];
        rangeColors(track, fill, thumb);
        float trackW = g.right - g.left;
        if (trackW <= 0.0f) return;
        float tr[4] = {kRangeTrackH * 0.5f, kRangeTrackH * 0.5f,
                       kRangeTrackH * 0.5f, kRangeTrackH * 0.5f};
        float fillW = g.thumbCX - g.left;
        DrawOp trackOp;
        trackOp.setRounded(g.left, g.centerY - kRangeTrackH * 0.5f, trackW,
                           kRangeTrackH, tr, track);
        m_displayList.push_back(trackOp);
        if (fillW > 0.0f) {
            DrawOp fillOp;
            fillOp.setRounded(g.left, g.centerY - kRangeTrackH * 0.5f, fillW,
                              kRangeTrackH, tr, fill);
            m_displayList.push_back(fillOp);
        }
        float ur[4] = {kRangeThumbD * 0.5f, kRangeThumbD * 0.5f,
                       kRangeThumbD * 0.5f, kRangeThumbD * 0.5f};
        DrawOp thumbOp;
        thumbOp.setRounded(g.thumbCX - kRangeThumbD * 0.5f,
                           g.centerY - kRangeThumbD * 0.5f, kRangeThumbD,
                           kRangeThumbD, ur, thumb);
        m_displayList.push_back(thumbOp);
    }
    void drawRangeDirect(Renderer& r, float sx, float sy, float sw, float sh) {
        (void)sx; (void)sy; (void)sw; (void)sh;
        RangeGeom g = rangeGeometry();
        float track[4], fill[4], thumb[4];
        rangeColors(track, fill, thumb);
        float trackW = g.right - g.left;
        if (trackW <= 0.0f) return;
        float tr[4] = {kRangeTrackH * 0.5f, kRangeTrackH * 0.5f,
                       kRangeTrackH * 0.5f, kRangeTrackH * 0.5f};
        r.drawRoundedRect(g.left, g.centerY - kRangeTrackH * 0.5f, trackW,
                          kRangeTrackH, tr, track);
        float fillW = g.thumbCX - g.left;
        if (fillW > 0.0f)
            r.drawRoundedRect(g.left, g.centerY - kRangeTrackH * 0.5f, fillW,
                              kRangeTrackH, tr, fill);
        float ur[4] = {kRangeThumbD * 0.5f, kRangeThumbD * 0.5f,
                       kRangeThumbD * 0.5f, kRangeThumbD * 0.5f};
        r.drawRoundedRect(g.thumbCX - kRangeThumbD * 0.5f,
                          g.centerY - kRangeThumbD * 0.5f, kRangeThumbD,
                          kRangeThumbD, ur, thumb);
    }
    // ── <textarea> ────────────────────────────────────────────────
    // Multiline mode shares this editor's selection/undo/clipboard code;
    // only layout and rendering branch. Fixed-height box with soft word
    // wrap and internal vertical scrolling, like browsers.
    bool multiline = false;
    int rows = 2;                     // HTML default
    int cols = 20;                    // HTML default (ch units)

    bool focusable() const override { return !disabled && MorphNode::focusable(); }

    // Agent semantic surface: password values are redacted here so the
    // bridge can never serialize a credential.
    AgentInfo agentInfo() const override {
        AgentInfo info;
        info.role = isRange ? "slider"
                    : inputType == "checkbox" ? "checkbox"
                    : inputType == "radio" ? "radio"
                    : "textbox";
        info.name = placeholder;
        info.hasValue = true;
        info.password = (inputType == "password");
        info.value = info.password ? "[redacted]" : value;
        info.disabled = disabled;
        return info;
    }
    MorphNode* focusTarget() override { return focusable() ? this : nullptr; }

    // Reserve text lines like browsers: without it an empty input is only
    // padding + border tall (content height zero). A textarea reserves
    // `rows` lines and keeps that as its fixed height.
    void layout(float px, float py, float parentW, float parentH,
                Renderer* r = nullptr, bool applyMargins = true) override {
        MorphNode::layout(px, py, parentW, parentH, r, applyMargins);
        if (!style.explicitHeight.isSet()) {
            float lineH = r ? r->lineHeightPx(m_computedFontSize, resolvedFontWeight())
                            : m_computedFontSize * 1.4f;
            int lines = multiline ? (rows > 0 ? rows : 1) : 1;
            float need = lineH * (float)lines
                         + m_computedPadding[0] + m_computedPadding[2];
#ifdef MORPH_FEATURE_BORDER
            UnitEnv bwEnv = unitEnv(0.0f, r);
            need += resolveUnits(style.borderWidth, bwEnv) * 2.0f;
#endif
            if (h < need) h = need;
            if (contentH < need) contentH = need;
        }
    }

    // Intrinsic inline width: `cols` characters. Browsers measure the `0`
    // advance (the `ch` unit), so a monospace default looks right and
    // proportional fonts stay consistent with CSS `ch`.
    float contentWidth(Renderer* r) override {
        if (!multiline || style.explicitWidth.isSet())
            return MorphNode::contentWidth(r);
        float fs = resolvedFontSize(r);
        float chW = r ? r->measureTextWidth("0", fs, resolvedFontWeight())
                      : fs * 0.6f;
        int n = cols > 0 ? cols : 1;
        UnitEnv env = unitEnv(0.0f, r);
        float pl = resolveUnits(style.padding[3], env);
        float pr = resolveUnits(style.padding[1], env);
        float bwH = 0.0f;
#ifdef MORPH_FEATURE_BORDER
        bwH = borderOuterH(style, env);
#endif
        return chW * (float)n + pl + pr + bwH;
    }

    static constexpr int BROWSER_MAX_LENGTH = 524288;
    // Horizontal content padding shared by layout, rendering and hit-testing.
    static constexpr float kPadX = 10.0f;
    // Max bytes of clipboard we will even consider (max code units * max 4 bytes/char).
    static constexpr size_t kMaxClipboardBytes = (size_t)BROWSER_MAX_LENGTH * 4;

    // ── Lifetime tracking for reentrancy UAF guard ──────────────────
    // JS callbacks (onInput/onChange) may delete `this` (e.g. parent.removeChild).
    // After any callback we must not touch `this` without checking liveness.
    static std::unordered_set<InputNode*>& liveSet() {
        static std::unordered_set<InputNode*> s;
        return s;
    }
    static bool isAlive(InputNode* p) { return liveSet().find(p) != liveSet().end(); }

    ~InputNode() override {
        liveSet().erase(this);
        if (MorphNode::s_mouseCapture == this) MorphNode::s_mouseCapture = nullptr;
        if (MorphNode::s_focusedNode == this) MorphNode::s_focusedNode = nullptr;
        // Invalidate any dangling renderer pointer held by this node.
        m_lastRenderer = nullptr;
    }

    InputNode() {
        type = NodeType::Input;
        style.cursor = CSS::Cursor::Text;
        liveSet().insert(this);
    }

    // ── Helpers for sanitization / truncation ───────────────────────
    // Strip C0 controls, DEL, surrogates, >0x10FFFF and truncated sequences.
    static std::string sanitizeInputText(const std::string& s) {
        std::string out;
        out.reserve(s.size());
        for (size_t i = 0; i < s.size();) {
            unsigned char b = (unsigned char)s[i];
            int len = (b < 0x80) ? 1 : ((b >> 5) == 0x6) ? 2 : ((b >> 4) == 0xE) ? 3 : 4;
            if (i + len > s.size()) break;
            unsigned cp = 0xFFFD;
            switch (len) {
                case 1: cp = b; break;
                case 2: cp = ((b & 0x1F) << 6) | (s[i+1] & 0x3F); break;
                case 3: cp = ((b & 0x0F) << 12) | ((s[i+1] & 0x3F) << 6) | (s[i+2] & 0x3F); break;
                default: cp = ((b & 0x07) << 18) | ((s[i+1] & 0x3F) << 12) | ((s[i+2] & 0x3F) << 6) | (s[i+3] & 0x3F); break;
            }
            bool ok = cp >= 0x20 && cp != 0x7F && (cp < 0xD800 || cp > 0xDFFF) && cp <= 0x10FFFF;
            if (ok) out.append(s, i, len);
            i += len;
        }
        return out;
    }
    // Multiline values keep `\n` (and normalize CR/CRLF to it); tabs expand
    // to four spaces so the renderer never has to deal with control glyphs.
    static std::string sanitizeMultilineText(const std::string& s) {
        std::string out;
        out.reserve(s.size());
        for (size_t i = 0; i < s.size();) {
            unsigned char b = (unsigned char)s[i];
            if (b == '\r') {
                out += '\n';
                i++;
                if (i < s.size() && s[i] == '\n') i++;
                continue;
            }
            if (b == '\t') {
                out += "    ";
                i++;
                continue;
            }
            int len = (b < 0x80) ? 1 : ((b >> 5) == 0x6) ? 2 : ((b >> 4) == 0xE) ? 3 : 4;
            if (i + len > s.size()) break;
            unsigned cp = 0xFFFD;
            switch (len) {
                case 1: cp = b; break;
                case 2: cp = ((b & 0x1F) << 6) | (s[i+1] & 0x3F); break;
                case 3: cp = ((b & 0x0F) << 12) | ((s[i+1] & 0x3F) << 6) | (s[i+2] & 0x3F); break;
                default: cp = ((b & 0x07) << 18) | ((s[i+1] & 0x3F) << 12) | ((s[i+2] & 0x3F) << 6) | (s[i+3] & 0x3F); break;
            }
            bool ok = (cp >= 0x20 || cp == 0x0A) && cp != 0x7F &&
                      (cp < 0xD800 || cp > 0xDFFF) && cp <= 0x10FFFF;
            if (ok) out.append(s, i, len);
            i += len;
        }
        return out;
    }
    std::string sanitizeValue(const std::string& s) const {
        return multiline ? sanitizeMultilineText(s) : sanitizeInputText(s);
    }
    static std::string truncateUTF16(const std::string& s, int maxUnits) {
        if (maxUnits <= 0) return "";
        if ((int)s.size() <= maxUnits) { // fast path for ASCII: bytes == units
            // Still need to count astral (2 units) - check if any 4-byte seq
            bool hasAstral = false;
            for (unsigned char c : s) if (c >= 0xF0) { hasAstral = true; break; }
            if (!hasAstral) return s.substr(0, (size_t)maxUnits);
        }
        int units = 0;
        size_t pos = 0;
        for (size_t i = 0; i < s.size();) {
            unsigned char b = (unsigned char)s[i];
            int len = (b < 0x80) ? 1 : ((b >> 5) == 0x6) ? 2 : ((b >> 4) == 0xE) ? 3 : 4;
            if (i + len > s.size()) break;
            unsigned cp = 0xFFFD;
            switch (len) {
                case 1: cp = b; break;
                case 2: cp = ((b & 0x1F) << 6) | (s[i+1] & 0x3F); break;
                case 3: cp = ((b & 0x0F) << 12) | ((s[i+1] & 0x3F) << 6) | (s[i+2] & 0x3F); break;
                default: cp = ((b & 0x07) << 18) | ((s[i+1] & 0x3F) << 12) | ((s[i+2] & 0x3F) << 6) | (s[i+3] & 0x3F); break;
            }
            int need = (cp > 0xFFFF) ? 2 : 1;
            if (units + need > maxUnits) break;
            units += need;
            i += len;
            pos = i;
        }
        return s.substr(0, pos);
    }
    int effectiveMaxLength() const {
        if (maxLength < 0 || maxLength > BROWSER_MAX_LENGTH) return BROWSER_MAX_LENGTH;
        return maxLength;
    }

    void setValue(const std::string& v) {
        if (isRange) {
            char* end = nullptr;
            double parsed = std::strtod(v.c_str(), &end);
            if (end != v.c_str())
                setRangeValue(parsed);
            return;
        }
        // Sanitize + cap to browser limit to prevent OOM via JS/IPC.
        std::string nv = sanitizeValue(v);
        if (utf16Length(nv) > BROWSER_MAX_LENGTH) nv = truncateUTF16(nv, BROWSER_MAX_LENGTH);
        if (value == nv) return;
        // No exceptions in shipped builds (-fno-exceptions): allocation
        // failure terminates, same as the rest of the runtime.
        value = std::move(nv);
#ifdef MORPH_FEATURE_INPUT
        clampCaret();
        m_layoutValid = false;
        // Programmatic value changes invalidate the edit history.
        m_undoStack.clear(); m_redoStack.clear();
        m_lastEditKind = EditKind::None;
#endif
        markDirty(PaintDirty);
    }
    void setPlaceholder(const std::string& p) {
        std::string np = sanitizeInputText(p);
        if (utf16Length(np) > BROWSER_MAX_LENGTH) np = truncateUTF16(np, BROWSER_MAX_LENGTH);
        if (placeholder == np) return;
        placeholder = std::move(np);
#ifdef MORPH_FEATURE_INPUT
        m_layoutValid = false;
        markDirty(PaintDirty);
#endif
    }
    void setMaxLength(int ml) {
        int clamped = std::clamp(ml, 0, BROWSER_MAX_LENGTH);
        if (maxLength == clamped) return;
        maxLength = clamped;
#ifdef MORPH_FEATURE_INPUT
        // If current value exceeds new cap, truncate it.
        if (utf16Length(value) > maxLength) {
            value = truncateUTF16(value, maxLength); clampCaret();
        }
        m_layoutValid = false;
        markDirty(PaintDirty);
#endif
    }

    // UTF-16 code-unit length of a UTF-8 string (HTML maxlength semantics:
    // BMP chars count 1, astral chars count 2).
    static int utf16Length(const std::string& s) {
        int units = 0;
        for (size_t i = 0; i < s.size();) {
            unsigned char b = (unsigned char)s[i];
            int len = (b < 0x80) ? 1 : ((b >> 5) == 0x6) ? 2 : ((b >> 4) == 0xE) ? 3 : 4;
            unsigned cp = 0xFFFD;
            if (i + len <= s.size()) {
                switch (len) {
                    case 1: cp = b; break;
                    case 2: cp = ((b & 0x1F) << 6) | (s[i+1] & 0x3F); break;
                    case 3: cp = ((b & 0x0F) << 12) | ((s[i+1] & 0x3F) << 6) | (s[i+2] & 0x3F); break;
                    default: cp = ((b & 0x07) << 18) | ((s[i+1] & 0x3F) << 12)
                                  | ((s[i+2] & 0x3F) << 6) | (s[i+3] & 0x3F); break;
                }
            }
            units += (cp > 0xFFFF) ? 2 : 1;
            i += len;
        }
        return units;
    }

#ifdef MORPH_FEATURE_INPUT
    // ── Editing state ────────────────────────────────────────────
    size_t caret = 0;            // insertion point (byte offset into value)
    size_t selAnchor = 0;        // selection anchor; range = [min, max] of {anchor, caret}
    float scrollX = 0;           // horizontal follow-scroll
    float m_scrollY = 0;         // textarea internal vertical scroll
    float m_scrollTargetY = 0;   // glide target for programmatic smooth scroll
    // Multi-line visual lines (soft-wrapped inside each logical line).
    struct VisualLine { size_t start, end; bool hard; };
    std::vector<VisualLine> m_lines;
    float m_lineH = 0.0f;
    float m_textTop = 0.0f, m_textLeft = 0.0f;
    float m_viewH = 0.0f;
    float m_maxScrollY = 0.0f;

#ifdef MORPH_FEATURE_TEXTAREA
    // ── morphRef scroll surface ──────────────────────────────────
    // A textarea scrolls its own text, not child nodes: report and move
    // m_scrollY instead of the generic scrollY/contentH pair.
    float scrollTopValue() const override { return multiline ? m_scrollY : 0.0f; }
    float scrollTargetTopValue() const override { return multiline ? m_scrollTargetY : 0.0f; }
    float scrollHeightValue() const override {
        if (!multiline) return 0.0f;
        return m_viewH + m_maxScrollY
               + m_computedPadding[0] + m_computedPadding[2];
    }
    float scrollViewportHeight() const override {
        if (!multiline) return 0.0f;
        return m_viewH + m_computedPadding[0] + m_computedPadding[2];
    }
    float scrollWidthValue() const override {
        return multiline ? scrollViewportWidth() : 0.0f;
    }
    float scrollViewportWidth() const override {
        return multiline ? w : 0.0f;
    }
    bool scrollableY() const override { return multiline && m_maxScrollY > 0.0f; }
    bool scrollableX() const override { return false; }
    void setScrollOffset(float x, float y) override {
        setScrollOffsetWithBehavior(x, y, ScrollBehavior::Auto);
    }
    void setScrollOffsetWithBehavior(float x, float y, ScrollBehavior behavior) override {
        (void)x;
        if (!multiline) return;
        float ny = std::clamp(y, 0.0f, m_maxScrollY);
        if (smoothScrollFor(behavior)) {
            if (ny == m_scrollTargetY) return;
            m_scrollTargetY = ny;
            if (ny != m_scrollY) markDirty(PaintDirty);
            return;
        }
        applyTextareaScroll(ny);
    }
    void applyTextareaScroll(float ny) {
        ny = std::clamp(ny, 0.0f, m_maxScrollY);
        m_scrollTargetY = ny;
        if (ny == m_scrollY) return;
        m_scrollY = ny;
        m_followCaret = false;
        m_layoutValid = false;
        markDirty(PaintDirty);
    }
#ifdef MORPH_FEATURE_SCROLL
    void updateSmoothScroll(float dt) override {
        MorphNode::updateSmoothScroll(dt);
        if (m_scrollTargetY == m_scrollY) return;
        float k = 1.0f - std::exp(-12.0f * dt);
        if (k < 0.0f) k = 0.0f;
        if (k > 1.0f) k = 1.0f;
        float v = m_scrollY + (m_scrollTargetY - m_scrollY) * k;
        if (std::fabs(m_scrollTargetY - v) < 0.5f) v = m_scrollTargetY;
        v = std::clamp(v, 0.0f, m_maxScrollY);
        if (v == m_scrollY) return;
        m_scrollY = v;
        m_followCaret = false;
        m_layoutValid = false;
        markDirty(PaintDirty);
    }
#endif // MORPH_FEATURE_SCROLL
    bool isAnimating() const override {
        if (m_scrollTargetY != m_scrollY) return true;
        return MorphNode::isAnimating();
    }
#endif // MORPH_FEATURE_TEXTAREA
    struct SelRect { float x0, x1, y, h; };
    std::vector<SelRect> m_selRects;
    float m_caretYPos = 0.0f, m_overlayH = 0.0f;
    // Follow-scroll only when the caret moved (not when the user wheels
    // the textarea away from it).
    bool m_followCaret = true;
    // Caret blink uses an absolute deadline: the main loop may sleep for the
    // full blink interval (instead of waking every 16 ms), so a dt-based
    // accumulator would miss the toggle after a long idle sleep.
    std::chrono::steady_clock::time_point m_caretNext{};
    std::chrono::steady_clock::time_point m_lastUpdate{};
    bool m_caretOn = true;
    bool m_dragSelecting = false;
    bool m_rangeDragging = false;
#ifdef MORPH_FEATURE_TEXTAREA
    // Vertical scrollbar drag (multiline): offset from thumb top to grab
    // point, so the thumb never jumps when the drag starts.
    bool m_sbDragging = false;
    float m_sbGrabDY = 0.0f;
#endif

    bool hasSelection() const { return selAnchor != caret; }
    size_t selStart() const { return selAnchor < caret ? selAnchor : caret; }
    size_t selEnd() const { return selAnchor < caret ? caret : selAnchor; }
    std::string selectedText() const { return value.substr(selStart(), selEnd() - selStart()); }

    // ── Undo / redo ──────────────────────────────────────────────
    struct EditSnapshot { std::string value; size_t caret; size_t selAnchor; };
    enum class EditKind { None, Type, Other };
    std::vector<EditSnapshot> m_undoStack, m_redoStack;
    EditKind m_lastEditKind = EditKind::None;
    float m_idleSinceEdit = 0.0f;
    bool m_wordDragMode = false;   // double-click then drag extends by words
    static constexpr size_t kMaxUndoDepth = 100;

    // Snapshots the current state before a mutation, starting a fresh undo
    // group. (Only insertText coalesces consecutive keystrokes; it manages
    // its own snapshots.) Fires no callbacks, so cannot kill `this`.
    bool pushUndo() {
        m_redoStack.clear();
        m_undoStack.push_back({value, caret, selAnchor});
        if (m_undoStack.size() > kMaxUndoDepth)
            m_undoStack.erase(m_undoStack.begin());
        return true;
    }

    void applySnapshot(const EditSnapshot& s) {
        value = s.value;
        caret = s.caret;
        selAnchor = s.selAnchor;
        clampCaret();
        m_followCaret = true;
        resetBlink();
        m_layoutValid = false;
        markDirty(PaintDirty);
    }

    void undo() {
        if (disabled || m_undoStack.empty()) return;
        EditSnapshot cur{value, caret, selAnchor};
        applySnapshot(m_undoStack.back());
        m_undoStack.pop_back();
        m_redoStack.push_back(std::move(cur));
        m_lastEditKind = EditKind::None;
        fireValueEvents("change");
    }
    void redo() {
        if (disabled || m_redoStack.empty()) return;
        EditSnapshot cur{value, caret, selAnchor};
        applySnapshot(m_redoStack.back());
        m_redoStack.pop_back();
        m_undoStack.push_back(std::move(cur));
        m_lastEditKind = EditKind::None;
        fireValueEvents("change");
    }

    // ── Word-boundary navigation ─────────────────────────────────
    static bool cpIsSpaceChar(unsigned cp) {
        return cp == ' ' || cp == '\t' || cp == '\v' || cp == '\f' ||
               cp == '\r' || cp == '\n' || cp == 0x85 || cp == 0xA0 ||
               cp == 0x1680 || (cp >= 0x2000 && cp <= 0x200A) ||
               cp == 0x2028 || cp == 0x2029 || cp == 0x202F ||
               cp == 0x205F || cp == 0x3000;
    }
    static bool cpIsAsciiPunct(unsigned cp) {
        return (cp >= 0x21 && cp <= 0x2F) || (cp >= 0x3A && cp <= 0x40) ||
               (cp >= 0x5B && cp <= 0x60) || (cp >= 0x7B && cp <= 0x7E);
    }
    static unsigned decodeCpAt(const std::string& s, size_t pos) {
        unsigned char b = (unsigned char)s[pos];
        int len = (b < 0x80) ? 1 : ((b >> 5) == 0x6) ? 2 : ((b >> 4) == 0xE) ? 3 : 4;
        if (pos + len > s.size()) return b;
        switch (len) {
            case 1: return b;
            case 2: return ((b & 0x1F) << 6) | (s[pos+1] & 0x3F);
            case 3: return ((b & 0x0F) << 12) | ((s[pos+1] & 0x3F) << 6) | (s[pos+2] & 0x3F);
            default: return ((b & 0x07) << 18) | ((s[pos+1] & 0x3F) << 12)
                          | ((s[pos+2] & 0x3F) << 6) | (s[pos+3] & 0x3F);
        }
    }
    // Word = maximal run of non-space chars; ASCII punctuation forms its own
    // run so Ctrl+Left stops between "foo.bar" segments (browser-like).
    size_t prevWordBoundary(size_t pos) {
        size_t p = pos > value.size() ? value.size() : pos;
        while (p > 0 && cpIsSpaceChar(decodeCpAt(value, prevBoundary(value, p))))
            p = prevBoundary(value, p);
        if (p == 0) return 0;
        bool wantPunct = cpIsAsciiPunct(decodeCpAt(value, prevBoundary(value, p)));
        size_t q = prevBoundary(value, p);
        while (q > 0) {
            size_t r = prevBoundary(value, q);
            unsigned c = decodeCpAt(value, r);
            if (cpIsSpaceChar(c) || cpIsAsciiPunct(c) != wantPunct) break;
            q = r;
        }
        return q;
    }
    size_t nextWordBoundary(size_t pos) {
        size_t p = pos >= value.size() ? value.size() : pos;
        while (p < value.size() && cpIsSpaceChar(decodeCpAt(value, p)))
            p = nextBoundary(value, p);
        if (p >= value.size()) return value.size();
        bool wantPunct = cpIsAsciiPunct(decodeCpAt(value, p));
        size_t q = nextBoundary(value, p);
        while (q < value.size()) {
            unsigned c = decodeCpAt(value, q);
            if (cpIsSpaceChar(c) || cpIsAsciiPunct(c) != wantPunct) break;
            q = nextBoundary(value, q);
        }
        return q;
    }

    // Case-insensitive key match without allocating a lowercased copy.
    static bool keyIs(const std::string& k, const char* lit) {
        size_t n = 0;
        for (; n < k.size() && lit[n]; n++)
            if (tolower((unsigned char)k[n]) != tolower((unsigned char)lit[n]))
                return false;
        return n == k.size() && lit[n] == '\0';
    }

    virtual bool onKeyEvent(const MorphEvent& e) override {
        if (disabled) return false;
        if (isRange) {
            double step = rangeStep > 0.0 ? rangeStep : 1.0;
            double span = rangeMax - rangeMin;
            if (keyIs(e.key, "left") || keyIs(e.key, "arrowleft") ||
                keyIs(e.key, "down") || keyIs(e.key, "arrowdown")) {
                setRangeFromUserValue(rangeValue - step);
                return true;
            }
            if (keyIs(e.key, "right") || keyIs(e.key, "arrowright") ||
                keyIs(e.key, "up") || keyIs(e.key, "arrowup")) {
                setRangeFromUserValue(rangeValue + step);
                return true;
            }
            if (keyIs(e.key, "home")) { setRangeFromUserValue(rangeMin); return true; }
            if (keyIs(e.key, "end")) { setRangeFromUserValue(rangeMax); return true; }
            if (keyIs(e.key, "pageup")) { setRangeFromUserValue(rangeValue + span * 0.1); return true; }
            if (keyIs(e.key, "pagedown")) { setRangeFromUserValue(rangeValue - span * 0.1); return true; }
            return false; // let global keydown handlers see other keys
        }
        const std::string& k = e.key;
        bool ctrl = (e.mods & 0x02) != 0;   // GLFW_MOD_CONTROL
        bool shift = (e.mods & 0x01) != 0;  // GLFW_MOD_SHIFT

        if (keyIs(k, "backspace")) {
            bool hadSel = deleteSelection();
            if (!isAlive(this)) return true;
            if (!hadSel && caret > 0) {
                if (!pushUndo()) return true;
                size_t p = ctrl ? prevWordBoundary(caret) : prevBoundary(value, caret);
                value.erase(p, caret - p);
                caret = p;
                m_lastEditKind = EditKind::None;
                if (!valueChanged()) return true;
            }
            return true;
        }
        if (keyIs(k, "delete")) {
            bool hadSel = deleteSelection();
            if (!isAlive(this)) return true;
            if (!hadSel && caret < value.size()) {
                if (!pushUndo()) return true;
                size_t n = ctrl ? nextWordBoundary(caret) : nextBoundary(value, caret);
                value.erase(caret, n - caret);
                m_lastEditKind = EditKind::None;
                if (!valueChanged()) return true;
            }
            return true;
        }
        // Ctrl+Left/Right jump by whole words (Shift extends the selection).
        if (keyIs(k, "left") || keyIs(k, "arrowleft")) {
            if (ctrl) { caret = prevWordBoundary(caret); if (!shift) selAnchor = caret; m_lastEditKind = EditKind::None; onEditVisualChange(); }
            else moveCaret(-1, shift);
            return true;
        }
        if (keyIs(k, "right") || keyIs(k, "arrowright")) {
            if (ctrl) { caret = nextWordBoundary(caret); if (!shift) selAnchor = caret; m_lastEditKind = EditKind::None; onEditVisualChange(); }
            else moveCaret(1, shift);
            return true;
        }
        if (keyIs(k, "home"))  { moveHomeEnd(0, shift); return true; }
        if (keyIs(k, "end"))   { moveHomeEnd(1, shift); return true; }
        if (keyIs(k, "up") || keyIs(k, "arrowup")) {
            if (multiline) moveCaretVertical(-1, shift);
            else moveHomeEnd(0, shift);
            return true;
        }
        if (keyIs(k, "down") || keyIs(k, "arrowdown")) {
            if (multiline) moveCaretVertical(1, shift);
            else moveHomeEnd(1, shift);
            return true;
        }
        if (keyIs(k, "enter") || keyIs(k, "kp_enter") || keyIs(k, "return")) {
            if (multiline) {
                insertText("\n");
                if (!isAlive(this)) return true;
                return true;
            }
            // Single-line inputs never insert a newline (onTextChar rejects
            // control characters), but the keydown must still reach app-level
            // onKeyDown handlers so forms can submit on Enter.
            return false;
        }
        if (ctrl && !k.empty()) {
            if (keyIs(k, "a")) {
                selAnchor = 0; caret = value.size(); m_layoutValid = false;
                onEditVisualChange(); return true;
            }
            if (keyIs(k, "z")) { shift ? redo() : undo(); return true; }
            if (keyIs(k, "y")) { redo(); return true; }
            // Password fields never expose plaintext to the clipboard.
            if (keyIs(k, "c")) { if (inputType != "password") morph::setClipboard(selectedText()); return true; }
            if (keyIs(k, "x")) { if (inputType != "password") morph::setClipboard(selectedText()); deleteSelection(); if (!isAlive(this)) return true; return true; }
            if (keyIs(k, "v")) {
                std::string clip = morph::getClipboard();
                if (clip.size() > kMaxClipboardBytes) clip.resize(kMaxClipboardBytes);
                if (!clip.empty()) insertText(clip);
                // insertText may have deleted `this`.
                if (!isAlive(this)) return true;
                return true;
            }
        }
        return false;   // not consumed — global onKeyDown handlers still fire
    }

    virtual void onTextChar(unsigned int codepoint) override {
        if (isRange) return;
        // Reject C0 controls, DEL and UTF-16 surrogates (never valid scalars).
        if (disabled || codepoint < 0x20 || codepoint == 0x7F ||
            (codepoint >= 0xD800 && codepoint <= 0xDFFF))
            return;
        char buf[5];
        int len = utf8Encode(codepoint, buf);
        insertText(std::string(buf, len));
    }

    virtual bool onEvent(MorphEvent& e) override {
        // Release always runs, even if the field was disabled mid-drag —
        // otherwise the global mouse capture would stay stuck on this node.
        if (e.type == EventType::MouseUp) {
            m_dragSelecting = false;
            m_rangeDragging = false;
            m_wordDragMode = false;
#ifdef MORPH_FEATURE_TEXTAREA
            m_sbDragging = false;
#endif
            if (MorphNode::s_mouseCapture == this)
                MorphNode::s_mouseCapture = nullptr;
        }
        if (!disabled) {
            if (e.type == EventType::Scroll && multiline) {
                float step = m_lineH > 0.0f ? m_lineH * 3.0f : 48.0f;
#ifdef MORPH_FEATURE_SCROLL
                const bool smooth = style.scrollBehaviorSmooth;
#else
                const bool smooth = false;
#endif
                float ny = (smooth ? m_scrollTargetY : m_scrollY) - e.scroll * step;
                if (ny < 0.0f) ny = 0.0f;
                if (ny > m_maxScrollY) ny = m_maxScrollY;
                if (smooth) {
                    if (ny != m_scrollTargetY) {
                        m_scrollTargetY = ny;
                        m_followCaret = false;
                        if (ny != m_scrollY) markDirty(PaintDirty);
                    }
                } else if (ny != m_scrollY) {
                    m_scrollY = ny;
                    m_scrollTargetY = ny;
                    m_followCaret = false;
                    m_layoutValid = false;
                    markDirty(PaintDirty);
                }
                e.scroll = 0.0f;
                return true;
            }
            if (e.type == EventType::MouseDown) {
                if (isRange) {
                    m_rangeDragging = true;
                    MorphNode::s_mouseCapture = this;
                    setRangeFromUserValue(rangeValueFromX(e.x));
                    if (!isAlive(this)) return true;
                    return true;
                }
#ifdef MORPH_FEATURE_TEXTAREA
                // Trailing scrollbar: thumb drag / track jump, never a
                // caret placement.
                TextScrollbar sb;
                if (textScrollbarGeometry(&sb) &&
                    e.x >= sb.trackX && e.x <= sb.trackX + sb.trackW &&
                    e.y >= sb.trackY && e.y <= sb.trackY + sb.trackH) {
                    if (e.y >= sb.thumbY && e.y <= sb.thumbY + sb.thumbH)
                        m_sbGrabDY = e.y - sb.thumbY;
                    else
                        m_sbGrabDY = sb.thumbH * 0.5f;
                    m_sbDragging = true;
                    MorphNode::s_mouseCapture = this;
                    scrollbarDragTo(e.y);
                    return true;
                }
#endif
                size_t p = charAtPos(e.x, e.y);
                selAnchor = p;
                caret = p;
                m_dragSelecting = true;
                m_wordDragMode = false;
                // Capture the mouse: moves/releases outside the field keep
                // extending/ending the selection, browser-style.
                MorphNode::s_mouseCapture = this;
                onEditVisualChange();
            } else if (e.type == EventType::DoubleClick) {
                selectWordAt(charAtPos(e.x, e.y));
                // Keep the drag alive: dragging after a double-click extends
                // the selection by whole words (browser behavior).
                m_dragSelecting = true;
                m_wordDragMode = true;
                onEditVisualChange();
            }
#ifdef MORPH_FEATURE_TEXTAREA
            else if (e.type == EventType::MouseMove && m_sbDragging) {
                scrollbarDragTo(e.y);
                return true;
            }
#endif
            else if (e.type == EventType::MouseMove && isRange && m_rangeDragging) {
                setRangeFromUserValue(rangeValueFromX(e.x));
                if (!isAlive(this)) return true;
                return true;
            }
            else if (e.type == EventType::MouseMove && m_dragSelecting) {
                if (multiline) {
                    float left, top, right, bottom;
                    contentBoxMetrics(&left, &top, &right, &bottom);
                    if (e.y < top || e.y > bottom) {
                        float step = m_lineH > 0.0f ? m_lineH : 16.0f;
                        m_scrollY += (e.y < top) ? -step : step;
                        if (m_scrollY < 0.0f) m_scrollY = 0.0f;
                        if (m_scrollY > m_maxScrollY) m_scrollY = m_maxScrollY;
                        m_scrollTargetY = m_scrollY;
                    }
                }
                size_t p = charAtPos(e.x, e.y);
                if (m_wordDragMode)
                    p = (p >= selAnchor) ? nextWordBoundary(p) : prevWordBoundary(p);
                if (p != caret) { caret = p; onEditVisualChange(); }
            }
        }
        return MorphNode::onEvent(e);
    }

    virtual void update(float dt) override {
        MorphNode::update(dt);
        if (isRange) return; // no caret to blink
        // Wall-clock delta for edit idle/undo grouping. `dt` can be 0 on the
        // first pump after the main loop blocked for a long time, but the
        // user's pause still has to count.
        const auto now = std::chrono::steady_clock::now();
        if (m_lastUpdate != std::chrono::steady_clock::time_point{}) {
            m_idleSinceEdit +=
                std::chrono::duration<float>(now - m_lastUpdate).count();
        }
        m_lastUpdate = now;
        if (!focused) { m_dragSelecting = false; m_caretNext = {}; return; }
        if (m_caretNext == std::chrono::steady_clock::time_point{}) {
            m_caretNext = now + std::chrono::milliseconds(530);
        }
        while (now >= m_caretNext) {
            m_caretOn = !m_caretOn;
            markDirty(PaintDirty);
            m_caretNext += std::chrono::milliseconds(530);
        }
    }

    // Tick-work/schedule predicates for update() pruning: a focused
    // text input must tick (caret blink deadline; the idle/undo timer
    // is wall-clock based and self-corrects across skipped calls).
    // Range inputs have no caret. Textareas also tick while their
    // follow-caret scroll target is unreached.
    bool localTickWork() const override {
        if (MorphNode::localTickWork()) return true;
        if (!isRange && focused && !disabled) return true;
#ifdef MORPH_FEATURE_TEXTAREA
        if (m_scrollTargetY != m_scrollY) return true;
#endif
        return false;
    }

    bool localHasSchedule() const override {
        return !isRange && focused && !disabled;
    }

    // The main loop sleeps until this deadline when nothing else is active.
    double nextUpdateDelay() const override {
        if (!focused || disabled) return MorphNode::nextUpdateDelay();
        const auto now = std::chrono::steady_clock::now();
        if (m_caretNext == std::chrono::steady_clock::time_point{} ||
            now >= m_caretNext) {
            return 0.0;
        }
        return std::chrono::duration<double>(m_caretNext - now).count();
    }

    // ── Cached text layout, shared by every render path ─────────
    // The flash compositor never calls draw()/executeDisplayList: it runs
    // recordDisplayList (display-list ops) + flattenExtra (text ops). So the
    // layout math (follow-scroll, positions) lives here and both paths read
    // the cached results.
    std::string m_dispCache;             // display text (password-masked)
    bool m_showPlaceholder = false;
    float m_textX = 0.0f, m_textY = 0.0f;
    float m_fsCache = 16.0f;
    CSS::FontWeight m_fwCache = CSS::FontWeight::Normal;
    float m_phColor[4] = {0.0f, 0.0f, 0.0f, 1.0f};
    // Edit overlay geometry (flatten-time absolute coords; -1 = hidden).
    // NaN = hidden sentinel (x can be legitimately negative when scrolled).
    float m_selX0 = NAN, m_selX1 = NAN, m_caretX = NAN;
    // Layout cache: recomputed only when an input to the layout changes.
    uint64_t m_layoutKey = 0;
    bool m_layoutValid = false;

    // FNV-1a fingerprint of everything computeTextLayout reads. Hashing is
    // orders of magnitude cheaper than the text shaping it guards against.
    uint64_t layoutKey() const {
        uint64_t h = 1469598103934665603ULL;
        auto mix = [&](const void* p, size_t n) {
            const unsigned char* b = (const unsigned char*)p;
            for (size_t i = 0; i < n; i++) { h ^= b[i]; h *= 1099511628211ULL; }
        };
        auto mixStr = [&](const std::string& s) {
            mix(s.data(), s.size());
            unsigned char sep = 1; mix(&sep, 1);
        };
        auto mixF = [&](float f) { uint32_t u; memcpy(&u, &f, 4); mix(&u, 4); };
        auto mixB = [&](bool b) { unsigned char v = b ? 1 : 0; mix(&v, 1); };
        mixStr(value); mixStr(placeholder); mixStr(inputType);
        mixF(x); mixF(y); mixF(w); mixF(h);
        mixF(scrollX); mixF(m_scrollY);
        mixB(multiline);
        { int rw = rows; mix(&rw, sizeof(rw)); int cl = cols; mix(&cl, sizeof(cl)); }
        mixF(effFontSize());
        { unsigned char v = static_cast<unsigned char>(effFontWeight()); mix(&v, 1); }
        mix(style.color, sizeof(float) * 4);
        mixB(focused); mixB(disabled); mixB(m_caretOn);
        uint64_t c = (uint64_t)caret, a = (uint64_t)selAnchor;
        mix(&c, 8); mix(&a, 8);
        return h;
    }
    // Called when the Renderer is destroyed/recreated so dangling pointer is cleared.
    void invalidateRendererCache() { m_lastRenderer = nullptr; m_layoutValid = false; }

    void computeTextLayout(Renderer& r) {
        uint64_t key = layoutKey();
        if (m_layoutValid && key == m_layoutKey && m_lastRenderer == &r) return;
        m_lastRenderer = &r;
        m_layoutKey = key;
        m_layoutValid = true;

        m_dispCache.clear();
        m_showPlaceholder = false;
        m_selX0 = m_selX1 = m_caretX = NAN;
        m_selRects.clear();
        m_fsCache = effFontSize();
        m_fwCache = effFontWeight();
        m_showPlaceholder = value.empty() && !placeholder.empty();

        const float* cc = style.color;
        m_phColor[0] = cc[0]; m_phColor[1] = cc[1];
        m_phColor[2] = cc[2]; m_phColor[3] = cc[3] * 0.45f;

        if (multiline) {
            computeMultilineLayout(r);
            return;
        }

        float availW = w - 2.0f * kPadX;
        if (availW <= 0.0f) return;
        m_dispCache = displayText();

        float textW = r.measureTextWidth(m_dispCache, m_fsCache, m_fwCache);
        float beforeW = r.measureTextWidth(displayPrefix(caret), m_fsCache, m_fwCache);

        // Horizontal follow-scroll keeps the caret inside the box.
        float maxScroll = textW > availW ? textW - availW : 0.0f;
        if (beforeW - scrollX > availW) scrollX = beforeW - availW;
        if (beforeW < scrollX) scrollX = beforeW;
        if (scrollX > maxScroll) scrollX = maxScroll;
        if (scrollX < 0) scrollX = 0;

        m_textX = x + kPadX - scrollX;
        // Line box shared by text, caret and selection highlight — the caret
        // matches the rendered font size (browser behavior).
        m_textY = y + (h - m_fsCache * 1.15f) * 0.5f;
        m_caretYPos = m_textY;
        m_overlayH = m_fsCache * 1.15f;

        if (focused && !disabled) {
            if (hasSelection() && !m_dispCache.empty()) {
                m_selX0 = m_textX + r.measureTextWidth(displayPrefix(selStart()), m_fsCache, m_fwCache);
                m_selX1 = m_textX + r.measureTextWidth(displayPrefix(selEnd()), m_fsCache, m_fwCache);
            }
            if (m_caretOn)
                m_caretX = m_textX + beforeW;
        }
    }

    // Content-box edges of the editor (border + padding excluded).
    void contentBoxMetrics(float* left, float* top, float* right, float* bottom) const {
        float bwL = 0.0f, bwR = 0.0f, bwT = 0.0f, bwB = 0.0f;
#ifdef MORPH_FEATURE_BORDER
        UnitEnv env = const_cast<InputNode*>(this)->unitEnv(0.0f, nullptr);
        bwL = getBorderWidth(style, 3, env);
        bwR = getBorderWidth(style, 1, env);
        bwT = getBorderWidth(style, 0, env);
        bwB = getBorderWidth(style, 2, env);
#endif
        *left = x + bwL + m_computedPadding[3];
        *top = y + bwT + m_computedPadding[0];
        *right = x + w - bwR - m_computedPadding[1];
        *bottom = y + h - bwB - m_computedPadding[2];
    }

    // Greedy word wrap over `value`. Lines are byte ranges excluding the
    // hard newline; spaces at a soft break are dropped from both lines, so
    // continuation lines start clean (browser behavior). Overlong words
    // break per codepoint.
    void buildVisualLines(Renderer& r, float availW) {
        m_lines.clear();
        auto measure = [&](size_t s, size_t e) {
            return r.measureTextWidth(value.substr(s, e - s), m_fsCache, m_fwCache);
        };
        float spaceW = r.measureTextWidth(" ", m_fsCache, m_fwCache);
        size_t pos = 0;
        while (true) {
            size_t nl = value.find('\n', pos);
            size_t hardEnd = (nl == std::string::npos) ? value.size() : nl;
            if (pos >= hardEnd) {
                m_lines.push_back({pos, pos, nl != std::string::npos});
            } else {
                size_t s = pos;
                while (s < hardEnd) {
                    if (measure(s, hardEnd) <= availW + 0.01f) {
                        m_lines.push_back({s, hardEnd, nl != std::string::npos});
                        break;
                    }
                    size_t bestEnd = s, bestNext = s;
                    float lineW = 0.0f;
                    size_t i = s;
                    while (i < hardEnd) {
                        while (i < hardEnd && value[i] == ' ') i++;
                        if (i >= hardEnd) break;
                        size_t wordStart = i;
                        while (i < hardEnd && value[i] != ' ') i++;
                        size_t wordEnd = i;
                        float wordW = measure(wordStart, wordEnd);
                        float gap = (bestEnd > s) ? spaceW : 0.0f;
                        if (lineW + gap + wordW <= availW + 0.01f) {
                            lineW += gap + wordW;
                            bestEnd = wordEnd;
                            bestNext = wordEnd;
                            continue;
                        }
                        if (bestEnd == s) {
                            // Not even the first word fits: break inside it.
                            float acc = 0.0f;
                            size_t e = wordStart;
                            for (size_t k = wordStart; k < wordEnd;) {
                                size_t nk = nextBoundary(value, k);
                                float cw = measure(k, nk);
                                if (e > wordStart && acc + cw > availW + 0.01f) break;
                                acc += cw;
                                e = nk;
                                k = nk;
                            }
                            if (e == wordStart) e = nextBoundary(value, wordStart);
                            bestEnd = bestNext = e;
                        }
                        break;
                    }
                    if (bestEnd == s) {
                        bestEnd = bestNext = nextBoundary(value, s);
                    }
                    m_lines.push_back({s, bestEnd, false});
                    s = bestNext;
                    while (s < hardEnd && value[s] == ' ') s++;
                }
            }
            if (nl == std::string::npos) break;
            pos = nl + 1;
        }
        if (m_lines.empty()) m_lines.push_back({0, 0, false});
    }

    void computeMultilineLayout(Renderer& r) {
        float left, top, right, bottom;
        contentBoxMetrics(&left, &top, &right, &bottom);
        m_textLeft = left;
        m_textTop = top;
        m_viewH = bottom - top > 0.0f ? bottom - top : 0.0f;
        m_lineH = r.lineHeightPx(m_fsCache, m_fwCache);
        m_overlayH = m_lineH;
        m_caretYPos = top;
        m_dispCache = value;
        m_lines.clear();
        if (right - left <= 0.0f || m_viewH <= 0.0f) {
            m_lines.push_back({0, 0, false});
            m_maxScrollY = 0.0f;
            m_scrollY = 0.0f;
            m_scrollTargetY = 0.0f;
            return;
        }
        const float availW = right - left;
        buildVisualLines(r, availW);
        float totalH = m_lineH * (float)m_lines.size();
#ifdef MORPH_FEATURE_SCROLL
        // Classic-scrollbar gutter: once the text overflows, wrap to the
        // narrower content width so lines never run under the thumb.
        if (totalH > m_viewH + 0.01f && style.scrollbarWidth > 0.0f &&
            availW > style.scrollbarWidth * 2.0f) {
            buildVisualLines(r, availW - style.scrollbarWidth);
            totalH = m_lineH * (float)m_lines.size();
        }
#endif
        m_maxScrollY = totalH > m_viewH ? totalH - m_viewH : 0.0f;

        // Follow-scroll keeps the caret line inside the viewport.
        const bool followCaret = focused && !disabled && m_followCaret;
        if (followCaret) {
            int idx = lineIndexFor(caret);
            float lineTop = (float)idx * m_lineH;
            if (lineTop - m_scrollY < 0.0f) m_scrollY = lineTop;
            if (lineTop + m_lineH - m_scrollY > m_viewH)
                m_scrollY = lineTop + m_lineH - m_viewH;
        }
        m_followCaret = false;
        if (m_scrollY < 0.0f) m_scrollY = 0.0f;
        if (m_scrollY > m_maxScrollY) m_scrollY = m_maxScrollY;
        if (followCaret) m_scrollTargetY = m_scrollY;
        if (m_scrollTargetY < 0.0f) m_scrollTargetY = 0.0f;
        if (m_scrollTargetY > m_maxScrollY) m_scrollTargetY = m_maxScrollY;

        if (!focused || disabled) return;
        int idx = lineIndexFor(caret);
        const auto& L = m_lines[idx];
        size_t local = caret < L.start ? L.start : (caret > L.end ? L.end : caret);
        float beforeW = r.measureTextWidth(
            value.substr(L.start, local - L.start), m_fsCache, m_fwCache);
        m_caretYPos = m_textTop + (float)idx * m_lineH - m_scrollY;
        if (m_caretOn) m_caretX = m_textLeft + beforeW;
        if (hasSelection()) {
            size_t a0 = selStart(), b0 = selEnd();
            for (size_t i = 0; i < m_lines.size(); i++) {
                const auto& ln = m_lines[i];
                size_t a = a0 > ln.start ? a0 : ln.start;
                size_t b = b0 < ln.end ? b0 : ln.end;
                if (b <= a) continue;
                float x0 = m_textLeft + r.measureTextWidth(
                    value.substr(ln.start, a - ln.start), m_fsCache, m_fwCache);
                float x1 = m_textLeft + r.measureTextWidth(
                    value.substr(ln.start, b - ln.start), m_fsCache, m_fwCache);
                m_selRects.push_back(
                    {x0, x1, m_textTop + (float)i * m_lineH - m_scrollY, m_lineH});
            }
        }
    }

    int lineIndexFor(size_t pos) const {
        if (m_lines.empty()) return 0;
        int idx = 0;
        for (size_t i = 0; i < m_lines.size(); i++) {
            if (m_lines[i].start <= pos) idx = (int)i;
            else break;
        }
        return idx;
    }

#ifdef MORPH_FEATURE_TEXTAREA
    // ── Textarea scrollbar ───────────────────────────────────────
    // Browser-style overlay thumb on the trailing edge. The wrap width in
    // computeMultilineLayout reserves `scrollbarWidth` when the text
    // overflows, so lines never run underneath the thumb.
    struct TextScrollbar
    {
        float trackX = 0, trackY = 0, trackW = 0, trackH = 0;
        float thumbY = 0, thumbH = 0, radius = 0;
    };

    bool textScrollbarGeometry(TextScrollbar* sb) const {
        if (!multiline || m_maxScrollY <= 0.0f || m_viewH <= 0.0f) return false;
        float sbw = style.scrollbarWidth;
        if (sbw <= 0.0f) return false;
        float bwR = 0.0f, bwT = 0.0f, bwB = 0.0f;
#ifdef MORPH_FEATURE_BORDER
        UnitEnv env = const_cast<InputNode*>(this)->unitEnv(0.0f, nullptr);
        bwR = getBorderWidth(style, 1, env);
        bwT = getBorderWidth(style, 0, env);
        bwB = getBorderWidth(style, 2, env);
#endif
        float trackH = h - bwT - bwB;
        if (trackH <= 0.0f) return false;
        float totalH = m_viewH + m_maxScrollY;
        float thumbH = trackH * (m_viewH / totalH);
        // Keep the thumb grabbable on very long documents.
        if (thumbH < 18.0f) thumbH = 18.0f;
        if (thumbH > trackH) thumbH = trackH;
        float travel = trackH - thumbH;
        float p = travel > 0.0f ? (m_scrollY / m_maxScrollY) * travel : 0.0f;
        if (p < 0.0f) p = 0.0f;
        if (p > travel) p = travel;
        float r = style.scrollbarBorderRadius;
        if (r > thumbH * 0.5f) r = thumbH * 0.5f;
        if (r > sbw * 0.5f) r = sbw * 0.5f;
        if (r < 0.5f) r = 0.5f;
        sb->trackX = x + w - bwR - sbw;
        sb->trackY = y + bwT;
        sb->trackW = sbw;
        sb->trackH = trackH;
        sb->thumbY = sb->trackY + p;
        sb->thumbH = thumbH;
        sb->radius = r;
        return true;
    }

    void scrollbarDragTo(float ey) {
        TextScrollbar sb;
        if (!textScrollbarGeometry(&sb)) return;
        float travel = sb.trackH - sb.thumbH;
        if (travel <= 0.0f) return;
        float rel = ey - m_sbGrabDY - sb.trackY;
        rel = std::clamp(rel, 0.0f, travel);
        float ny = (rel / travel) * m_maxScrollY;
        if (ny == m_scrollY) return;
        m_scrollY = ny;
        m_scrollTargetY = ny;
        m_followCaret = false;
        m_layoutValid = false;
        markDirty(PaintDirty);
    }

    void appendTextScrollbarOps() {
        TextScrollbar sb;
        if (!textScrollbarGeometry(&sb)) return;
        if (style.scrollbarTrackColor[3] > 0.01f) {
            DrawOp track;
            track.setRect(sb.trackX, sb.trackY, sb.trackW, sb.trackH,
                          style.scrollbarTrackColor);
            m_displayList.push_back(track);
        }
        DrawOp thumb;
        float rr[4] = {sb.radius, sb.radius, sb.radius, sb.radius};
        thumb.setRounded(sb.trackX, sb.thumbY, sb.trackW, sb.thumbH, rr,
                         style.scrollbarThumbColor);
        m_displayList.push_back(thumb);
    }

    void drawTextScrollbar(Renderer& r) {
        TextScrollbar sb;
        if (!textScrollbarGeometry(&sb)) return;
        if (style.scrollbarTrackColor[3] > 0.01f)
            r.drawRect(sb.trackX, sb.trackY, sb.trackW, sb.trackH,
                       style.scrollbarTrackColor);
        float rr[4] = {sb.radius, sb.radius, sb.radius, sb.radius};
        r.drawRoundedRect(sb.trackX, sb.thumbY, sb.trackW, sb.thumbH, rr,
                          style.scrollbarThumbColor);
    }
#endif // MORPH_FEATURE_TEXTAREA

    // Legacy immediate-mode path (window render() fallback): draws value/
    // placeholder text + selection highlight + caret directly, clipped to
    // the content box.
    void drawTextAndCaret(Renderer& r) {
        if (isRange) return;
        computeTextLayout(r);

        if (multiline) {
            float left, top, right, bottom;
            contentBoxMetrics(&left, &top, &right, &bottom);
            r.beginClip(left, top, right - left, bottom - top);
            if (focused && !disabled) {
                float hl[4] = {0.20f, 0.56f, 1.0f, 0.35f};
                for (const auto& sr : m_selRects) {
                    float x0 = std::min(sr.x0, sr.x1);
                    float x1 = std::max(sr.x0, sr.x1);
                    r.drawRect(x0, sr.y, x1 - x0, sr.h, hl);
                }
            }
            if (m_showPlaceholder) {
                r.drawText(placeholder, m_textLeft, m_textTop - m_scrollY,
                           m_phColor, TextAlign::Left, m_fsCache, m_fwCache);
            } else {
                for (size_t i = 0; i < m_lines.size(); i++) {
                    const auto& ln = m_lines[i];
                    if (ln.end <= ln.start) continue;
                    float y = m_textTop + (float)i * m_lineH - m_scrollY;
                    if (y + m_lineH < top || y > bottom) continue;
                    r.drawText(value.substr(ln.start, ln.end - ln.start),
                               m_textLeft, y, style.color, TextAlign::Left,
                               m_fsCache, m_fwCache);
                }
            }
            if (!std::isnan(m_caretX) && m_caretYPos + m_overlayH >= top &&
                m_caretYPos <= bottom)
                r.drawRect(m_caretX, m_caretYPos, 2.0f, m_overlayH, style.color);
            r.endClip();
            return;
        }

        r.beginClip(x + kPadX, y, w - 2.0f * kPadX, h);

        if (!std::isnan(m_selX0) && m_selX1 != m_selX0) {
            float hl[4] = {0.20f, 0.56f, 1.0f, 0.35f};
            float left = std::min(m_selX0, m_selX1);
            float right = std::max(m_selX0, m_selX1);
            r.drawRect(left, m_textY, right - left,
                       m_fsCache * 1.15f, hl);
        }

        if (m_showPlaceholder) {
            r.drawText(placeholder, m_textX, m_textY, m_phColor,
                       TextAlign::Left, m_fsCache, m_fwCache);
        } else if (!m_dispCache.empty()) {
            r.drawText(m_dispCache, m_textX, m_textY, style.color,
                       TextAlign::Left, m_fsCache, m_fwCache);
        }

        // Caret: thin bar at the insertion point, blinking while focused,
        // sized to the rendered font's line box.
        if (!std::isnan(m_caretX))
            r.drawRect(m_caretX, m_textY, 2.0f, m_fsCache * 1.15f, style.color);

        r.endClip();
    }

    // Flash compositor path: text leaves the node as a FlatTextOp; selection
    // + caret ride FlatRenderNode overlay fields drawn by renderNode between
    // this node's background and its text, clipped to the content box.
    int flattenExtra(RenderFrame& frame, FlatRenderNode& fn) override {
        if (isRange) return 0; // track/thumb ride the display list
        fn.clipText = true;
        fn.caretY = m_caretYPos;
        fn.caretH = m_overlayH;
        fn.selX0 = m_selX0;
        fn.selX1 = m_selX1;
        fn.caretX = m_caretX;
        { float sc[4] = {0.20f, 0.56f, 1.0f, 0.35f}; memcpy(fn.selColor, sc, sizeof(float) * 4); }
        memcpy(fn.caretColor, style.color, sizeof(float) * 4);
        fn.selRects.clear();

        auto pushOp = [&](const std::string& text, float px, float py, const float* col) {
            FlatTextOp fto;
            fto.nodeId = fn.id;
            fto.text = text;
            fto.x = px;
            fto.y = py;
            fto.color[0] = col[0]; fto.color[1] = col[1];
            fto.color[2] = col[2]; fto.color[3] = col[3];
            fto.color[3] *= fn.opacity;   // group opacity, like TextNode
            fto.align = CSS::TextAlign::Left;
            fto.centerInk = 1;            // input text is always a solo run
            fto.fontSize = m_fsCache;
            fto.fontWeight = m_fwCache;
            frame.textOps.push_back(std::move(fto));
        };

        if (multiline) {
            fn.textClipPadX = m_textLeft - x;
            for (const auto& sr : m_selRects)
                fn.selRects.push_back({sr.x0, sr.x1, sr.y, sr.h});
            int count = 0;
            if (m_showPlaceholder) {
                pushOp(placeholder, m_textLeft, m_textTop - m_scrollY, m_phColor);
                count++;
            } else {
                for (size_t i = 0; i < m_lines.size(); i++) {
                    const auto& ln = m_lines[i];
                    if (ln.end <= ln.start) continue;
                    float y = m_textTop + (float)i * m_lineH - m_scrollY;
                    if (y + m_lineH < m_textTop || y > m_textTop + m_viewH) continue;
                    pushOp(value.substr(ln.start, ln.end - ln.start),
                           m_textLeft, y, style.color);
                    count++;
                }
            }
            return count;
        }

        fn.textClipPadX = kPadX;
        const char* txt = nullptr;
        const float* col = nullptr;
        if (m_showPlaceholder) { txt = placeholder.c_str(); col = m_phColor; }
        else if (!m_dispCache.empty()) { txt = m_dispCache.c_str(); col = style.color; }
        if (!txt || !*txt) return 0;
        pushOp(txt, m_textX, m_textY, col);
        return 1;
    }
#endif // MORPH_FEATURE_INPUT

    void recordDisplayList(Renderer& r) override {
        m_displayList.clear();
        auto sc = [&](float v) { return m_hasLayoutTransition ? v : std::round(v); };
        float sx = sc(x), sy = sc(y);
        float sw = sc(w), sh = sc(h);
        float radii[4];
        resolvedControlRadii(radii, !m_isTransitioning);
#ifdef MORPH_FEATURE_BORDER
        recordBoxOps(m_displayList, style, unitEnv(w, nullptr), sx, sy, sw, sh,
                     !m_isTransitioning, true, effectiveColor());
#else
        DrawOp bg;
        {
            bg.setRounded(sx, sy, sw, sh, radii, style.bgColor);
        }
        m_displayList.push_back(bg);
#endif

        if (isRange)
            appendRangeOps(sx, sy, sw, sh);

#ifdef MORPH_FEATURE_INPUT
        if (!isRange)
        {
            // Text layout cache for flattenExtra; selection/caret ride the
            // FlatRenderNode overlay fields (see flattenExtra).
            computeTextLayout(r);
#ifdef MORPH_FEATURE_TEXTAREA
            appendTextScrollbarOps();
#endif
        }
#endif
    }

    void executeDisplayList(Renderer& r) override {
        auto sc = [&](float v) { return m_hasLayoutTransition ? v : std::round(v); };
        float sx = sc(x), sy = sc(y);
        float sw = sc(w), sh = sc(h);
        float radii[4];
        resolvedRadii(radii, !m_isTransitioning);

#ifdef MORPH_FEATURE_TRANSFORM
        bool pushedSelf = pushSelfTransform(r, sx, sy);
#endif

        // 1. Render self (background)
#ifdef MORPH_FEATURE_SHADOW
        shadow_paint::ShadowExec shE;
#endif
        for (auto& op : m_displayList) {
            switch (op.type) {
                case DrawOp::Rect:
#ifdef MORPH_FEATURE_SHADOW
                    shadow_paint::shadowPre(r, style, unitEnv(w, nullptr), op.x, op.y, op.w, op.h, kSharpRadii, shE);
#endif
#ifdef MORPH_FEATURE_GRADIENT
                    if (style.bgGradient.enabled) {
                        r.drawGradRect(op.x,op.y,op.w,op.h,kSharpRadii,&op.r,&style.bgGradient,0.0f,nullptr,nullptr);
#ifdef MORPH_FEATURE_SHADOW
                    shadow_paint::shadowPost(r, op.x, op.y, op.w, op.h, kSharpRadii, shE);
#endif
                        break;
                    }
#endif
                    r.drawRect(op.x,op.y,op.w,op.h,&op.r);
                    #ifdef MORPH_FEATURE_SHADOW
                        shadow_paint::shadowPost(r, op.x, op.y, op.w, op.h, kSharpRadii, shE);
                    #endif
                    break;
                case DrawOp::RoundedRect:
#ifdef MORPH_FEATURE_SHADOW
                    shadow_paint::shadowPre(r, style, unitEnv(w, nullptr), op.x, op.y, op.w, op.h, op.radii, shE);
#endif
#ifdef MORPH_FEATURE_GRADIENT
                    if (style.bgGradient.enabled) {
                        r.drawGradRect(op.x,op.y,op.w,op.h,op.radii,&op.r,&style.bgGradient,0.0f,nullptr,nullptr);
#ifdef MORPH_FEATURE_SHADOW
                    shadow_paint::shadowPost(r, op.x, op.y, op.w, op.h, op.radii, shE);
#endif
                        break;
                    }
#endif
                    r.drawRoundedRect(op.x,op.y,op.w,op.h,op.radii,&op.r);
                    #ifdef MORPH_FEATURE_SHADOW
                        shadow_paint::shadowPost(r, op.x, op.y, op.w, op.h, op.radii, shE);
                    #endif
                    break;
                case DrawOp::BorderedRect:
#ifdef MORPH_FEATURE_SHADOW
                    shadow_paint::shadowPre(r, style, unitEnv(w, nullptr), op.x, op.y, op.w, op.h, kSharpRadii, shE);
#endif
#ifdef MORPH_FEATURE_GRADIENT
                    if (style.bgGradient.enabled) {
                        r.drawGradRect(op.x,op.y,op.w,op.h,kSharpRadii,&op.r,&style.bgGradient,op.data[1],&op.br,nullptr);
#ifdef MORPH_FEATURE_SHADOW
                    {
                        float shBw = op.data[1];
                        float shR[4] = {
                            op.radii[0] > shBw ? op.radii[0] - shBw : 0.0f,
                            op.radii[1] > shBw ? op.radii[1] - shBw : 0.0f,
                            op.radii[2] > shBw ? op.radii[2] - shBw : 0.0f,
                            op.radii[3] > shBw ? op.radii[3] - shBw : 0.0f,
                        };
                        shadow_paint::shadowPost(r, op.x + shBw, op.y + shBw,
                                                 op.w - 2.0f * shBw, op.h - 2.0f * shBw, shR, shE);
                    }
#endif
                        break;
                    }
#endif
                    r.drawBorderedRect(op.x,op.y,op.w,op.h,&op.r,op.data[1],&op.br);
                    #ifdef MORPH_FEATURE_SHADOW
                                        {
                                            float shBw = op.data[1];
                                            float shR[4] = {
                                                op.radii[0] > shBw ? op.radii[0] - shBw : 0.0f,
                                                op.radii[1] > shBw ? op.radii[1] - shBw : 0.0f,
                                                op.radii[2] > shBw ? op.radii[2] - shBw : 0.0f,
                                                op.radii[3] > shBw ? op.radii[3] - shBw : 0.0f,
                                            };
                        shadow_paint::shadowPost(r, op.x + shBw, op.y + shBw,
                                                                     op.w - 2.0f * shBw, op.h - 2.0f * shBw, shR, shE);
                                        }
                    #endif
                    break;
                case DrawOp::BorderedRoundedRect:
#ifdef MORPH_FEATURE_SHADOW
                    shadow_paint::shadowPre(r, style, unitEnv(w, nullptr), op.x, op.y, op.w, op.h, op.radii, shE);
#endif
#ifdef MORPH_FEATURE_GRADIENT
                    if (style.bgGradient.enabled) {
                        r.drawGradRect(op.x,op.y,op.w,op.h,op.radii,&op.r,&style.bgGradient,op.data[1],&op.br,nullptr);
#ifdef MORPH_FEATURE_SHADOW
                    {
                        float shBw = op.data[1];
                        float shR[4] = {
                            op.radii[0] > shBw ? op.radii[0] - shBw : 0.0f,
                            op.radii[1] > shBw ? op.radii[1] - shBw : 0.0f,
                            op.radii[2] > shBw ? op.radii[2] - shBw : 0.0f,
                            op.radii[3] > shBw ? op.radii[3] - shBw : 0.0f,
                        };
                        shadow_paint::shadowPost(r, op.x + shBw, op.y + shBw,
                                                 op.w - 2.0f * shBw, op.h - 2.0f * shBw, shR, shE);
                    }
#endif
                        break;
                    }
#endif
                    r.drawBorderedRoundedRect(op.x,op.y,op.w,op.h,op.radii,&op.r,op.data[1],&op.br);
                    #ifdef MORPH_FEATURE_SHADOW
                                        {
                                            float shBw = op.data[1];
                                            float shR[4] = {
                                                op.radii[0] > shBw ? op.radii[0] - shBw : 0.0f,
                                                op.radii[1] > shBw ? op.radii[1] - shBw : 0.0f,
                                                op.radii[2] > shBw ? op.radii[2] - shBw : 0.0f,
                                                op.radii[3] > shBw ? op.radii[3] - shBw : 0.0f,
                                            };
                        shadow_paint::shadowPost(r, op.x + shBw, op.y + shBw,
                                                                     op.w - 2.0f * shBw, op.h - 2.0f * shBw, shR, shE);
                                        }
                    #endif
                    break;
                case DrawOp::BorderRing:
#ifdef MORPH_FEATURE_BORDER
                    execBorderRingOp(r, op, style); break;
#else
                    break;
#endif
                default: break;
            }
        }

        // 2. Clip + text/caret + scroll + children
        bool needRadiusClip = maxRadius4(radii) > 0.0f;
#ifdef MORPH_FEATURE_SCROLL
        bool scrolling = scrollsVertically(sh) || scrollsHorizontally(sw);
        bool needRectClip = scrolling || clipsOverflowBox();
#else
        bool needRectClip = false;
#endif

        if (needRectClip || needRadiusClip) {
#ifdef MORPH_FEATURE_TRANSFORM
            if (needRectClip) {
                if (pushedSelf)
                    r.beginRoundedClip(sx, sy, sw, sh, kSharpRadii);
                else
                    r.beginClip(sx, sy, sw, sh);
            }
#else
            if (needRectClip) r.beginClip(sx, sy, sw, sh);
#endif
            if (needRadiusClip) r.beginRoundedClip(sx, sy, sw, sh, radii);
#ifdef MORPH_FEATURE_INPUT
            drawTextAndCaret(r);
#endif
#ifdef MORPH_FEATURE_SCROLL
            if (scrolling) r.pushScrollOffset(-effScrollX(sw), -effScrollY(sh));
#endif
            for (auto* child : children)
                child->executeDisplayList(r);
#ifdef MORPH_FEATURE_SCROLL
            if (scrolling) r.popScrollOffset(-effScrollX(sw), -effScrollY(sh));
#endif
            if (needRadiusClip) r.endRoundedClip();
            if (needRectClip) r.endClip();
        } else {
#ifdef MORPH_FEATURE_INPUT
            drawTextAndCaret(r);
#endif
            for (auto* child : children)
                child->executeDisplayList(r);
        }

#ifdef MORPH_FEATURE_SCROLL
        if (scrolling) drawScrollbar(r);
#endif

#ifdef MORPH_FEATURE_TRANSFORM
        if (pushedSelf) r.popTransform();
#endif
    }

    void draw(Renderer& r) override {
        auto sc = [&](float v) { return m_hasLayoutTransition ? v : std::round(v); };
        float sx = sc(x), sy = sc(y);
        float sw = sc(w), sh = sc(h);
        float radii[4];
        resolvedControlRadii(radii, !m_isTransitioning);
#ifdef MORPH_FEATURE_TRANSFORM
        bool pushedSelf = pushSelfTransform(r, sx, sy);
#endif
#ifdef MORPH_FEATURE_BORDER
        paintBoxDirect(r, style, unitEnv(w, nullptr), sx, sy, sw, sh, !m_isTransitioning,
                       true, effectiveColor());
#else
#ifdef MORPH_FEATURE_GRADIENT
        if (style.bgGradient.enabled) {
            r.drawGradRect(sx, sy, sw, sh, radii,
                           style.bgColor, &style.bgGradient, 0.0f, nullptr,
                           nullptr);
        } else {
#endif
            r.drawRoundedRect(sx, sy, sw, sh, radii, style.bgColor);
#ifdef MORPH_FEATURE_GRADIENT
        }
#endif
#endif
        if (isRange) {
            drawRangeDirect(r, sx, sy, sw, sh);
            for (auto* child : children)
                child->draw(r);
#ifdef MORPH_FEATURE_TRANSFORM
            if (pushedSelf) r.popTransform();
#endif
            return;
        }
#ifdef MORPH_FEATURE_SCROLL
        if (scrollsVertically(sh) || scrollsHorizontally(sw)) {
#ifdef MORPH_FEATURE_TRANSFORM
            if (pushedSelf)
                r.beginRoundedClip(sx, sy, sw, sh, kSharpRadii);
            else
                r.beginClip(sx, sy, sw, sh);
#else
            r.beginClip(sx, sy, sw, sh);
#endif
            r.pushScrollOffset(-effScrollX(sw), -effScrollY(sh));
#ifdef MORPH_FEATURE_INPUT
            drawTextAndCaret(r);
#endif
            for (auto* child : children) {
                float childVisX = child->x - effScrollX(sw);
                float childVisY = child->y - effScrollY(sh);
                if (childVisX + child->w > sx && childVisX < sx + sw &&
                    childVisY + child->h > sy && childVisY < sy + sh)
                    child->draw(r);
            }
            r.popScrollOffset(-effScrollX(sw), -effScrollY(sh));
            r.endClip();
            drawScrollbar(r);
        } else
#endif
        {
#ifdef MORPH_FEATURE_INPUT
            drawTextAndCaret(r);
#ifdef MORPH_FEATURE_TEXTAREA
            drawTextScrollbar(r);
#endif
#endif
            for (auto* child : children)
                child->draw(r);
        }

#ifdef MORPH_FEATURE_TRANSFORM
        if (pushedSelf) r.popTransform();
#endif
    }

#ifdef MORPH_FEATURE_SCROLL
    void drawScrollbar(Renderer& r) {
        auto sc = [&](float v) { return m_hasLayoutTransition ? v : std::round(v); };
        float sx = sc(x), sy = sc(y);
        float sw = sc(w), sh = sc(h);
        float sbw = m_isTransitioning ? style.scrollbarWidth : snapBorderWidth(style.scrollbarWidth);
        float radius = m_isTransitioning ? style.scrollbarBorderRadius : snapRadius(style.scrollbarBorderRadius);
        float sbRadii[4];
        bool vBar = scrollsVertically(sh);
        // Overlay style: the track paints only with an explicit track
        // color (default transparent) — otherwise just the thumb floats.
        bool showTrack = style.scrollbarTrackColor[3] > 0.01f;
        if (vBar) {
            float trackX = sx + sw - sbw;
            if (showTrack)
                r.drawRect(trackX, sy, sbw, sh, style.scrollbarTrackColor);
            float tp, ts;
            vScrollThumb(sh, &tp, &ts);
            float thumbH = sc(ts);
            float thumbY = sy + sc(tp);
            if (thumbY < sy) thumbY = sy;
            if (thumbY + thumbH > sy + sh) thumbY = sy + sh - thumbH;
            float tr = radius;
            if (tr > thumbH * 0.5f) tr = thumbH * 0.5f;
            if (tr < 0.5f) tr = 0.5f;
            fillRadii(sbRadii, tr);
            r.drawRoundedRect(trackX, thumbY, sbw, thumbH, sbRadii, style.scrollbarThumbColor);
        }
        if (scrollsHorizontally(sw)) {
            float trackW = sw - (vBar ? sbw : 0.0f);
            float trackY = sy + sh - sbw;
            if (showTrack)
                r.drawRect(sx, trackY, trackW, sbw, style.scrollbarTrackColor);
            float tp, ts;
            hScrollThumb(trackW, &tp, &ts);
            float thumbW = sc(ts);
            float thumbX = sx + sc(tp);
            if (thumbX < sx) thumbX = sx;
            if (thumbX + thumbW > sx + trackW) thumbX = sx + trackW - thumbW;
            float tr = radius;
            if (tr > thumbW * 0.5f) tr = thumbW * 0.5f;
            if (tr < 0.5f) tr = 0.5f;
            fillRadii(sbRadii, tr);
            r.drawRoundedRect(thumbX, trackY, thumbW, sbw, sbRadii, style.scrollbarThumbColor);
        }
    }
#endif

#ifdef MORPH_FEATURE_INPUT
private:
    static size_t prevBoundary(const std::string& s, size_t pos) {
        if (pos == 0 || pos > s.size()) return 0;
        size_t p = pos - 1;
        while (p > 0 && (s[p] & 0xC0) == 0x80) p--;
        return p;
    }
    static size_t nextBoundary(const std::string& s, size_t pos) {
        if (pos >= s.size()) return s.size();
        size_t p = pos + 1;
        while (p < s.size() && (s[p] & 0xC0) == 0x80) p++;
        return p;
    }

    void clampCaret() {
        if (caret > value.size()) caret = value.size();
        if (selAnchor > value.size()) selAnchor = value.size();
    }

    // Fires React-style per-edit events: onInput + onChange both carry the
    // current value (React normalizes change → input for text fields).
    // Returns false if `this` was deleted inside a callback.
    bool fireValueEvents(const char* tn) {
        MorphEvent me;
        me.type = EventType::Focus;
        JsObject evt = buildEventJs(me);
        evt.set("value", JsString(value));
        evt.set("type", JsString(tn));
        JsObject target;
        target.set("value", JsString(value));
        target.set("id", JsString(nodeId));
        target.set("type", JsString("input"));
        evt.set("target", target);
        evt.set("currentTarget", target);
        if (onInput) onInput(evt);
        if (!isAlive(this)) return false;
        if (onChange) onChange(evt);
        if (!isAlive(this)) return false;
        return true;
    }

    // User-driven range set (drag/keyboard): sanitizes, mirrors the
    // value string, fires input+change like a text edit. Callers must
    // not touch `this` afterwards without an isAlive check.
    void setRangeFromUserValue(double v) {
        double s = sanitizeRangeValue(v);
        if (s == rangeValue) return;
        rangeValue = s;
        syncRangeValueString();
        markDirty(PaintDirty);
        fireValueEvents("input");
    }

    bool valueChanged() {
        clampCaret();
        m_followCaret = true;
        resetBlink();
        markDirty(PaintDirty);
        return fireValueEvents("change");
    }

    void onEditVisualChange() {
        m_followCaret = true;
        resetBlink();
        markDirty(PaintDirty);
    }

    void resetBlink() {
        m_caretOn = true;
        m_caretNext = std::chrono::steady_clock::now() + std::chrono::milliseconds(530);
    }

    void insertText(const std::string& text) {
        // Sanitize first (paste and script paths share the same policy).
        std::string clean = sanitizeValue(text);
        if (clean.empty()) return;
        // Undo grouping decided BEFORE any mutation: single word-char
        // keystrokes coalesce (until 1s idle or a different edit kind);
        // pastes, spaces and punctuation start fresh groups.
        unsigned cp0 = decodeCpAt(clean, 0);
        bool typeGroup = clean.size() <= 4 && !cpIsSpaceChar(cp0) &&
                         !cpIsAsciiPunct(cp0) && m_lastEditKind != EditKind::Other;
        bool coalesce = typeGroup && m_idleSinceEdit < 1.0f;
        // Any new edit kills redo, coalesced or not (browser behavior).
        m_redoStack.clear();
        if (!coalesce) {
            m_undoStack.push_back({value, caret, selAnchor});
            if (m_undoStack.size() > kMaxUndoDepth)
                m_undoStack.erase(m_undoStack.begin());
        }
        m_lastEditKind = typeGroup ? EditKind::Type : EditKind::Other;
        m_idleSinceEdit = 0.0f;
        // Replace selection without recording its own undo step — the
        // snapshot above already covers "text + selection" pre-state.
        deleteSelectionRaw();
        // Enforce maxlength in UTF-16 code units (browser semantics).
        int cap = effectiveMaxLength();
        int budget = cap - utf16Length(value);
        if (budget <= 0) { resetBlink(); markDirty(PaintDirty); return; }
        std::string accepted;
        accepted.reserve(std::min<size_t>(clean.size(), (size_t)budget * 4));
        int used = 0;
        for (size_t i = 0; i < clean.size();) {
            unsigned char b = (unsigned char)clean[i];
            int len = (b < 0x80) ? 1 : ((b >> 5) == 0x6) ? 2 : ((b >> 4) == 0xE) ? 3 : 4;
            if (i + len > clean.size()) break;
            unsigned cp = 0xFFFD;
            switch (len) {
                case 1: cp = b; break;
                case 2: cp = ((b & 0x1F) << 6) | (clean[i+1] & 0x3F); break;
                case 3: cp = ((b & 0x0F) << 12) | ((clean[i+1] & 0x3F) << 6) | (clean[i+2] & 0x3F); break;
                default: cp = ((b & 0x07) << 18) | ((clean[i+1] & 0x3F) << 12) | ((clean[i+2] & 0x3F) << 6) | (clean[i+3] & 0x3F); break;
            }
            int units = (cp > 0xFFFF) ? 2 : 1;
            if (used + units > budget) break;
            // Avoid extra alloc for single char: append slice directly.
            accepted.append(clean, i, len);
            used += units;
            i += len;
        }
        if (accepted.empty()) { resetBlink(); markDirty(PaintDirty); return; }
        value.insert(caret, accepted);
        caret += accepted.size();
        selAnchor = caret;
        valueChanged();
    }

    // Deletes the selected range, recording an undo step first.
    // Notifies like any other edit (callers return before touching
    // more state, and all of them check isAlive first).
    bool deleteSelection() {
        if (!hasSelection()) return false;
        (void)pushUndo();
        m_lastEditKind = EditKind::Other;
        deleteSelectionRaw();
        return valueChanged();
    }

    // Raw deletion used by paths that already recorded an undo snapshot
    // (e.g. insertText replacing the selection).
    void deleteSelectionRaw() {
        if (!hasSelection()) return;
        value.erase(selStart(), selEnd() - selStart());
        caret = selStart();
        selAnchor = caret;
    }

    void moveCaret(int dir, bool extend) {
        caret = (dir < 0) ? prevBoundary(value, caret) : nextBoundary(value, caret);
        if (!extend) selAnchor = caret;
        onEditVisualChange();
    }

    void moveHomeEnd(bool end, bool extend) {
        if (multiline && !m_lines.empty()) {
            int idx = lineIndexFor(caret);
            const auto& L = m_lines[idx];
            caret = end ? L.end : L.start;
        } else {
            caret = end ? value.size() : 0;
        }
        if (!extend) selAnchor = caret;
        onEditVisualChange();
    }

    // Browser-style Up/Down: preserve the horizontal caret position while
    // moving one visual (soft-wrapped) line.
    void moveCaretVertical(int dir, bool extend) {
        if (m_lines.empty() || m_lineH <= 0.0f) return;
        int idx = lineIndexFor(caret);
        const auto& L = m_lines[idx];
        size_t local = caret < L.start ? L.start : (caret > L.end ? L.end : caret);
        float x = m_textLeft;
        if (Renderer* r = m_lastRenderer)
            x += r->measureTextWidth(value.substr(L.start, local - L.start),
                                     m_fsCache, m_fwCache);
        int target = idx + dir;
        if (target < 0) target = 0;
        if (target >= (int)m_lines.size()) target = (int)m_lines.size() - 1;
        caret = charAtLineX(target, x);
        if (!extend) selAnchor = caret;
        onEditVisualChange();
    }

    void selectWordAt(size_t pos) {
        if (value.empty()) { selAnchor = caret = 0; return; }
        if (pos >= value.size()) pos = value.size() - 1;
        auto isWord = [](char c) { return !isspace((unsigned char)c); };
        size_t s = pos, epos = pos;
        while (s > 0 && isWord(value[s]) && isWord(value[s - 1])) s--;
        while (epos < value.size() && isWord(value[epos])) epos++;
        selAnchor = s;
        caret = epos;
    }

    // Maps a click position to the nearest caret byte offset.
    size_t charAtPos(float px, float py) {
        if (!multiline) return charAtX(px);
        if (m_lines.empty() || m_lineH <= 0.0f || !m_lastRenderer) return 0;
        int idx = (int)std::floor((py - m_textTop + m_scrollY) / m_lineH);
        if (idx < 0) idx = 0;
        if (idx >= (int)m_lines.size()) idx = (int)m_lines.size() - 1;
        return charAtLineX(idx, px);
    }

    // Nearest caret offset on one visual line (O(n) in line length).
    size_t charAtLineX(int idx, float clickX) {
        Renderer* r = m_lastRenderer;
        if (!r || idx < 0 || idx >= (int)m_lines.size()) return 0;
        const auto& L = m_lines[idx];
        float relX = clickX - m_textLeft;
        float acc = 0.0f;
        size_t best = L.start;
        float bestDist = relX < 0 ? -relX : relX;
        for (size_t k = L.start; k < L.end;) {
            size_t nk = nextBoundary(value, k);
            acc += r->measureTextWidth(value.substr(k, nk - k), m_fsCache, m_fwCache);
            float d = acc - relX;
            if (d < 0) d = -d;
            if (d < bestDist) { bestDist = d; best = nk; }
            k = nk;
        }
        return best;
    }

    // Maps a click x-coordinate to the nearest caret byte offset.
    // O(n): accumulates one display-grapheme width at a time instead of
    // re-measuring the whole prefix per candidate. In password mode the
    // display is one bullet per value char, so value offsets advance in
    // lockstep with display graphemes.
    size_t charAtX(float clickX) {
        Renderer* r = m_lastRenderer;
        if (!r || m_dispCache.empty()) return 0;
        float relX = clickX - (x + kPadX) + scrollX;
        float fs = m_fsCache;
        CSS::FontWeight fw = m_fwCache;
        size_t best = 0;                       // boundary before first char
        float bestDist = relX < 0 ? -relX : relX;
        float acc = 0.0f;
        size_t vi = 0;                         // matching offset into value
        for (size_t di = 0; di < m_dispCache.size();) {
            unsigned char b = (unsigned char)m_dispCache[di];
            int dlen = (b < 0x80) ? 1 : ((b >> 5) == 0x6) ? 2 : ((b >> 4) == 0xE) ? 3 : 4;
            if (di + dlen > m_dispCache.size()) break;
            acc += r->measureTextWidth(m_dispCache.substr(di, dlen), fs, fw);
            di += dlen;
            vi = nextBoundary(value, vi);
            float d = acc - relX;
            if (d < 0) d = -d;
            if (d < bestDist) { bestDist = d; best = vi; }
        }
        return best;
    }

    // Password masking: one bullet per character, like browsers.
    std::string displayText() const {
        if (inputType != "password" || value.empty()) return value;
        std::string d;
        for (size_t i = 0; i < value.size();)
            d += "\xE2\x80\xA2", i = nextBoundary(value, i);
        return d;
    }
    // Display-layer prefix up to a byte offset in the value (for measuring).
    std::string displayPrefix(size_t bytePos) const {
        if (inputType != "password") return value.substr(0, bytePos);
        std::string d;
        for (size_t i = 0; i < bytePos && i <= value.size();) {
            d += "\xE2\x80\xA2";
            if (i >= value.size()) break;
            i = nextBoundary(value, i);
        }
        return d;
    }

    float effFontSize() const {
        return resolvedFontSize(nullptr);
    }
    CSS::FontWeight effFontWeight() const {
        return resolvedFontWeight();
    }

    static int utf8Encode(unsigned int cp, char out[5]) {
        if (cp < 0x80) { out[0] = (char)cp; return 1; }
        if (cp < 0x800) {
            out[0] = (char)(0xC0 | (cp >> 6));
            out[1] = (char)(0x80 | (cp & 0x3F));
            return 2;
        }
        if (cp < 0x10000) {
            out[0] = (char)(0xE0 | (cp >> 12));
            out[1] = (char)(0x80 | ((cp >> 6) & 0x3F));
            out[2] = (char)(0x80 | (cp & 0x3F));
            return 3;
        }
        out[0] = (char)(0xF0 | (cp >> 18));
        out[1] = (char)(0x80 | ((cp >> 12) & 0x3F));
        out[2] = (char)(0x80 | ((cp >> 6) & 0x3F));
        out[3] = (char)(0x80 | (cp & 0x3F));
        return 4;
    }

    // Renderer seen during the last paint — used for click-to-caret text
    // measurement outside the draw pass. Only valid between paint and the
    // next renderer teardown; guarded by the null check in charAtX.
    Renderer* m_lastRenderer = nullptr;
#endif // MORPH_FEATURE_INPUT
};
