package dev.spul.checkout

import android.app.Application
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.OkHttpClient

class CheckoutApp : Application() {
    var shop = Shop(OkHttpClient(), BuildConfig.SHOP.toHttpUrl())
}
