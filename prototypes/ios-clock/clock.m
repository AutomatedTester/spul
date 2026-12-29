// The stand-in for a clock probe: time in the app stands still, and moves only
// when the Mac says so. What the app reads is virtual. Its timers wait in a
// queue here. What the system does inside itself stays on real time.
#import <CoreFoundation/CoreFoundation.h>
#import <Foundation/Foundation.h>
#import <QuartzCore/QuartzCore.h>
#import <TargetConditionals.h>
#import <arpa/inet.h>
#import <dlfcn.h>
#import <mach-o/dyld.h>
#import <mach-o/getsect.h>
#import <mach/mach_time.h>
#import <objc/message.h>
#import <objc/runtime.h>
#import <os/lock.h>
#import <pthread.h>
#import <stdatomic.h>
#import <sys/socket.h>
#import <sys/time.h>
#import <time.h>
#import <unistd.h>
#if TARGET_OS_IPHONE
#import <UIKit/UIKit.h>
#endif

#define INTERPOSE(ours, theirs)                                                    \
  __attribute__((used, section("__DATA,__interpose"))) static struct {             \
    const void *a, *b;                                                             \
  } interpose_##theirs = {(const void *)(unsigned long)&ours,                      \
                          (const void *)(unsigned long)&theirs};

// ---- where the clock is

static os_unfair_lock lock = OS_UNFAIR_LOCK_INIT;
static bool on;
// What lets touches in while the clock stands still, each to be tried alone:
// s, UIKit's update scheduler keeps the real time. It hands out touches between
// the screen's own frames, and on a clock that stands still it asks the time over
// and over, for a moment that never comes. h, the time of each touch is the
// clock's. c, frames are drawn.
static bool try_s, try_h, try_c;
static _Atomic bool moving;
static FILE *slow;  // where to say which timers took long
static mach_timebase_info_data_t base;
static uint64_t abs0, cont0, wall0;     // where the clock started: ticks, ticks, ns
static _Atomic uint64_t moved;          // how far it has moved since, in ns
static NSMutableDictionary<NSString *, NSNumber *> *escaped, *held_for;

static uint64_t ticks(uint64_t ns) { return (uint64_t)((__uint128_t)ns * base.denom / base.numer); }
static uint64_t nanos(uint64_t t) { return (uint64_t)((__uint128_t)t * base.numer / base.denom); }
// It never goes back, whoever moves it.
static void raise_to(uint64_t to) {
  uint64_t at = moved;
  while (at < to && !atomic_compare_exchange_weak(&moved, &at, to)) {}
}
static uint64_t v_abs(void) { return abs0 + ticks(moved); }
static uint64_t v_cont(void) { return cont0 + ticks(moved); }
static uint64_t v_wall(void) { return wall0 + moved; }

// The images whose own reads stay real: they wait in the kernel, or draw in
// another process, and neither knows of our clock. Their timers stay real too.
static const char *REAL_MONO[] = {"libdispatch.dylib", "CoreFoundation", "libsystem_", "QuartzCore",
                                  "libxpc.dylib", "BackBoardServices", "FrontBoardServices", "RunningBoardServices",
                                  "BoardServices", "LaunchServices", "libapp_launch_measurement.dylib",
                                  "libobjc.A.dylib", "libdyld.dylib", "IOKit", "Metal", "RenderBox",
                                  // Theirs answer the test agent, not the app: about 990 are due at 0.5 s.
                                  "AXCoreUtilities", "libAccessibility.dylib"};
static const char *REAL_WALL[] = {"libdispatch.dylib", "libsystem_", "libxpc.dylib"};
typedef struct { uintptr_t from, to; } Range;
static Range real_mono[128], real_wall[64];
static int n_mono, n_wall;
static Range uikit;
static Range quartz;  // QuartzCore, whose timers bring the screen's own frames

static void add_image(const struct mach_header *h, intptr_t slide) {
  Dl_info info;
  if (!dladdr(h, &info) || !info.dli_fname) return;
  const char *name = strrchr(info.dli_fname, '/');
  name = name ? name + 1 : info.dli_fname;
  unsigned long size = 0;
  uint8_t *text = getsegmentdata((const struct mach_header_64 *)h, "__TEXT", &size);
  Range r = {(uintptr_t)text, (uintptr_t)text + size};
  if (!strcmp(name, "QuartzCore")) quartz = r;
  if (!strcmp(name, "UIKitCore")) uikit = r;
  for (size_t i = 0; i < sizeof REAL_MONO / sizeof *REAL_MONO; i++)
    if (!strncmp(name, REAL_MONO[i], strlen(REAL_MONO[i])) && n_mono < 128) { real_mono[n_mono++] = r; break; }
  for (size_t i = 0; i < sizeof REAL_WALL / sizeof *REAL_WALL; i++)
    if (!strncmp(name, REAL_WALL[i], strlen(REAL_WALL[i])) && n_wall < 64) { real_wall[n_wall++] = r; break; }
}
static bool in(void *pc, Range *r, int n) {
  uintptr_t p = (uintptr_t)pc;
  for (int i = 0; i < n; i++) if (p >= r[i].from && p < r[i].to) return true;
  return false;
}
static bool draws(void *pc) { return in(pc, &quartz, 1); }
static NSString *image(void *pc) {
  Dl_info info;
  if (!dladdr(pc, &info) || !info.dli_fname) return @"?";
  return @(info.dli_fname).lastPathComponent;
}
static __thread const char *made_by;  // who made the timer counted last
static void tally(NSMutableDictionary *d, NSString *what, void *pc) {
  NSString *key = [NSString stringWithFormat:@"%@ < %@", what, image(pc)];
  Dl_info info;
  made_by = dladdr(pc, &info) ? info.dli_sname : NULL;
  if (in(pc, &uikit, 1) && made_by) key = [key stringByAppendingFormat:@" %s", info.dli_sname];
  os_unfair_lock_lock(&lock);
  d[key] = @([d[key] intValue] + 1);
  os_unfair_lock_unlock(&lock);
}
#define PC __builtin_return_address(0)
static bool gestures(void *pc);
#define MONO (on && !in(PC, real_mono, n_mono) && !gestures(PC))
#define WALL (on && !in(PC, real_wall, n_wall))

