// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// A clock for browser tests that runs faster than the one on the wall.
//
// Tests wait: for a hover to light, a card to leave, a limit to pass. With
// TANGENT_TEST_CLOCK=4 every process of a test lives four seconds in each real
// one. Each wait keeps its length on the app's clock and everything in it
// keeps its order, and the test itself doesn't change.
//
// Only scripts/lib/one_image.py compiles this, into the test program of a
// snapshot. No GN target lists it, so no app can contain it. The program is
// one image, and its own definition of a system function comes before the
// system's. So this has every clock the code reads and every deadline it hands
// out, while the system's own libraries keep real time. What the two exchange
// is converted here. Without the variable, every function passes through.

#import <AppKit/AppKit.h>
#import <CoreVideo/CoreVideo.h>
#import <QuartzCore/QuartzCore.h>
#include <crt_externs.h>
#include <dispatch/dispatch.h>
#include <dlfcn.h>
#include <mach-o/dyld.h>
#include <mach-o/loader.h>
#include <mach-o/nlist.h>
#include <mach/mach.h>
#include <mach/mach_time.h>
#import <objc/runtime.h>
#include <poll.h>
#include <pthread.h>
#include <stdlib.h>
#include <string.h>
#include <sys/event.h>
#include <sys/select.h>
#include <sys/time.h>
#include <time.h>
#include <unistd.h>

#include <algorithm>
#include <cmath>

