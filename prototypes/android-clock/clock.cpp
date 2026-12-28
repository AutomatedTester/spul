// The stand-in for a clock probe: an agent in a debuggable app. Time in the app
// stands still, and moves only when the computer says so. It puts functions of
// its own behind the native methods where Java reads a clock or waits for one.
#include <android/log.h>
#include <jni.h>
#include <pthread.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <time.h>
#include <unistd.h>

#include <algorithm>
#include <atomic>
#include <cerrno>
#include <cstddef>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <map>
#include <mutex>
#include <set>
#include <string>
#include <vector>

#define LOG(...) __android_log_print(ANDROID_LOG_INFO, "spul-clock", __VA_ARGS__)
constexpr int64_t MS = 1000000, FRAME = 1000000000 / 60;

static JavaVM *vm;
static int64_t mono0, boot0, wall0;
static std::atomic<int64_t> moved{0};

static int64_t real(clockid_t c) { timespec t; clock_gettime(c, &t); return t.tv_sec * 1000000000LL + t.tv_nsec; }

// The runtime's own housekeeping keeps the real time: it gives up on work that
// seems to take too long.
static bool ours() {
  static thread_local int known = -1;
  if (known < 0) {
    char name[17] = "";
    pthread_getname_np(pthread_self(), name, sizeof name);
    known = !(strstr(name, "Daemon") || strstr(name, "Finalizer") || strstr(name, "ReferenceQueue") || strstr(name, "Jit thread") ||
              strstr(name, "Signal Catcher") || !strcmp(name, "spul-clock") || !strcmp(name, "spul-frames"));
  }
  return known;
}
static int64_t mono() { return ours() ? mono0 + moved : real(CLOCK_MONOTONIC); }
static int64_t boot() { return ours() ? boot0 + moved : real(CLOCK_BOOTTIME); }
static int64_t wall() { return ours() ? wall0 + moved : real(CLOCK_REALTIME); }

// ---- reading it. These take no arguments, so it does not matter to them which
// of the ways that ART calls a native method is used.
static jlong mono_ms() { return mono() / MS; }
static jlong mono_ns() { return mono(); }
static jlong boot_ms() { return boot() / MS; }
static jlong boot_ns() { return boot(); }
static jlong wall_ms() { return wall() / MS; }
static jlong wall_us() { return wall() / 1000; }

// ---- waiting for it
enum Kind { LOOPER, PARKED, MONITOR };
struct Wait { Kind kind; int64_t due; jlong queue; jobject of; };
static std::mutex lock;
static std::map<int64_t, Wait> waits;
static int64_t next_id = 1;
static std::map<jlong, bool> loopers;  // whether each is waiting in its poll
static std::map<std::string, int> held, escaped;
struct Frame { jobject receiver; int64_t due; jlong looper; };
static std::map<jlong, Frame> frames;  // who draws, and when it wants to: 0 for not

// Freed by the thread that moves the clock, once it can no longer be using them.
// No call into Java is made while holding `lock`: that could wait for the
// garbage collector, which could be waiting for a thread that wants `lock`.
static std::vector<jobject> trash;
static void drop(jobject o) { std::lock_guard<std::mutex> l(lock); trash.push_back(o); }
static thread_local jlong my_looper = 0;

static void tally(std::map<std::string, int> &d, const char *what) { std::lock_guard<std::mutex> l(lock); d[what]++; }
static int64_t add(Wait w) { std::lock_guard<std::mutex> l(lock); waits[next_id] = w; return next_id++; }
static void remove(int64_t id) { std::lock_guard<std::mutex> l(lock); waits.erase(id); }