// ---- reading it

// Which places in UIKit read a clock, to be looked up later.
static struct { _Atomic uintptr_t pc; _Atomic int n, schedules; } sites[256];
static bool schedules(void *pc) {
  Dl_info info;
  const char *name = dladdr(pc, &info) ? info.dli_sname : NULL;
  return name && (!strncmp(name, "schedulerMode", 13) || !strncmp(name, "schedulerStep", 13) ||
                  !strncmp(name, "_UIQOSProcessing", 16) || !strncmp(name, "_UIUpdateScheduler", 18));
}
// Whether this is one of UIKit's gesture recognisers (g keeps them, and the
// timers they set, on real time).
static bool try_g;
static bool gestures(void *pc) {
  uintptr_t p = (uintptr_t)pc;
  if (!try_g || p < uikit.from || p >= uikit.to) return false;
  Dl_info info;
  const char *name = dladdr(pc, &info) ? info.dli_sname : NULL;
  return name && (strstr(name, "Gesture") || strstr(name, "Recognizer"));
}
// Whether this is UIKit's scheduler, which keeps the real time.
static bool scheduler_reads(void *pc) {
  uintptr_t p = (uintptr_t)pc;
  if (p < uikit.from || p >= uikit.to) return false;
  for (size_t i = p / 4 % 256, k = 0; k < 256; k++, i = (i + 1) % 256) {
    uintptr_t was = 0;
    if (sites[i].pc == p || atomic_compare_exchange_strong(&sites[i].pc, &was, p) || was == p) {
      sites[i].n++;
      if (!sites[i].schedules) sites[i].schedules = schedules(pc) ? 1 : gestures(pc) ? 3 : 2;
      return (try_s && sites[i].schedules == 1) || sites[i].schedules == 3;
    }
  }
  return (try_s && schedules(pc)) || gestures(pc);
}
static void say_sites(void) {
  FILE *f = getenv("SPUL_SITES") ? fopen(getenv("SPUL_SITES"), "w") : NULL;
  if (!f) return;
  for (int i = 0; i < 256; i++) {
    if (!sites[i].pc) continue;
    uint8_t *at = (uint8_t *)sites[i].pc;
    Dl_info info = {0};
    dladdr(at, &info);
    fprintf(f, "SITE %d UIKitCore+0x%lx %s ", sites[i].n, (unsigned long)(sites[i].pc - uikit.from), info.dli_sname ?: "?");
    for (int b = 0; b < 160; b++) fprintf(f, "%02x", at[b]);
    fprintf(f, "\n");
  }
  fclose(f);
}
#define REALLY scheduler_reads(PC)

