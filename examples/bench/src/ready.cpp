#include "morph_api.h"

#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <fstream>

void signalReady()
{
    const char* path = std::getenv("BENCH_OUT");
    if (path == nullptr || *path == '\0')
    {
        return;
    }

    const auto now = std::chrono::system_clock::now().time_since_epoch();
    const auto ms = std::chrono::duration_cast<std::chrono::milliseconds>(now).count();

    std::ofstream out(path, std::ios::trunc);
    if (!out)
    {
        std::fprintf(stderr, "bench: cannot write BENCH_OUT path: %s\n", path);
        return;
    }

    out << ms;
}
