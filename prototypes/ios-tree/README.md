# Does an iOS app's accessibility tree build inside the app?

A throwaway experiment. It stays on its branch and is never merged.

`SwiftUIApp` and `UIKitApp` show the seven screens of `examples/checkout` with
fixed contents. Nothing of Spul is in them. Each screen is read three ways:

- `public`: `tree.m`, loaded as `../ios-injection` loads its library, walks
  UIKit's public accessibility API.
- `snapshot`: the same library calls `_accessibilityUserTestingSnapshot`, a
  private method that makes a snapshot of an app for tests.
- the test agent: `Host.swift`, an XCUITest, takes a snapshot from outside, in
  an app that has no library.

An app builds no tree until accessibility is on. That switch belongs to the
whole machine, so the library leaves it alone and answers this one app's
question with yes. The first reading is made with it off, to show that.

`trees.py` turns the three into the same plain nodes and compares role, name,
value, enabled, selected and frame. XCUITest does not tell a heading from other
text, so neither does the comparison.

It passes when, on every screen of both apps, one of the two readings from
inside matches the test agent's.