static uint64_t my_abs(void) { return MONO && !REALLY ? v_abs() : mach_absolute_time(); }
static uint64_t my_cont(void) { return MONO ? v_cont() : mach_continuous_time(); }
static uint64_t my_approx(void) { return MONO ? v_abs() : mach_approximate_time(); }
static CFTimeInterval my_media(void) { return on && !REALLY ? nanos(v_abs()) / 1e9 : CACurrentMediaTime(); }
static int my_gettimeofday(struct timeval *tv, void *tz) {
  if (!WALL || !tv) return gettimeofday(tv, tz);
  uint64_t ns = v_wall();
  *tv = (struct timeval){ns / NSEC_PER_SEC, (int)(ns % NSEC_PER_SEC / 1000)};
  return 0;
}
static time_t my_time(time_t *out) {
  if (!WALL) return time(out);
  time_t t = v_wall() / NSEC_PER_SEC;
  if (out) *out = t;
  return t;
}
static bool v_clock(clockid_t id, bool wall, bool mono, uint64_t *ns) {
  switch (id) {
    case CLOCK_REALTIME: *ns = v_wall(); return wall;
    case CLOCK_MONOTONIC: case CLOCK_MONOTONIC_RAW: case CLOCK_MONOTONIC_RAW_APPROX: *ns = nanos(v_cont()); return mono;
    case CLOCK_UPTIME_RAW: case CLOCK_UPTIME_RAW_APPROX: *ns = nanos(v_abs()); return mono;
    default: return false;  // processor time is no clock of the app's
  }
}
static int my_clock_gettime(clockid_t id, struct timespec *ts) {
  uint64_t ns;
  if (!on || !v_clock(id, WALL, MONO, &ns)) return clock_gettime(id, ts);
  *ts = (struct timespec){ns / NSEC_PER_SEC, ns % NSEC_PER_SEC};
  return 0;
}
static uint64_t my_clock_ns(clockid_t id) {
  uint64_t ns;
  return on && v_clock(id, WALL, MONO, &ns) ? ns : clock_gettime_nsec_np(id);
}
static CFAbsoluteTime v_cf_now(void) {
  return on ? v_wall() / 1e9 - kCFAbsoluteTimeIntervalSince1970 : CFAbsoluteTimeGetCurrent();
}
static bool draws(void *pc);
static CFAbsoluteTime my_cf_now(void) { return draws(PC) ? CFAbsoluteTimeGetCurrent() : v_cf_now(); }
// When a touch happened. The system stamps it in real time, which is far ahead of
// a clock that stands still.
extern uint64_t IOHIDEventGetTimeStamp(CFTypeRef event) __attribute__((weak_import));
static _Atomic bool pacing;
static uint64_t my_hid_time(CFTypeRef event) { return on && try_h ? v_abs() : IOHIDEventGetTimeStamp(event); }
INTERPOSE(my_hid_time, IOHIDEventGetTimeStamp)

// Every touch comes in through a callback on this client. Ours goes first, so
// that a touch can be held before UIKit has it or any lock of its own.
extern int IOHIDEventGetType(CFTypeRef event) __attribute__((weak_import));
extern long IOHIDEventGetIntegerValue(CFTypeRef event, uint32_t field) __attribute__((weak_import));
extern CFArrayRef IOHIDEventGetChildren(CFTypeRef event) __attribute__((weak_import));
extern double IOHIDEventGetFloatValue(CFTypeRef event, uint32_t field) __attribute__((weak_import));
typedef void (*HIDCallback)(void *target, void *refcon, void *sender, CFTypeRef event);
extern void IOHIDEventSystemClientRegisterEventCallback(void *client, HIDCallback f, void *target, void *refcon) __attribute__((weak_import));
typedef struct { HIDCallback f; void *target, *refcon; } Listener;
static void fetch_event(CFTypeRef event);
static void my_hid_event(void *target, void *refcon, void *sender, CFTypeRef event) {
  Listener *l = target;
  if (pacing) fetch_event(event);
  l->f(l->target, l->refcon, sender, event);
}
static void my_hid_register(void *client, HIDCallback f, void *target, void *refcon) {
  if (!f) return IOHIDEventSystemClientRegisterEventCallback(client, f, target, refcon);
  Listener *l = malloc(sizeof *l);
  *l = (Listener){f, target, refcon};
  IOHIDEventSystemClientRegisterEventCallback(client, my_hid_event, l, NULL);
}
INTERPOSE(my_hid_register, IOHIDEventSystemClientRegisterEventCallback)
INTERPOSE(my_abs, mach_absolute_time)
INTERPOSE(my_cont, mach_continuous_time)
INTERPOSE(my_approx, mach_approximate_time)
INTERPOSE(my_media, CACurrentMediaTime)
INTERPOSE(my_gettimeofday, gettimeofday)
INTERPOSE(my_time, time)
INTERPOSE(my_clock_gettime, clock_gettime)
INTERPOSE(my_clock_ns, clock_gettime_nsec_np)
INTERPOSE(my_cf_now, CFAbsoluteTimeGetCurrent)

// ---- its timers

@interface SpulTimer : NSObject
@property uint64_t due, every, seq;  // ns since the start
@property const char *by;            // who made it
@property(strong) id of;             // the source or run loop timer, if it is one
@property(copy) void (^fire)(void);
@end
@implementation SpulTimer
@end
static NSMutableArray<SpulTimer *> *timers;
static uint64_t seq;

static void hold(uint64_t due, uint64_t every, id of, void (^fire)(void)) {
  SpulTimer *t = [SpulTimer new];
  // One that is set again for now while the clock moves would be for ever: SwiftUI
  // finds its timer a fraction of a microsecond early, and sets it again.
  if (moving && due <= moved) due = moved + 100000;
  t.due = due; t.every = every; t.of = of; t.fire = fire; t.by = made_by;
  os_unfair_lock_lock(&lock);
  t.seq = seq++;
  if (of) [timers filterUsingPredicate:[NSPredicate predicateWithBlock:^BOOL(SpulTimer *o, id b) { return o.of != of; }]];
  [timers addObject:t];
  os_unfair_lock_unlock(&lock);
}
static void drop(id of) {
  os_unfair_lock_lock(&lock);
  [timers filterUsingPredicate:[NSPredicate predicateWithBlock:^BOOL(SpulTimer *o, id b) { return o.of != of; }]];
  os_unfair_lock_unlock(&lock);
}

