package dev.spul.checkout

import android.graphics.Bitmap
import androidx.test.platform.app.InstrumentationRegistry
import okhttp3.OkHttpClient
import java.io.File

/** A device makes no request on its main thread. [CheckoutRule] knows when the answer is dealt with. */
fun client(): OkHttpClient = OkHttpClient()

/** Keeps a picture of the screen, which Gradle fetches (`app/build/outputs/connected_android_test_additional_output`). */
fun picture(name: String) {
    val folder = InstrumentationRegistry.getArguments().getString("additionalTestOutputDir") ?: return
    val screen = InstrumentationRegistry.getInstrumentation().uiAutomation.takeScreenshot() ?: return
    File(folder, "$name.png").outputStream().use { screen.compress(Bitmap.CompressFormat.PNG, 100, it) }
}