static void (*poll_once)(JNIEnv *, jobject, jlong, jint);
static void (*wake)(JNIEnv *, jclass, jlong);
static void my_poll_once(JNIEnv *env, jobject queue, jlong ptr, jint timeout) {
  if (!ours()) return poll_once(env, queue, ptr, timeout);
  my_looper = ptr;
  int64_t id = 0;
  if (timeout > 0) {
    tally(held, "a message of a Handler");
    // Handlers count in whole milliseconds.
    id = add({LOOPER, ((mono0 + moved) / MS + timeout) * MS - mono0, ptr, nullptr});
  }
  { std::lock_guard<std::mutex> l(lock); loopers[ptr] = timeout != 0; }
  poll_once(env, queue, ptr, timeout > 0 ? -1 : timeout);
  { std::lock_guard<std::mutex> l(lock); loopers[ptr] = false; if (id) waits.erase(id); }
}
static void (*destroy)(JNIEnv *, jclass, jlong);
static void my_destroy(JNIEnv *env, jclass c, jlong ptr) {
  { std::lock_guard<std::mutex> l(lock); loopers.erase(ptr); }
  destroy(env, c, ptr);
}

struct Parker { void (*park)(JNIEnv *, jobject, jboolean, jlong); };
static Parker parkers[2];
template <int N> static void my_park(JNIEnv *env, jobject unsafe, jboolean absolute, jlong time) {
  if (!ours() || (!absolute && time == 0)) return parkers[N].park(env, unsafe, absolute, time);
  int64_t due = absolute ? time * MS - wall0 : moved + time;
  if (due <= moved) return;
  static jclass thread = (jclass)env->NewGlobalRef(env->FindClass("java/lang/Thread"));
  static jmethodID current = env->GetStaticMethodID(thread, "currentThread", "()Ljava/lang/Thread;");
  jobject me = env->NewGlobalRef(env->CallStaticObjectMethod(thread, current));
  tally(held, "a parked thread");
  int64_t id = add({PARKED, due, 0, me});
  parkers[N].park(env, unsafe, false, 0);
  remove(id);
  drop(me);
}

static void (*object_wait)(JNIEnv *, jobject, jlong, jint);
static void wait_on(JNIEnv *env, jobject o, int64_t ns, const char *what) {
  tally(held, what);
  jobject of = env->NewGlobalRef(o);
  int64_t id = add({MONITOR, moved + ns, 0, of});
  object_wait(env, o, 0, 0);
  remove(id);
  drop(of);
}
static void my_wait(JNIEnv *env, jobject o, jlong ms, jint ns) {
  if (!ours() || (ms == 0 && ns == 0)) return object_wait(env, o, ms, ns);
  wait_on(env, o, ms * MS + ns, "Object.wait");
}
static void (*thread_sleep)(JNIEnv *, jclass, jobject, jlong, jint);
static void my_sleep(JNIEnv *env, jclass c, jobject on, jlong ms, jint ns) {
  if (!ours()) return thread_sleep(env, c, on, ms, ns);
  wait_on(env, on, ms * MS + ns, "Thread.sleep");  // its caller holds the lock on `on`
}

// ---- frames
static void (*schedule_vsync)(JNIEnv *, jclass, jlong);
static jclass choreographer;
static jmethodID get_instance, dispatch_vsync;
static jfieldID its_receiver, receiver_ptr;
static void my_schedule_vsync(JNIEnv *env, jclass c, jlong ptr) {
  {
    std::lock_guard<std::mutex> l(lock);
    auto f = frames.find(ptr);
    if (f != frames.end()) { if (!f->second.due) f->second.due = (moved / FRAME + 1) * FRAME; return; }
  }
  jobject mine = env->CallStaticObjectMethod(choreographer, get_instance);
  if (env->ExceptionCheck()) env->ExceptionClear();
  jobject receiver = mine ? env->GetObjectField(mine, its_receiver) : nullptr;
  if (!receiver || env->GetLongField(receiver, receiver_ptr) != ptr) {
    tally(escaped, "frames of something other than this thread's Choreographer");
    return schedule_vsync(env, c, ptr);
  }
  tally(held, "frames of a Choreographer");
  jobject kept = env->NewGlobalRef(receiver);
  std::lock_guard<std::mutex> l(lock);
  frames[ptr] = {kept, (moved / FRAME + 1) * FRAME, my_looper};
}

