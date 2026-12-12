#pragma once
// FIFO microtask queue. JavaScript drains microtasks when the current
// native callback returns; Morph calls run_microtasks() at every callback
// boundary: module init, input callbacks, timer callbacks, animation-frame
// callbacks, effects, and each main-loop turn.
#include <functional>
#include <mutex>
#include <utility>
#include <vector>

#include "../types/js_value.h"
#include "../core/wake.h"

namespace morph
{
namespace microtask_detail
{
inline std::vector<std::function<void()>>& queue()
{
    static std::vector<std::function<void()>> pending;
    return pending;
}

inline std::mutex& queue_mutex()
{
    static std::mutex mutex;
    return mutex;
}
} // namespace microtask_detail

// Queueing is safe from any thread; draining stays on the UI thread.
// Returns the JavaScript `undefined` result so `const r = queueMicrotask(f)`
// keeps its value semantics.
inline JsUndefined queue_microtask(std::function<void()> fn)
{
    {
        std::lock_guard<std::mutex> lock(microtask_detail::queue_mutex());
        microtask_detail::queue().push_back(std::move(fn));
    }
    wake_main();
    return JsUndefined{};
}

// True when a microtask is queued (possibly by a worker thread).
inline bool has_pending_microtasks()
{
    std::lock_guard<std::mutex> lock(microtask_detail::queue_mutex());
    return !microtask_detail::queue().empty();
}

// Drop queued microtasks without running them. Dev hot reload uses this
// before unloading a logic library so callbacks into the old code cannot
// survive the swap; production never clears the queue.
inline void clear_microtasks()
{
    std::vector<std::function<void()>> dropped;
    {
        std::lock_guard<std::mutex> lock(microtask_detail::queue_mutex());
        dropped.swap(microtask_detail::queue());
    }
}

// Drains until the queue is empty. A microtask that queues another
// microtask runs it in the same checkpoint, matching the JavaScript
// microtask checkpoint.
inline void run_microtasks()
{
    for (;;)
    {
        std::vector<std::function<void()>> batch;
        {
            std::lock_guard<std::mutex> lock(microtask_detail::queue_mutex());
            if (microtask_detail::queue().empty())
            {
                return;
            }
            batch.swap(microtask_detail::queue());
        }
        for (auto& fn : batch)
        {
            if (fn)
            {
                fn();
            }
        }
    }
}
} // namespace morph
