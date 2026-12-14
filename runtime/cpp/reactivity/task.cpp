#include "task.h"
#ifdef MORPH_FEATURE_MICROTASKS
#include "microtask.h"
#endif
#include "../core/wake.h"
#include <algorithm>
#include <vector>

// Entire file compiles to nothing without the feature define — apps
// without timers/async/fetch ship zero scheduler code. The template
// omits the pump call and the build skips this TU.
#ifdef MORPH_FEATURE_TASKS

namespace morph {

// ── Internal state ──────────────────────────────────────────────

namespace {

// Coroutines pending resumption (pushed by next_frame::await_suspend)
static std::vector<std::coroutine_handle<>> s_pending;
static std::mutex s_mutex;

// Timer management
static std::vector<TimerEntry> s_timers;
static std::mutex s_timer_mutex;
static std::atomic<int> s_next_timer_id{1};

} // anonymous namespace

// ── next_frame awaiter ──

bool next_frame::await_suspend(std::coroutine_handle<> h) noexcept {
    {
        std::lock_guard<std::mutex> lock(s_mutex);
        s_pending.push_back(h);
    }
    wake_main();
    return true; // always suspend
}

bool has_pending_tasks() {
    std::lock_guard<std::mutex> lock(s_mutex);
    return !s_pending.empty();
}

double next_timer_delay() {
    std::lock_guard<std::mutex> lock(s_timer_mutex);
    const auto now = std::chrono::steady_clock::now();
    double best = -1.0;
    for (const auto& t : s_timers) {
        if (!t.active) continue;
        const double d = std::chrono::duration<double>(t.next_fire - now).count();
        if (d <= 0.0) return 0.0;
        if (best < 0.0 || d < best) best = d;
    }
    return best;
}

// ── process_tasks ──

void process_tasks() {
    // Drain pending coroutines once per frame.
    // Each coroutine runs exactly one iteration of its loop, then re-queues
    // itself via co_await next_frame(). It will be picked up next frame.
    std::vector<std::coroutine_handle<>> batch;
    {
        std::lock_guard<std::mutex> lock(s_mutex);
        batch.swap(s_pending);
    }
    for (auto h : batch) {
        if (!h.done()) {
            h.resume();
        }
        if (h.done()) {
            h.destroy();
        }
#ifdef MORPH_FEATURE_MICROTASKS
        // A resumed coroutine is a task boundary: drain after it.
        run_microtasks();
#endif
    }

    // Fire due timers by id. Callbacks run after the timer lock is released
    // so a microtask (or timer callback) can schedule the next timer without
    // deadlocking on the non-recursive mutex. Looking each id up again keeps
    // JavaScript cancellation semantics: an earlier callback that clears a
    // later due timer prevents it from running.
    // JavaScript fires due timers in deadline order, then insertion order
    // (ids are monotonic). Collect before re-arming intervals so a burst
    // processed in one pump runs earliest-deadline-first; otherwise a
    // later-scheduled short timeout could be cancelled by an earlier
    // insertion that was due later.
    std::vector<std::pair<std::chrono::steady_clock::time_point, int>> due;
    auto now = std::chrono::steady_clock::now();
    {
        std::lock_guard<std::mutex> lock(s_timer_mutex);
        for (auto& t : s_timers) {
            if (!t.active) continue;
            if (now >= t.next_fire) {
                due.emplace_back(t.next_fire, t.id);
                if (t.interval_ms > 0) {
                    t.next_fire = now + std::chrono::milliseconds(t.interval_ms);
                }
            }
        }
    }
    std::sort(due.begin(), due.end(), [](const auto& a, const auto& b) {
        return a.first != b.first ? a.first < b.first : a.second < b.second;
    });
    for (const auto& [fire_at, id] : due) {
        (void)fire_at;
        std::function<void()> fn;
        {
            std::lock_guard<std::mutex> lock(s_timer_mutex);
            auto it = std::find_if(
                s_timers.begin(), s_timers.end(),
                [id](const TimerEntry& t) { return t.id == id; });
            if (it == s_timers.end() || !it->active) continue;
            fn = it->fn;
            if (it->interval_ms == 0) {
                // One-shots are inactive before the callback runs; a nested
                // clear is a no-op and the entry is collected below.
                it->active = false;
            }
        }
        if (!fn) continue;
        fn();
#ifdef MORPH_FEATURE_MICROTASKS
        // Timer callbacks are task boundaries.
        run_microtasks();
#endif
    }
    {
        std::lock_guard<std::mutex> lock(s_timer_mutex);
        // Garbage collect inactive timers.
        std::erase_if(s_timers, [](const TimerEntry& e) { return !e.active; });
    }
}

// ── Teardown (dev hot reload) ──

void reset_tasks() {
    std::vector<std::coroutine_handle<>> pending;
    {
        std::lock_guard<std::mutex> lock(s_mutex);
        pending.swap(s_pending);
    }
    for (auto h : pending) {
        if (h) {
            h.destroy();
        }
    }
    {
        std::lock_guard<std::mutex> lock(s_timer_mutex);
        s_timers.clear();
    }
}

// ── Timer API ──

int set_timeout(std::function<void()> fn, int ms) {
    int id = s_next_timer_id++;
    {
        std::lock_guard<std::mutex> lock(s_timer_mutex);
        s_timers.push_back(TimerEntry{
            .id = id,
            .fn = std::move(fn),
            .next_fire = std::chrono::steady_clock::now() + std::chrono::milliseconds(ms),
            .interval_ms = 0,
            .active = true,
        });
    }
    // Recompute the main loop's sleep deadline (timer may come from a worker).
    wake_main();
    return id;
}

int set_interval(std::function<void()> fn, int ms) {
    int id = s_next_timer_id++;
    // `interval_ms == 0` marks a one-shot entry, so a zero (or negative)
    // interval must clamp to the smallest real period. Browsers clamp too;
    // without this, `setInterval(fn, 0)` fired once and stopped.
    const int period = std::max(ms, 1);
    auto now = std::chrono::steady_clock::now();
    {
        std::lock_guard<std::mutex> lock(s_timer_mutex);
        s_timers.push_back(TimerEntry{
            .id = id,
            .fn = std::move(fn),
            .next_fire = now + std::chrono::milliseconds(period),
            .interval_ms = period,
            .active = true,
        });
    }
    wake_main();
    return id;
}

void clear_timer(int id) {
    std::lock_guard<std::mutex> lock(s_timer_mutex);
    for (auto& t : s_timers) {
        if (t.id == id) {
            t.active = false;
            return;
        }
    }
}

} // namespace morph
#endif // feature gate
