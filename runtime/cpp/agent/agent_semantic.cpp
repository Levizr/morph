#include "agent/agent_semantic.h"

#ifdef MORPH_FEATURE_AGENT

// Semantic snapshot of the live UI tree for the agent bridge (P2).
// Design: docs/future/tooling/agent-inspection.md.
//
// Every op takes a fresh snapshot walk on the UI thread (the bridge's
// poll thread), so handles always resolve against the current tree.
// Each node gets a generational handle {index, generation} from a slot
// table keyed by node pointer: a slot's generation bumps when the slot
// is reused for a different node or when a window's root tree is
// replaced (hot reload), so a stale handle fails with StaleElement
// instead of acting on the wrong element. Node pointers are only ever
// dereferenced during the walk that just verified them in the tree.
//
// Names/roles come from NodeType + MorphNode::agentInfo() (ARIA attrs
// are not lowered into the runtime tree yet, so accessible names derive
// from widget hooks and text content). display:none subtrees are
// excluded, mirroring accessibility-tree practice.

#include "agent/agent_bridge.h"
#include "agent/agent_json.h"
#include "core/node.h"
#include "core/window.h"
#include "core/window_manager.h"
#ifdef MORPH_GFX_SOKOL
// After window_manager.h: backend.h names ::GLFWwindow (declared there).
#include "gfx/backend.h"
#endif

#ifdef MORPH_FEATURE_TASKS
#include "reactivity/task.h"
#endif
#ifdef MORPH_FEATURE_MICROTASKS
#include "reactivity/microtask.h"
#endif
#ifdef MORPH_FEATURE_ANIMATION_FRAME
#include "core/animation_frame.h"
#endif

#include <algorithm>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <deque>
#include <thread>
#include <unordered_map>
#include <unordered_set>
#include <utility>
#include <vector>