// ---- moving it

// Whether every looper waits again, and all that was woken has gone on.
static bool rest(const std::set<int64_t> &woken) {
  int calm = 0;
  for (int i = 0; i < 20000; i++) {
    bool busy = false;
    {
      std::lock_guard<std::mutex> l(lock);
      for (auto &q : loopers) busy |= !q.second;
      for (int64_t id : woken) busy |= waits.count(id) > 0;
      for (auto &w : waits) busy |= w.second.kind == LOOPER && w.second.due <= moved;
    }
    calm = busy ? 0 : calm + 1;
    if (calm > 3) return true;
    usleep(100);
  }
  return false;
}
static int frame_count;
static std::mutex moving;
static void draw(JNIEnv *env, const std::vector<Frame> &them) {
  for (const Frame &f : them) env->CallVoidMethod(f.receiver, dispatch_vsync, (jlong)(mono0 + moved), (jlong)0, (jint)++frame_count);
  if (env->ExceptionCheck()) { env->ExceptionDescribe(); env->ExceptionClear(); }
}
// Those that want a frame by now. Whoever is about to be woken counts as busy
// until it waits again. With `lock` held.
static std::vector<Frame> take_frames(int64_t by) {
  std::vector<Frame> them;
  for (auto &f : frames)
    if (f.second.due && f.second.due <= by) {
      f.second.due = 0;
      if (loopers.count(f.second.looper)) loopers[f.second.looper] = false;
      them.push_back(f.second);
    }
  return them;
}
// While the clock stands still the screen is still drawn, at the time it is.
// Otherwise an app's first screen would wait for the clock.
static void *stand_still(void *) {
  JNIEnv *env;
  JavaVMAttachArgs args = {JNI_VERSION_1_6, "spul-frames", nullptr};
  vm->AttachCurrentThreadAsDaemon(&env, &args);
  for (;;) {
    usleep(16667);
    std::lock_guard<std::mutex> m(moving);
    std::vector<Frame> them;
    { std::lock_guard<std::mutex> l(lock); them = take_frames(INT64_MAX); }
    draw(env, them);
    if (!them.empty()) rest({});
  }
}
static int advance(JNIEnv *env, int64_t to) {
  std::lock_guard<std::mutex> m(moving);
  int fired = 0;
  std::vector<jobject> old;
  { std::lock_guard<std::mutex> l(lock); old.swap(trash); }
  for (jobject o : old) env->DeleteGlobalRef(o);
  static jclass object = (jclass)env->NewGlobalRef(env->FindClass("java/lang/Object"));
  static jmethodID notify_all = env->GetMethodID(object, "notifyAll", "()V");
  static jclass support = (jclass)env->NewGlobalRef(env->FindClass("java/util/concurrent/locks/LockSupport"));
  static jmethodID unpark = env->GetStaticMethodID(support, "unpark", "(Ljava/lang/Thread;)V");
  for (;;) {
    int64_t due = INT64_MAX;
    std::set<int64_t> woken;
    std::vector<Wait> wakes;
    std::vector<Frame> draws;
    {
      std::lock_guard<std::mutex> l(lock);
      for (auto &w : waits) due = std::min(due, w.second.due);
      for (auto &f : frames) if (f.second.due) due = std::min(due, f.second.due);
      if (due > to) break;
      if (due > moved) moved = due;
      for (auto &w : waits)
        if (w.second.due <= moved) {
          woken.insert(w.first);
          if (w.second.kind == LOOPER) loopers[w.second.queue] = false;
          wakes.push_back(w.second);
        }
      if (wakes.empty()) draws = take_frames(moved);
    }
    for (Wait &w : wakes) {
      if (w.kind == LOOPER) wake(env, nullptr, w.queue);
      if (w.kind == PARKED) env->CallStaticVoidMethod(support, unpark, w.of);
      if (w.kind == MONITOR) { env->MonitorEnter(w.of); env->CallVoidMethod(w.of, notify_all); env->MonitorExit(w.of); }
      fired++;
    }
    draw(env, draws);
    if (!rest(woken)) {
      tally(escaped, "something woken that did not come to rest");
      std::lock_guard<std::mutex> l(lock);
      for (int64_t id : woken) waits.erase(id);
    }
  }
  moved = to;
  rest({});
  return fired;
}

