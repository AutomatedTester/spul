# The checkout on Android

The checkout's web client (`../web`) again, as a native app: the same words,
the same requests to the cart service, and an element of the same role and
name for each thing a test asks for. It has two buttons that the web client
does not: "View receipt", which asks the shop for the order, and "Try again"
when the checkout could not start. The checkout itself is in Jetpack
Compose. The screen that confirms an order is made of Views
(`res/layout/order.xml`), and its receipt is a web page in a `WebView`
(`assets/receipt.html`), which asks the shop for the order itself.

Nothing in it is for Spul.

It needs a JDK, 17 to 23, and the Android SDK with platform 36, at
`ANDROID_HOME`.

```sh
./gradlew :app:testDebugUnitTest             # the tests, on this machine
./gradlew :app:connectedDebugAndroidTest     # the shared ones and the receipt's, on a device or emulator
./gradlew :app:installDebug                  # the app
./gradlew :app:installDebug -Pshop=http://192.168.1.20:4001   # with the cart service somewhere else
```

The app talks to `http://10.0.2.2:4001`, which in an emulator is port 4001 of
the machine that runs it. Start the cart service there with `PORT=4001`, as
[../README.md](../README.md) says. Only a debug build may talk to a shop
without a certificate.

## The tests

`src/test` has what the checkout does when buttons are pressed before the shop
has answered. `src/sharedTest` is the web client's suite (`../suite`) on this app. It runs
both on this machine, in Robolectric, and on a device. The web client's tapes
(`../tapes`) answer it, so a request that the web client does not make fails
the test with its name. After the tapes are recorded again, run these too.

Elements are found by role and name, and nothing waits or tries again: a step
is over once the checkout has no work left.