// A dispatch_time_t says which clock it is on in its top bits.
#define MONO_BIT (1ull << 63)
#define WALL_BITS (3ull << 62)
static dispatch_time_t my_dispatch_time(dispatch_time_t when, int64_t delta) {
  if (!MONO) return dispatch_time(when, delta);
  if (when == DISPATCH_TIME_NOW) when = v_abs();
  else if (when == DISPATCH_WALLTIME_NOW) when = (dispatch_time_t)-(int64_t)v_wall();
  else if (when == MONO_BIT) when = v_cont() | MONO_BIT;
  return dispatch_time(when, delta);
}
static dispatch_time_t my_dispatch_walltime(const struct timespec *ts, int64_t delta) {
  if (!on || ts) return dispatch_walltime(ts, delta);
  uint64_t ns = v_wall();
  struct timespec now = {ns / NSEC_PER_SEC, ns % NSEC_PER_SEC};
  return dispatch_walltime(&now, delta);
}
// When a dispatch time is, in ns since the start. Not for DISPATCH_TIME_FOREVER.
static uint64_t since_start(dispatch_time_t when) {
  int64_t ns;
  if (when == DISPATCH_TIME_NOW || when == DISPATCH_WALLTIME_NOW || when == MONO_BIT) return moved;
  if ((when & WALL_BITS) == WALL_BITS) ns = -(int64_t)when - (int64_t)wall0;
  else if (when & MONO_BIT) ns = (int64_t)nanos(when & ~MONO_BIT) - (int64_t)nanos(cont0);
  else ns = (int64_t)nanos(when) - (int64_t)nanos(abs0);
  return ns < 0 ? 0 : (uint64_t)ns;
}
static void my_after(dispatch_time_t when, dispatch_queue_t q, dispatch_block_t block) {
  if (!MONO || when == DISPATCH_TIME_FOREVER) return dispatch_after(when, q, block);
  uint64_t due = since_start(when);
  if (due <= moved) return dispatch_async(q, block);
  tally(held_for, @"dispatch_after", PC);
  hold(due, 0, nil, ^{ dispatch_async(q, block); });
}
static void my_after_f(dispatch_time_t when, dispatch_queue_t q, void *ctx, dispatch_function_t f) {
  if (!MONO || when == DISPATCH_TIME_FOREVER) return dispatch_after_f(when, q, ctx, f);
  uint64_t due = since_start(when);
  if (due <= moved) return dispatch_async_f(q, ctx, f);
  tally(held_for, @"dispatch_after_f", PC);
  hold(due, 0, nil, ^{ dispatch_async_f(q, ctx, f); });
}
static void my_set_timer(dispatch_source_t s, dispatch_time_t start, uint64_t every, uint64_t leeway) {
  if (!MONO) return dispatch_source_set_timer(s, start, every, leeway);
  if (start == DISPATCH_TIME_FOREVER) {
    drop(s);
    return dispatch_source_set_timer(s, start, every, leeway);
  }
  tally(held_for, @"dispatch_source_set_timer", PC);
  dispatch_source_set_timer(s, DISPATCH_TIME_FOREVER, DISPATCH_TIME_FOREVER, 0);
  __weak dispatch_source_t weak = s;
  hold(since_start(start), every == DISPATCH_TIME_FOREVER ? 0 : every, s, ^{
    dispatch_source_t s = weak;
    if (s && !dispatch_source_testcancel(s)) dispatch_source_set_timer(s, DISPATCH_TIME_NOW, DISPATCH_TIME_FOREVER, 0);
  });
}
INTERPOSE(my_dispatch_time, dispatch_time)
INTERPOSE(my_dispatch_walltime, dispatch_walltime)
INTERPOSE(my_after, dispatch_after)
INTERPOSE(my_after_f, dispatch_after_f)
INTERPOSE(my_set_timer, dispatch_source_set_timer)

// A wait with a limit holds a thread, so it stays real; its limit is on our
// clock, so it is put on the real one.
static dispatch_time_t real_limit(dispatch_time_t when, NSString *what, void *pc) {
  if (!on || in(pc, real_mono, n_mono) || when == DISPATCH_TIME_FOREVER || when == DISPATCH_TIME_NOW) return when;
  tally(escaped, what, pc);
  uint64_t due = since_start(when);
  return dispatch_time(DISPATCH_TIME_NOW, due > moved ? (int64_t)(due - moved) : 0);
}
static long my_sem_wait(dispatch_semaphore_t s, dispatch_time_t w) { return dispatch_semaphore_wait(s, real_limit(w, @"dispatch_semaphore_wait", PC)); }
static long my_group_wait(dispatch_group_t g, dispatch_time_t w) { return dispatch_group_wait(g, real_limit(w, @"dispatch_group_wait", PC)); }
static long my_block_wait(dispatch_block_t b, dispatch_time_t w) { return dispatch_block_wait(b, real_limit(w, @"dispatch_block_wait", PC)); }
INTERPOSE(my_sem_wait, dispatch_semaphore_wait)
INTERPOSE(my_group_wait, dispatch_group_wait)
INTERPOSE(my_block_wait, dispatch_block_wait)

