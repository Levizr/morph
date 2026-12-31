#pragma once
#include <mutex>
#include <cmath>
#include <vector>
#include <functional>
#include <string>
#include <cstddef>
#include <type_traits>
#include "../types/js_types.h"
#include "../core/wake.h"
namespace morph {

// ── Thread-local effect tracking for auto-subscription ──
struct EffectNode;
struct EffectContext {
    EffectNode* current = nullptr;
};
extern thread_local EffectContext g_effect_ctx;

// ── Effect node ──
struct EffectNode {
    std::function<void()> fn;
    std::function<void()> cleanup_fn;
    /// Explicit dependency readers (`morphEffect(fn, [dep])`). When set,
    /// only these reads subscribe the effect; reads inside the body do not.
    std::function<void()> deps_fn;
    /// False while the body runs under explicit deps. The deps reader runs
    /// with tracking enabled; everything else is untracked.
    bool track_reads = true;
    bool pending = false;
    bool dead = false;

    struct Dep {
        struct SignalBase* sig;
    };
    std::vector<Dep> deps;

    void run();
    void cleanup();
};

// ── SignalBase (type-erased subscriber management) ──
struct SignalBase {
    std::vector<EffectNode*> subscribers_;
    std::mutex m_mutex;

    // Body-flow mutable locals are seeded by their component's setup
    // effect. A write made while an effect runs prunes that effect's
    // subscription first, so seeding can never re-enqueue its own
    // effect (reads through helper functions included).
    bool body_local = false;

    // Returns true when newly subscribed; records the dep on the
    // effect so cleanup()/destroy_effect() can unsubscribe (without
    // this, branching effects stay subscribed forever and deleted
    // effects remain in subscribers_ as dangling pointers).
    bool subscribe(EffectNode* node) {
        for (auto* s : subscribers_)
            if (s == node) return false;
        subscribers_.push_back(node);
        node->deps.push_back(EffectNode::Dep{this});
        return true;
    }

    void unsubscribe(EffectNode* node) {
        for (size_t i = 0; i < subscribers_.size(); i++) {
            if (subscribers_[i] == node) {
                subscribers_[i] = subscribers_.back();
                subscribers_.pop_back();
                return;
            }
        }
    }

    void notify_all();
};

// ── Signal<T> ──
template<typename T>
struct Signal : SignalBase {
    T value_;

    explicit Signal(T v, bool body_local_ = false) : value_(v) {
        SignalBase::body_local = body_local_;
    }

    T get() {
        if (g_effect_ctx.current && g_effect_ctx.current->track_reads) {
            std::lock_guard<std::mutex> lock(m_mutex);
            subscribe(g_effect_ctx.current);
        }
        return value_;
    }

    void set(T v) {
        std::lock_guard<std::mutex> lock(m_mutex);
        // Writing the current value is not a dependency change. Effects
        // (and their cleanups) must not re-run just because a setter was
        // called with an equal value — matching `Object.is` in deps.
        if constexpr (requires { static_cast<bool>(value_ == v); }) {
            if (value_ == v) return;
        }
        value_ = v;
        EffectNode* cur = g_effect_ctx.current;
        if (body_local && cur != nullptr) {
            unsubscribe(cur);
        }
        notify_all();
    }

    /// Read without subscribing the running effect. Body-flow setup
    /// effects seed their own mutable locals; subscribing to a signal
    /// they write would re-enqueue the effect on every run.
    T peek() {
        std::lock_guard<std::mutex> lock(m_mutex);
        return value_;
    }

    /// JS `number` values narrow into typed signals the way the emitter
    /// narrows `int x = <JsNumber>` — `.as_int()` / `.as_double()`. A
    /// `(next: number) => void` handler (param type `JsNumber`) feeding a
    /// native-typed state setter otherwise has no implicit conversion.
    void set(const JsNumber& v)
        requires(std::is_arithmetic_v<T> && !std::is_same_v<T, JsNumber>)
    {
        if constexpr (std::is_integral_v<T>) {
            set(static_cast<T>(v.as_int()));
        } else {
            set(static_cast<T>(v.as_double()));
        }
    }

