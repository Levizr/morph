#include "signal.h"
#ifdef MORPH_FEATURE_MICROTASKS
#include "microtask.h"
#endif
#include <mutex>
#include <vector>

// Entire file compiles to nothing without the feature define — static
// apps with no state/effects/events ship zero reactive machinery. The
// template omits the pump calls and the build skips this TU.
#ifdef MORPH_FEATURE_REACTIVITY

namespace morph {

thread_local EffectContext g_effect_ctx;
thread_local MountScopeState g_mount_scope;

// Global effect pool + pending queue
static std::vector<EffectNode*> s_pool;
static std::vector<EffectNode*> s_pending;
static std::mutex s_pending_mutex;

void SignalBase::notify_all() {
    bool queued = false;
    {
        // Caller (set()) already holds m_mutex — no deadlock
        std::lock_guard<std::mutex> lock(s_pending_mutex);
        for (auto* sub : subscribers_) {
            if (!sub->pending) {
                sub->pending = true;
                s_pending.push_back(sub);
            }
            queued = true;
        }
    }
    // A native worker can write a signal while the main loop is blocked in
    // glfwWaitEvents(). Break that block so the effect runs now instead of
    // on the next input event.
    if (queued) wake_main();
}

bool has_pending_effects() {
    std::lock_guard<std::mutex> lock(s_pending_mutex);
    return !s_pending.empty();
}

EffectNode* create_effect(std::function<void()> fn) {
    auto* node = new EffectNode();
    node->fn = std::move(fn);
    {
        std::lock_guard<std::mutex> lock(s_pending_mutex);
        s_pool.push_back(node);
    }
    node->run();
    return node;
}

EffectNode* create_effect_cleanup(std::function<std::function<void()>()> fn) {
    auto* node = new EffectNode();
    node->fn = [node, f = std::move(fn)]() {
        node->cleanup_fn = f();
    };
    {
        std::lock_guard<std::mutex> lock(s_pending_mutex);
        s_pool.push_back(node);
    }
    node->run();
    return node;
}

EffectNode* create_effect_deps(std::function<void()> deps, std::function<void()> fn) {
    auto* node = new EffectNode();
    node->deps_fn = std::move(deps);
    node->fn = std::move(fn);
    {
        std::lock_guard<std::mutex> lock(s_pending_mutex);
        s_pool.push_back(node);
    }
    node->run();
    return node;
}

EffectNode* create_effect_deps_cleanup(std::function<void()> deps,
                                       std::function<std::function<void()>()> fn) {
    auto* node = new EffectNode();
    node->deps_fn = std::move(deps);
    node->fn = [node, f = std::move(fn)]() {
        node->cleanup_fn = f();
    };
    {
        std::lock_guard<std::mutex> lock(s_pending_mutex);
        s_pool.push_back(node);
    }
    node->run();
    return node;
}

void EffectNode::cleanup() {
    for (auto& dep : deps) {
        std::lock_guard<std::mutex> lock(dep.sig->m_mutex);
        dep.sig->unsubscribe(this);
    }
    deps.clear();
}

void EffectNode::run() {
    if (cleanup_fn) {
        auto tmp = std::move(cleanup_fn);
        cleanup_fn = nullptr;
        tmp();
    }
    cleanup();
    if (deps_fn) {
        // Subscribe to exactly the listed dependencies, then run the body
        // with tracking off so extra reads cannot extend the signature.
        track_reads = true;
        g_effect_ctx.current = this;
        deps_fn();
        g_effect_ctx.current = nullptr;
        track_reads = false;
    }
    g_effect_ctx.current = this;
    fn();
    g_effect_ctx.current = nullptr;
    track_reads = true;
    pending = false;
}

void run_pending_effects() {
    // Swap under lock so effects can re-enqueue during run()
    std::vector<EffectNode*> batch;
    {
        std::lock_guard<std::mutex> lock(s_pending_mutex);
        batch.swap(s_pending);
    }
    if (batch.empty()) return;
    for (auto* node : batch) {
        if (!node->dead) {
            node->run();
        }
    }
    // Any effects that were enqueued during runs are in s_pending
    // Drain them too (recursive, but finite because pending flag is cleared in run())
    if (!s_pending.empty()) {
        run_pending_effects();
    }
#ifdef MORPH_FEATURE_MICROTASKS
    // Effects run as one task turn; microtasks queued by them drain here.
    run_microtasks();
#endif
}

void destroy_effect(EffectNode* node) {
    if (!node)
        return;
    // Mark dead first (the run path skips dead nodes), then release the
    // lock before cleanup: cleanup takes per-signal locks, and set()
    // already holds a signal lock when taking the pool lock — nesting
    // them the other way round would invert the lock order.
    {
        std::lock_guard<std::mutex> lock(s_pending_mutex);
        node->dead = true;
    }
    if (node->cleanup_fn) {
        auto fn = std::move(node->cleanup_fn);
        node->cleanup_fn = nullptr;
        fn();
    }
    node->cleanup();
    {
        std::lock_guard<std::mutex> lock(s_pending_mutex);
        for (size_t i = 0; i < s_pool.size(); i++) {
            if (s_pool[i] == node) {
                s_pool[i] = s_pool.back();
                s_pool.pop_back();
                break;
            }
        }
        for (size_t i = 0; i < s_pending.size(); i++) {
            if (s_pending[i] == node) {
                s_pending[i] = s_pending.back();
                s_pending.pop_back();
                break;
            }
        }
    }
    delete node;
}

void destroy_associated_effect(EffectNode* node) {
    if (!node)
        return;
    bool alive = false;
    {
        std::lock_guard<std::mutex> lock(s_pending_mutex);
        for (auto* p : s_pool) {
            if (p == node) {
                alive = true;
                break;
            }
        }
        if (!alive) {
            for (auto* p : s_pending) {
                if (p == node) {
                    alive = true;
                    break;
                }
            }
        }
    }
    if (!alive)
        return;
    destroy_effect(node);
}

void destroy_all_effects() {
    std::lock_guard<std::mutex> lock(s_pending_mutex);
    for (auto* node : s_pool) {
        if (node->cleanup_fn) node->cleanup_fn();
        node->cleanup();
        delete node;
    }
    s_pool.clear();
    s_pending.clear();
}

} // namespace morph}
#endif // MORPH_FEATURE_REACTIVITY