static int my_nanosleep(const struct timespec *a, struct timespec *b) { if (on) tally(escaped, @"nanosleep", PC); return nanosleep(a, b); }
static int my_usleep(useconds_t us) { if (on) tally(escaped, @"usleep", PC); return usleep(us); }
static unsigned my_sleep(unsigned s) { if (on) tally(escaped, @"sleep", PC); return sleep(s); }
INTERPOSE(my_nanosleep, nanosleep)
INTERPOSE(my_usleep, usleep)
INTERPOSE(my_sleep, sleep)

// Run loop timers. They wait at a date that never comes until we make them due,
// and then their own run loop fires them.
#define NEVER 4e9  // CoreFoundation holds later dates to about this
static id due_now;
static CFAbsoluteTime due_date;
static void hold_timer(CFRunLoopRef loop, CFRunLoopTimerRef t, void *pc) {
  CFAbsoluteTime at = CFRunLoopTimerGetNextFireDate(t);
  if (!CFRunLoopTimerIsValid(t) || at >= 3e9) return;
  tally(held_for, @"run loop timer", pc);
  double ns = (at + kCFAbsoluteTimeIntervalSince1970) * 1e9 - (double)wall0;
  double every = CFRunLoopTimerGetInterval(t) * 1e9;
  // The date is a double, good to about 100 ns.
  uint64_t due = ns < 0 ? 0 : (uint64_t)(ns + 500) / 1000 * 1000;
  CFRunLoopTimerSetNextFireDate(t, NEVER);
  id timer = (__bridge id)t, l = (__bridge id)loop;
  hold(due, every > 0 ? (uint64_t)every : 0, timer, ^{
    CFRunLoopTimerRef t = (__bridge CFRunLoopTimerRef)timer;
    if (!CFRunLoopTimerIsValid(t)) return;
    CFRunLoopTimerSetNextFireDate(t, v_cf_now());
    CFRunLoopWakeUp((__bridge CFRunLoopRef)l);
    os_unfair_lock_lock(&lock);
    due_now = timer;
    due_date = CFRunLoopTimerGetNextFireDate(t);
    os_unfair_lock_unlock(&lock);
  });
}
// Whether the run loop timer made due last has fired. One that repeats is then
// put off again.
static bool timer_fired(void) {
  os_unfair_lock_lock(&lock);
  id timer = due_now;
  os_unfair_lock_unlock(&lock);
  CFRunLoopTimerRef t = (__bridge CFRunLoopTimerRef)timer;
  if (!timer) return true;
  if (CFRunLoopTimerIsValid(t)) {
    CFAbsoluteTime at = CFRunLoopTimerGetNextFireDate(t);
    if (at == due_date) return false;
    if (at < NEVER) CFRunLoopTimerSetNextFireDate(t, NEVER);
  }
  due_now = nil;
  return true;
}
static void my_add_timer(CFRunLoopRef loop, CFRunLoopTimerRef t, CFRunLoopMode mode) {
  CFRunLoopAddTimer(loop, t, mode);
  if (on && !draws(PC) && !gestures(PC)) hold_timer(loop, t, PC);
  static _Atomic int shown;
  if (on && draws(PC) && shown++ < 2)
    fprintf(stderr, "TRACE a timer of QuartzCore\n%s\n", [[NSThread callStackSymbols] componentsJoinedByString:@"\n"].UTF8String);
}
static void my_set_fire(CFRunLoopTimerRef t, CFAbsoluteTime at) {
  CFRunLoopTimerSetNextFireDate(t, at);
  if (on && !draws(PC) && !gestures(PC)) hold_timer(CFRunLoopGetMain(), t, PC);
}
static void my_invalidate(CFRunLoopTimerRef t) { drop((__bridge id)t); CFRunLoopTimerInvalidate(t); }
INTERPOSE(my_add_timer, CFRunLoopAddTimer)
INTERPOSE(my_set_fire, CFRunLoopTimerSetNextFireDate)
INTERPOSE(my_invalidate, CFRunLoopTimerInvalidate)

// Calls inside CoreFoundation do not pass through the above, so the timers and
// dates it makes for Objective-C are caught at their methods.
static void swap(Class c, SEL s, id (^with)(IMP old)) {
  Method m = class_getInstanceMethod(c, s);
  if (!m) { NSLog(@"spul clock: no %@", NSStringFromSelector(s)); return; }
  method_setImplementation(m, imp_implementationWithBlock(with(method_getImplementation(m))));
}
static void catch_objc(void) {
  Class timer = object_getClass(NSTimer.class), date = object_getClass(NSDate.class);
  swap(timer, @selector(scheduledTimerWithTimeInterval:target:selector:userInfo:repeats:), ^id(IMP old) {
    return ^(id c, NSTimeInterval i, id t, SEL s, id u, BOOL r) {
      id made = ((id(*)(id, SEL, NSTimeInterval, id, SEL, id, BOOL))old)(c, @selector(scheduledTimerWithTimeInterval:target:selector:userInfo:repeats:), i, t, s, u, r);
      hold_timer(CFRunLoopGetCurrent(), (__bridge CFRunLoopTimerRef)made, PC);
      return made; }; });
  swap(timer, @selector(scheduledTimerWithTimeInterval:repeats:block:), ^id(IMP old) {
    return ^(id c, NSTimeInterval i, BOOL r, id b) {
      id made = ((id(*)(id, SEL, NSTimeInterval, BOOL, id))old)(c, @selector(scheduledTimerWithTimeInterval:repeats:block:), i, r, b);
      hold_timer(CFRunLoopGetCurrent(), (__bridge CFRunLoopTimerRef)made, PC);
      return made; }; });
  swap(timer, @selector(scheduledTimerWithTimeInterval:invocation:repeats:), ^id(IMP old) {
    return ^(id c, NSTimeInterval i, id v, BOOL r) {
      id made = ((id(*)(id, SEL, NSTimeInterval, id, BOOL))old)(c, @selector(scheduledTimerWithTimeInterval:invocation:repeats:), i, v, r);
      hold_timer(CFRunLoopGetCurrent(), (__bridge CFRunLoopTimerRef)made, PC);
      return made; }; });
  swap(date, @selector(timeIntervalSinceReferenceDate), ^id(IMP old) { return ^NSTimeInterval(id c) { return v_cf_now(); }; });
  swap(date, @selector(date), ^id(IMP old) { return ^(id c) { return [c dateWithTimeIntervalSinceReferenceDate:v_cf_now()]; }; });
}

