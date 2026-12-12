#include "animation_frame.h"
#include "wake.h"
#ifdef MORPH_FEATURE_MICROTASKS
#include "../reactivity/microtask.h"
#endif

#include <algorithm>
#include <chrono>
#include <vector>

// Entire file compiles to nothing without the feature define — apps that
// never schedule a frame callback ship zero scheduler code. The template
// omits the pump call and the build skips this TU.
#ifdef MORPH_FEATURE_ANIMATION_FRAME

namespace morph
{

namespace
{

struct FrameRequest
{
    int handle = 0;
    bool active = true;
    std::function<void(double)> callback;
};

std::vector<FrameRequest> s_requests;
int s_next_handle = 1;
std::chrono::steady_clock::time_point s_origin = std::chrono::steady_clock::now();

double frame_timestamp()
{
    const auto elapsed = std::chrono::steady_clock::now() - s_origin;
    return std::chrono::duration<double, std::milli>(elapsed).count();
}

} // namespace

int request_animation_frame_impl(std::function<void(double)> callback)
{
    const int handle = s_next_handle++;
    s_requests.push_back(FrameRequest{handle, true, std::move(callback)});
    wake_main();
    return handle;
}

bool has_pending_animation_frames()
{
    for (const FrameRequest& request : s_requests)
    {
        if (request.active)
        {
            return true;
        }
    }
    return false;
}

void cancel_animation_frame(int handle)
{
    for (FrameRequest& request : s_requests)
    {
        if (request.handle == handle)
        {
            request.active = false;
            return;
        }
    }
}

void clear_animation_frames()
{
    s_requests.clear();
}

void run_animation_frames()
{
    // Snapshot the requests scheduled before this frame. A callback that
    // schedules another callback lands in the next frame, matching rAF.
    std::vector<int> batch;
    batch.reserve(s_requests.size());
    for (const FrameRequest& request : s_requests)
    {
        if (request.active)
        {
            batch.push_back(request.handle);
        }
    }
    if (batch.empty())
    {
        return;
    }

    const double timestamp = frame_timestamp();
    for (const int handle : batch)
    {
        // A cancel from an earlier callback in this batch must win.
        auto it = std::find_if(s_requests.begin(), s_requests.end(),
                               [handle](const FrameRequest& request)
                               { return request.handle == handle; });
        if (it == s_requests.end() || !it->active)
        {
            continue;
        }
        std::function<void(double)> callback = std::move(it->callback);
        it->active = false;
        if (callback)
        {
            callback(timestamp);
#ifdef MORPH_FEATURE_MICROTASKS
            // Each animation-frame callback is a task boundary.
            run_microtasks();
#endif
        }
    }
    std::erase_if(s_requests, [](const FrameRequest& request) { return !request.active; });
}

} // namespace morph

#endif // MORPH_FEATURE_ANIMATION_FRAME
