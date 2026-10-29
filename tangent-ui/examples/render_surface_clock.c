// Deterministic time for the render harness (docs/render-surface.md).
//
// Injected with DYLD_INSERT_LIBRARIES into the render_surface example only.
// Interposes clock_gettime and, once frozen, answers CLOCK_UPTIME_RAW (what
// Rust's Instant::now reads on macOS) with a virtual time the harness steps
// -- but only for callers inside the main executable, where the chrome, gpui
// and std live. Metal, AppKit and libdispatch keep the real clock.
#include <crt_externs.h>
#include <dlfcn.h>
#include <stdint.h>
#include <time.h>

static int frozen;
static uint64_t virtual_ns;

void tangent_harness_clock_freeze(void) {
    virtual_ns = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
    frozen = 1;
}

void tangent_harness_clock_advance(uint64_t ns) { virtual_ns += ns; }

static int harness_clock_gettime(clockid_t clock, struct timespec *ts) {
    if (frozen && clock == CLOCK_UPTIME_RAW) {
        Dl_info info;
        if (dladdr(__builtin_return_address(0), &info) &&
            info.dli_fbase == (void *)_NSGetMachExecuteHeader()) {
            ts->tv_sec = (time_t)(virtual_ns / 1000000000ull);
            ts->tv_nsec = (long)(virtual_ns % 1000000000ull);
            return 0;
        }
    }
    return clock_gettime(clock, ts);
}

__attribute__((used)) static const struct {
    const void *replacement;
    const void *replacee;
} interposers[] __attribute__((section("__DATA,__interpose"))) = {
    {(const void *)harness_clock_gettime, (const void *)clock_gettime},
};