// ---- moving it

#if TARGET_OS_IPHONE
#include "screen.m"
#else
static uint64_t next_frame(void) { return UINT64_MAX; }
static void draw_frame(void) {}
static void screen_starts(void) {}
static void screen_moved(void) {}
#endif

// Lets what a timer began on the main thread and on others come to rest.
static int rest(void) {
  bool fired = false;
  int i = 0;
  for (; i < 3 || (!fired && i < 200); i++) {
    dispatch_sync(dispatch_get_main_queue(), ^{ CFRunLoopWakeUp(CFRunLoopGetMain()); });
    usleep(2000);
    fired = timer_fired();
  }
  if (!fired) {  // its run loop is not running in a mode the timer is in
    tally(escaped, @"a timer that did not fire", (void *)rest);
    due_now = nil;
  }
  return i;
}
// While the clock stands still the screen is still drawn, at the time it is, so
// that a first screen or a touch does not wait for the clock.
static void *stand_still(void *unused) {
  static _Atomic bool waits;
  for (;;) {
    usleep(16667);
    if (moving || waits) continue;
    waits = true;
    dispatch_async(dispatch_get_main_queue(), ^{ if (!moving) draw_frame(); waits = false; });
  }
}
static _Atomic uint64_t settled;  // the time by which every timer due has run
static int advance_to(uint64_t to) {
  moving = true;
  int fired = 0;
  for (;;) {
    os_unfair_lock_lock(&lock);
    SpulTimer *next = nil;
    for (SpulTimer *t in timers)
      if (t.due <= to && (!next || t.due < next.due || (t.due == next.due && t.seq < next.seq))) next = t;
    if (next && next.every) next.due += next.every;
    else if (next) [timers removeObject:next];
    uint64_t due = next ? next.due - next.every : UINT64_MAX;
    os_unfair_lock_unlock(&lock);
    uint64_t frame = next_frame();
    if (frame <= to && frame < due) {
      if (next && next.every) next.due -= next.every;
      else if (next) { os_unfair_lock_lock(&lock); [timers addObject:next]; os_unfair_lock_unlock(&lock); }
      raise_to(frame);
      dispatch_sync(dispatch_get_main_queue(), ^{ screen_moved(); draw_frame(); });
      continue;
    }
    if (!next) break;
    raise_to(due);
    uint64_t from = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
    NSString *what = slow ? [NSString stringWithFormat:@"%@ made by %s", next.of ? CFBridgingRelease(CFCopyDescription((__bridge CFTypeRef)next.of)) : @"a block", next.by ?: "?"] : nil;
    dispatch_sync(dispatch_get_main_queue(), ^{ screen_moved(); next.fire(); });
    uint64_t took = clock_gettime_nsec_np(CLOCK_UPTIME_RAW) - from;
    int tries = rest();
    fired++;
    uint64_t all = clock_gettime_nsec_np(CLOCK_UPTIME_RAW) - from;
    if (slow && all > 100000000)
      fprintf(slow, "at %.4f: %.0f ms (%.0f until the main thread had it, %d tries) %s\n", due / 1e9, all / 1e6, took / 1e6, tries, what.UTF8String);
  }
  raise_to(to);
  dispatch_sync(dispatch_get_main_queue(), ^{ screen_moved(); });
  rest();
  settled = to;
  moving = false;
  return fired;
}

