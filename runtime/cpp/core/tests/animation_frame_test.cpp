// requestAnimationFrame runtime test (headless): one-shot callbacks run at
// the start of a frame, share the frame timestamp, receive the timestamp
// only when they declare a parameter, and schedule follow-up work for the
// next frame. Cancellation works before a frame and from an earlier
// callback in the same batch.
#include "../animation_frame.h"

#include <cmath>
#include <cstdio>
#include <vector>

static int failures = 0;
static int checks = 0;

static void check(bool condition, const char* name, int line)
{
    checks++;
    if (!condition)
    {
        failures++;
        std::printf("FAIL %s (line %d)\n", name, line);
    }
}

#define CHECK(condition, name) check((condition), (name), __LINE__)

static void testNoRequests()
{
    morph::run_animation_frames();
    CHECK(true, "running with no requests is a no-op");
}

static void testOneShotAndArguments()
{
    int calls = 0;
    int zero_arg_calls = 0;
    std::vector<double> timestamps;

    const int first = morph::request_animation_frame(
        [&](double timestamp)
        {
            calls++;
            timestamps.push_back(timestamp);
        });
    const int second = morph::request_animation_frame([&]() { zero_arg_calls++; });

    CHECK(first > 0, "handle is positive");
    CHECK(second > first, "handles increase");
    CHECK(calls == 0 && zero_arg_calls == 0, "callbacks wait for the next frame");

    morph::run_animation_frames();
    CHECK(calls == 1, "one-parameter callback runs once");
    CHECK(zero_arg_calls == 1, "zero-parameter callback runs once");
    CHECK(timestamps.size() == 1, "one timestamp recorded");
    CHECK(std::isfinite(timestamps[0]) && timestamps[0] >= 0.0, "timestamp is finite and non-negative");

    morph::run_animation_frames();
    CHECK(calls == 1 && zero_arg_calls == 1, "callbacks are one-shot");

    morph::cancel_animation_frame(first);
    morph::run_animation_frames();
    CHECK(calls == 1, "cancelling a finished handle is a no-op");
}

static void testNextFrameScheduling()
{
    int outer_calls = 0;
    int inner_calls = 0;
    double outer_time = -1.0;
    double inner_time = -1.0;

    morph::request_animation_frame(
        [&](double timestamp)
        {
            outer_calls++;
            outer_time = timestamp;
            morph::request_animation_frame(
                [&](double next_timestamp)
                {
                    inner_calls++;
                    inner_time = next_timestamp;
                });
        });

    morph::run_animation_frames();
    CHECK(outer_calls == 1, "outer callback runs");
    CHECK(inner_calls == 0, "callback scheduled during a frame waits for the next one");

    morph::run_animation_frames();
    CHECK(inner_calls == 1, "scheduled callback runs on the next frame");
    CHECK(inner_time >= outer_time, "timestamps never go backwards");
}

static void testCancellation()
{
    int calls = 0;
    const int handle = morph::request_animation_frame([&]() { calls++; });
    morph::cancel_animation_frame(handle);
    morph::run_animation_frames();
    CHECK(calls == 0, "cancelled callback never runs");

    int first_calls = 0;
    int second_calls = 0;
    int second_handle = 0;
    morph::request_animation_frame(
        [&]()
        {
            first_calls++;
            morph::cancel_animation_frame(second_handle);
        });
    second_handle = morph::request_animation_frame([&]() { second_calls++; });

    morph::run_animation_frames();
    CHECK(first_calls == 1, "earlier callback runs");
    CHECK(second_calls == 0, "cancel from an earlier callback in the same batch wins");
}

static void testSharedTimestamp()
{
    std::vector<double> timestamps;
    morph::request_animation_frame([&](double timestamp) { timestamps.push_back(timestamp); });
    morph::request_animation_frame([&](double timestamp) { timestamps.push_back(timestamp); });
    morph::run_animation_frames();
    CHECK(timestamps.size() == 2, "both callbacks run");
    CHECK(timestamps[0] == timestamps[1], "callbacks in one frame share a timestamp");
}

int main()
{
    testNoRequests();
    testOneShotAndArguments();
    testNextFrameScheduling();
    testCancellation();
    testSharedTimestamp();
    std::printf("[animation-frame-test] %d checks, %d failures\n", checks, failures);
    return failures == 0 ? 0 : 1;
}
