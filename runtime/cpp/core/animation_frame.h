#pragma once
#include <cstdint>
#include <functional>
#include <type_traits>
#include <utility>

// Frame-callback scheduler (requestAnimationFrame). Callbacks run once at
// the start of the next runtime frame, before windows update/render, and
// receive a millisecond timestamp measured from app start.
//
// The implementation lives in core/animation_frame.cpp and is compiled only
// when the app schedules a frame callback (MORPH_FEATURE_ANIMATION_FRAME).
namespace morph
{

int request_animation_frame_impl(std::function<void(double)> callback);
void cancel_animation_frame(int handle);
void run_animation_frames();
// Drop every queued frame callback. Dev hot reload calls this before
// unloading a logic library; production keeps its callbacks for life.
void clear_animation_frames();

// True when a frame callback is queued (possibly by a worker thread).
bool has_pending_animation_frames();

namespace animation_frame_detail
{

// JavaScript ignores arguments a callback does not declare, so a
// zero-parameter callback and a one-parameter callback must both work.
template <typename Fn>
void invoke(Fn& fn, double timestamp)
{
    if constexpr (std::is_invocable_v<Fn&, double>)
    {
        std::invoke(fn, timestamp);
    }
    else
    {
        static_assert(std::is_invocable_v<Fn&>,
                      "frame callback cannot be called with the supplied timestamp");
        std::invoke(fn);
    }
}

} // namespace animation_frame_detail

template <typename Fn>
int request_animation_frame(Fn&& fn)
{
    return request_animation_frame_impl(
        [callback = std::forward<Fn>(fn)](double timestamp) mutable
        { animation_frame_detail::invoke(callback, timestamp); });
}

} // namespace morph