// While a touch is under way the clock keeps pace with the real one. It is also
// never behind the touch: a finger that was down for 60 ms was so for the app.
static _Atomic bool still = true;
static _Atomic int touches;  // how many there have been
static _Atomic int waiting;
static _Atomic bool by_touch;
// While a touch is under way its own times move the clock, so that how fast the
// app or the computer is makes no difference to how long the touch was.
static _Atomic uint64_t down, down_at, allowed, last_stamp, handed_on, last_real;
static _Atomic int touch_seen;
static _Atomic bool finger;
static void *keep_pace(void *unused) {
  for (;;) @autoreleasepool {
    if (!pacing) { still = true; usleep(1000); continue; }
    still = false;
    uint64_t from = moved, real = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
    while (pacing) @autoreleasepool {
      uint64_t now = clock_gettime_nsec_np(CLOCK_UPTIME_RAW), to = from + now - real;
      // From before the first touch until a moment after the last.
      if (by_touch && (touch_seen != touches || finger || waiting || now - last_real < 150000000)) { to = touch_seen == touches ? allowed : moved; from = moved > to ? moved : to; real = now; }
      if (to > settled) advance_to(to);
      usleep(1000);
    }
  }
  return NULL;
}
// A touch is held, on the thread that fetches it, until the clock has come as
// far as the touch has and the timers due by then have run. A finger that is
// down for 3 s is so for the app, however slow the app is.
static double fetch_times[3];  // begin, commit and deadline, as UIKit last had them
static _Atomic int fetched, sent;
static __weak id fetcher;
static void look_at_fetcher(void) {
  id f = fetcher;
  SEL s[] = {NSSelectorFromString(@"beginTimeForTouchEvents"), NSSelectorFromString(@"commitTimeForTouchEvents"), NSSelectorFromString(@"deadlineTimeForTouchEvents")};
  for (int i = 0; i < 3; i++)
    fetch_times[i] = [f respondsToSelector:s[i]] ? ((double (*)(id, SEL))objc_msgSend)(f, s[i]) : -1;
}
static NSMutableDictionary *ways;  // which ways UIKit takes an event in: method -> times, and the first stack
static void passed(NSString *what) {
  what = [what stringByAppendingString:NSThread.isMainThread ? @" (main)" : @" (other)"];
  os_unfair_lock_lock(&lock);
  bool first = !ways[what];
  ways[what] = @([ways[what] intValue] + 1);
  os_unfair_lock_unlock(&lock);
  if (!first || !slow) return;
  fprintf(slow, "WAY %s\n%s\n", what.UTF8String, [[NSThread callStackSymbols] componentsJoinedByString:@"\n"].UTF8String);
}
static NSMutableDictionary *not_handed_on;
// Where each finger of an event is. The event itself can be a hand, and says
// nothing of where: its fingers are events of their own under it.
static NSArray *fingers(CFTypeRef event) {
  uint32_t field = 11 << 16;
  NSMutableArray *all = [NSMutableArray array];
  NSArray *under = (__bridge NSArray *)IOHIDEventGetChildren(event);
  for (id e in [@[(__bridge id)event] arrayByAddingObjectsFromArray:under ?: @[]]) {
    CFTypeRef one = (__bridge CFTypeRef)e;
    if (IOHIDEventGetType(one) == 11)
      [all addObject:@[@(IOHIDEventGetIntegerValue(one, field | 9)), @(IOHIDEventGetFloatValue(one, field)), @(IOHIDEventGetFloatValue(one, field | 1))]];
  }
  return all;
}
static void fetch_event(CFTypeRef event) {
  if (NSThread.isMainThread) return;
  uint64_t stamp = nanos(IOHIDEventGetTimeStamp(event));
  int type = IOHIDEventGetType(event);
  fetched++;
  passed([NSString stringWithFormat:@"a HID event of type %d", type]);
  if (type != 11) return;  // no touch
  // A finger that rests on the screen sends the same again some 60 times a
  // second. Only what changes something waits, or they would queue up.
  static NSArray *before;
  NSArray *now = fingers(event);
  bool is_down = [now.lastObject[0] boolValue];
  bool changes = touch_seen != touches || ![now isEqual:before];
  before = now;
  passed([NSString stringWithFormat:@"a touch, %s, %s", is_down ? "down" : "up", changes ? "changed" : "the same"]);
  if (!changes) {
    last_real = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
    return;
  }
  waiting++;
  if (touch_seen != touches) {
    down = last_stamp = stamp; handed_on = 0; down_at = allowed = moved; finger = true; last_real = clock_gettime_nsec_np(CLOCK_UPTIME_RAW); touch_seen = touches;
  } else if (stamp > last_stamp) {
    // The app has the one before first.
    // Not every one is handed on, so this waits only while the app is busy.
    for (int i = 0; pacing && handed_on < last_stamp && i < 40; i++) {
      dispatch_sync(dispatch_get_main_queue(), ^{});
      usleep(1000);
    }
    if (handed_on < last_stamp) tally(not_handed_on, @"a touch", (void *)fetch_event);
    allowed = down_at + (stamp - down);
    while (pacing && settled < allowed) usleep(500);
    last_stamp = stamp;
  }
  last_real = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
  waiting--;
}
static void follow_touches(void) {
  ways = [NSMutableDictionary dictionary];
  not_handed_on = [NSMutableDictionary dictionary];
  Class fetch = NSClassFromString(@"UIEventFetcher"), env = NSClassFromString(@"UIEventEnvironment");
  if (slow) for (Class c in @[fetch, env]) {
    unsigned n = 0;
    Method *m = class_copyMethodList(c, &n);
    for (unsigned k = 0; k < n; k++) fprintf(slow, "METHOD %s %s %s\n", class_getName(c), sel_getName(method_getName(m[k])), method_getTypeEncoding(m[k]));
    free(m);
  }
  swap(NSClassFromString(@"UIApplication"), @selector(sendEvent:), ^id(IMP old) {
    return ^(id app, id event) {
      sent++;
      passed(@"sendEvent:");
      bool touch = [[event valueForKey:@"type"] intValue] == 0, still_down = false;
      if (touch) for (id t in [event valueForKey:@"allTouches"]) {
        int phase = [[t valueForKey:@"phase"] intValue];
        still_down |= phase != 3 && phase != 4;
      }
      uint64_t stamp = (uint64_t)([[event valueForKey:@"timestamp"] doubleValue] * 1e9);
      ((void (*)(id, SEL, id))old)(app, @selector(sendEvent:), event);
      if (touch) { finger = still_down; handed_on = stamp + 1000; } }; });
}

