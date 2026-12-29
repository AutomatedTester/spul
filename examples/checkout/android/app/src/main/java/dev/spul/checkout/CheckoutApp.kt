package dev.spul.checkout

import android.app.Application
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.OkHttpClient

class CheckoutApp : Application() {
    val client = OkHttpClient()
    var shop = Shop(client, BuildConfig.SHOP.toHttpUrl())
}