    // ── Functional updater: `setCount(c => c + 1)` ──
    // React-style updaters read the current value and return the next one.
    // `peek()` keeps the updater from subscribing the running effect to the
    // signal it is about to write.
    //
    // JsValue is callable (`value(fn)`) and implicitly converts to string,
    // so without this exclusion an event payload such as `setQ(e["value"])`
    // would pick this overload and recursively call itself with the same
    // JsValue — a stack overflow on the first keystroke. Keep it on the
    // value overload; typed signals already have `.as_string()`/`.as_int()`
    // lowering paths for dynamic values.
    template <typename F>
        requires(std::is_invocable_v<F&, T> &&
                 !std::is_same_v<std::decay_t<F>, JsValue>)
    void set(F&& updater) {
        set(updater(peek()));
    }

    T& operator*() { return value_; }
};

// ── create_effect ──
EffectNode* create_effect(std::function<void()> fn);

// ── create_effect with cleanup ──
// An effect callback may return its cleanup closure: the closure is stored
// on the node and runs before the next run and on destroy — the documented
// `morphEffect` contract (docs/dev/bugs#4). Overload resolution picks this
// form only when the callback returns a cleanup (exact match beats the
// discarded-return conversion), so every existing `void`-body call site
// keeps the overload above unchanged.
EffectNode* create_effect_cleanup(std::function<std::function<void()>()> fn);

template <typename F, std::enable_if_t<!std::is_void_v<std::invoke_result_t<F>> &&
                                      std::is_convertible_v<std::invoke_result_t<F>,
                                                            std::function<void()>>,
                                      int> = 0>
inline EffectNode* create_effect(F&& fn) {
    return create_effect_cleanup(
        std::function<std::function<void()>()>(std::forward<F>(fn)));
}

// ── create_effect with explicit dependencies ──
// The deps reader is evaluated once per run with subscription tracking on;
// the effect body then runs untracked, so only the listed dependencies can
// re-trigger it (the documented morphEffect contract). This also keeps a
// non-dep signal read in the body from extending the signature.
EffectNode* create_effect_deps(std::function<void()> deps, std::function<void()> fn);
EffectNode* create_effect_deps_cleanup(std::function<void()> deps,
                                       std::function<std::function<void()>()> fn);

template <typename F, std::enable_if_t<!std::is_void_v<std::invoke_result_t<F>> &&
                                      std::is_convertible_v<std::invoke_result_t<F>,
                                                            std::function<void()>>,
                                      int> = 0>
inline EffectNode* create_effect_deps(std::function<void()> deps, F&& fn) {
    return create_effect_deps_cleanup(
        std::move(deps), std::function<std::function<void()>()>(std::forward<F>(fn)));
}

// ── Run a dep-guarded effect body, keeping a returned cleanup ──
// Plain `void` bodies run as before; a returned cleanup closure is stored
// on the currently-running effect node (no-op without one).
template <typename F>
inline void run_guarded_effect(F&& f) {
    if constexpr (std::is_void_v<std::invoke_result_t<F>>) {
        f();
    } else if constexpr (std::is_convertible_v<std::invoke_result_t<F>,
                                               std::function<void()>>) {
        if (g_effect_ctx.current != nullptr) {
            g_effect_ctx.current->cleanup_fn = f();
        } else {
            f();
        }
    } else {
        f();
    }
}

// ── Destroy one effect (unmount path) ──
// Marks dead (skipped by the run path), unsubscribes, removes from the
// pool/pending queue, deletes. Unmount-only — never on a hot path.
void destroy_effect(EffectNode* node);

// Destroy an effect owned by a node being deleted. Safe when shutdown
// `destroy_all_effects()` already deleted the pool entry (membership is
// checked without dereferencing the pointer).
void destroy_associated_effect(EffectNode* node);

// ── Mount-scoped effect ownership ──
// While a MountScope is active (route mount), create_effect_scoped
// registers the node into the scope's list; otherwise it behaves exactly
// like create_effect. Hot-path cost when no scope is active: one
// predictable thread_local null check. Entry windows never pay more.
struct MountScopeState {
    std::vector<EffectNode*>* effects = nullptr;
};
extern thread_local MountScopeState g_mount_scope;

inline EffectNode* create_effect_scoped(std::function<void()> fn) {
    EffectNode* node = create_effect(std::move(fn));
    if (g_mount_scope.effects)
        g_mount_scope.effects->push_back(node);
    return node;
}

// Mount-scoped variant of the cleanup overload above: overload resolution
// picks this form only when the callback returns a cleanup closure.
template <typename F, std::enable_if_t<!std::is_void_v<std::invoke_result_t<F>> &&
                                      std::is_convertible_v<std::invoke_result_t<F>,
                                                            std::function<void()>>,
                                      int> = 0>
inline EffectNode* create_effect_scoped(F&& fn) {
    EffectNode* node = create_effect(std::forward<F>(fn));
    if (g_mount_scope.effects)
        g_mount_scope.effects->push_back(node);
    return node;
}

inline EffectNode* create_effect_deps_scoped(std::function<void()> deps,
                                             std::function<void()> fn) {
    EffectNode* node = create_effect_deps(std::move(deps), std::move(fn));
    if (g_mount_scope.effects)
        g_mount_scope.effects->push_back(node);
    return node;
}

template <typename F, std::enable_if_t<!std::is_void_v<std::invoke_result_t<F>> &&
                                      std::is_convertible_v<std::invoke_result_t<F>,
                                                            std::function<void()>>,
                                      int> = 0>
inline EffectNode* create_effect_deps_scoped(std::function<void()> deps, F&& fn) {
    EffectNode* node = create_effect_deps(std::move(deps), std::forward<F>(fn));
    if (g_mount_scope.effects)
        g_mount_scope.effects->push_back(node);
    return node;
}

class MountScope {
public:
    explicit MountScope(std::vector<EffectNode*>* effects)
        : m_prev(g_mount_scope.effects) {
        g_mount_scope.effects = effects;
    }
    ~MountScope() {
        g_mount_scope.effects = m_prev;
    }
    MountScope(const MountScope&) = delete;
    MountScope& operator=(const MountScope&) = delete;

private:
    std::vector<EffectNode*>* m_prev;
};

// ── Run all pending effects ──
void run_pending_effects();

// True when an effect is queued (a worker wrote a signal while the main
// loop was blocked). The generated loop uses this to schedule another turn.
bool has_pending_effects();

// ── Destroy all effects (cleanup at shutdown) ──
void destroy_all_effects();

// ── to_string helper for reactive text ──
inline std::string str(const std::string& s) { return s; }

// Format a double the way users expect in a UI: "8" (not "8.000000"),
// "2.5" (not "2.500000") and "Error" for non-finite results instead of
// leaking "nan"/"inf" into the interface.
inline std::string fmt_double(double v) {
    if (std::isnan(v) || std::isinf(v)) return "Error";
    std::string s = std::to_string(v);
    auto dot = s.find('.');
    if (dot != std::string::npos) {
        auto last = s.find_last_not_of('0');   // last non-trailing-zero char
        if (last == std::string::npos) {
            s = "0";
        } else if (last < dot) {
            s.erase(dot);                       // fractional part is all zeros
        } else {
            s.erase(last + 1);                  // drop trailing fractional zeros
        }
        if (!s.empty() && s.back() == '.') s.pop_back();
    }
    if (s == "-0") return "0";
    return s;
}
inline std::string str(int64_t v) { return std::to_string(v); }
inline std::string str(int v) { return std::to_string(v); }
inline std::string str(unsigned v) { return std::to_string(v); }
// On Windows (LLP64) int64_t IS long long — the overload above already
// covers it, and a second definition would not compile.
#ifndef _WIN32
inline std::string str(long long v) { return std::to_string(v); }
#endif
inline std::string str(unsigned long long v) { return std::to_string(v); }
inline std::string str(float v) { return fmt_double((double)v); }
inline std::string str(double v) { return fmt_double(v); }
inline std::string str(JsValue v) { return v.toString().to_std_string(); }
// Numeric coercion for generated reactive-style casts: accepts typed
// signals (double/int) and untyped JsValue expressions alike.
inline double to_number(double v) { return v; }
inline double to_number(float v) { return (double)v; }
inline double to_number(int v) { return (double)v; }
inline double to_number(int64_t v) { return (double)v; }
inline double to_number(unsigned v) { return (double)v; }
inline double to_number(unsigned long long v) { return (double)v; }
inline double to_number(bool v) { return v ? 1.0 : 0.0; }
inline double to_number(const JsValue& v) { return v.as_double(); }
inline double to_number(const JsNumber& v) { return v.as_double(); }
inline std::string str(JsString v) { return v.value; }
inline std::string str(JsNumber v) { return v.as_string(); }
inline std::string str(JsBoolean v) { return v.value ? "true" : "false"; }
inline std::string str(const char* s) { return std::string(s); }
inline std::string str(bool v) { return v ? "true" : "false"; }
template<typename T> std::string str(T v) { return std::to_string(v); }

} // namespace morph
