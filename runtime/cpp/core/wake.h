#pragma once
// Cross-thread wake hook for the main event loop.
//
// The generated main loop blocks in glfwWaitEvents() when nothing is left to
// draw. Work queued from a worker thread (a native token stream writing a
// signal, a timer, a microtask, a frame callback) must break that block, or
// the UI would stay asleep until the next input event. The generated main
// installs glfwPostEmptyEvent as the hook; runtime code calls wake_main()
// after queueing anything the main thread has to drain.
//
// Before the hook is installed (module init runs before GLFW) wake_main() is
// a no-op: the main thread is executing setup code, not waiting.
#include <atomic>

namespace morph
{

namespace wake_detail
{
inline std::atomic<void (*)()>& hook() noexcept
{
    static std::atomic<void (*)()> fn{nullptr};
    return fn;
}
} // namespace wake_detail

// Install the main loop's wake function. Passing nullptr uninstalls it
// (shutdown, before glfwTerminate).
inline void set_wake_hook(void (*fn)()) noexcept
{
    wake_detail::hook().store(fn, std::memory_order_release);
}

// Ask a blocked main loop to run another turn. Safe from any thread and a
// no-op when the loop is not waiting (extra wakeups are harmless: the loop
// simply finds no work and blocks again).
inline void wake_main() noexcept
{
    void (*fn)() = wake_detail::hook().load(std::memory_order_acquire);
    if (fn)
    {
        fn();
    }
}

} // namespace morph