#define REAL(name) \
  static auto* const real = reinterpret_cast<decltype(&name)>(dlsym(RTLD_NEXT, #name))

extern "C" int __ulock_wait(uint32_t, void*, uint64_t, uint32_t);

namespace {

constexpr char kScale[] = "TANGENT_TEST_CLOCK";
constexpr char kStart[] = "TANGENT_TEST_CLOCK_START";

struct Clock {
  // How many seconds pass in a real one. 1 outside a test.
  int64_t scale = 1;
  // The real time at which both clocks agreed, in ns. One for all processes of
  // a run, so a relaunched browser never finds dates from its future.
  int64_t start = 0;
};

// The system is asked for the length of a tick once: each call is a trip to the
// kernel, and clocks are read all the time.
const mach_timebase_info_data_t& Tick() {
  static const mach_timebase_info_data_t tick = [] {
    mach_timebase_info_data_t info;
    mach_timebase_info(&info);
    return info;
  }();
  return tick;
}

int64_t Nanoseconds(uint64_t ticks) {
  return static_cast<int64_t>(static_cast<__int128>(ticks) * Tick().numer / Tick().denom);
}

int64_t Ticks(int64_t ns) {
  return static_cast<int64_t>(static_cast<__int128>(ns) * Tick().denom / Tick().numer);
}

int64_t RealNow() {
  REAL(mach_absolute_time);
  return Nanoseconds(real());
}

Clock Read() {
  Clock clock;
  const char* scale = getenv(kScale);
  if (!scale) {
    return clock;
  }
  if (!getenv(kStart)) {
    setenv(kStart, [NSString stringWithFormat:@"%lld", RealNow()].UTF8String, 1);
  }
  // The launcher's limits on a test are about the machine, so it keeps real
  // time. The processes it starts are a test or belong to one.
  char** argv = *_NSGetArgv();
  for (int i = 1; i < *_NSGetArgc(); ++i) {
    if (!strncmp(argv[i], "--type=", 7) || !strcmp(argv[i], "--single-process-tests")) {
      clock.scale = std::clamp(atoi(scale), 1, 16);
      clock.start = atoll(getenv(kStart));
    }
  }
  return clock;
}

const Clock& Now() {
  static const Clock clock = Read();
  return clock;
}

// How far the fast clock is ahead, in ns.
int64_t Ahead() {
  return Now().scale == 1 ? 0 : (Now().scale - 1) * (RealNow() - Now().start);
}

double AheadSeconds() { return Ahead() / 1e9; }

// A time that the system stamped, in seconds since the Mac started.
double Converted(double stamp) {
  return stamp + (Now().scale - 1) * (stamp - Now().start / 1e9);
}

// The same, in ticks. It and the time between two frames come with each frame.
CVTimeStamp Converted(CVTimeStamp stamp) {
  const int64_t start = Ticks(Now().start);
  const int64_t faster = Now().scale - 1;
  if (stamp.hostTime) {
    stamp.hostTime += faster * (static_cast<int64_t>(stamp.hostTime) - start);
  }
  stamp.videoRefreshPeriod *= Now().scale;
  return stamp;
}

struct DisplayCallback {
  CVDisplayLinkOutputCallback function;
  void* context;
};

CVReturn RunDisplayCallback(CVDisplayLinkRef link, const CVTimeStamp* now,
                            const CVTimeStamp* output, CVOptionFlags in, CVOptionFlags* out,
                            void* context) {
  const auto* callback = static_cast<const DisplayCallback*>(context);
  const CVTimeStamp times[] = {Converted(*now), Converted(*output)};
  return callback->function(link, &times[0], &times[1], in, out, callback->context);
}

// What is left of a wait, never rounded down to a poll.
template <typename T>
T Shorter(T wait) {
  return wait <= 0 ? wait : (wait + Now().scale - 1) / Now().scale;
}

timespec Shorter(timespec wait) {
  const int64_t ns = Shorter<int64_t>(wait.tv_sec * 1'000'000'000 + wait.tv_nsec);
  return {static_cast<time_t>(ns / 1'000'000'000), static_cast<long>(ns % 1'000'000'000)};
}

// A date on the fast clock as one the system will reach at the same moment.
CFAbsoluteTime SystemDate(CFAbsoluteTime date) {
  if (Now().scale == 1) {
    return date;
  }
  REAL(CFAbsoluteTimeGetCurrent);
  const CFAbsoluteTime now = real();
  const double left = date - (now + AheadSeconds());
  return now + left / Now().scale;
}

template <typename Event>
void ShortenTimer(Event& event) {
  if (event.filter == EVFILT_TIMER && !(event.fflags & NOTE_ABSOLUTE)) {
    event.data = Shorter<int64_t>(event.data);
  }
}

}  // namespace

extern "C" {

// What time it is.

uint64_t mach_absolute_time() {
  REAL(mach_absolute_time);
  const uint64_t now = real();
  if (Now().scale == 1) {
    return now;
  }
  return now + Ticks(Ahead());
}

uint64_t mach_continuous_time() {
  REAL(mach_continuous_time);
  return real() + Ticks(Ahead());
}

uint64_t clock_gettime_nsec_np(clockid_t clock) {
  REAL(clock_gettime_nsec_np);
  const bool processor = clock == CLOCK_PROCESS_CPUTIME_ID || clock == CLOCK_THREAD_CPUTIME_ID;
  return real(clock) + (processor ? 0 : Ahead());
}

int clock_gettime(clockid_t clock, timespec* out) {
  REAL(clock_gettime);
  const int result = real(clock, out);
  if (!result && clock != CLOCK_PROCESS_CPUTIME_ID && clock != CLOCK_THREAD_CPUTIME_ID) {
    const int64_t ns = out->tv_nsec + Ahead();
    out->tv_sec += ns / 1'000'000'000;
    out->tv_nsec = ns % 1'000'000'000;
  }
  return result;
}

int gettimeofday(timeval* out, void* zone) {
  REAL(gettimeofday);
  const int result = real(out, zone);
  if (!result && out) {
    const int64_t us = out->tv_usec + Ahead() / 1000;
    out->tv_sec += us / 1'000'000;
    out->tv_usec = us % 1'000'000;
  }
  return result;
}

time_t time(time_t* out) {
  timeval now;
  gettimeofday(&now, nullptr);
  if (out) {
    *out = now.tv_sec;
  }
  return now.tv_sec;
}

CFAbsoluteTime CFAbsoluteTimeGetCurrent() {
  REAL(CFAbsoluteTimeGetCurrent);
  return real() + AheadSeconds();
}

CFTimeInterval CACurrentMediaTime() {
  REAL(CACurrentMediaTime);
  return real() + AheadSeconds();
}

// How long to wait.

int nanosleep(const timespec* wait, timespec* left) {
  REAL(nanosleep);
  const timespec shorter = Shorter(*wait);
  const int result = real(&shorter, left);
  if (result && left) {
    const int64_t ns = (left->tv_sec * 1'000'000'000 + left->tv_nsec) * Now().scale;
    *left = {static_cast<time_t>(ns / 1'000'000'000), static_cast<long>(ns % 1'000'000'000)};
  }
  return result;
}

int usleep(useconds_t wait) {
  REAL(usleep);
  return real(Shorter<int64_t>(wait));
}

unsigned int sleep(unsigned int seconds) {
  const timespec wait = {static_cast<time_t>(seconds), 0};
  nanosleep(&wait, nullptr);
  return 0;
}

int pthread_cond_timedwait_relative_np(pthread_cond_t* cond, pthread_mutex_t* mutex,
                                       const timespec* wait) {
  REAL(pthread_cond_timedwait_relative_np);
  if (!wait) {
    return real(cond, mutex, wait);
  }
  const timespec shorter = Shorter(*wait);
  return real(cond, mutex, &shorter);
}

int pthread_cond_timedwait(pthread_cond_t* cond, pthread_mutex_t* mutex, const timespec* until) {
  REAL(pthread_cond_timedwait);
  if (Now().scale == 1 || !until) {
    return real(cond, mutex, until);
  }
  timeval now;
  gettimeofday(&now, nullptr);
  const int64_t ns = std::max<int64_t>(
      0, (until->tv_sec - now.tv_sec) * 1'000'000'000 + until->tv_nsec - now.tv_usec * 1000);
  const timespec wait = {static_cast<time_t>(ns / 1'000'000'000),
                         static_cast<long>(ns % 1'000'000'000)};
  return pthread_cond_timedwait_relative_np(cond, mutex, &wait);
}

int __ulock_wait(uint32_t operation, void* address, uint64_t value, uint32_t timeout_us) {
  REAL(__ulock_wait);
  return real(operation, address, value, Shorter<int64_t>(timeout_us));
}

mach_msg_return_t mach_msg(mach_msg_header_t* message, mach_msg_option_t options,
                           mach_msg_size_t send, mach_msg_size_t receive, mach_port_name_t port,
                           mach_msg_timeout_t timeout, mach_port_name_t notify) {
  REAL(mach_msg);
  return real(message, options, send, receive, port, Shorter<int64_t>(timeout), notify);
}

int kevent64(int queue, const struct kevent64_s* changes, int change_count,
             struct kevent64_s* events, int event_count, unsigned int flags,
             const timespec* wait) {
  REAL(kevent64);
  timespec shorter;
  if (wait) {
    shorter = Shorter(*wait);
    wait = &shorter;
  }
  if (Now().scale == 1 || change_count <= 0) {
    return real(queue, changes, change_count, events, event_count, flags, wait);
  }
  auto* copy = static_cast<struct kevent64_s*>(alloca(sizeof(*changes) * change_count));
  memcpy(copy, changes, sizeof(*changes) * change_count);
  std::for_each(copy, copy + change_count, [](auto& event) { ShortenTimer(event); });
  return real(queue, copy, change_count, events, event_count, flags, wait);
}

int kevent(int queue, const struct kevent* changes, int change_count, struct kevent* events,
           int event_count, const timespec* wait) {
  REAL(kevent);
  timespec shorter;
  if (wait) {
    shorter = Shorter(*wait);
    wait = &shorter;
  }
  if (Now().scale == 1 || change_count <= 0) {
    return real(queue, changes, change_count, events, event_count, wait);
  }
  auto* copy = static_cast<struct kevent*>(alloca(sizeof(*changes) * change_count));
  memcpy(copy, changes, sizeof(*changes) * change_count);
  std::for_each(copy, copy + change_count, [](auto& event) { ShortenTimer(event); });
  return real(queue, copy, change_count, events, event_count, wait);
}

int poll(pollfd* fds, nfds_t count, int timeout) {
  REAL(poll);
  return real(fds, count, static_cast<int>(Shorter<int64_t>(timeout)));
}

// The header declares another variant of it under this name.
int Select(int count, fd_set* read, fd_set* write, fd_set* error, timeval* wait) asm("_select");
int Select(int count, fd_set* read, fd_set* write, fd_set* error, timeval* wait) {
  static auto* const real = reinterpret_cast<decltype(&Select)>(dlsym(RTLD_NEXT, "select"));
  if (!wait) {
    return real(count, read, write, error, wait);
  }
  const int64_t us = Shorter<int64_t>(wait->tv_sec * 1'000'000 + wait->tv_usec);
  timeval shorter = {static_cast<time_t>(us / 1'000'000),
                     static_cast<suseconds_t>(us % 1'000'000)};
  return real(count, read, write, error, &shorter);
}

CFRunLoopTimerRef CFRunLoopTimerCreate(CFAllocatorRef allocator, CFAbsoluteTime date,
                                       CFTimeInterval interval, CFOptionFlags flags,
                                       CFIndex order, CFRunLoopTimerCallBack callback,
                                       CFRunLoopTimerContext* context) {
  REAL(CFRunLoopTimerCreate);
  return real(allocator, SystemDate(date), interval / Now().scale, flags, order, callback,
              context);
}

void CFRunLoopTimerSetNextFireDate(CFRunLoopTimerRef timer, CFAbsoluteTime date) {
  REAL(CFRunLoopTimerSetNextFireDate);
  real(timer, SystemDate(date));
}

void CFRunLoopTimerSetTolerance(CFRunLoopTimerRef timer, CFTimeInterval tolerance) {
  REAL(CFRunLoopTimerSetTolerance);
  real(timer, tolerance / Now().scale);
}

CFRunLoopRunResult CFRunLoopRunInMode(CFRunLoopMode mode, CFTimeInterval seconds, Boolean once) {
  REAL(CFRunLoopRunInMode);
  return real(mode, seconds / Now().scale, once);
}

dispatch_time_t dispatch_time(dispatch_time_t when, int64_t delta) {
  REAL(dispatch_time);
  return real(when, Shorter<int64_t>(delta));
}

dispatch_time_t dispatch_walltime(const timespec* when, int64_t delta) {
  REAL(dispatch_walltime);
  return real(when, Shorter<int64_t>(delta));
}

void dispatch_source_set_timer(dispatch_source_t source, dispatch_time_t start, uint64_t interval,
                               uint64_t leeway) {
  REAL(dispatch_source_set_timer);
  const uint64_t scale = Now().scale;
  real(source, start, interval == DISPATCH_TIME_FOREVER ? interval : interval / scale,
       leeway / scale);
}

// The display keeps its real rate, so to the app it is a slower one. Frames
// stamped with real time would lie ever further in the app's past, and what
// they animate would never end.
CVReturn CVDisplayLinkSetOutputCallback(CVDisplayLinkRef link,
                                        CVDisplayLinkOutputCallback function, void* context) {
  REAL(CVDisplayLinkSetOutputCallback);
  if (Now().scale == 1 || !function) {
    return real(link, function, context);
  }
  // Kept to the end of the process: the last call can come after a new one is set.
  return real(link, &RunDisplayCallback, new DisplayCallback{function, context});
}

CVReturn CVDisplayLinkGetCurrentTime(CVDisplayLinkRef link, CVTimeStamp* now) {
  REAL(CVDisplayLinkGetCurrentTime);
  const CVReturn result = real(link, now);
  if (result == kCVReturnSuccess && Now().scale != 1) {
    *now = Converted(*now);
  }
  return result;
}

CVTime CVDisplayLinkGetNominalOutputVideoRefreshPeriod(CVDisplayLinkRef link) {
  REAL(CVDisplayLinkGetNominalOutputVideoRefreshPeriod);
  CVTime period = real(link);
  if (!(period.flags & kCVTimeIsIndefinite)) {
    period.timeValue *= Now().scale;
  }
  return period;
}

double CGDisplayModeGetRefreshRate(CGDisplayModeRef mode) {
  REAL(CGDisplayModeGetRefreshRate);
  return real(mode) / Now().scale;
}

}  // extern "C"

namespace {

// The interface is a library of its own and calls the system directly. Point
// its imports here before any of its code runs.
struct Replacement {
  const char* name;
  void* function;
};
const Replacement kReplacements[] = {
    {"_mach_absolute_time", reinterpret_cast<void*>(&mach_absolute_time)},
    {"_mach_continuous_time", reinterpret_cast<void*>(&mach_continuous_time)},
    {"_clock_gettime_nsec_np", reinterpret_cast<void*>(&clock_gettime_nsec_np)},
    {"_clock_gettime", reinterpret_cast<void*>(&clock_gettime)},
    {"_gettimeofday", reinterpret_cast<void*>(&gettimeofday)},
    {"_CACurrentMediaTime", reinterpret_cast<void*>(&CACurrentMediaTime)},
    {"_nanosleep", reinterpret_cast<void*>(&nanosleep)},
    {"_pthread_cond_timedwait", reinterpret_cast<void*>(&pthread_cond_timedwait)},
    {"_dispatch_time", reinterpret_cast<void*>(&dispatch_time)},
};

void Redirect(const mach_header* header, intptr_t slide) {
  const auto* load = reinterpret_cast<const load_command*>(
      reinterpret_cast<const mach_header_64*>(header) + 1);
  const symtab_command* symbols = nullptr;
  const dysymtab_command* dynamic = nullptr;
  const segment_command_64* linkedit = nullptr;
  const char* name = "";
  for (uint32_t i = 0; i < header->ncmds; ++i) {
    if (load->cmd == LC_ID_DYLIB) {
      name = reinterpret_cast<const char*>(load) +
             reinterpret_cast<const dylib_command*>(load)->dylib.name.offset;
    } else if (load->cmd == LC_SYMTAB) {
      symbols = reinterpret_cast<const symtab_command*>(load);
    } else if (load->cmd == LC_DYSYMTAB) {
      dynamic = reinterpret_cast<const dysymtab_command*>(load);
    } else if (load->cmd == LC_SEGMENT_64 &&
               !strcmp(reinterpret_cast<const segment_command_64*>(load)->segname, SEG_LINKEDIT)) {
      linkedit = reinterpret_cast<const segment_command_64*>(load);
    }
    load = reinterpret_cast<const load_command*>(reinterpret_cast<const char*>(load) +
                                                 load->cmdsize);
  }
  if (!strstr(name, "libtangent_ui")) {
    return;
  }
  const char* file = reinterpret_cast<const char*>(slide + linkedit->vmaddr - linkedit->fileoff);
  const auto* table = reinterpret_cast<const nlist_64*>(file + symbols->symoff);
  const auto* indirect = reinterpret_cast<const uint32_t*>(file + dynamic->indirectsymoff);
  int redirected = 0;
  load = reinterpret_cast<const load_command*>(
      reinterpret_cast<const mach_header_64*>(header) + 1);
  for (uint32_t i = 0; i < header->ncmds; ++i) {
    const auto* segment = reinterpret_cast<const segment_command_64*>(load);
    const auto* section = reinterpret_cast<const section_64*>(segment + 1);
    for (uint32_t s = 0; load->cmd == LC_SEGMENT_64 && s < segment->nsects; ++s, ++section) {
      const uint32_t type = section->flags & SECTION_TYPE;
      if (type != S_NON_LAZY_SYMBOL_POINTERS && type != S_LAZY_SYMBOL_POINTERS) {
        continue;
      }
      auto** slots = reinterpret_cast<void**>(slide + section->addr);
      for (uint64_t slot = 0; slot < section->size / sizeof(void*); ++slot) {
        const uint32_t symbol = indirect[section->reserved1 + slot];
        if (symbol & (INDIRECT_SYMBOL_LOCAL | INDIRECT_SYMBOL_ABS)) {
          continue;
        }
        const char* import = file + symbols->stroff + table[symbol].n_un.n_strx;
        for (const Replacement& replacement : kReplacements) {
          if (strcmp(import, replacement.name)) {
            continue;
          }
          const vm_address_t page = trunc_page(reinterpret_cast<vm_address_t>(&slots[slot]));
          if (vm_protect(mach_task_self(), page, PAGE_SIZE, false,
                         VM_PROT_READ | VM_PROT_WRITE | VM_PROT_COPY)) {
            abort();
          }
          slots[slot] = replacement.function;
          ++redirected;
        }
      }
    }
    load = reinterpret_cast<const load_command*>(reinterpret_cast<const char*>(load) +
                                                 load->cmdsize);
  }
  // Half a test on each clock would fail in ways that explain nothing.
  if (!redirected) {
    fprintf(stderr, "TANGENT_TEST_CLOCK: no clock found in %s\n", name);
    abort();
  }
}

// A property that reads a time the system stamped.
void Convert(Class type, SEL property, double (*convert)(double)) {
  Method method = class_getInstanceMethod(type, property);
  auto original = reinterpret_cast<double (*)(id, SEL)>(method_getImplementation(method));
  method_setImplementation(method, imp_implementationWithBlock(^double(id self) {
                             return convert(original(self, property));
                           }));
}

__attribute__((constructor)) void Start() {
  if (Now().scale == 1) {
    return;
  }
  _dyld_register_func_for_add_image(&Redirect);
  Class link = NSClassFromString(@"CADisplayLink");
  Convert(link, @selector(timestamp), &Converted);
  Convert(link, @selector(targetTimestamp), &Converted);
  Convert(link, @selector(duration), [](double time) { return time * Now().scale; });
  for (SEL interval : {@selector(minimumRefreshInterval), @selector(maximumRefreshInterval)}) {
    Convert(NSScreen.class, interval, [](double time) { return time * Now().scale; });
  }
  // An event is stamped by the system, or by a test with the system's uptime.
  // One that the app made carries the app's own time already.
  Convert(NSEvent.class, @selector(timestamp), [](double time) {
    return time > RealNow() / 1e9 + 0.5 ? time : Converted(time);
  });
}

}  // namespace