static void *listen_to_mac(void *unused) {
  @autoreleasepool {
    const char *port = getenv("SPUL_PORT");
    struct sockaddr_in to = {.sin_family = AF_INET, .sin_port = htons((uint16_t)atoi(port ?: "0"))};
    to.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    int s = socket(AF_INET, SOCK_STREAM, 0);
    if (connect(s, (struct sockaddr *)&to, sizeof to)) { NSLog(@"spul clock: cannot connect"); return NULL; }
    FILE *f = fdopen(s, "r+");
    setvbuf(f, NULL, _IONBF, 0);
    char line[256];
    while (fgets(line, sizeof line, f)) @autoreleasepool {
      int fired = 0;
      if (!strncmp(line, "to ", 3)) fired = advance_to(strtoull(line + 3, NULL, 10));
      if (!strncmp(line, "run", 3)) { by_touch = strncmp(line, "run on", 6); touches++; still = false; pacing = true; }
      if (!strncmp(line, "stop", 4)) {
        // Only once the finger is up: the rest of a touch is not the next one's.
        for (int i = 0; by_touch && i < 10000 && (touch_seen == touches ? finger || waiting || clock_gettime_nsec_np(CLOCK_UPTIME_RAW) - last_real < 300000000 : i < 3000); i++) usleep(1000);
        while (waiting) usleep(500);
        pacing = false; while (!still) usleep(500); }
      if (!strncmp(line, "sites", 5)) say_sites();
      bool frames = next_frame() != UINT64_MAX;
      look_at_fetcher();
      os_unfair_lock_lock(&lock);
      NSMutableArray *dues = [NSMutableArray array];
      [timers filterUsingPredicate:[NSPredicate predicateWithBlock:^BOOL(SpulTimer *t, id b) {
        return ![t.of isKindOfClass:NSTimer.class] || [t.of isValid]; }]];
      for (SpulTimer *t in timers) [dues addObject:@(t.due / 1e9)];
      NSDictionary *state = @{@"moved_s": @(moved / 1e9), @"fired": @(fired), @"pending": dues,
                              @"fetched": @(fetched), @"ways": [ways copy] ?: @{}, @"not_handed_on": [not_handed_on copy] ?: @{}, @"sent": @(sent), @"now_real": @(CACurrentMediaTime()), @"now": @(nanos(v_abs()) / 1e9),
                              @"touch_begin": @(fetch_times[0]), @"touch_commit": @(fetch_times[1]), @"touch_deadline": @(fetch_times[2]),
                              @"escaped": [escaped copy], @"held": [held_for copy], @"frames": @(frames)};
      os_unfair_lock_unlock(&lock);
      NSMutableData *d = [[NSJSONSerialization dataWithJSONObject:state options:0 error:nil] mutableCopy];
      [d appendBytes:"\n" length:1];
      write(s, d.bytes, d.length);
    }
  }
  return NULL;
}

__attribute__((constructor)) static void start(void) {
  if (!getenv("SPUL_PORT")) return;
  @autoreleasepool {
    timers = [NSMutableArray array];
    escaped = [NSMutableDictionary dictionary];
    held_for = [NSMutableDictionary dictionary];
    mach_timebase_info(&base);
    _dyld_register_func_for_add_image(add_image);
    abs0 = mach_absolute_time();
    cont0 = mach_continuous_time();
    wall0 = clock_gettime_nsec_np(CLOCK_REALTIME) / 1000 * 1000;
    catch_objc();
    screen_starts();
    int (*cycle)(void) = (int (*)(void))dlsym(RTLD_DEFAULT, "_UIUpdateCycleEnabled");
    fprintf(stderr, "UIKit's update cycle: %d\n", cycle ? cycle() : -1);
    const char *try = getenv("SPUL_TRY") ?: "s";
    try_h = strchr(try, 'h'); try_c = strchr(try, 'c'); try_s = strchr(try, 's'); try_g = strchr(try, 'g');
    on = true;
    pthread_t t;
    if (try_c) pthread_create(&t, NULL, stand_still, NULL);
    pthread_create(&t, NULL, listen_to_mac, NULL);
    pthread_create(&t, NULL, keep_pace, NULL);
    if (getenv("SPUL_SLOW") && (slow = fopen(getenv("SPUL_SLOW"), "w"))) setvbuf(slow, NULL, _IOLBF, 0);
    follow_touches();
  }
}
