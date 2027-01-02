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
size_t walkNode(MorphNode* n, int wid, Snapshot& snap)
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
        size_t ci = walkNode(child, wid, snap);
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

struct ResolvedTarget
{
    MorphNode* node = nullptr;
    std::shared_ptr<MorphWindow> window;
    SemNode info;
    float cx = 0, cy = 0;
};

Result resolveInputTarget(const Snapshot& snap, long long idx, long long gen, const Params& p,
                          ResolvedTarget& out)
{
    if (idx < 0 || idx >= (long long)g_slots.size())
        return staleElement("handle index out of range — re-run find or get_tree");
    const Slot& slot = g_slots[(size_t)idx];
    if (!slot.alive || !slot.node || slot.generation != (uint32_t)gen)
        return staleElement("element handle is stale — re-run find or get_tree");
    auto it = snap.byNode.find(slot.node);
    if (it == snap.byNode.end())
        return staleElement("element is no longer in the tree — re-run find or get_tree");
    out.info = snap.nodes[it->second];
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
    out.node = slot.node;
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

Result executeSingle(const std::string& op, const std::string& paramsRaw)
{
    Params p;
    Result parsed = parseParams(paramsRaw, p);
    if (!parsed.ok)
        return parsed;

    if (op == "click" || op == "hover" || op == "type" || op == "scroll" || op == "drag" ||
        op == "wait_idle")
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
            if (p.hasWindow && sn.wid != p.window)
                continue;
            if (p.hasRole && sn.role != p.role)
                continue;
            if (p.hasName && sn.nameLower.find(p.name) == std::string::npos &&
                sn.aggLower.find(p.name) == std::string::npos)
                continue;
            if (p.hasText && sn.aggLower.find(p.text) == std::string::npos)
                continue;
            if (p.hasState)
            {
                bool has = false;
                for (const std::string& s : sn.states)
                    if (s == p.state)
                        has = true;
                if (!has)
                    continue;
            }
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

    // Bridge only dispatches the three ops above.
    Result r;
    r.code = "UnknownOp";
    r.message = "unknown op \"" + op + "\"";
    return r;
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
        win.injectMouseButton(btn, GLFW_PRESS, 0, t.cx, t.cy);
        win.injectMouseButton(btn, GLFW_RELEASE, 0, t.cx, t.cy);
        if (p.dblclick && btn == GLFW_MOUSE_BUTTON_LEFT)
        {
            win.injectMouseButton(btn, GLFW_PRESS, 0, t.cx, t.cy);
            win.injectMouseButton(btn, GLFW_RELEASE, 0, t.cx, t.cy);
        }
        bool idle = settleIdle(250);
        return okResult("{\"clicked\":" + handleJson(t.info) + ",\"button\":\"" + btnName +
                        "\",\"status\":\"" + (idle ? "idle" : "pending") + "\"}");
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
        win.injectMouseButton(GLFW_MOUSE_BUTTON_LEFT, GLFW_PRESS, 0, t.cx, t.cy);
        win.injectMouseButton(GLFW_MOUSE_BUTTON_LEFT, GLFW_RELEASE, 0, t.cx, t.cy);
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
        bool idle = settleIdle(250);
        return okResult("{\"typed\":" + std::to_string(typed) +
                        ",\"cleared\":" + std::string(p.clearText ? "true" : "false") +
                        ",\"status\":\"" + (idle ? "idle" : "pending") + "\"}");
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
        t.window->injectScroll(t.cx, t.cy, (float)dx, (float)dy, 0);
        bool idle = settleIdle(250);
        return okResult("{\"scrolled\":{\"dx\":" + numJson(dx) + ",\"dy\":" + numJson(dy) +
                        "},\"status\":\"" + (idle ? "idle" : "pending") + "\"}");
    }

    if (op == "drag")
    {
        if (!p.hasFrom || !p.hasTo)
            return badRequest("drag requires params.from and params.to handles");
        long long steps = p.hasSteps ? p.steps : 8;
        if (steps <= 0)
            return badRequest("params.steps must be positive");
        if (steps > 200)
            steps = 200;
        ResolvedTarget from, to;
        Result rr = resolveInputTarget(snap, p.fromIndex, p.fromGen, p, from);
        if (!rr.ok)
            return rr;
        rr = resolveInputTarget(snap, p.toIndex, p.toGen, p, to);
        if (!rr.ok)
            return rr;
        if (from.info.wid != to.info.wid)
            return badRequest("drag endpoints must be in the same window");
        InputGuard guard;
        MorphWindow& win = *from.window;
        win.injectMouseMove(from.cx, from.cy);
        win.injectMouseButton(GLFW_MOUSE_BUTTON_LEFT, GLFW_PRESS, 0, from.cx, from.cy);
        for (long long i = 1; i <= steps; i++)
        {
            float f = (float)i / (float)steps;
            win.injectMouseMove(from.cx + (to.cx - from.cx) * f, from.cy + (to.cy - from.cy) * f);
        }
        win.injectMouseButton(GLFW_MOUSE_BUTTON_LEFT, GLFW_RELEASE, 0, to.cx, to.cy);
        bool idle = settleIdle(250);
        return okResult("{\"from\":" + handleJson(from.info) + ",\"to\":" + handleJson(to.info) +
                        ",\"steps\":" + std::to_string(steps) +
                        ",\"status\":\"" + (idle ? "idle" : "pending") + "\"}");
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