namespace morph
{
namespace agent
{
namespace semantic
{
namespace
{

constexpr size_t kMaxNodes = 5000;
constexpr size_t kMaxEmit = 5000;
constexpr size_t kAggTextCap = 1000;

std::string trim(const std::string& s)
{
    size_t b = 0, e = s.size();
    while (b < e && (s[b] == ' ' || s[b] == '\t' || s[b] == '\n' || s[b] == '\r'))
        b++;
    while (e > b && (s[e - 1] == ' ' || s[e - 1] == '\t' || s[e - 1] == '\n' || s[e - 1] == '\r'))
        e--;
    return s.substr(b, e - b);
}

std::string lowerOf(const std::string& s)
{
    std::string out = s;
    for (char& c : out)
        if (c >= 'A' && c <= 'Z')
            c = (char)(c - 'A' + 'a');
    return out;
}

// Byte-truncate without splitting a UTF-8 sequence.
std::string capLen(const std::string& s, size_t maxBytes)
{
    if (s.size() <= maxBytes)
        return s;
    size_t n = maxBytes;
    while (n > 0 && ((unsigned char)s[n] & 0xC0) == 0x80)
        n--;
    return s.substr(0, n);
}

// ------------------------------------------------------------------ params

struct Params
{
    bool hasWindow = false;
    long long window = -1;
    bool hasMaxDepth = false;
    long long maxDepth = -1;
    bool prune = true;
    bool hasRole = false;
    std::string role;
    bool hasName = false;
    std::string name; // stored lowercased
    bool hasText = false;
    std::string text; // stored lowercased
    bool hasState = false;
    std::string state;
    bool hasHandle = false;
    long long handleIndex = -1;
    long long handleGen = -1;
    // Input ops (P3).
    bool hasTypeText = false;
    std::string typeText;
    bool hasClear = false;
    bool clearText = false;
    bool hasDx = false;
    double dx = 0;
    bool hasDy = false;
    double dy = 0;
    bool hasSteps = false;
    long long steps = 8;
    bool hasTimeout = false;
    long long timeoutMs = 5000;
    bool hasButton = false;
    std::string button;
    bool hasDblclick = false;
    bool dblclick = false;
    bool hasFrom = false;
    long long fromIndex = -1;
    long long fromGen = -1;
    bool hasTo = false;
    long long toIndex = -1;
    long long toGen = -1;
    // Screenshot ops (P4).
    bool hasX = false;
    long long x = 0;
    bool hasY = false;
    long long y = 0;
    bool hasW = false;
    long long w = 0;
    bool hasH = false;
    long long h = 0;
    bool hasPadding = false;
    long long padding = 0;
    bool hasHighlight = false;
    bool highlight = false;
    bool hasCapture = false;
    bool capture = false;
    // Input polish (P6+): modifiers, submit-on-type, key op, wait_for.
    bool hasMods = false;
    int modsMask = 0; // GLFW_MOD_* bits: shift=1 ctrl=2 alt=4 super=8
    bool hasSubmit = false;
    bool submit = false;
    bool hasKey = false;
    std::string keySpec;
    bool hasGone = false;
    bool gone = false;
};

bool intField(const jsonscan::RawValue& v, long long& out)
{
    return jsonscan::parseIntStrict(v.isString ? v.str : v.raw, out);
}

Result badRequest(const std::string& message)
{
    Result r;
    r.code = "BadRequest";
    r.message = message;
    return r;
}

bool doubleField(const jsonscan::RawValue& v, double& out)
{
    const std::string& raw = v.isString ? v.str : v.raw;
    if (raw.empty())
        return false;
    char* end = nullptr;
    double d = std::strtod(raw.c_str(), &end);
    if (end != raw.c_str() + (long)raw.size())
        return false;
    out = d;
    return true;
}

bool boolFieldValue(const jsonscan::RawValue& v, bool& out)
{
    std::string val = v.isString ? lowerOf(v.str) : lowerOf(trim(v.raw));
    if (val == "true")
    {
        out = true;
        return true;
    }
    if (val == "false")
    {
        out = false;
        return true;
    }
    return false;
}

Result parseParams(const std::string& raw, Params& p)
{
    std::string t = trim(raw);
    if (t.empty())
        return Result{true};
    if (t[0] != '{')
        return badRequest("params must be an object");
    std::string err;
    auto parseHandle = [&](const jsonscan::RawValue& v, long long& idx, long long& gen, bool& has,
                           const std::string& key) {
        has = true;
        if (v.isString)
        {
            // "index:generation" form.
            size_t colon = v.str.find(':');
            if (colon == std::string::npos ||
                !jsonscan::parseIntStrict(trim(v.str.substr(0, colon)), idx) ||
                !jsonscan::parseIntStrict(trim(v.str.substr(colon + 1)), gen))
            {
                err = "params." + key + " string must be \"index:generation\"";
                return;
            }
        }
        else if (!v.raw.empty() && v.raw[0] == '{')
        {
            bool ok = jsonscan::scanTopObject(
                v.raw, [&](const std::string& hk, const jsonscan::RawValue& hv) {
                    if (hk == "index")
                        intField(hv, idx);
                    else if (hk == "generation")
                        intField(hv, gen);
                });
            if (!ok || idx < 0 || gen < 0)
                err = "params." + key + " needs integer index and generation";
        }
        else
        {
            err = "params." + key + " must be an object or \"index:generation\" string";
        }
    };
    bool wellFormed = jsonscan::scanTopObject(t, [&](const std::string& key, const jsonscan::RawValue& v) {
        if (!err.empty())
            return;
        auto needString = [&](std::string& dst, bool& has) {
            if (!v.isString)
            {
                err = "params." + key + " must be a string";
                return;
            }
            dst = v.str;
            has = true;
        };
        auto needInt = [&](long long& dst, bool& has) {
            if (!intField(v, dst))
            {
                err = "params." + key + " must be an integer";
                return;
            }
            has = true;
        };
        auto needBool = [&](bool& dst, bool& has) {
            if (!boolFieldValue(v, dst))
            {
                err = "params." + key + " must be a boolean";
                return;
            }
            has = true;
        };
        if (key == "window")
            needInt(p.window, p.hasWindow);
        else if (key == "max_depth" || key == "depth")
            needInt(p.maxDepth, p.hasMaxDepth);
        else if (key == "prune")
        {
            bool b = true;
            if (boolFieldValue(v, b))
                p.prune = b;
            else
                err = "params.prune must be a boolean";
        }
        else if (key == "role")
            needString(p.role, p.hasRole);
        else if (key == "name" || key == "label")
            needString(p.name, p.hasName);
        else if (key == "text")
        {
            // Shared by find (lowercased below) and type (original case).
            needString(p.text, p.hasText);
            p.typeText = p.text;
            p.hasTypeText = p.hasText;
        }
        else if (key == "state")
            needString(p.state, p.hasState);
        else if (key == "clear")
            needBool(p.clearText, p.hasClear);
        else if (key == "dblclick")
            needBool(p.dblclick, p.hasDblclick);
        else if (key == "dx")
        {
            if (doubleField(v, p.dx))
                p.hasDx = true;
            else
                err = "params.dx must be a number";
        }
        else if (key == "dy")
        {
            if (doubleField(v, p.dy))
                p.hasDy = true;
            else
                err = "params.dy must be a number";
        }
        else if (key == "steps")
            needInt(p.steps, p.hasSteps);
        else if (key == "timeout_ms")
            needInt(p.timeoutMs, p.hasTimeout);
        else if (key == "button")
            needString(p.button, p.hasButton);
        else if (key == "handle")
            parseHandle(v, p.handleIndex, p.handleGen, p.hasHandle, key);
        else if (key == "from")
            parseHandle(v, p.fromIndex, p.fromGen, p.hasFrom, key);
        else if (key == "to")
            parseHandle(v, p.toIndex, p.toGen, p.hasTo, key);
        else if (key == "x")
            needInt(p.x, p.hasX);
        else if (key == "y")
            needInt(p.y, p.hasY);
        else if (key == "w")
            needInt(p.w, p.hasW);
        else if (key == "h")
            needInt(p.h, p.hasH);
        else if (key == "padding")
            needInt(p.padding, p.hasPadding);
        else if (key == "highlight")
            needBool(p.highlight, p.hasHighlight);
        else if (key == "capture")
            needBool(p.capture, p.hasCapture);
        else if (key == "submit")
            needBool(p.submit, p.hasSubmit);
        else if (key == "gone")
            needBool(p.gone, p.hasGone);
        else if (key == "key")
            needString(p.keySpec, p.hasKey);
        else if (key == "mods")
        {
            p.hasMods = true;
            auto applyMod = [&](const std::string& tok) {
                std::string t = lowerOf(trim(tok));
                if (t == "shift")
                    p.modsMask |= 1;
                else if (t == "ctrl" || t == "control")
                    p.modsMask |= 2;
                else if (t == "alt")
                    p.modsMask |= 4;
                else if (t == "meta" || t == "super" || t == "cmd")
                    p.modsMask |= 8;
                else if (!t.empty())
                    err = "params.mods entries must be shift/ctrl/alt/meta";
            };
            if (v.isString)
            {
                size_t pos = 0;
                while (pos <= v.str.size())
                {
                    size_t comma = v.str.find(',', pos);
                    applyMod(v.str.substr(pos, comma == std::string::npos ? std::string::npos
                                                                            : comma - pos));
                    if (comma == std::string::npos)
                        break;
                    pos = comma + 1;
                }
            }
            else if (!v.raw.empty() && v.raw[0] == '[')
            {
                size_t i2 = 0;
                while (i2 < v.raw.size())
                {
                    if (v.raw[i2] == '"')
                    {
                        std::string s;
                        if (jsonscan::parseString(v.raw, i2, s))
                            applyMod(s);
                    }
                    else
                    {
                        i2++;
                    }
                }
            }
            else
            {
                err = "params.mods must be a string or array of strings";
            }
        }
        // Unknown keys are ignored (forward compatibility).
    });
    if (!err.empty())
        return badRequest(err);
    if (!wellFormed)
        return badRequest("malformed params");
    p.name = lowerOf(p.name);
    p.text = lowerOf(p.text);
    Result ok;
    ok.ok = true;
    return ok;
}
// ------------------------------------------------------- handles and slots

struct Slot
{
    MorphNode* node = nullptr;
    uint32_t generation = 0;
    bool alive = false;
    int wid = -1;
};

std::vector<Slot> g_slots;
std::unordered_map<MorphNode*, size_t> g_slotOf;
std::deque<size_t> g_freeSlots;
std::unordered_map<int, MorphNode*> g_roots;

void epochBump()
{
    for (size_t i = 0; i < g_slots.size(); i++)
    {
        g_slots[i].generation++;
        g_slots[i].alive = false;
        g_slots[i].node = nullptr;
        g_slots[i].wid = -1;
    }
    g_slotOf.clear();
    g_freeSlots.clear();
    for (size_t i = 0; i < g_slots.size(); i++)
        g_freeSlots.push_back(i);
}

size_t slotFor(MorphNode* n, int wid)
{
    auto it = g_slotOf.find(n);
    if (it != g_slotOf.end())
    {
        g_slots[it->second].alive = true;
        g_slots[it->second].wid = wid;
        return it->second;
    }
    size_t idx;
    if (!g_freeSlots.empty())
    {
        idx = g_freeSlots.front();
        g_freeSlots.pop_front();
        g_slots[idx].node = n;
        g_slots[idx].generation++;
        g_slots[idx].alive = true;
        g_slots[idx].wid = wid;
    }
    else
    {
        idx = g_slots.size();
        g_slots.push_back(Slot{n, 1, true, wid});
    }
    g_slotOf[n] = idx;
    return idx;
}

// ----------------------------------------------------------------- snapshot

struct SemNode
{
    MorphNode* node = nullptr;
    int wid = -1;
    size_t handleIndex = 0;
    uint32_t generation = 0;
    std::string role;
    std::string name;
    std::string text; // own text runs only
    bool hasValue = false;
    std::string value;
    long long x = 0, y = 0, w = 0, h = 0;
    std::vector<std::string> states;
    std::vector<size_t> childIdx;
    std::string aggText;    // descendant text (capped), for name/find
    std::string nameLower;
    std::string aggLower;
    size_t parentIdx = (size_t)-1;
    std::string nodeId; // element id attribute (diagnose duplicate check)
    long long contentW = 0, contentH = 0;
};

struct Snapshot
{
    std::vector<SemNode> nodes;
    std::unordered_map<MorphNode*, size_t> byNode;
    struct WinInfo
    {
        int wid = -1;
        std::string title;
        int width = 0, height = 0;
        size_t rootIdx = (size_t)-1;
        bool hasRoot = false;
    };
    std::vector<WinInfo> windows;
    bool truncated = false;
};

std::string roleForType(MorphNode* n)
{
    if (n->isTextRun())
        return "text";
    switch (n->type)
    {
    case NodeType::Button: return "button";
    case NodeType::Input: return "textbox";
    case NodeType::Img: return "image";
    case NodeType::Text:
    case NodeType::Expr: return "text";
    case NodeType::List: return "list";
    case NodeType::ListItem: return "listitem";
    case NodeType::Select: return "combobox";
    case NodeType::Svg: return "image";
    default: return "generic";
    }
}

// Returns the snapshot index for n, or (size_t)-1 when skipped.
size_t walkNode(MorphNode* n, int wid, Snapshot& snap, size_t parentIdx = (size_t)-1)
{
    const size_t none = (size_t)-1;
    if (!n)
        return none;
    if (snap.nodes.size() >= kMaxNodes)
    {
        snap.truncated = true;
        return none;
    }
    if (n->style.display == CSS::Display::None)
        return none;
    if (n->type == NodeType::LineBreak)
        return none;
    // Blank inline text runs (whitespace between elements, empty exprs)
    // carry no semantics; skipping them keeps find(role=text) useful.
    if (n->isTextRun() && trim(n->textContent()).empty())
        return none;

    size_t idx = snap.nodes.size();
    snap.nodes.push_back(SemNode{});
    snap.byNode[n] = idx;

    SemNode& sn = snap.nodes[idx];
    sn.node = n;
    sn.wid = wid;
    sn.parentIdx = parentIdx;
    sn.nodeId = capLen(n->nodeId, 128);
    sn.contentW = std::lround(n->contentW);
    sn.contentH = std::lround(n->contentH);
    size_t slotIdx = slotFor(n, wid);
    sn.handleIndex = slotIdx;
    sn.generation = g_slots[slotIdx].generation;

    MorphNode::AgentInfo info = n->agentInfo();
    sn.role = info.role.empty() ? roleForType(n) : info.role;
    sn.x = std::lround(n->x);
    sn.y = std::lround(n->y);
    sn.w = std::lround(n->w);
    sn.h = std::lround(n->h);
    if (info.hasValue)
    {
        sn.hasValue = true;
        sn.value = capLen(info.value, 300);
    }
    if (n == MorphNode::s_focusedNode)
        sn.states.push_back("focused");
    if (n == MorphNode::s_lastHoveredNode)
        sn.states.push_back("hovered");
    if (n == MorphNode::s_activePressNode)
        sn.states.push_back("pressed");
    if (info.disabled)
        sn.states.push_back("disabled");
    if (info.password)
        sn.states.push_back("password");
    if (n->clipsOverflowBox() && (n->contentH > n->h + 0.5f || n->contentW > n->w + 0.5f))
        sn.states.push_back("clipped");

    std::string ownText = trim(n->textContent());
    if (n->isTextRun() && !ownText.empty())
        sn.text = capLen(ownText, 300);

    std::string agg = ownText;
    for (MorphNode* child : n->children)
    {
        size_t ci = walkNode(child, wid, snap, idx);
        if (ci == none)
            continue;
        snap.nodes[idx].childIdx.push_back(ci);
        const std::string& childAgg = snap.nodes[ci].aggText;
        if (!childAgg.empty())
        {
            if (!agg.empty() && agg.size() < kAggTextCap)
                agg += " ";
            agg += childAgg;
        }
    }

    SemNode& done = snap.nodes[idx];
    done.aggText = capLen(trim(agg), kAggTextCap);
    done.aggLower = lowerOf(done.aggText);
    if (!trim(info.name).empty())
        done.name = capLen(trim(info.name), 160);
    else if (done.role == "button" || done.role == "link" || n->isTextRun())
        done.name = capLen(done.aggText, 160);
    done.nameLower = lowerOf(done.name);
    return idx;
}

Snapshot buildSnapshot(long long onlyWindow)
{
    Snapshot snap;
    auto wins = WindowManager::get().allWindows();
    std::sort(wins.begin(), wins.end(),
              [](const auto& a, const auto& b) { return a.first < b.first; });

    // Root replacement (hot reload / navigation) invalidates every
    // outstanding handle generation, even where pointers get reused.
    std::unordered_map<int, MorphNode*> curRoots;
    for (auto& [wid, w] : wins)
        curRoots[wid] = w ? w->root() : nullptr;
    if (curRoots != g_roots)
    {
        epochBump();
        g_roots = curRoots;
    }

    std::unordered_set<int> included;
    for (auto& [wid, w] : wins)
    {
        Snapshot::WinInfo info;
        info.wid = wid;
        if (w)
        {
            info.title = w->title();
            info.width = w->width();
            info.height = w->height();
        }
        snap.windows.push_back(info);
        if (onlyWindow >= 0 && wid != onlyWindow)
            continue;
        included.insert(wid);
        if (!w || !w->root())
            continue;
        size_t rootIdx = walkNode(w->root(), wid, snap);
        if (rootIdx != (size_t)-1)
        {
            snap.windows.back().rootIdx = rootIdx;
            snap.windows.back().hasRoot = true;
        }
    }

    // Sweep: slots in included windows whose node vanished are dead and
    // reusable (generation bumps on reuse). Other windows' slots are
    // untouched by a filtered snapshot.
    for (size_t i = 0; i < g_slots.size(); i++)
    {
        Slot& s = g_slots[i];
        if (!s.alive || !s.node)
            continue;
        if (!included.count(s.wid))
            continue;
        if (snap.byNode.find(s.node) == snap.byNode.end())
        {
            g_slotOf.erase(s.node);
            s.alive = false;
            s.node = nullptr;
            g_freeSlots.push_back(i);
        }
    }
    return snap;
}

// ------------------------------------------------------------------ emitting

struct EmitCtx
{
    const Snapshot& snap;
    size_t emitted = 0;
    bool truncated = false;
};

std::string handleJson(const SemNode& sn)
{
    return "{\"index\":" + std::to_string(sn.handleIndex) +
           ",\"generation\":" + std::to_string(sn.generation) + "}";
}

std::string nodeHeadJson(EmitCtx& ctx, size_t idx)
{
    const SemNode& sn = ctx.snap.nodes[idx];
    ctx.emitted++;
    if (ctx.emitted > kMaxEmit)
        ctx.truncated = true;
    std::string out = "{\"handle\":" + handleJson(sn);
    out += ",\"role\":\"" + jsonscan::escape(sn.role) + "\"";
    out += ",\"window\":" + std::to_string(sn.wid);
    if (!sn.name.empty())
        out += ",\"name\":\"" + jsonscan::escape(sn.name) + "\"";
    if (!sn.text.empty())
        out += ",\"text\":\"" + jsonscan::escape(sn.text) + "\"";
    if (sn.hasValue)
        out += ",\"value\":\"" + jsonscan::escape(sn.value) + "\"";
    out += ",\"rect\":{\"x\":" + std::to_string(sn.x) + ",\"y\":" + std::to_string(sn.y) +
           ",\"w\":" + std::to_string(sn.w) + ",\"h\":" + std::to_string(sn.h) + "}";
    if (!sn.states.empty())
    {
        out += ",\"states\":[";
        for (size_t i = 0; i < sn.states.size(); i++)
        {
            if (i)
                out += ",";
            out += "\"" + jsonscan::escape(sn.states[i]) + "\"";
        }
        out += "]";
    }
    return out;
}

bool isPrunable(const Snapshot& snap, size_t idx)
{
    const SemNode& sn = snap.nodes[idx];
    return sn.role == "generic" && sn.name.empty() && sn.text.empty() && !sn.hasValue &&
           sn.states.empty() && sn.childIdx.size() == 1;
}

std::string nodeJson(EmitCtx& ctx, size_t idx, long long depthLeft, bool prune)
{
    const SemNode& sn = ctx.snap.nodes[idx];
    std::string out = nodeHeadJson(ctx, idx);
    if (!sn.childIdx.empty())
    {
        if (depthLeft > 0)
        {
            out += ",\"children\":[";
            bool first = true;
            // Inline emitter so pruned wrappers splice grandchildren here.
            std::function<void(size_t, long long)> emitChild = [&](size_t ci, long long d) {
                if (ctx.emitted > kMaxEmit)
                {
                    ctx.truncated = true;
                    return;
                }
                if (prune && isPrunable(ctx.snap, ci))
                {
                    emitChild(ctx.snap.nodes[ci].childIdx[0], d);
                    return;
                }
                if (!first)
                    out += ",";
                first = false;
                out += nodeJson(ctx, ci, d - 1, prune);
            };
            for (size_t ci : sn.childIdx)
                emitChild(ci, depthLeft);
            out += "]";
        }
        else
        {
            out += ",\"childCount\":" + std::to_string(sn.childIdx.size());
        }
    }
    out += "}";
    return out;
}

Result okResult(std::string json)
{
    Result r;
    r.ok = true;
    r.resultJson = std::move(json);
    return r;
}

Result staleElement(const std::string& message)
{
    Result r;
    r.code = "StaleElement";
    r.message = message;
    return r;
}

} // namespace

// ------------------------------------------------------------ input (P3)
// Synthetic input goes through MorphWindow::inject* — the same code the
// GLFW callbacks run — at the element's center, so focus, capture,
// :hover/:active, and click semantics match a human exactly. Handlers
// that open native dialogs during dispatch hit the dialog stub
// (inputInProgress guard) instead of deadlocking the session.

struct InputGuard
{
    InputGuard() { setInputInProgress(true); }
    ~InputGuard() { setInputInProgress(false); }
    InputGuard(const InputGuard&) = delete;
    InputGuard& operator=(const InputGuard&) = delete;
};

struct Pending
{
    bool effects = false, tasks = false, microtasks = false, animFrames = false, render = false;
    bool syncAny() const { return effects || tasks || microtasks || animFrames; }
    bool sameSync(const Pending& o) const
    {
        return effects == o.effects && tasks == o.tasks && microtasks == o.microtasks &&
               animFrames == o.animFrames;
    }
};

Pending pendingNow()
{
    Pending p;
#ifdef MORPH_FEATURE_REACTIVITY
    p.effects = morph::has_pending_effects();
#endif
#ifdef MORPH_FEATURE_TASKS
    p.tasks = morph::has_pending_tasks();
#endif
#ifdef MORPH_FEATURE_MICROTASKS
    p.microtasks = morph::has_pending_microtasks();
#endif
#ifdef MORPH_FEATURE_ANIMATION_FRAME
    p.animFrames = morph::has_pending_animation_frames();
#endif
    p.render = WindowManager::get().needsFrame();
    return p;
}

bool runPendingPass()
{
    bool had = false;
#ifdef MORPH_FEATURE_ANIMATION_FRAME
    if (morph::has_pending_animation_frames())
    {
        had = true;
        morph::run_animation_frames();
    }
#endif
#ifdef MORPH_FEATURE_TASKS
    if (morph::has_pending_tasks())
    {
        had = true;
        morph::process_tasks();
    }
#endif
#ifdef MORPH_FEATURE_REACTIVITY
    if (morph::has_pending_effects())
    {
        had = true;
        morph::run_pending_effects();
    }
#endif
#ifdef MORPH_FEATURE_MICROTASKS
    if (morph::has_pending_microtasks())
    {
        had = true;
        morph::run_microtasks();
    }
#endif
    return had;
}

// Drain synchronously-runnable work (effects/microtasks/due tasks/
// animation frames) until quiescent, the budget expires, or a pass makes
// no progress (only future-timer/frame work remains). Returns sync-idle.
bool settleIdle(long long budgetMs)
{
    auto deadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(budgetMs);
    for (int i = 0; i < 500; i++)
    {
        Pending before = pendingNow();
        if (!before.syncAny())
            return true;
        if (!runPendingPass())
            break;
        Pending after = pendingNow();
        if (after.syncAny() && after.sameSync(before))
            break;
        if (std::chrono::steady_clock::now() >= deadline)
            break;
    }
    return !pendingNow().syncAny();
}

std::string pendingJson(const Pending& p)
{
    auto b = [](bool v) { return std::string(v ? "true" : "false"); };
    return "{\"effects\":" + b(p.effects) + ",\"tasks\":" + b(p.tasks) +
           ",\"microtasks\":" + b(p.microtasks) + ",\"animationFrames\":" + b(p.animFrames) +
           ",\"render\":" + b(p.render) + "}";
}

bool syncIdle() { return !pendingNow().syncAny(); }

std::string pendingSummaryJson() { return pendingJson(pendingNow()); }

struct ResolvedTarget
{
    MorphNode* node = nullptr;
    std::shared_ptr<MorphWindow> window;
    SemNode info;
    float cx = 0, cy = 0;
};

// Resolve a generational handle against a fresh snapshot (no size or
// window checks — screenshot bounds and describe share this).
Result resolveHandleInSnap(const Snapshot& snap, long long idx, long long gen, SemNode& outInfo,
                           MorphNode*& outNode)
{
    if (idx < 0 || idx >= (long long)g_slots.size())
        return staleElement("handle index out of range — re-run find or get_tree");
    const Slot& slot = g_slots[(size_t)idx];
    if (!slot.alive || !slot.node || slot.generation != (uint32_t)gen)
        return staleElement("element handle is stale — re-run find or get_tree");
    auto it = snap.byNode.find(slot.node);
    if (it == snap.byNode.end())
        return staleElement("element is no longer in the tree — re-run find or get_tree");
    outInfo = snap.nodes[it->second];
    outNode = slot.node;
    Result ok;
    ok.ok = true;
    return ok;
}

Result resolveInputTarget(const Snapshot& snap, long long idx, long long gen, const Params& p,
                          ResolvedTarget& out)
{
    Result rr = resolveHandleInSnap(snap, idx, gen, out.info, out.node);
    if (!rr.ok)
        return rr;
    if (p.hasWindow && out.info.wid != p.window)
        return badRequest("handle does not belong to the requested window");
    if (out.info.w <= 0 || out.info.h <= 0)
    {
        Result r;
        r.code = "NotVisible";
        r.message = "element has zero size and cannot be targeted";
        return r;
    }
    out.window = WindowManager::get().get(out.info.wid);
    if (!out.window)
        return staleElement("window for element is gone — re-run find or get_tree");
    out.cx = (float)(out.info.x + out.info.w / 2.0);
    out.cy = (float)(out.info.y + out.info.h / 2.0);
    Result ok;
    ok.ok = true;
    return ok;
}

std::vector<unsigned int> decodeUtf8(const std::string& s)
{
    std::vector<unsigned int> out;
    for (size_t i = 0; i < s.size();)
    {
        unsigned char c = (unsigned char)s[i];
        unsigned int cp;
        size_t len;
        if (c < 0x80)
        {
            cp = c;
            len = 1;
        }
        else if ((c & 0xE0) == 0xC0)
        {
            cp = c & 0x1F;
            len = 2;
        }
        else if ((c & 0xF0) == 0xE0)
        {
            cp = c & 0x0F;
            len = 3;
        }
        else if ((c & 0xF8) == 0xF0)
        {
            cp = c & 0x07;
            len = 4;
        }
        else
        {
            i++;
            continue;
        }
        if (i + len > s.size())
            break;
        bool ok = true;
        for (size_t k = 1; k < len; k++)
        {
            unsigned char cc = (unsigned char)s[i + k];
            if ((cc & 0xC0) != 0x80)
            {
                ok = false;
                break;
            }
            cp = (cp << 6) | (cc & 0x3F);
        }
        if (!ok)
        {
            i++;
            continue;
        }
        if (cp <= 0x10FFFF && !(cp >= 0xD800 && cp <= 0xDFFF))
            out.push_back(cp);
        i += len;
    }
    return out;
}

void keyPressRelease(MorphWindow& win, int key, int mods, float x, float y)
{
    win.injectKey(key, 0, GLFW_PRESS, mods, x, y);
    win.injectKey(key, 0, GLFW_RELEASE, mods, x, y);
}

std::string numJson(double v)
{
    char buf[40];
    std::snprintf(buf, sizeof(buf), "%.10g", v);
    return buf;
}

Result executeInput(const std::string& op, const Params& p);

// ------------------------------------------------------------ diagnose (P5)

struct Issue
{
    std::string code, severity, message;
    size_t nodeIdx = (size_t)-1;
    std::vector<size_t> related;
};

bool isInteractiveRole(const std::string& role)
{
    return role == "button" || role == "link" || role == "textbox" || role == "combobox" ||
           role == "slider" || role == "checkbox" || role == "radio";
}

std::vector<Issue> collectIssues(const Snapshot& snap, bool& truncated)
{
    constexpr size_t kMaxIssues = 200;
    std::vector<Issue> out;
    auto push = [&](Issue issue) {
        if (out.size() >= kMaxIssues)
        {
            truncated = true;
            return;
        }
        out.push_back(std::move(issue));
    };

    for (size_t i = 0; i < snap.nodes.size(); i++)
    {
        const SemNode& sn = snap.nodes[i];
        if (isInteractiveRole(sn.role) && sn.name.empty())
            push({"missing-label", "warning", "interactive element has no accessible name", i, {}});
        if (!sn.childIdx.empty() && (sn.w <= 0 || sn.h <= 0))
            push({"zero-size-container", "warning",
                  "container with " + std::to_string(sn.childIdx.size()) +
                      " children has zero size",
                  i, {}});
        bool clippedState = false;
        for (const std::string& s : sn.states)
            if (s == "clipped")
                clippedState = true;
        bool textSpill = !sn.text.empty() && (sn.contentW > sn.w + 1 || sn.contentH > sn.h + 1);
        if ((clippedState && !sn.aggText.empty()) || textSpill)
            push({"clipped-text", "warning", "text exceeds its box and may be clipped", i, {}});
    }

    std::unordered_map<std::string, std::vector<size_t>> byId;
    for (size_t i = 0; i < snap.nodes.size(); i++)
        if (!snap.nodes[i].nodeId.empty())
            byId[snap.nodes[i].nodeId].push_back(i);
    for (auto& [id, idxs] : byId)
    {
        if (idxs.size() < 2)
            continue;
        Issue issue;
        issue.code = "duplicate-id";
        issue.severity = "error";
        issue.message = "duplicate id \"" + id + "\" (" + std::to_string(idxs.size()) + " elements)";
        issue.nodeIdx = idxs[0];
        issue.related.assign(idxs.begin() + 1, idxs.end());
        push(std::move(issue));
    }

    auto containsRect = [](const SemNode& a, const SemNode& b) {
        return a.x <= b.x && a.y <= b.y && a.x + a.w >= b.x + b.w && a.y + a.h >= b.y + b.h;
    };
    for (size_t pi = 0; pi < snap.nodes.size(); pi++)
    {
        const SemNode& parent = snap.nodes[pi];
        const auto& kids = parent.childIdx;
        if (kids.size() < 2 || kids.size() > 64)
            continue;
        for (size_t a = 0; a < kids.size(); a++)
        {
            for (size_t b = a + 1; b < kids.size(); b++)
            {
                const SemNode& A = snap.nodes[kids[a]];
                const SemNode& B = snap.nodes[kids[b]];
                if (A.w <= 0 || A.h <= 0 || B.w <= 0 || B.h <= 0)
                    continue;
                long long ix0 = std::max(A.x, B.x), iy0 = std::max(A.y, B.y);
                long long ix1 = std::min(A.x + A.w, B.x + B.w);
                long long iy1 = std::min(A.y + A.h, B.y + B.h);
                if (ix1 <= ix0 || iy1 <= iy0)
                    continue;
                if (containsRect(A, B) || containsRect(B, A))
                    continue;
                push({"overlapping-nodes", "warning", "sibling elements partially overlap", kids[a],
                      {kids[b]}});
            }
        }
    }
    return out;
}

bool nodeMatches(const SemNode& sn, const Params& p)
{
    if (p.hasWindow && sn.wid != p.window)
        return false;
    if (p.hasRole && sn.role != p.role)
        return false;
    if (p.hasName && sn.nameLower.find(p.name) == std::string::npos &&
        sn.aggLower.find(p.name) == std::string::npos)
        return false;
    if (p.hasText && sn.aggLower.find(p.text) == std::string::npos)
        return false;
    if (p.hasState)
    {
        bool has = false;
        for (const std::string& s : sn.states)
            if (s == p.state)
                has = true;
        if (!has)
            return false;
    }
    return true;
}

std::string issueJson(const Snapshot& snap, const Issue& issue)
{
    const SemNode& sn = snap.nodes[issue.nodeIdx];
    std::string out = "{\"code\":\"" + jsonscan::escape(issue.code) + "\",\"severity\":\"" +
                      jsonscan::escape(issue.severity) + "\",\"message\":\"" +
                      jsonscan::escape(issue.message) + "\",\"window\":" +
                      std::to_string(sn.wid) + ",\"handle\":" + handleJson(sn) +
                      ",\"rect\":{\"x\":" + std::to_string(sn.x) + ",\"y\":" + std::to_string(sn.y) +
                      ",\"w\":" + std::to_string(sn.w) + ",\"h\":" + std::to_string(sn.h) + "}";
    if (!issue.related.empty())
    {
        out += ",\"related\":[";
        for (size_t i = 0; i < issue.related.size(); i++)
        {
            if (i)
                out += ",";
            out += handleJson(snap.nodes[issue.related[i]]);
        }
        out += "]";
    }
    out += "}";
    return out;
}

Result executeSingle(const std::string& op, const std::string& paramsRaw)
{
    Params p;
    Result parsed = parseParams(paramsRaw, p);
    if (!parsed.ok)
        return parsed;

    if (op == "click" || op == "hover" || op == "type" || op == "scroll" || op == "drag" ||
        op == "wait_idle" || op == "screenshot_element" || op == "screenshot_region" ||
        op == "highlight_bounds" || op == "key" || op == "resize" || op == "wait_for")
        return executeInput(op, p);

    Snapshot snap = buildSnapshot(p.hasWindow ? p.window : -1);
    long long maxDepth = p.hasMaxDepth ? p.maxDepth : -1;
    long long depthFor = (maxDepth < 0) ? (long long)1e9 : maxDepth;

    if (op == "get_tree")
    {
        EmitCtx ctx{snap};
        std::string out = "{\"windows\":[";
        bool firstWin = true;
        for (const auto& win : snap.windows)
        {
            if (p.hasWindow && win.wid != p.window)
                continue;
            if (!firstWin)
                out += ",";
            firstWin = false;
            out += "{\"id\":" + std::to_string(win.wid) + ",\"title\":\"" +
                   jsonscan::escape(win.title) + "\",\"width\":" + std::to_string(win.width) +
                   ",\"height\":" + std::to_string(win.height) + ",\"root\":";
            if (win.hasRoot)
                out += nodeJson(ctx, win.rootIdx, depthFor, p.prune);
            else
                out += "null";
            out += "}";
        }
        out += "],\"truncated\":" + std::string(snap.truncated || ctx.truncated ? "true" : "false") +
               "}";
        return okResult(std::move(out));
    }

    if (op == "find")
    {
        EmitCtx ctx{snap};
        std::string out = "{\"matches\":[";
        size_t count = 0;
        bool first = true;
        for (size_t i = 0; i < snap.nodes.size(); i++)
        {
            const SemNode& sn = snap.nodes[i];
            if (!nodeMatches(sn, p))
                continue;
            if (ctx.emitted >= kMaxEmit)
            {
                ctx.truncated = true;
                break;
            }
            if (!first)
                out += ",";
            first = false;
            out += nodeHeadJson(ctx, i);
            if (!sn.childIdx.empty())
                out += ",\"childCount\":" + std::to_string(sn.childIdx.size());
            out += "}";
            count++;
        }
        out += "],\"count\":" + std::to_string(count) +
               ",\"truncated\":" + std::string(snap.truncated || ctx.truncated ? "true" : "false") +
               "}";
        return okResult(std::move(out));
    }

    if (op == "describe")
    {
        if (!p.hasHandle)
            return badRequest("describe requires params.handle {index,generation}");
        if (p.handleIndex < 0 || p.handleIndex >= (long long)g_slots.size())
            return staleElement("handle index out of range — re-run find or get_tree");
        const Slot& slot = g_slots[(size_t)p.handleIndex];
        if (!slot.alive || !slot.node || slot.generation != (uint32_t)p.handleGen)
            return staleElement("element handle is stale — re-run find or get_tree");
        auto it = snap.byNode.find(slot.node);
        if (it == snap.byNode.end())
            return staleElement("element is no longer in the tree — re-run find or get_tree");
        EmitCtx ctx{snap};
        long long depth = p.hasMaxDepth ? depthFor : 2;
        return okResult(nodeJson(ctx, it->second, depth, p.prune));
    }

    if (op == "diagnose" || op == "audit")
    {
        bool truncated = false;
        std::vector<Issue> issues = collectIssues(snap, truncated);
        std::string out = "{\"issues\":[";
        for (size_t i = 0; i < issues.size(); i++)
        {
            if (i)
                out += ",";
            out += issueJson(snap, issues[i]);
        }
        out += "],\"count\":" + std::to_string(issues.size()) +
               ",\"truncated\":" + std::string(truncated ? "true" : "false");
        if (op == "audit")
        {
            std::unordered_map<std::string, int> byCode;
            size_t interactive = 0, labeled = 0;
            for (const Issue& issue : issues)
                byCode[issue.code]++;
            for (const SemNode& sn : snap.nodes)
            {
                if (isInteractiveRole(sn.role))
                {
                    interactive++;
                    if (!sn.name.empty())
                        labeled++;
                }
            }
            std::vector<std::pair<std::string, int>> summary(byCode.begin(), byCode.end());
            std::sort(summary.begin(), summary.end());
            out += ",\"summary\":{";
            for (size_t i = 0; i < summary.size(); i++)
            {
                if (i)
                    out += ",";
                out += "\"" + jsonscan::escape(summary[i].first) +
                       "\":" + std::to_string(summary[i].second);
            }
            out += "},\"coverage\":{\"nodes\":" + std::to_string(snap.nodes.size()) +
                   ",\"interactive\":" + std::to_string(interactive) +
                   ",\"labeledInteractive\":" + std::to_string(labeled) +
                   ",\"windows\":" + std::to_string(snap.windows.size()) + "}";
            bool ready = !snap.windows.empty() && syncIdle();
            out += ",\"ready\":" + std::string(ready ? "true" : "false");
        }
        out += "}";
        return okResult(std::move(out));
    }

    // Bridge only dispatches the ops above.
    Result r;
    r.code = "UnknownOp";
    r.message = "unknown op \"" + op + "\"";
    return r;
}

// ------------------------------------------------------------ capture (P4)
// PNG encoding with stored (uncompressed) DEFLATE blocks: no zlib
// dependency, deterministic output. Adequate for dev-tooling captures
// (element crops are small; full-window captures are a few MB).

void putU32BE(std::string& out, uint32_t v)
{
    out += (char)(v >> 24);
    out += (char)(v >> 16);
    out += (char)(v >> 8);
    out += (char)v;
}

uint32_t pngCrc32(const unsigned char* data, size_t len)
{
    static uint32_t table[256];
    static bool ready = false;
    if (!ready)
    {
        for (uint32_t n = 0; n < 256; n++)
        {
            uint32_t c = n;
            for (int k = 0; k < 8; k++)
                c = (c & 1) ? (0xEDB88320u ^ (c >> 1)) : (c >> 1);
            table[n] = c;
        }
        ready = true;
    }
    uint32_t crc = 0xFFFFFFFFu;
    for (size_t i = 0; i < len; i++)
        crc = table[(crc ^ data[i]) & 0xFF] ^ (crc >> 8);
    return crc ^ 0xFFFFFFFFu;
}

uint32_t adler32Of(const unsigned char* data, size_t len)
{
    uint32_t a = 1, b = 0;
    for (size_t i = 0; i < len; i++)
    {
        a = (a + data[i]) % 65521;
        b = (b + a) % 65521;
    }
    return (b << 16) | a;
}

void pngChunk(std::string& out, const char* type, const std::string& data)
{
    putU32BE(out, (uint32_t)data.size());
    size_t typePos = out.size();
    out += type;
    out += data;
    uint32_t crc = pngCrc32((const unsigned char*)out.data() + typePos, 4 + data.size());
    putU32BE(out, crc);
}

std::string pngEncode(const unsigned char* rgba, int w, int h)
{
    std::string out = "\x89PNG\r\n\x1a\n";
    std::string ihdr;
    putU32BE(ihdr, (uint32_t)w);
    putU32BE(ihdr, (uint32_t)h);
    ihdr += (char)8; // bit depth
    ihdr += (char)6; // RGBA
    ihdr += (char)0;
    ihdr += (char)0;
    ihdr += (char)0;
    pngChunk(out, "IHDR", ihdr);

    // Scanlines with filter byte 0, wrapped in stored DEFLATE blocks
    // inside a zlib stream (header 0x78 0x01, Adler-32 trailer).
    std::string idat;
    idat += (char)0x78;
    idat += (char)0x01;
    std::string raw;
    raw.reserve((size_t)h * (1 + (size_t)w * 4));
    for (int y = 0; y < h; y++)
    {
        raw += (char)0;
        raw.append((const char*)(rgba + (size_t)y * (size_t)w * 4), (size_t)w * 4);
    }
    size_t pos = 0;
    while (true)
    {
        size_t chunk = std::min<size_t>(65535, raw.size() - pos);
        bool last = (pos + chunk >= raw.size());
        idat += (char)(last ? 1 : 0);
        idat += (char)(chunk & 0xFF);
        idat += (char)((chunk >> 8) & 0xFF);
        uint32_t nlen = ~((uint32_t)chunk);
        idat += (char)(nlen & 0xFF);
        idat += (char)((nlen >> 8) & 0xFF);
        idat.append(raw, pos, chunk);
        pos += chunk;
        if (last)
            break;
    }
    putU32BE(idat, adler32Of((const unsigned char*)raw.data(), raw.size()));
    pngChunk(out, "IDAT", idat);
    pngChunk(out, "IEND", "");
    return out;
}

std::string base64Encode(const std::string& data)
{
    static const char* T = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    std::string out;
    out.reserve(((data.size() + 2) / 3) * 4);
    for (size_t i = 0; i < data.size(); i += 3)
    {
        size_t rem = data.size() - i;
        uint32_t v = (unsigned char)data[i] << 16;
        if (rem > 1)
            v |= (unsigned char)data[i + 1] << 8;
        if (rem > 2)
            v |= (unsigned char)data[i + 2];
        out += T[(v >> 18) & 63];
        out += T[(v >> 12) & 63];
        out += rem > 1 ? T[(v >> 6) & 63] : '=';
        out += rem > 2 ? T[v & 63] : '=';
    }
    return out;
}

void drawHighlightBorder(std::vector<unsigned char>& rgba, int W, int H, int bx, int by, int bw,
                         int bh)
{
    auto setPx = [&](int x, int y) {
        if (x < 0 || y < 0 || x >= W || y >= H)
            return;
        size_t o = ((size_t)y * (size_t)W + (size_t)x) * 4;
        rgba[o] = 255;
        rgba[o + 1] = 0;
        rgba[o + 2] = 255;
        rgba[o + 3] = 255;
    };
    for (int t = 0; t < 2; t++)
    {
        int x0 = bx + t, x1 = bx + bw - 1 - t, y0 = by + t, y1 = by + bh - 1 - t;
        if (x1 < x0 || y1 < y0)
            break;
        for (int x = x0; x <= x1; x++)
        {
            setPx(x, y0);
            setPx(x, y1);
        }
        for (int y = y0; y <= y1; y++)
        {
            setPx(x0, y);
            setPx(x1, y);
        }
    }
}

// Capture a logical-coord rect of one window. elem (when non-null) is
// the element the rect came from, used to place the highlight border.
Result doCapture(std::shared_ptr<MorphWindow> window, int wid, long long logicX, long long logicY,
                 long long logicW, long long logicH, const SemNode* elem, bool highlight)
{
#ifdef MORPH_GFX_SOKOL
    if (morph::gfx::backendIsNative())
    {
        Result r;
        r.code = "UnsupportedBackend";
        r.message = "screenshot capture is not available on native sokol backends yet "
                    "(no image readback API; use opengl/glcore)";
        return r;
    }
#endif
    if (!window || !window->handle())
    {
        Result r;
        r.code = "StaleElement";
        r.message = "window is gone — re-run find or get_tree";
        return r;
    }
    int fbW = 0, fbH = 0;
    glfwGetFramebufferSize(window->handle(), &fbW, &fbH);
    if (fbW <= 0 || fbH <= 0)
    {
        Result r;
        r.code = "CaptureFailed";
        r.message = "window has no framebuffer";
        return r;
    }
    double scaleX = window->width() > 0 ? (double)fbW / (double)window->width() : 1.0;
    double scaleY = window->height() > 0 ? (double)fbH / (double)window->height() : 1.0;
    int fx = (int)std::lround((double)logicX * scaleX);
    int fy = (int)std::lround((double)logicY * scaleY);
    int fw = std::max(1, (int)std::lround((double)logicW * scaleX));
    int fh = std::max(1, (int)std::lround((double)logicH * scaleY));

    auto cap = std::make_shared<CaptureResult>();
    {
        InputGuard guard;
        window->requestCapture(fx, fy, fw, fh, cap);
        if (window->presenterActive())
        {
            // Commit plans the frame; renderFrame posts the present job
            // to the presenter thread, which presents it and services
            // the capture pre-swap. The dirty mark forces a NEW frame
            // id — the presenter skips presenting an unchanged frame
            // (presentIt gate), which would starve the capture.
            window->requestRepaint();
            if (window->root())
                window->root()->markDirty(SubtreeDirty);
            if (window->hasPendingRender())
                window->commitFrame();
            window->renderFrame();
        }
        else
        {
            glfwMakeContextCurrent(window->handle());
            if (window->hasPendingRender())
                window->commitFrame();
            window->renderFrame();
        }
        std::unique_lock<std::mutex> lock(cap->m);
        if (!cap->cv.wait_for(lock, std::chrono::seconds(5), [&cap] { return cap->done; }))
        {
            Result r;
            r.code = "Timeout";
            r.message = "capture did not complete (no frame presented within 5s)";
            return r;
        }
    }
    if (!cap->ok)
    {
        Result r;
        r.code = "CaptureFailed";
        r.message = "capture region is empty (outside the framebuffer?)";
        return r;
    }
    if (highlight)
    {
        int bx, by, bw, bh;
        if (elem)
        {
            bx = (int)std::lround((double)elem->x * scaleX) - cap->x;
            by = (int)std::lround((double)elem->y * scaleY) - cap->y;
            bw = (int)std::lround((double)elem->w * scaleX);
            bh = (int)std::lround((double)elem->h * scaleY);
        }
        else
        {
            bx = 1;
            by = 1;
            bw = cap->w - 2;
            bh = cap->h - 2;
        }
        drawHighlightBorder(cap->rgba, cap->w, cap->h, bx, by, bw, bh);
    }
    std::string png = pngEncode(cap->rgba.data(), cap->w, cap->h);
    if (png.size() > 16u * 1024 * 1024)
    {
        Result r;
        r.code = "CaptureFailed";
        r.message = "capture too large";
        return r;
    }
    std::string out = "{\"png_base64\":\"" + base64Encode(png) +
                      "\",\"width\":" + std::to_string(cap->w) +
                      ",\"height\":" + std::to_string(cap->h) +
                      ",\"rect\":{\"x\":" + std::to_string(cap->x) +
                      ",\"y\":" + std::to_string(cap->y) + ",\"w\":" + std::to_string(cap->w) +
                      ",\"h\":" + std::to_string(cap->h) + "},\"window\":" +
                      std::to_string(wid) + ",\"format\":\"png\"}";
    Result r;
    r.ok = true;
    r.resultJson = std::move(out);
    return r;
}

// Post-action delta (P6 polish): after settle, report the new focus
// handle, window count, and diagnose issue/error counts so agents can
// skip a follow-up status/describe call on most steps.
std::string withDelta(std::string resultJson)
{
    if (!resultJson.empty() && resultJson.back() == '}')
        resultJson.pop_back();
    Snapshot after = buildSnapshot(-1);
    std::string focus = "null";
    if (MorphNode::s_focusedNode)
    {
        auto it = after.byNode.find(MorphNode::s_focusedNode);
        if (it != after.byNode.end())
            focus = handleJson(after.nodes[it->second]);
    }
    bool truncated = false;
    std::vector<Issue> issues = collectIssues(after, truncated);
    long long errors = 0;
    for (const Issue& i : issues)
        if (i.severity == "error")
            errors++;
    resultJson += ",\"focus\":" + focus +
                  ",\"windows\":" + std::to_string(after.windows.size()) +
                  ",\"issues\":" + std::to_string(issues.size()) +
                  ",\"errors\":" + std::to_string(errors) + "}";
    return resultJson;
}

struct KeyMapped
{
    int code = 0;
    bool isChar = false;
    unsigned int ch = 0;
};

bool mapKeyToken(const std::string& tokenRaw, int modsMask, KeyMapped& out)
{
    std::string orig = trim(tokenRaw);
    std::string t = lowerOf(orig);
    struct Named
    {
        const char* name;
        int code;
    };
    static const Named kNamed[] = {
        {"enter", GLFW_KEY_ENTER},     {"return", GLFW_KEY_ENTER}, {"escape", GLFW_KEY_ESCAPE},
        {"esc", GLFW_KEY_ESCAPE},       {"tab", GLFW_KEY_TAB},       {"backspace", GLFW_KEY_BACKSPACE},
        {"delete", GLFW_KEY_DELETE},   {"del", GLFW_KEY_DELETE},   {"right", GLFW_KEY_RIGHT},
        {"arrowright", GLFW_KEY_RIGHT}, {"left", GLFW_KEY_LEFT},     {"arrowleft", GLFW_KEY_LEFT},
        {"up", GLFW_KEY_UP},            {"arrowup", GLFW_KEY_UP},     {"down", GLFW_KEY_DOWN},
        {"arrowdown", GLFW_KEY_DOWN},  {"pageup", GLFW_KEY_PAGE_UP}, {"pagedown", GLFW_KEY_PAGE_DOWN},
        {"home", GLFW_KEY_HOME},        {"end", GLFW_KEY_END},       {"insert", GLFW_KEY_INSERT},
        {"capslock", GLFW_KEY_CAPS_LOCK}, {"space", GLFW_KEY_SPACE},
    };
    for (const Named& n : kNamed)
        if (t == n.name)
        {
            out.code = n.code;
            return true;
        }
    if (t.size() >= 2 && t[0] == 'f')
    {
        bool digits = true;
        for (size_t i = 1; i < t.size(); i++)
            digits = digits && t[i] >= '0' && t[i] <= '9';
        if (digits)
        {
            long long n = std::strtoll(t.c_str() + 1, nullptr, 10);
            if (n >= 1 && n <= 12)
            {
                out.code = GLFW_KEY_F1 + (int)n - 1;
                return true;
            }
        }
    }
    if (orig.size() != 1)
        return false;
    unsigned char oc = (unsigned char)orig[0];
    bool shift = (modsMask & 1) != 0;
    if ((oc >= 'a' && oc <= 'z') || (oc >= 'A' && oc <= 'Z'))
    {
        out.code = GLFW_KEY_A + (std::toupper(oc) - 'A');
        out.isChar = true;
        out.ch = (std::isupper(oc) || shift) ? (unsigned int)std::toupper(oc)
                                             : (unsigned int)std::tolower(oc);
        return true;
    }
    if (oc >= '0' && oc <= '9')
    {
        out.code = GLFW_KEY_0 + (oc - '0');
        out.isChar = true;
        if (shift)
        {
            static const char* kShifted = "!@#$%^&*()"; // for 1..9,0
            out.ch = (unsigned int)kShifted[oc == '0' ? 9 : oc - '1'];
        }
        else
        {
            out.ch = oc;
        }
        return true;
    }
    auto namedCode = [&](std::initializer_list<std::pair<char, int>> table) {
        for (auto& [c, code] : table)
            if (oc == (unsigned char)c)
            {
                out.code = code;
                out.isChar = true;
                out.ch = oc;
                return true;
            }
        return false;
    };
    return namedCode({
        {'-', GLFW_KEY_MINUS},       {'=', GLFW_KEY_EQUAL},        {',', GLFW_KEY_COMMA},
        {'.', GLFW_KEY_PERIOD},      {'/', GLFW_KEY_SLASH},        {'\\', GLFW_KEY_BACKSLASH},
        {';', GLFW_KEY_SEMICOLON},   {'\'', GLFW_KEY_APOSTROPHE},  {'[', GLFW_KEY_LEFT_BRACKET},
        {']', GLFW_KEY_RIGHT_BRACKET}, {'`', GLFW_KEY_GRAVE_ACCENT},
        {'!', GLFW_KEY_1}, {'@', GLFW_KEY_2}, {'#', GLFW_KEY_3}, {'$', GLFW_KEY_4},
        {'%', GLFW_KEY_5}, {'^', GLFW_KEY_6}, {'&', GLFW_KEY_7}, {'*', GLFW_KEY_8},
        {'(', GLFW_KEY_9}, {')', GLFW_KEY_0}, {'_', GLFW_KEY_MINUS}, {'+', GLFW_KEY_EQUAL},
        {'{', GLFW_KEY_LEFT_BRACKET}, {'}', GLFW_KEY_RIGHT_BRACKET}, {'|', GLFW_KEY_BACKSLASH},
        {':', GLFW_KEY_SEMICOLON}, {'"', GLFW_KEY_APOSTROPHE}, {'<', GLFW_KEY_COMMA},
        {'>', GLFW_KEY_PERIOD}, {'?', GLFW_KEY_SLASH}, {'~', GLFW_KEY_GRAVE_ACCENT},
    });
}

Result executeInput(const std::string& op, const Params& p)
{
    if (op == "wait_idle")
    {
        long long budget = p.hasTimeout ? p.timeoutMs : 5000;
        if (budget < 0)
            budget = 0;
        if (budget > 30000)
            budget = 30000;
        InputGuard guard;
        bool idle = settleIdle(budget);
        return okResult("{\"idle\":" + std::string(idle ? "true" : "false") +
                        ",\"pending\":" + pendingJson(pendingNow()) + "}");
    }

    if (op == "wait_for")
    {
        long long budget = p.hasTimeout ? p.timeoutMs : 5000;
        if (budget < 0)
            budget = 0;
        if (budget > 30000)
            budget = 30000;
        InputGuard guard;
        auto start = std::chrono::steady_clock::now();
        auto deadline = start + std::chrono::milliseconds(budget);
        for (int iter = 0; iter < 100000; iter++)
        {
            Snapshot snap2 = buildSnapshot(-1);
            size_t count = 0;
            const SemNode* first = nullptr;
            for (const SemNode& sn : snap2.nodes)
            {
                if (nodeMatches(sn, p))
                {
                    if (!first)
                        first = &sn;
                    count++;
                }
            }
            long long waited = (long long)std::chrono::duration_cast<std::chrono::milliseconds>(
                                   std::chrono::steady_clock::now() - start)
                                   .count();
            bool satisfied = p.gone ? count == 0 : count > 0;
            if (satisfied)
            {
                return okResult(std::string("{\"matched\":") +
                                (first ? handleJson(*first) : std::string("null")) +
                                ",\"count\":" + std::to_string(count) +
                                ",\"waited_ms\":" + std::to_string(waited) + "}");
            }
            if (std::chrono::steady_clock::now() >= deadline)
            {
                Result r;
                r.code = "Timeout";
                r.message = "condition not met within " + std::to_string(budget) + "ms";
                return r;
            }
            settleIdle(10);
            std::this_thread::sleep_for(std::chrono::milliseconds(5));
        }
        Result r;
        r.code = "Timeout";
        r.message = "condition not met within " + std::to_string(budget) + "ms";
        return r;
    }

    Snapshot snap = buildSnapshot(-1);

    if (op == "hover")
    {
        if (!p.hasHandle)
            return badRequest("hover requires params.handle {index,generation}");
        ResolvedTarget t;
        Result rr = resolveInputTarget(snap, p.handleIndex, p.handleGen, p, t);
        if (!rr.ok)
            return rr;
        InputGuard guard;
        t.window->injectMouseMove(t.cx, t.cy);
        return okResult("{\"hovered\":" + handleJson(t.info) + "}");
    }

    if (op == "click")
    {
        if (!p.hasHandle)
            return badRequest("click requires params.handle {index,generation}");
        ResolvedTarget t;
        Result rr = resolveInputTarget(snap, p.handleIndex, p.handleGen, p, t);
        if (!rr.ok)
            return rr;
        int btn = GLFW_MOUSE_BUTTON_LEFT;
        std::string btnName = "left";
        if (p.hasButton)
        {
            std::string b = lowerOf(p.button);
            if (b == "right")
            {
                btn = GLFW_MOUSE_BUTTON_RIGHT;
                btnName = "right";
            }
            else if (b == "middle")
            {
                btn = GLFW_MOUSE_BUTTON_MIDDLE;
                btnName = "middle";
            }
            else if (b != "left")
            {
                return badRequest("params.button must be left, right, or middle");
            }
        }
        InputGuard guard;
        MorphWindow& win = *t.window;
        win.injectMouseMove(t.cx, t.cy);
        win.injectMouseButton(btn, GLFW_PRESS, p.modsMask, t.cx, t.cy);
        win.injectMouseButton(btn, GLFW_RELEASE, p.modsMask, t.cx, t.cy);
        if (p.dblclick && btn == GLFW_MOUSE_BUTTON_LEFT)
        {
            win.injectMouseButton(btn, GLFW_PRESS, p.modsMask, t.cx, t.cy);
            win.injectMouseButton(btn, GLFW_RELEASE, p.modsMask, t.cx, t.cy);
        }
        bool idle = settleIdle(250);
        return okResult(withDelta("{\"clicked\":" + handleJson(t.info) + ",\"button\":\"" +
                                  btnName + "\",\"status\":\"" + (idle ? "idle" : "pending") +
                                  "\"}"));
    }

    if (op == "type")
    {
        if (!p.hasHandle)
            return badRequest("type requires params.handle {index,generation}");
        if (!p.hasTypeText)
            return badRequest("type requires params.text");
        ResolvedTarget t;
        Result rr = resolveInputTarget(snap, p.handleIndex, p.handleGen, p, t);
        if (!rr.ok)
            return rr;
        if (t.info.role != "textbox")
        {
            Result r;
            r.code = "NotEditable";
            r.message = "element is not a text input (role " + t.info.role + ")";
            return r;
        }
        std::vector<unsigned int> chars = decodeUtf8(p.typeText);
        if (chars.size() > 10000)
            return badRequest("params.text is too long (max 10000 characters)");
        InputGuard guard;
        MorphWindow& win = *t.window;
        // Focus through the real press path (clicks focus inputs), then
        // keys/chars through KeyCb/CharCb exactly like a human typing.
        win.injectMouseMove(t.cx, t.cy);
        win.injectMouseButton(GLFW_MOUSE_BUTTON_LEFT, GLFW_PRESS, p.modsMask, t.cx, t.cy);
        win.injectMouseButton(GLFW_MOUSE_BUTTON_LEFT, GLFW_RELEASE, p.modsMask, t.cx, t.cy);
        if (p.clearText)
        {
            keyPressRelease(win, GLFW_KEY_A, GLFW_MOD_CONTROL, t.cx, t.cy);
            keyPressRelease(win, GLFW_KEY_BACKSPACE, 0, t.cx, t.cy);
        }
        size_t typed = 0;
        for (unsigned int cp : chars)
        {
            if (cp == '\r')
                continue;
            if (cp == '\n')
                keyPressRelease(win, GLFW_KEY_ENTER, 0, t.cx, t.cy);
            else if (cp == '\t')
                keyPressRelease(win, GLFW_KEY_TAB, 0, t.cx, t.cy);
            else
                win.injectChar(cp);
            typed++;
        }
        if (p.submit)
            keyPressRelease(win, GLFW_KEY_ENTER, 0, t.cx, t.cy);
        bool idle = settleIdle(250);
        return okResult(withDelta("{\"typed\":" + std::to_string(typed) +
                                  ",\"cleared\":" + std::string(p.clearText ? "true" : "false") +
                                  ",\"status\":\"" + (idle ? "idle" : "pending") + "\"}"));
    }

    if (op == "scroll")
    {
        if (!p.hasHandle)
            return badRequest("scroll requires params.handle {index,generation}");
        if (!p.hasDx && !p.hasDy)
            return badRequest("scroll requires params.dy and/or params.dx");
        ResolvedTarget t;
        Result rr = resolveInputTarget(snap, p.handleIndex, p.handleGen, p, t);
        if (!rr.ok)
            return rr;
        double dx = p.hasDx ? p.dx : 0;
        double dy = p.hasDy ? p.dy : 0;
        InputGuard guard;
        t.window->injectMouseMove(t.cx, t.cy);
        t.window->injectScroll(t.cx, t.cy, (float)dx, (float)dy, p.modsMask);
        bool idle = settleIdle(250);
        return okResult(withDelta("{\"scrolled\":{\"dx\":" + numJson(dx) + ",\"dy\":" + numJson(dy) +
                                  "},\"status\":\"" + (idle ? "idle" : "pending") + "\"}"));
    }

    if (op == "drag")
    {
        // Two addressing modes: from+to handles (drop targets), or
        // handle+dx/dy offsets (sliders, splitters, canvases).
        bool offsetMode = false;
        long long steps = p.hasSteps ? p.steps : 8;
        if (steps <= 0)
            return badRequest("params.steps must be positive");
        if (steps > 200)
            steps = 200;
        ResolvedTarget from;
        Result rr;
        float toCx = 0, toCy = 0;
        std::string toPart;
        if (p.hasFrom && p.hasTo)
        {
            ResolvedTarget to;
            rr = resolveInputTarget(snap, p.fromIndex, p.fromGen, p, from);
            if (!rr.ok)
                return rr;
            rr = resolveInputTarget(snap, p.toIndex, p.toGen, p, to);
            if (!rr.ok)
                return rr;
            if (from.info.wid != to.info.wid)
                return badRequest("drag endpoints must be in the same window");
            toCx = to.cx;
            toCy = to.cy;
            toPart = ",\"to\":" + handleJson(to.info);
        }
        else if (p.hasHandle && (p.hasDx || p.hasDy))
        {
            offsetMode = true;
            rr = resolveInputTarget(snap, p.handleIndex, p.handleGen, p, from);
            if (!rr.ok)
                return rr;
            double dxv = p.hasDx ? p.dx : 0, dyv = p.hasDy ? p.dy : 0;
            toCx = from.cx + (float)dxv;
            toCy = from.cy + (float)dyv;
            toPart = ",\"dx\":" + numJson(dxv) + ",\"dy\":" + numJson(dyv);
        }
        else
        {
            return badRequest("drag requires params.from+params.to handles, or "
                              "params.handle with params.dx/dy");
        }
        (void)offsetMode;
        InputGuard guard;
        MorphWindow& win = *from.window;
        win.injectMouseMove(from.cx, from.cy);
        win.injectMouseButton(GLFW_MOUSE_BUTTON_LEFT, GLFW_PRESS, p.modsMask, from.cx, from.cy);
        for (long long i = 1; i <= steps; i++)
        {
            float f = (float)i / (float)steps;
            win.injectMouseMove(from.cx + (toCx - from.cx) * f, from.cy + (toCy - from.cy) * f);
        }
        win.injectMouseButton(GLFW_MOUSE_BUTTON_LEFT, GLFW_RELEASE, p.modsMask, toCx, toCy);
        bool idle = settleIdle(250);
        return okResult(withDelta("{\"from\":" + handleJson(from.info) + toPart +
                                  ",\"steps\":" + std::to_string(steps) +
                                  ",\"status\":\"" + (idle ? "idle" : "pending") + "\"}"));
    }

    if (op == "key")
    {
        if (!p.hasKey)
            return badRequest("key requires params.key");
        // Split "Ctrl+Shift+S" into modifiers + final key token.
        std::vector<std::string> parts;
        {
            size_t pos = 0;
            while (pos <= p.keySpec.size())
            {
                size_t plus = p.keySpec.find('+', pos);
                parts.push_back(trim(p.keySpec.substr(
                    pos, plus == std::string::npos ? std::string::npos : plus - pos)));
                if (plus == std::string::npos)
                    break;
                pos = plus + 1;
            }
        }
        if (parts.empty() || parts.back().empty())
            return badRequest("key requires a key name, e.g. \"Enter\" or \"Ctrl+S\"");
        int mods = p.modsMask;
        for (size_t i = 0; i + 1 < parts.size(); i++)
        {
            std::string m = lowerOf(parts[i]);
            if (m == "shift")
                mods |= 1;
            else if (m == "ctrl" || m == "control")
                mods |= 2;
            else if (m == "alt")
                mods |= 4;
            else if (m == "meta" || m == "super" || m == "cmd")
                mods |= 8;
            else
                return badRequest("unknown modifier \"" + parts[i] + "\" in key spec");
        }
        KeyMapped km;
        if (!mapKeyToken(parts.back(), mods, km))
            return badRequest("unknown key \"" + parts.back() + "\"");
        std::shared_ptr<MorphWindow> win;
        float cx = 0, cy = 0;
        if (MorphNode::s_focusedNode)
        {
            auto it = snap.byNode.find(MorphNode::s_focusedNode);
            if (it != snap.byNode.end())
            {
                const SemNode& fi = snap.nodes[it->second];
                win = WindowManager::get().get(fi.wid);
                cx = (float)(fi.x + fi.w / 2.0);
                cy = (float)(fi.y + fi.h / 2.0);
            }
        }
        if (!win)
        {
            int wid = p.hasWindow ? (int)p.window
                                  : (snap.windows.empty() ? -1 : snap.windows[0].wid);
            if (wid < 0)
                return badRequest("no window available");
            win = WindowManager::get().get(wid);
            if (!win)
            {
                Result r;
                r.code = "NotFound";
                r.message = "no such window " + std::to_string(wid);
                return r;
            }
            cx = win->width() / 2.0f;
            cy = win->height() / 2.0f;
        }
        InputGuard guard;
        win->injectMouseMove(cx, cy);
        win->injectKey(km.code, 0, GLFW_PRESS, mods, cx, cy);
        if (km.isChar && !(mods & (2 | 4 | 8)))
            win->injectChar(km.ch);
        win->injectKey(km.code, 0, GLFW_RELEASE, mods, cx, cy);
        bool idle = settleIdle(250);
        return okResult(withDelta("{\"key\":\"" + jsonscan::escape(p.keySpec) +
                                  "\",\"status\":\"" + (idle ? "idle" : "pending") + "\"}"));
    }

    if (op == "resize")
    {
        if (!p.hasW || !p.hasH)
            return badRequest("resize requires params.w and params.h");
        if (p.w <= 0 || p.h <= 0 || p.w > 16384 || p.h > 16384)
            return badRequest("params.w/h out of range (1..16384)");
        int wid = -1;
        std::shared_ptr<MorphWindow> win;
        if (p.hasWindow)
        {
            wid = (int)p.window;
            win = WindowManager::get().get(wid);
        }
        else if (!snap.windows.empty())
        {
            wid = snap.windows[0].wid;
            win = WindowManager::get().get(wid);
        }
        if (!win)
        {
            Result r;
            r.code = "NotFound";
            r.message =
                wid >= 0 ? "no such window " + std::to_string(wid) : "no window available";
            return r;
        }
        InputGuard guard;
        glfwSetWindowSize(win->handle(), (int)p.w, (int)p.h);
        // Resizes land async (configure event on a later loop turn);
        // poll events briefly until the reported size settles so the
        // result reflects reality instead of the pre-resize size.
        int aw = 0, ah = 0;
        {
            auto until = std::chrono::steady_clock::now() + std::chrono::milliseconds(500);
            do
            {
                glfwPollEvents();
                glfwGetWindowSize(win->handle(), &aw, &ah);
                if (aw == (int)p.w && ah == (int)p.h)
                    break;
                std::this_thread::sleep_for(std::chrono::milliseconds(5));
            } while (std::chrono::steady_clock::now() < until);
        }
        settleIdle(250);
        return okResult("{\"window\":" + std::to_string(wid) + ",\"width\":" +
                        std::to_string(aw) + ",\"height\":" + std::to_string(ah) +
                        ",\"requested\":{\"w\":" + std::to_string(p.w) +
                        ",\"h\":" + std::to_string(p.h) + "}}");
    }

    if (op == "screenshot_element" || op == "highlight_bounds")
    {
        if (!p.hasHandle)
            return badRequest(op + " requires params.handle {index,generation}");
        SemNode info;
        MorphNode* node = nullptr;
        Result rr = resolveHandleInSnap(snap, p.handleIndex, p.handleGen, info, node);
        if (!rr.ok)
            return rr;
        if (op == "highlight_bounds" && !p.capture)
        {
            return okResult("{\"handle\":" + handleJson(info) +
                            ",\"window\":" + std::to_string(info.wid) + ",\"rect\":{\"x\":" +
                            std::to_string(info.x) + ",\"y\":" + std::to_string(info.y) +
                            ",\"w\":" + std::to_string(info.w) + ",\"h\":" + std::to_string(info.h) +
                            "}}");
        }
        if (info.w <= 0 || info.h <= 0)
        {
            Result r;
            r.code = "NotVisible";
            r.message = "element has zero size and cannot be captured";
            return r;
        }
        if (p.hasWindow && info.wid != p.window)
            return badRequest("handle does not belong to the requested window");
        auto win = WindowManager::get().get(info.wid);
        if (!win)
            return staleElement("window for element is gone — re-run find or get_tree");
        long long pad = p.hasPadding ? p.padding : 0;
        long long lx = std::max(0LL, info.x - pad), ly = std::max(0LL, info.y - pad);
        long long lw = info.w + 2 * pad, lh = info.h + 2 * pad;
        if (lw < 1 || lh < 1)
            return badRequest("params.padding shrinks the capture to nothing");
        bool hl = (op == "highlight_bounds") ? true : p.highlight;
        return doCapture(win, info.wid, lx, ly, lw, lh, &info, hl);
    }

    if (op == "screenshot_region")
    {
        // x/y default to 0 and w/h to the full window size, so an empty
        // params object is a full-window capture (CLI `screenshot`
        // without a handle).
        std::shared_ptr<MorphWindow> win;
        int wid = -1;
        if (p.hasWindow)
        {
            wid = (int)p.window;
            win = WindowManager::get().get(wid);
        }
        else if (!snap.windows.empty())
        {
            wid = snap.windows[0].wid;
            win = WindowManager::get().get(wid);
        }
        if (!win)
        {
            Result r;
            r.code = "NotFound";
            r.message =
                wid >= 0 ? "no such window " + std::to_string(wid) : "no window available";
            return r;
        }
        long long rx = p.hasX ? p.x : 0, ry = p.hasY ? p.y : 0;
        long long rw = p.hasW ? p.w : win->width(), rh = p.hasH ? p.h : win->height();
        if (rw <= 0 || rh <= 0)
            return badRequest("params.w and params.h must be positive");
        long long pad = p.hasPadding ? p.padding : 0;
        long long lx = std::max(0LL, rx - pad), ly = std::max(0LL, ry - pad);
        long long lw = rw + 2 * pad, lh = rh + 2 * pad;
        if (lw < 1 || lh < 1)
            return badRequest("params.padding shrinks the capture to nothing");
        return doCapture(win, wid, lx, ly, lw, lh, nullptr, p.highlight);
    }

    // Unreachable: executeSingle branches only the ops above.
    Result r;
    r.code = "UnknownOp";
    r.message = "unknown op \"" + op + "\"";
    return r;
}

Result executeBatch(const std::string& paramsRaw)
{
    jsonscan::RawValue opsVal;
    if (!jsonscan::getField(paramsRaw, "ops", opsVal) || opsVal.isString)
        return badRequest("batch requires params.ops array");
    const std::string& arr = opsVal.raw;
    size_t i = 0;
    jsonscan::skipWs(arr, i);
    if (i >= arr.size() || arr[i] != '[')
        return badRequest("batch requires params.ops array");
    i++;
    std::vector<std::string> elems;
    while (true)
    {
        jsonscan::skipWs(arr, i);
        if (i >= arr.size())
            return badRequest("malformed params.ops array");
        if (arr[i] == ']')
            break;
        if (arr[i] == ',')
        {
            i++;
            continue;
        }
        if (arr[i] != '{')
            return badRequest("params.ops entries must be objects");
        size_t start = i;
        if (!jsonscan::skipBalanced(arr, i))
            return badRequest("malformed params.ops array");
        elems.push_back(arr.substr(start, i - start));
        if (elems.size() > 100)
            return badRequest("batch is limited to 100 ops");
    }
    if (elems.empty())
        return badRequest("params.ops array is empty");

    std::string results = "[";
    size_t completed = 0;
    std::string failJson = "null";
    bool first = true;
    for (size_t k = 0; k < elems.size(); k++)
    {
        std::string innerOp, innerParams;
        bool haveOp = false, haveParams = false;
        jsonscan::scanTopObject(elems[k], [&](const std::string& key, const jsonscan::RawValue& v) {
            if (key == "op")
            {
                innerOp = v.isString ? v.str : v.raw;
                haveOp = true;
            }
            else if (key == "params")
            {
                innerParams = v.isString ? v.str : v.raw;
                haveParams = true;
            }
        });
        Result r;
        if (!haveOp || innerOp.empty())
            r = badRequest("batch op missing op");
        else if (innerOp == "batch")
            r = badRequest("nested batch is not allowed");
        else
            r = executeSingle(innerOp, haveParams ? innerParams : std::string());
        if (!first)
            results += ",";
        first = false;
        if (r.ok)
        {
            results += "{\"ok\":true,\"result\":" + r.resultJson + "}";
            completed++;
        }
        else
        {
            results += "{\"ok\":false,\"error\":{\"code\":\"" + jsonscan::escape(r.code) +
                       "\",\"message\":\"" + jsonscan::escape(r.message) + "\"}}";
            failJson = "{\"index\":" + std::to_string(k) + ",\"code\":\"" +
                       jsonscan::escape(r.code) + "\",\"message\":\"" +
                       jsonscan::escape(r.message) + "\"}";
            break;
        }
    }
    results += "]";
    return okResult("{\"completed\":" + std::to_string(completed) +
                    ",\"total\":" + std::to_string(elems.size()) +
                    ",\"results\":" + results + ",\"error\":" + failJson + "}");
}

Result execute(const std::string& op, const std::string& paramsRaw)
{
    if (op == "batch")
        return executeBatch(paramsRaw);
    return executeSingle(op, paramsRaw);
}

} // namespace semantic
} // namespace agent
} // namespace morph

#endif // MORPH_FEATURE_AGENT