static std::string json(const std::map<std::string, int> &d) {
  std::string s = "{";
  for (auto &e : d) s += (s.size() > 1 ? "," : "") + ("\"" + e.first + "\":") + std::to_string(e.second);
  return s + "}";
}
static void *serve(void *) {
  JNIEnv *env;
  JavaVMAttachArgs args = {JNI_VERSION_1_6, "spul-clock", nullptr};
  vm->AttachCurrentThreadAsDaemon(&env, &args);
  int server = socket(AF_UNIX, SOCK_STREAM, 0);
  sockaddr_un at = {.sun_family = AF_UNIX};
  strcpy(at.sun_path + 1, "spul-clock");
  if (bind(server, (sockaddr *)&at, offsetof(sockaddr_un, sun_path) + 1 + strlen("spul-clock")) || listen(server, 1)) { LOG("cannot listen: %s", strerror(errno)); return nullptr; }
  for (;;) {
    int s = accept(server, nullptr, nullptr);
    if (s < 0) return nullptr;
    FILE *f = fdopen(s, "r");
    char line[128];
    while (fgets(line, sizeof line, f)) {
      int fired = 0;
      if (!strncmp(line, "to ", 3)) fired = advance(env, atoll(line + 3));
      std::string reply;
      {
        std::lock_guard<std::mutex> l(lock);
        reply = "{\"moved_s\":" + std::to_string(moved / 1e9) + ",\"fired\":" + std::to_string(fired) + ",\"frames\":" + std::to_string(frame_count) +
                ",\"waiting\":" + std::to_string(waits.size()) + ",\"held\":" + json(held) + ",\"escaped\":" + json(escaped) + "}\n";
      }
      write(s, reply.data(), reply.size());
    }
    fclose(f);
  }
}

// ---- putting it in place

// What a native method calls now. ART keeps it in the method itself, after its
// class, flags and two indexes.
static void *behind(JNIEnv *env, jclass c, const char *name, const char *sig, bool is_static) {
  jmethodID m = is_static ? env->GetStaticMethodID(c, name, sig) : env->GetMethodID(c, name, sig);
  if (!m) { env->ExceptionClear(); return nullptr; }
  jobject reflected = env->ToReflectedMethod(c, m, is_static);
  jclass executable = env->FindClass("java/lang/reflect/Executable");
  jfieldID art = env->GetFieldID(executable, "artMethod", "J");
  if (!art) { env->ExceptionClear(); return nullptr; }
  return *(void **)(env->GetLongField(reflected, art) + 16);
}
static void put(JNIEnv *env, const char *of, const char *name, const char *sig, void *mine, void **theirs = nullptr, bool is_static = true) {
  jclass c = env->FindClass(of);
  if (!c) { env->ExceptionClear(); LOG("no class %s", of); tally(escaped, (std::string("no class ") + of).c_str()); return; }
  std::string what = std::string(of) + "." + name + sig;
  if (theirs) {
    *theirs = behind(env, c, name, sig, is_static);
    if (!*theirs) { LOG("no method %s", what.c_str()); tally(escaped, ("no method " + what).c_str()); return; }
  }
  JNINativeMethod m = {name, sig, mine};
  if (env->RegisterNatives(c, &m, 1)) { env->ExceptionClear(); LOG("not replaced: %s", what.c_str()); tally(escaped, ("not replaced: " + what).c_str()); }
  else LOG("replaced %s", what.c_str());
}

