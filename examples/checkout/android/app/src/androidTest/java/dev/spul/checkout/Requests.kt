package dev.spul.checkout

import okhttp3.OkHttpClient

/** A device makes no request on its main thread. [CheckoutRule] knows when the answer is dealt with. */
fun client(): OkHttpClient = OkHttpClient()
