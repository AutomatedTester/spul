package dev.spul.checkout

import okhttp3.HttpUrl
import okhttp3.OkHttpClient

/** The cart service, the only one the app talks to. */
class Shop(private val client: OkHttpClient, val url: HttpUrl)
