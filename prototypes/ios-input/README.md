# Does a touch land while the app's clock stands still?

A throwaway experiment. It stays on its branch and is never merged.

`TapApp` has things to touch, in UIKit and in SwiftUI, and writes down each
touch. Nothing of Spul is in it. The clock is `../ios-clock/clock.m`, loaded
into the app and never moved unless a touch does not land. `Host.swift` is an
XCUITest that touches the app from outside, in three ways:

- `direct`: hands the touch to the system with the private calls that XCUITest
  itself uses, and asks nothing of the app.
- `tap, not waiting`: `XCUIElement.tap()`, with XCUITest's wait for an app at
  rest switched off.
- `tap`: `XCUIElement.tap()` as it is, on one button only, because the wait can
  take minutes. The app always has something turning, so it is never at rest.

A touch that has not landed after a second gets the app's clock moved, a tenth
of a second at a time, to see how much of it the touch needs. Touches that hold
or repeat are expected to need some: that is what they are timed by.

`direct` runs on real time first. A touch that does not land there says nothing
about the clock. It passes when every touch that lands on real time also lands
at once with the clock stopped.

This cannot be tried on Mac Catalyst: mouse events given to the app's window
did not land reliably on real time either.
