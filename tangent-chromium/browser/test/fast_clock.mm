// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// A clock for browser tests that doesn't wait.
//
// Tests mostly wait: for a hover to light, a card to leave, a limit to pass.
// With TANGENT_TEST_CLOCK=16, time passes up to 16 times as fast while every
// process of a test waits, and at its real speed while one of them works. So
// no timer gains on the work it runs beside. Each wait keeps its length on the
// app's clock and everything in it keeps its order. StopTestClock stops time
// altogether, for work of macOS that no process here does.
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
#include <mach/thread_info.h>
#import <objc/runtime.h>
#include <poll.h>
#include <pthread.h>
#include <stdlib.h>
#include <string.h>
#include <fcntl.h>
#include <libproc.h>
#include <spawn.h>
#include <sys/event.h>
#include <sys/mman.h>
#include <sys/proc.h>
#include <sys/select.h>
#include <sys/time.h>
#include <time.h>
#include <unistd.h>

#include <algorithm>
#include <atomic>
#include <cmath>
#include <iterator>

#define REAL_AS(real, name) \
  static auto* const real = reinterpret_cast<decltype(&name)>(dlsym(RTLD_NEXT, #name))
#define REAL(name) REAL_AS(real, name)

extern "C" int __ulock_wait(uint32_t, void*, uint64_t, uint32_t);

namespace {

constexpr char kScale[] = "TANGENT_TEST_CLOCK";
constexpr char kPage[] = "TANGENT_TEST_CLOCK_PAGE";
constexpr char kStats[] = "TANGENT_TEST_CLOCK_STATS";
// An app that draws gets this many times its frames' real distance.
constexpr char kFrames[] = "TANGENT_TEST_CLOCK_FRAMES";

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

int64_t InNanoseconds(uint64_t ticks) {
  return static_cast<int64_t>(static_cast<__int128>(ticks) * Tick().numer / Tick().denom);
}

int64_t Ticks(int64_t ns) {
  return static_cast<int64_t>(static_cast<__int128>(ns) * Tick().denom / Tick().numer);
}

int64_t RealNow() {
  REAL(mach_absolute_time);
  return InNanoseconds(real());
}

// A process of the test.
struct Process {
  std::atomic<int32_t> pid;
  // Whether its main thread has waited for a message. Before that it starts.
  std::atomic<bool> started;
  // Its display links that run: it has asked for frames, and macOS makes them.
  std::atomic<int32_t> links;
};

// When a wait of a process ends, in the app's time. 0 is never.
struct Due {
  std::atomic<int32_t> pid;
  std::atomic<int64_t> date;
};

// Shared by all processes of a test. Lives in the test's user data directory,
// so a browser that is started again goes on from the time of the last one.
struct Page {
  // How far the app's clock is ahead of the real one, in ns. Only grows, by
  // the hand of one thread.
  std::atomic<int64_t> ahead;
  // The app's time while it stands still, else 0.
  std::atomic<int64_t> stopped;
  std::atomic<int32_t> stops;
  // Processes that are being started.
  std::atomic<int32_t> starting;
  // The real time at which a thread last got a message.
  std::atomic<int64_t> message;
  // The real time of the last frame.
  std::atomic<int64_t> frame;
  // A test opens 200 tabs at once.
  Process processes[1024];
  // The first so many of them were ever used.
  std::atomic<int32_t> dues;
  Due due[2048];
};

struct Clock {
  // The most seconds that pass in a real one. 1 outside a test.
  int64_t scale = 1;
  // The same while frames are drawn.
  int64_t frames = 1;
  Page* page = nullptr;
  Process* process = nullptr;
  bool drives = false;
};

Process* Find(Page& page, pid_t pid) {
  for (Process& process : page.processes) {
    if (process.pid == pid) {
      return &process;
    }
  }
  return nullptr;
}

// Its main thread has its program to start, so it works.
Process* Enter(Page& page, pid_t pid) {
  for (Process& process : page.processes) {
    int32_t none = 0;
    if (process.pid.compare_exchange_strong(none, -1)) {
      process.started = false;
      process.links = 0;
      process.pid = pid;
      return &process;
    }
  }
  fprintf(stderr, "TANGENT_TEST_CLOCK: too many processes\n");
  abort();
}

Clock Read() {
  Clock clock;
  const char* scale = getenv(kScale);
  if (!scale || atoi(scale) <= 1) {
    return clock;
  }
  // The launcher's limits on a test are about the machine, so it keeps real
  // time. The processes it starts are a test or belong to one.
  bool child = false;
  NSString* folder = NSTemporaryDirectory();
  char** argv = *_NSGetArgv();
  for (int i = 1; i < *_NSGetArgc(); ++i) {
    child |= !strncmp(argv[i], "--type=", 7);
    clock.drives |= !strcmp(argv[i], "--single-process-tests");
    if (!strncmp(argv[i], "--user-data-dir=", 16)) {
      folder = @(argv[i] + 16);
    }
  }
  if (child) {
    clock.drives = false;
  }
  if (!child && !clock.drives) {
    return clock;
  }
  if (clock.drives) {
    setenv(kPage, [folder stringByAppendingPathComponent:@"TangentTestClock"].UTF8String, 1);
  }
  const char* path = getenv(kPage);
  const int file = path ? open(path, clock.drives ? O_RDWR | O_CREAT : O_RDWR, 0600) : -1;
  if (file < 0 || ftruncate(file, sizeof(Page))) {
    // Half a test on each clock would fail in ways that explain nothing.
    fprintf(stderr, "TANGENT_TEST_CLOCK: no clock at %s\n", path ?: "");
    abort();
  }
  void* page = mmap(nullptr, sizeof(Page), PROT_READ | PROT_WRITE, MAP_SHARED, file, 0);
  close(file);
  if (page == MAP_FAILED) {
    abort();
  }
  clock.page = static_cast<Page*>(page);
  if (clock.drives) {
    // Never the same as the real time: that tells the two apart.
    if (!clock.page->ahead) {
      clock.page->ahead = 1'000'000'000;
    }
    // Nothing of the last run is left but its time.
    clock.page->stopped = 0;
    clock.page->stops = 0;
    clock.page->starting = 0;
    for (Process& process : clock.page->processes) {
      process.pid = 0;
    }
    for (Due& due : clock.page->due) {
      due.pid = 0;
      due.date = 0;
    }
    clock.page->dues = 0;
  }
  // The process that started this one enters it, and may not have yet.
  REAL(usleep);
  for (int i = 0; child && i < 1000 && !clock.process; ++i) {
    clock.process = Find(*clock.page, getpid());
    if (!clock.process) {
      real(200);
    }
  }
  if (!clock.process) {
    clock.process = Enter(*clock.page, getpid());
  }
  clock.scale = std::clamp(atoi(scale), 2, 64);
  const char* frames = getenv(kFrames);
  clock.frames = std::clamp<int64_t>(frames ? atoi(frames) : 3, 1, clock.scale);
  return clock;
}

const Clock& Now() {
  static const Clock clock = Read();
  return clock;
}

// How far the app's clock is ahead, in ns.
int64_t Ahead() {
  const Clock& clock = Now();
  if (clock.scale == 1) {
    return 0;
  }
  if (const int64_t stopped = clock.page->stopped.load(std::memory_order_acquire)) {
    return stopped - RealNow();
  }
  return clock.page->ahead.load(std::memory_order_acquire);
}

int64_t AppNow() { return RealNow() + Ahead(); }

double AheadSeconds() { return Ahead() / 1e9; }

// A time that the system just stamped, in seconds since the Mac started.
double Converted(double stamp) { return stamp + AheadSeconds(); }

// How far the clock was ahead at the end of each step of the driver. An event
// waits before it is read, and is read more than once. It happened at one time.
struct Past {
  std::atomic<int64_t> real;
  std::atomic<int64_t> ahead;
};
Past past[1 << 14];
std::atomic<uint64_t> steps;
int64_t ahead_at_start;

void Remember(int64_t real) {
  Past& step = past[steps % std::size(past)];
  step.real = real;
  step.ahead = Ahead();
  ++steps;
}

// How far it was ahead at that real time. Older ones than these 16 seconds are
// made up by a test. All of them get the same answer, which keeps their
// distances.
int64_t AheadAt(int64_t real) {
  const uint64_t end = steps;
  if (!end) {
    return ahead_at_start;
  }
  if (const Past& latest = past[(end - 1) % std::size(past)]; real >= latest.real) {
    return latest.ahead;
  }
  // The driver writes over the oldest meanwhile.
  uint64_t first = end > std::size(past) - 64 ? end - std::size(past) + 64 : 0, last = end - 1;
  if (real < past[first % std::size(past)].real) {
    return ahead_at_start;
  }
  while (last - first > 1) {
    const uint64_t middle = (first + last) / 2;
    (past[middle % std::size(past)].real <= real ? first : last) = middle;
  }
  return past[first % std::size(past)].ahead;
}

void GotMessage() { Now().page->message.store(RealNow(), std::memory_order_release); }

// Around a wait for messages.
class Waiting {
 public:
  explicit Waiting(bool waits) : waits_(waits && Now().scale != 1) {
    if (waits_ && pthread_main_np()) {
      Now().process->started = true;
    }
  }
  ~Waiting() {
    if (waits_) {
      GotMessage();
    }
  }

 private:
  const bool waits_;
};

// Time never steps over the end of a wait.
class Deadline {
 public:
  Deadline() = default;
  Deadline(const Deadline&) = delete;
  Deadline& operator=(const Deadline&) = delete;
  ~Deadline() { Set(0); }

  void Set(int64_t date) {
    if (!date) {
      if (due_) {
        due_->date = 0;
        due_->pid = 0;
        due_ = nullptr;
      }
      return;
    }
    Page& page = *Now().page;
    for (int i = 0; !due_ && i < static_cast<int>(std::size(page.due)); ++i) {
      int32_t none = 0;
      if (page.due[i].pid.compare_exchange_strong(none, getpid())) {
        due_ = &page.due[i];
        for (int used = page.dues; used <= i && !page.dues.compare_exchange_weak(used, i + 1);) {
        }
      }
    }
    if (due_) {
      due_->date = date;
    }
  }

 private:
  Due* due_ = nullptr;
};

// The real ns after which so much of the app's time can have passed. The clock
// says nothing when it gets there, so it is looked at, but not all the time.
int64_t Shortest(int64_t left) {
  if (Now().page->stopped) {
    return 4'000'000;
  }
  return std::max<int64_t>(left / Now().scale, std::min<int64_t>(left, 1'000'000));
}

// Runs `wait`, which takes real ns and says whether it ended by itself, until
// so much of the app's time has passed.
template <typename Wait>
void Until(int64_t ns, Wait wait) {
  const int64_t end = AppNow() + ns;
  Deadline deadline;
  deadline.Set(end);
  for (int64_t left = ns; left > 0; left = end - AppNow()) {
    if (wait(Shortest(left))) {
      return;
    }
  }
}

int64_t Length(const timespec& wait) { return wait.tv_sec * 1'000'000'000 + wait.tv_nsec; }

timespec Time(int64_t ns) {
  return {static_cast<time_t>(ns / 1'000'000'000), static_cast<long>(ns % 1'000'000'000)};
}

// A date that the system never reaches.
constexpr double kNever = 6e10;

// The same, in ticks. It and the time between two frames come with each frame.
CVTimeStamp Converted(CVTimeStamp stamp) {
  if (stamp.hostTime) {
    stamp.hostTime += Ticks(Ahead());
  }
  stamp.videoRefreshPeriod *= Now().frames;
  return stamp;
}

void SawFrame() { Now().page->frame.store(RealNow(), std::memory_order_relaxed); }

struct DisplayCallback {
  CVDisplayLinkOutputCallback function;
  void* context;
};

CVReturn RunDisplayCallback(CVDisplayLinkRef link, const CVTimeStamp* now,
                            const CVTimeStamp* output, CVOptionFlags in, CVOptionFlags* out,
                            void* context) {
  SawFrame();
  const auto* callback = static_cast<const DisplayCallback*>(context);
  const CVTimeStamp times[] = {Converted(*now), Converted(*output)};
  return callback->function(link, &times[0], &times[1], in, out, callback->context);
}

// The shortest that a wait can take, never rounded down to a poll. Used where
// the system calls back: what then finds its time not reached waits again.
template <typename T>
T Shorter(T wait) {
  return wait <= 0 ? wait : (wait + Now().scale - 1) / Now().scale;
}

// The one timer with which Chromium's message pump ends a wait in kevent.
struct WakeUp {
  int64_t date = 0;
  struct kevent64_s event;
  Deadline deadline;
};
thread_local WakeUp wake_up;

int64_t Unit(uint32_t flags) {
  return flags & NOTE_USECONDS ? 1000 : flags & NOTE_NSECONDS ? 1 : 1'000'000;
}

void Arm(struct kevent64_s& event, int64_t left) {
  const int64_t unit = Unit(event.fflags);
  event.data = (Shortest(left) + unit - 1) / unit;
}

void ShortenTimer(struct kevent64_s& event) {
  if (event.filter != EVFILT_TIMER || event.fflags & NOTE_ABSOLUTE) {
    return;
  }
  if (event.flags & EV_DELETE) {
    wake_up.date = 0;
    wake_up.deadline.Set(0);
    return;
  }
  const int64_t left = std::max<int64_t>(event.data, 0) * Unit(event.fflags);
  event.fflags &= ~NOTE_LEEWAY;
  wake_up.date = AppNow() + left;
  wake_up.event = event;
  wake_up.deadline.Set(wake_up.date);
  Arm(event, left);
}

void ShortenTimer(struct kevent& event) {
  if (event.filter == EVFILT_TIMER && !(event.fflags & NOTE_ABSOLUTE)) {
    event.data = Shorter<int64_t>(event.data);
  }
}

// Takes the timer out of what came if it is early, and sets it again.
int Early(int, struct kevent*, int count) { return count; }
int Early(int queue, struct kevent64_s* events, int count) {
  REAL(kevent64);
  int kept = 0;
  for (int i = 0; i < count; ++i) {
    if (events[i].filter == EVFILT_TIMER && events[i].ident == wake_up.event.ident &&
        wake_up.date) {
      if (const int64_t left = wake_up.date - AppNow(); left > 0) {
        struct kevent64_s again = wake_up.event;
        Arm(again, left);
        real(queue, &again, 1, nullptr, 0, KEVENT_FLAG_NONE, nullptr);
        continue;
      }
      wake_up.date = 0;
      wake_up.deadline.Set(0);
    }
    events[kept++] = events[i];
  }
  return kept;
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
  if (!result && Now().scale != 1 && clock != CLOCK_PROCESS_CPUTIME_ID && clock != CLOCK_THREAD_CPUTIME_ID) {
    *out = Time(Length(*out) + Ahead());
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
  if (Now().scale == 1) {
    return real(wait, left);
  }
  Waiting waiting(true);
  Until(Length(*wait), [&](int64_t ns) {
    const timespec shorter = Time(ns);
    real(&shorter, nullptr);
    return false;
  });
  return 0;
}

int usleep(useconds_t wait) {
  const timespec time = Time(wait * 1000ll);
  return nanosleep(&time, nullptr);
}

unsigned int sleep(unsigned int seconds) {
  const timespec wait = {static_cast<time_t>(seconds), 0};
  nanosleep(&wait, nullptr);
  return 0;
}

int pthread_cond_timedwait_relative_np(pthread_cond_t* cond, pthread_mutex_t* mutex,
                                       const timespec* wait) {
  REAL(pthread_cond_timedwait_relative_np);
  if (Now().scale == 1 || !wait) {
    return real(cond, mutex, wait);
  }
  int result = ETIMEDOUT;
  Until(Length(*wait), [&](int64_t ns) {
    const timespec shorter = Time(ns);
    result = real(cond, mutex, &shorter);
    return result != ETIMEDOUT;
  });
  return result;
}

int pthread_cond_timedwait(pthread_cond_t* cond, pthread_mutex_t* mutex, const timespec* until) {
  REAL(pthread_cond_timedwait);
  if (Now().scale == 1 || !until) {
    return real(cond, mutex, until);
  }
  timeval now;
  gettimeofday(&now, nullptr);
  const timespec wait = Time(std::max<int64_t>(
      0, (until->tv_sec - now.tv_sec) * 1'000'000'000 + until->tv_nsec - now.tv_usec * 1000));
  return pthread_cond_timedwait_relative_np(cond, mutex, &wait);
}

int __ulock_wait(uint32_t operation, void* address, uint64_t value, uint32_t timeout_us) {
  REAL(__ulock_wait);
  if (Now().scale == 1 || !timeout_us) {
    return real(operation, address, value, timeout_us);
  }
  int result = 0;
  Until(timeout_us * 1000ll, [&](int64_t ns) {
    result = real(operation, address, value, static_cast<uint32_t>((ns + 999) / 1000));
    return !(result == -ETIMEDOUT || (result < 0 && errno == ETIMEDOUT));
  });
  return result;
}

mach_msg_return_t mach_msg(mach_msg_header_t* message, mach_msg_option_t options,
                           mach_msg_size_t send, mach_msg_size_t receive, mach_port_name_t port,
                           mach_msg_timeout_t timeout, mach_port_name_t notify) {
  REAL(mach_msg);
  const bool timed = options & MACH_RCV_TIMEOUT;
  Waiting waiting((options & MACH_RCV_MSG) && !(options & MACH_SEND_MSG) && (!timed || timeout));
  if (Now().scale == 1 || !timed || !timeout || (options & MACH_SEND_MSG)) {
    return real(message, options, send, receive, port, timeout, notify);
  }
  mach_msg_return_t result = MACH_RCV_TIMED_OUT;
  Until(timeout * 1'000'000ll, [&](int64_t ns) {
    result = real(message, options, send, receive, port,
                  static_cast<mach_msg_timeout_t>((ns + 999'999) / 1'000'000), notify);
    return result != MACH_RCV_TIMED_OUT;
  });
  return result;
}

}  // extern "C"

namespace {

template <typename Event, typename Call>
int Poll(int queue, const Event* changes, int change_count, Event* events, int event_count,
         const timespec* wait, Call call) {
  if (Now().scale == 1) {
    return call(changes, change_count, wait);
  }
  auto* copy = static_cast<Event*>(alloca(sizeof(Event) * std::max(change_count, 1)));
  if (change_count > 0) {
    memcpy(copy, changes, sizeof(Event) * change_count);
    std::for_each(copy, copy + change_count, [](auto& event) { ShortenTimer(event); });
  }
  const bool waits = event_count > 0 && (!wait || Length(*wait) > 0);
  Waiting waiting(waits);
  if (!waits || !wait) {
    while (true) {
      const int count = call(copy, change_count, wait);
      const int kept = count > 0 ? Early(queue, events, count) : count;
      if (kept || !waits) {
        return kept;
      }
      change_count = 0;
    }
  }
  int result = 0;
  Until(Length(*wait), [&](int64_t ns) {
    const timespec shorter = Time(ns);
    result = call(copy, change_count, &shorter);
    // They are made once.
    change_count = 0;
    return result != 0;
  });
  return result;
}

}  // namespace

extern "C" {

int kevent64(int queue, const struct kevent64_s* changes, int change_count,
             struct kevent64_s* events, int event_count, unsigned int flags,
             const timespec* wait) {
  REAL(kevent64);
  if (flags & KEVENT_FLAG_IMMEDIATE) {
    const timespec none = {};
    return Poll(queue, changes, change_count, events, event_count, &none, [&](auto* made, int count, auto*) {
      return real(queue, made, count, events, event_count, flags, nullptr);
    });
  }
  return Poll(queue, changes, change_count, events, event_count, wait, [&](auto* made, int count, auto* time) {
    return real(queue, made, count, events, event_count, flags, time);
  });
}

int kevent(int queue, const struct kevent* changes, int change_count, struct kevent* events,
           int event_count, const timespec* wait) {
  REAL(kevent);
  return Poll(queue, changes, change_count, events, event_count, wait, [&](auto* made, int count, auto* time) {
    return real(queue, made, count, events, event_count, time);
  });
}

int poll(pollfd* fds, nfds_t count, int timeout) {
  REAL(poll);
  if (Now().scale == 1 || timeout <= 0) {
    return real(fds, count, timeout);
  }
  int result = 0;
  Until(timeout * 1'000'000ll, [&](int64_t ns) {
    result = real(fds, count, static_cast<int>((ns + 999'999) / 1'000'000));
    return result != 0;
  });
  return result;
}

// The header declares another variant of it under this name.
int Select(int count, fd_set* read, fd_set* write, fd_set* error, timeval* wait) asm("_select");
int Select(int count, fd_set* read, fd_set* write, fd_set* error, timeval* wait) {
  static auto* const real = reinterpret_cast<decltype(&Select)>(dlsym(RTLD_NEXT, "select"));
  if (Now().scale == 1 || !wait) {
    return real(count, read, write, error, wait);
  }
  // It empties the sets when it times out.
  fd_set* const sets[] = {read, write, error};
  fd_set asked[3];
  for (int i = 0; i < 3; ++i) {
    if (sets[i]) {
      asked[i] = *sets[i];
    }
  }
  int result = 0;
  Until(wait->tv_sec * 1'000'000'000 + wait->tv_usec * 1000, [&](int64_t ns) {
    for (int i = 0; i < 3; ++i) {
      if (sets[i]) {
        *sets[i] = asked[i];
      }
    }
    timeval shorter = {static_cast<time_t>(ns / 1'000'000'000),
                       static_cast<suseconds_t>(ns % 1'000'000'000 / 1000)};
    result = real(count, read, write, error, &shorter);
    return result != 0;
  });
  return result;
}

// Until the app's clock has reached its time, a timer that rings is set again.
struct Timer {
  CFRunLoopTimerCallBack callback;
  CFRunLoopTimerContext context;
  CFTimeInterval interval;
  // In the app's time, 0 for one that never rings.
  int64_t date;
  Deadline deadline;
};

static void Set(CFRunLoopTimerRef ref, Timer& timer) {
  REAL(CFRunLoopTimerSetNextFireDate);
  REAL_AS(now, CFAbsoluteTimeGetCurrent);
  real(ref, timer.date ? now() + Shortest(std::max<int64_t>(timer.date - AppNow(), 0)) / 1e9
                       : kNever);
}

static int64_t AppDate(CFAbsoluteTime date) {
  const double left = date - CFAbsoluteTimeGetCurrent();
  return left > 1e9 ? 0 : AppNow() + static_cast<int64_t>(std::max(left, 0.0) * 1e9);
}

// When the last message came before the main thread's run loop woke.
static int64_t before_wake = 0;

static void Ring(CFRunLoopTimerRef ref, void* info) {
  Timer* const timer = static_cast<Timer*>(info);
  if (!timer->date || AppNow() < timer->date) {
    // This was no message.
    Now().page->message = before_wake;
    Set(ref, *timer);
    return;
  }
  timer->date = timer->interval > 0 && timer->interval < 1e9
                    ? std::max(timer->date + static_cast<int64_t>(timer->interval * 1e9), AppNow())
                    : 0;
  timer->deadline.Set(timer->date);
  Set(ref, *timer);
  timer->callback(ref, timer->context.info);
}

CFRunLoopTimerRef CFRunLoopTimerCreate(CFAllocatorRef allocator, CFAbsoluteTime date,
                                       CFTimeInterval interval, CFOptionFlags flags,
                                       CFIndex order, CFRunLoopTimerCallBack callback,
                                       CFRunLoopTimerContext* context) {
  REAL(CFRunLoopTimerCreate);
  if (Now().scale == 1) {
    return real(allocator, date, interval, flags, order, callback, context);
  }
  Timer* const timer = new Timer{callback, context ? *context : CFRunLoopTimerContext{}, interval,
                                 AppDate(date), {}};
  timer->deadline.Set(timer->date);
  if (timer->context.retain) {
    timer->context.retain(timer->context.info);
  }
  CFRunLoopTimerContext own = {};
  own.info = timer;
  own.release = [](const void* info) {
    const Timer* const timer = static_cast<const Timer*>(info);
    if (timer->context.release) {
      timer->context.release(timer->context.info);
    }
    delete timer;
  };
  // An interval keeps the system's timer after it rang.
  const CFRunLoopTimerRef ref =
      real(allocator, kNever, kNever, flags, order, &Ring, &own);
  Set(ref, *timer);
  return ref;
}

void CFRunLoopTimerSetNextFireDate(CFRunLoopTimerRef ref, CFAbsoluteTime date) {
  REAL(CFRunLoopTimerSetNextFireDate);
  if (Now().scale == 1) {
    return real(ref, date);
  }
  CFRunLoopTimerContext context = {};
  CFRunLoopTimerGetContext(ref, &context);
  Timer& timer = *static_cast<Timer*>(context.info);
  timer.date = AppDate(date);
  timer.deadline.Set(timer.date);
  Set(ref, timer);
}

void CFRunLoopTimerSetTolerance(CFRunLoopTimerRef timer, CFTimeInterval tolerance) {
  REAL(CFRunLoopTimerSetTolerance);
  real(timer, tolerance / Now().scale);
}

CFRunLoopRunResult CFRunLoopRunInMode(CFRunLoopMode mode, CFTimeInterval seconds, Boolean once) {
  REAL(CFRunLoopRunInMode);
  return real(mode, seconds / Now().scale, once);
}

static dispatch_time_t real_dispatch_time(int64_t ns) {
  REAL(dispatch_time);
  return real(DISPATCH_TIME_NOW, ns);
}

dispatch_time_t dispatch_time(dispatch_time_t when, int64_t delta) {
  REAL(dispatch_time);
  return real(when, Shorter<int64_t>(delta));
}

// Real ns that are left until a time of dispatch_time above, or -1 for one that
// isn't such a time.
static int64_t Left(dispatch_time_t when) {
  if (Now().scale == 1 || when == DISPATCH_TIME_NOW || when == DISPATCH_TIME_FOREVER ||
      static_cast<int64_t>(when) < 0) {
    return -1;
  }
  return std::max<int64_t>(0, InNanoseconds(when) - RealNow());
}

struct Later {
  int64_t date;
  dispatch_queue_t queue;
  dispatch_block_t block;
  Deadline deadline;
};

static void After(Later* later) {
  REAL(dispatch_after);
  const int64_t left = later->date - AppNow();
  if (left <= 0) {
    dispatch_async(later->queue, later->block);
    delete later;
    return;
  }
  // On a queue of the system, to call a busy one only once.
  real(real_dispatch_time(Shortest(left)), dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0),
       ^{ After(later); });
}

void dispatch_after(dispatch_time_t when, dispatch_queue_t queue, dispatch_block_t block) {
  REAL(dispatch_after);
  const int64_t left = Left(when);
  if (left < 0) {
    return real(when, queue, block);
  }
  Later* const later = new Later{AppNow() + left * Now().scale, queue, [block copy], {}};
  later->deadline.Set(later->date);
  After(later);
}

void dispatch_after_f(dispatch_time_t when, dispatch_queue_t queue, void* context,
                      dispatch_function_t work) {
  dispatch_after(when, queue, ^{ work(context); });
}

intptr_t dispatch_semaphore_wait(dispatch_semaphore_t semaphore, dispatch_time_t when) {
  REAL(dispatch_semaphore_wait);
  const int64_t left = Left(when);
  if (left < 0) {
    return real(semaphore, when);
  }
  intptr_t result = 1;
  Until(left * Now().scale, [&](int64_t ns) {
    result = real(semaphore, real_dispatch_time(ns));
    return result == 0;
  });
  return result;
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

CVReturn CVDisplayLinkStart(CVDisplayLinkRef link) {
  REAL(CVDisplayLinkStart);
  const CVReturn result = real(link);
  if (result == kCVReturnSuccess && Now().process) {
    ++Now().process->links;
  }
  return result;
}

CVReturn CVDisplayLinkStop(CVDisplayLinkRef link) {
  REAL(CVDisplayLinkStop);
  const CVReturn result = real(link);
  if (result == kCVReturnSuccess && Now().process) {
    --Now().process->links;
  }
  return result;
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
    period.timeValue *= Now().frames;
  }
  return period;
}

double CGDisplayModeGetRefreshRate(CGDisplayModeRef mode) {
  REAL(CGDisplayModeGetRefreshRate);
  return real(mode) / Now().frames;
}

// A process that starts works from before it exists.
static int Spawn(decltype(&posix_spawn) real, pid_t* pid, const char* path,
                 const posix_spawn_file_actions_t* actions, const posix_spawnattr_t* attributes,
                 char* const argv[], char* const envp[]) {
  bool child = false;
  for (char* const* argument = argv; Now().scale != 1 && *argument; ++argument) {
    child |= !strncmp(*argument, "--type=", 7) && strcmp(*argument, "--type=crashpad-handler");
  }
  if (!child) {
    return real(pid, path, actions, attributes, argv, envp);
  }
  Page& page = *Now().page;
  ++page.starting;
  pid_t started = 0;
  const int result = real(&started, path, actions, attributes, argv, envp);
  if (!result) {
    Enter(page, started);
    if (pid) {
      *pid = started;
    }
  }
  --page.starting;
  return result;
}

int posix_spawn(pid_t* pid, const char* path, const posix_spawn_file_actions_t* actions,
                const posix_spawnattr_t* attributes, char* const argv[], char* const envp[]) {
  REAL(posix_spawn);
  return Spawn(real, pid, path, actions, attributes, argv, envp);
}

int posix_spawnp(pid_t* pid, const char* path, const posix_spawn_file_actions_t* actions,
                 const posix_spawnattr_t* attributes, char* const argv[], char* const envp[]) {
  REAL(posix_spawnp);
  return Spawn(real, pid, path, actions, attributes, argv, envp);
}

// The system's asks which library calls it, and looks through every name in the
// program for that.
int __cxa_atexit(void (*)(void*), void*, void*);
extern void* __dso_handle;
int atexit(void (*function)()) {
  return __cxa_atexit([](void* f) { reinterpret_cast<void (*)()>(f)(); },
                      reinterpret_cast<void*>(function), &__dso_handle);
}

// For the tests (chrome_control_test.mm).

// Time stands still from a StopTestClock(true) to its StopTestClock(false).
void StopTestClock(bool stop) {
  if (Now().scale == 1) {
    return;
  }
  Page& page = *Now().page;
  if (stop) {
    if (!page.stops++) {
      // A little later than now, which another thread may just have read.
      page.stopped = AppNow() + 100'000;
    }
  } else if (!--page.stops) {
    page.ahead = page.stopped - RealNow();
    page.stopped = 0;
  }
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
    {"_pthread_cond_timedwait_relative_np",
     reinterpret_cast<void*>(&pthread_cond_timedwait_relative_np)},
    {"_dispatch_time", reinterpret_cast<void*>(&dispatch_time)},
    {"_dispatch_after", reinterpret_cast<void*>(&dispatch_after)},
    {"_dispatch_after_f", reinterpret_cast<void*>(&dispatch_after_f)},
    {"_dispatch_semaphore_wait", reinterpret_cast<void*>(&dispatch_semaphore_wait)},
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

// Counts the links that a process lets run.
void CountLinks(Class type) {
  static char counted;
  const auto count = ^(id link, bool runs) {
    if (!!objc_getAssociatedObject(link, &counted) != runs) {
      objc_setAssociatedObject(link, &counted, runs ? @YES : nil, OBJC_ASSOCIATION_RETAIN);
      Now().process->links += runs ? 1 : -1;
    }
  };
  Method pause = class_getInstanceMethod(type, @selector(setPaused:));
  auto set = reinterpret_cast<void (*)(id, SEL, BOOL)>(method_getImplementation(pause));
  method_setImplementation(pause, imp_implementationWithBlock(^(id self, BOOL paused) {
                             set(self, @selector(setPaused:), paused);
                             count(self, !paused);
                           }));
  Method end = class_getInstanceMethod(type, @selector(invalidate));
  auto invalidate = reinterpret_cast<void (*)(id, SEL)>(method_getImplementation(end));
  method_setImplementation(end, imp_implementationWithBlock(^(id self) {
                             count(self, false);
                             invalidate(self, @selector(invalidate));
                           }));
}

// Why the clock doesn't run ahead.
enum Why { kWaits, kDraws, kStopped, kStarts, kBrowser, kMessage, kRuns, kWhys };
constexpr const char* kNames[] = {"waits",   "draws",    "stopped", "others",
                                  "browser", "messages", "unseen"};

// Blind spot: a thread that waits for the disk or for a service of macOS doesn't
// run. If it also isn't the browser's main thread, then nothing here tells that
// it is at work, and a timer that time runs ahead to can beat it. With
// TANGENT_TEST_CLOCK_STATS, Blocked counts how often a thread waits for the disk
// when time reaches a timer that way. A wait for a service looks like any other.
Why Look(const Clock& clock) {
  const Page& page = *clock.page;
  if (page.stops) {
    return kStopped;
  }
  if (page.starting) {
    return kStarts;
  }
  // Whatever the browser's main thread does outside of its run loop is work,
  // also when it waits there for macOS and nothing here runs.
  if (!CFRunLoopIsWaiting(CFRunLoopGetMain())) {
    return kBrowser;
  }
  // What one thread sends arrives at the next a little later.
  if (RealNow() - page.message.load(std::memory_order_acquire) < 300'000) {
    return kMessage;
  }
  // A frame is on its way or was just here.
  bool draws = RealNow() - page.frame.load(std::memory_order_relaxed) < 25'000'000;
  for (const Process& process : page.processes) {
    const pid_t pid = process.pid;
    if (pid <= 0) {
      continue;
    }
    if (!process.started) {
      return kStarts;
    }
    draws |= process.links > 0;
    // Threads that run or are ready to, whatever they are for. The one that
    // asks is one of the browser's.
    proc_taskinfo info;
    if (proc_pidinfo(pid, PROC_PIDTASKINFO, 0, &info, sizeof(info)) == sizeof(info) &&
        info.pti_numrunning > (pid == getpid())) {
      return kRuns;
    }
  }
  return draws ? kDraws : kWaits;
}

bool Blocked(const Page& page) {
  for (const Process& process : page.processes) {
    uint64_t threads[256];
    const int size = process.pid > 0 ? proc_pidinfo(process.pid, PROC_PIDLISTTHREADS, 0, threads,
                                                    sizeof(threads))
                                     : 0;
    for (int i = 0; i < size / static_cast<int>(sizeof(threads[0])); ++i) {
      proc_threadinfo info;
      if (proc_pidinfo(process.pid, PROC_PIDTHREADINFO, threads[i], &info, sizeof(info)) ==
              sizeof(info) &&
          info.pth_run_state == TH_STATE_UNINTERRUPTIBLE) {
        return true;
      }
    }
  }
  return false;
}

// Forgets the processes that ended.
void Bury(const Clock& clock) {
  for (Process& process : clock.page->processes) {
    const pid_t pid = process.pid;
    proc_bsdinfo info;
    if (pid <= 0 || &process == clock.process ||
        (proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, &info, sizeof(info)) == sizeof(info) &&
         info.pbi_status != SZOMB)) {
      continue;
    }
    for (Due& due : clock.page->due) {
      if (due.pid == pid) {
        due.date = 0;
        due.pid = 0;
      }
    }
    process.pid = 0;
  }
}

// Lets time pass faster while nobody works. It looks once in a real
// millisecond, so a Mac without time for this thread has none for the others'
// work either: then the clock is no faster than that work.
void* Drive(void*) {
  constexpr int64_t kStep = 1'000'000;
  REAL(nanosleep);
  pthread_setname_np("TangentTestClock");
  const Clock& clock = Now();
  Page& page = *clock.page;
  const int64_t begin = RealNow(), app_begin = AppNow();
  int64_t buried = begin, last = begin, spent[kWhys] = {};
  int timers = 0, blind = 0;
  int stats = -1;
  if (const char* const folder = getenv(kStats)) {
    stats = open([NSString stringWithFormat:@"%s/%d", folder, getpid()].UTF8String,
                 O_WRONLY | O_CREAT | O_TRUNC, 0600);
  }
  while (true) {
    const timespec step = Time(kStep);
    real(&step, nullptr);
    Why why = Look(clock);
    for (int i = 0; i < 3 && why > kStarts; ++i) {
      // macOS wakes threads together. One that only looked whether its time has
      // come is done by now.
      const timespec moment = Time(100'000);
      real(&moment, nullptr);
      why = Look(clock);
    }
    if (why == kWaits || why == kDraws) {
      // To the end of the next wait and no further. One that is over has its
      // thread on the way, or none that listens.
      const int64_t app = AppNow();
      const int64_t most = kStep * ((why == kDraws ? clock.frames : clock.scale) - 1);
      int64_t ahead = most;
      for (int i = 0; i < page.dues; ++i) {
        if (const int64_t date = page.due[i].date; date > app - 20'000'000) {
          ahead = std::min(ahead, std::max<int64_t>(date - app, 0));
        }
      }
      if (stats >= 0 && ahead && ahead < most) {
        ++timers;
        blind += Blocked(page);
      }
      page.ahead += ahead;
    }
    const int64_t now = RealNow();
    Remember(now);
    spent[why] += now - last;
    if (now - buried > 20'000'000) {
      Bury(clock);
      if (stats >= 0) {
        NSMutableString* line = [NSMutableString stringWithFormat:@"real %.3f app %.3f",
                                 (now - begin) / 1e9, (AppNow() - app_begin) / 1e9];
        for (int i = 0; i < kWhys; ++i) {
          [line appendFormat:@" %s %.3f", kNames[i], spent[i] / 1e9];
        }
        [line appendFormat:@" timers %d blind %d\n", timers, blind];
        pwrite(stats, line.UTF8String, line.length, 0);
      }
      buried = now;
    }
    last = now;
  }
  return nullptr;
}

__attribute__((constructor)) void Start() {
  if (Now().scale == 1) {
    return;
  }
  CFRunLoopObserverRef observer = CFRunLoopObserverCreateWithHandler(
      nullptr, kCFRunLoopBeforeWaiting | kCFRunLoopAfterWaiting, true, LONG_MIN,
      ^(CFRunLoopObserverRef, CFRunLoopActivity activity) {
        if (activity == kCFRunLoopBeforeWaiting) {
          Now().process->started = true;
        } else {
          before_wake = Now().page->message;
          GotMessage();
        }
      });
  CFRunLoopAddObserver(CFRunLoopGetMain(), observer, kCFRunLoopCommonModes);
  if (Now().drives) {
    ahead_at_start = Ahead();
    pthread_t driver;
    pthread_create(&driver, nullptr, &Drive, nullptr);
    // Only the browser opens the interface.
    _dyld_register_func_for_add_image(&Redirect);
  }
  Class link = NSClassFromString(@"CADisplayLink");
  Convert(link, @selector(timestamp), [](double stamp) {
    SawFrame();
    return Converted(stamp);
  });
  Convert(link, @selector(targetTimestamp), &Converted);
  CountLinks(link);
  Convert(link, @selector(duration), [](double time) { return time * Now().frames; });
  for (SEL interval : {@selector(minimumRefreshInterval), @selector(maximumRefreshInterval)}) {
    Convert(NSScreen.class, interval, [](double time) { return time * Now().frames; });
  }
  // An event is stamped by the system, or by a test with the system's uptime.
  // One that the app made carries the app's own time already.
  Convert(NSEvent.class, @selector(timestamp), [](double time) {
    return time > RealNow() / 1e9 + 0.5 ? time : time + AheadAt(time * 1e9) / 1e9;
  });
}

}  // namespace
