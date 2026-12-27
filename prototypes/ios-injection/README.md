# Can a library be loaded into an iOS simulator app at launch?

A throwaway experiment. It stays on its branch and is never merged.

`run.py` builds two small apps, one in SwiftUI and one in UIKit, with nothing
of Spul in them, and a library that is the stand-in for a probe. On each iOS
version the machine has, it launches each app twice in a new simulator:

1. as it is. Nothing may report: this shows that the reports below come from
   the library and not from the app.
2. with `DYLD_INSERT_LIBRARIES` set for the app alone. The library has to
   report from inside the app, over a socket to the Mac with the token it was
   given: once before the app starts, and once when the app is on screen, with
   the windows it can see.

It passes when both apps do both on every iOS version it was asked for. An iOS
version the machine lacks is no answer, and fails too. The results, with how
long the simulator took to boot, install and launch, are in `results.json` and
the job's summary.