extern "C" JNIEXPORT jint JNICALL Agent_OnAttach(JavaVM *jvm, char *, void *) {
  // Android attaches the agent twice as the app starts, from two linker
  // namespaces, so each copy has variables of its own. One clock is enough.
  if (getenv("SPUL_CLOCK")) return JNI_OK;
  setenv("SPUL_CLOCK", "1", 1);
  vm = jvm;
  JNIEnv *env;
  if (vm->GetEnv((void **)&env, JNI_VERSION_1_6)) return JNI_ERR;
  mono0 = real(CLOCK_MONOTONIC);
  boot0 = real(CLOCK_BOOTTIME);
  wall0 = real(CLOCK_REALTIME) / MS * MS;

  choreographer = (jclass)env->NewGlobalRef(env->FindClass("android/view/Choreographer"));
  get_instance = env->GetStaticMethodID(choreographer, "getInstance", "()Landroid/view/Choreographer;");
  its_receiver = env->GetFieldID(choreographer, "mDisplayEventReceiver", "Landroid/view/Choreographer$FrameDisplayEventReceiver;");
  if (env->ExceptionCheck()) { env->ExceptionDescribe(); env->ExceptionClear(); }
  jclass receiver = env->FindClass("android/view/DisplayEventReceiver");
  receiver_ptr = env->GetFieldID(receiver, "mReceiverPtr", "J");
  if (env->ExceptionCheck()) { env->ExceptionDescribe(); env->ExceptionClear(); }
  dispatch_vsync = env->GetMethodID(receiver, "dispatchVsync", "(JJI)V");
  if (env->ExceptionCheck()) { env->ExceptionDescribe(); env->ExceptionClear(); }

  put(env, "java/lang/System", "nanoTime", "()J", (void *)mono_ns);
  put(env, "java/lang/System", "currentTimeMillis", "()J", (void *)wall_ms);
  put(env, "android/os/SystemClock", "uptimeMillis", "()J", (void *)mono_ms);
  put(env, "android/os/SystemClock", "uptimeNanos", "()J", (void *)mono_ns);
  put(env, "android/os/SystemClock", "elapsedRealtime", "()J", (void *)boot_ms);
  put(env, "android/os/SystemClock", "elapsedRealtimeNanos", "()J", (void *)boot_ns);
  put(env, "android/os/SystemClock", "currentTimeMicro", "()J", (void *)wall_us);
  wake = (void (*)(JNIEnv *, jclass, jlong))behind(env, env->FindClass("android/os/MessageQueue"), "nativeWake", "(J)V", true);
  if (wake) {
    put(env, "android/os/MessageQueue", "nativeDestroy", "(J)V", (void *)my_destroy, (void **)&destroy);
    put(env, "android/os/MessageQueue", "nativePollOnce", "(JI)V", (void *)my_poll_once, (void **)&poll_once, false);
  } else tally(escaped, "no way to wake a looper");
  put(env, "jdk/internal/misc/Unsafe", "park", "(ZJ)V", (void *)my_park<0>, (void **)&parkers[0].park, false);
  put(env, "sun/misc/Unsafe", "park", "(ZJ)V", (void *)my_park<1>, (void **)&parkers[1].park, false);
  put(env, "java/lang/Object", "wait", "(JI)V", (void *)my_wait, (void **)&object_wait, false);
  if (object_wait) put(env, "java/lang/Thread", "sleep", "(Ljava/lang/Object;JI)V", (void *)my_sleep, (void **)&thread_sleep);
  if (its_receiver && receiver_ptr && dispatch_vsync)
    put(env, "android/view/DisplayEventReceiver", "nativeScheduleVsync", "(J)V", (void *)my_schedule_vsync, (void **)&schedule_vsync);
  else tally(escaped, "frames");
  pthread_t t;
  pthread_create(&t, nullptr, serve, nullptr);
  pthread_create(&t, nullptr, stand_still, nullptr);
  LOG("the clock stands still");
  return JNI_OK;
}
