// Timer scheduler test (headless): due timers fire deadline-first then by
// scheduling id, a callback can cancel a later due timer, and a zero-delay
// interval keeps a real period instead of behaving like a one-shot.
#include "../../reactivity/task.h"

#include <chrono>
#include <cstdio>
#include <thread>
#include <vector>

static int failures = 0;
static int checks = 0;

static void check(bool cond, const char* name, int line)
{
    checks++;
    if (!cond)
    {
        failures++;
        std::printf("FAIL %s (line %d)\n", name, line);
    }
}

#define CHECK(cond, name) check((cond), (name), __LINE__)

static bool order_is(const std::vector<int>& actual, std::initializer_list<int> expected)
{
    return actual == std::vector<int>(expected);
}

static void test_deadline_order()
{
    morph::reset_tasks();
    std::vector<int> fired;
    morph::set_timeout([&] { fired.push_back(2); }, 8);
    morph::set_timeout([&] { fired.push_back(1); }, 0);
    std::this_thread::sleep_for(std::chrono::milliseconds(15));
    morph::process_tasks();
    CHECK(order_is(fired, {1, 2}), "due timers fire earliest deadline first");
    morph::reset_tasks();
}

static void test_cancel_from_earlier_timer()
{
    morph::reset_tasks();
    std::vector<int> fired;
    int later = 0;
    morph::set_timeout(
        [&] {
            morph::clear_timer(later);
            fired.push_back(1);
        },
        0);
    later = morph::set_timeout([&] { fired.push_back(2); }, 0);
    std::this_thread::sleep_for(std::chrono::milliseconds(3));
    morph::process_tasks();
    CHECK(order_is(fired, {1}), "an earlier callback can cancel a later due timer");
    morph::reset_tasks();
}

static void test_zero_interval_keeps_a_period()
{
    morph::reset_tasks();
    int count = 0;
    int id = morph::set_interval([&] { ++count; }, 0);
    // A zero period must clamp to a real 1 ms period. Without the clamp the
    // `interval_ms == 0` sentinel marks the entry as a one-shot, so it fires
    // once and never re-arms.
    std::this_thread::sleep_for(std::chrono::milliseconds(2));
    morph::process_tasks();
    CHECK(count >= 1, "zero-delay interval fires");

    std::this_thread::sleep_for(std::chrono::milliseconds(3));
    morph::process_tasks();
    CHECK(count >= 2, "zero-delay interval keeps firing after its period");
    morph::clear_timer(id);
    morph::process_tasks();
    morph::reset_tasks();
}

int main()
{
    test_deadline_order();
    test_cancel_from_earlier_timer();
    test_zero_interval_keeps_a_period();
    std::printf("task: %d checks, %d failures\n", checks, failures);
    return failures == 0 ? 0 : 1;
}
