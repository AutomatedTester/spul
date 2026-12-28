# How much of an iOS app's time can be taken over?

A throwaway experiment. It stays on its branch and is never merged.

`clock.m` is the stand-in for a clock probe, loaded as `../ios-injection` loads
its own. Time in the app stands still and moves only when the Mac says so.

- What the app reads (`Date`, `ContinuousClock`, `DispatchTime`,
  `CACurrentMediaTime` and the C functions under them) is replaced with
  `__interpose`. The libraries that wait in the kernel or draw in another
  process keep the real time.
- Its timers wait in a queue of ours: dispatch timers, run loop timers and
  `Task.sleep`, which is a dispatch timer underneath.
- Display links run 60 times in each virtual second, except the one that fetches
  touches. Each window's layer is all
  but stopped at our time, so Core Animation draws what belongs to it.
- The timers that bring QuartzCore the screen's own frames stay real. On iOS,
  UIKit draws and lays out in an update cycle that they start, so a screen can
  appear while the clock stands still. Mac Catalyst has no such cycle, so a
  pass there does not show that this works.
- A blocking wait, such as `sleep`, holds a real thread. It is counted by name
  as escaped.

`UIKitApp` and `SwiftUIApp` know nothing of this. Each sets off every way of
using time in `Cases.swift` and on its own screen, and writes down when it was
called back. `run.py` runs each app twice in a new simulator:

1. on real time, due in 3 seconds: every case has to work.
2. on the clock, due in 30 seconds: nothing may happen in 3 real seconds, nor
   before its time as the clock moves, and each case has to read 30 seconds on
   three clocks when it is called. Half way, a linear animation has to be half
   way.

It passes when every case does. Those named `extra` are for information.
