# Can an Android app's clock be taken over?

A throwaway experiment. It stays on its branch and is never merged.

`clock.cpp` is the stand-in for a clock probe: an agent that Android attaches to
a debuggable app as it starts (`am start --attach-agent-bind`), with no change
to the app. Time in the app stands still and moves only when the computer says
so. The agent puts its own functions behind the native methods where Java meets
time:

- what reads a clock: `System` and `SystemClock`.
- `MessageQueue.nativePollOnce`, where every `Handler` waits.
- `Unsafe.park`, `Object.wait` and `Thread.sleep`, under thread pools, `Timer`
  and coroutines off the main thread.
- `DisplayEventReceiver.nativeScheduleVsync`, where every `Choreographer` asks
  for a frame. As the clock moves, frames come 60 times in each virtual second.
  While it stands still they come too, all at the same time, so that a first
  screen is drawn.

These are not public, so a new Android can move them. The runner lets the
emulator's apps use hidden methods (`hidden_api_policy`).

The app knows nothing of this. It sets off each way of using time, in views, in
Compose and in coroutines, and writes down when it was called back. `run.py`
runs it twice:

1. on real time, due in 3 seconds: every case has to work.
2. on the clock, due in 30 seconds: nothing may happen in 3 real seconds, nor
   before its time as the clock moves, and each case has to read 30 seconds on
   four clocks when it is called. Half way, a linear animation has to be half
   way.

It passes when every case does. Those named `extra` are for information:
`AlarmManager` waits in another process.
