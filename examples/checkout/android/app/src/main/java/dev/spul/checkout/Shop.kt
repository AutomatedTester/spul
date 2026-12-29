package dev.spul.checkout

import android.net.Uri
import kotlinx.coroutines.CancellableContinuation
import kotlinx.coroutines.suspendCancellableCoroutine
import okhttp3.Call
import okhttp3.Callback
import okhttp3.HttpUrl
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.Response
import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject
import java.io.IOException
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException

data class Product(val sku: String, val name: String, val cents: Long)
data class Card(val id: Long, val brand: String, val last4: String, val expiry: String, val expired: Boolean)
data class Line(val sku: String, val name: String, val quantity: Int, val cents: Long)
data class Discount(val code: String, val percent: Int, val cents: Long)

data class Cart(
    val id: Long,
    val code: String?,
    /** Why the code is not applied, when it is not. */
    val refusal: String?,
    val lines: List<Line>,
    val subtotal: Long,
    val discount: Discount?,
    val vat: Long,
    val total: Long,
)

data class Order(val number: Long, val total: Long, val brand: String, val last4: String, val email: String)

/** The shop answered, and said no. */
class Refused(val error: String, message: String) : Exception(message)

/** The cart service, the only one the app talks to. */
class Shop(private val client: OkHttpClient, val url: HttpUrl) {
    suspend fun products(): List<Product> = ask("GET", "api/products").getJSONArray("products").map {
        Product(it.getString("sku"), it.getString("name"), it.getLong("unit_cents"))
    }

    suspend fun cards(): List<Card> = ask("GET", "api/cards").getJSONArray("cards").map {
        Card(it.getLong("id"), it.getString("brand"), it.getString("last4"), it.getString("expiry"), it.getBoolean("expired"))
    }

    suspend fun newCart(): Cart = cart(ask("POST", "api/carts"))

    suspend fun cart(id: Long): Cart = cart(ask("GET", "api/carts/$id"))

    suspend fun setQuantity(cart: Long, sku: String, quantity: Int): Cart =
        cart(ask("PUT", "api/carts/$cart/items/${Uri.encode(sku)}", JSONObject().put("quantity", quantity)))

    suspend fun applyCode(cart: Long, code: String): Cart = cart(ask("PUT", "api/carts/$cart/code", JSONObject().put("code", code)))

    suspend fun removeCode(cart: Long): Cart = cart(ask("DELETE", "api/carts/$cart/code"))

    suspend fun pay(cart: Long, card: Long): Order {
        val order = ask("POST", "api/carts/$cart/checkout", JSONObject().put("card", card)).getJSONObject("order")
        val with = order.getJSONObject("card")
        return Order(
            order.getLong("number"),
            order.getLong("total_cents"),
            with.getString("brand"),
            with.getString("last4"),
            order.getJSONObject("email").getString("to"),
        )
    }

    private suspend fun ask(method: String, path: String, body: JSONObject? = null): JSONObject {
        val json = body?.toString()?.toByteArray()?.toRequestBody("application/json".toMediaType())
        val sent = json ?: if (method == "GET" || method == "DELETE") null else ByteArray(0).toRequestBody()
        val request = Request.Builder().url(checkNotNull(url.resolve(path))).method(method, sent).build()
        val (status, text) = client.newCall(request).answer()
        val answer = try {
            JSONObject(text)
        } catch (e: JSONException) {
            throw IOException("the shop's answer was not JSON (status $status)", e)
        }
        if (status !in 200..299) throw Refused(answer.optString("error"), explain(answer))
        return answer
    }

    private fun cart(answer: JSONObject): Cart {
        val cart = answer.getJSONObject("cart")
        val quote = cart.getJSONObject("quote")
        return Cart(
            id = cart.getLong("id"),
            code = if (cart.isNull("code")) null else cart.getString("code"),
            refusal = cart.optJSONObject("code_refused")?.let(::explain),
            lines = quote.getJSONArray("lines").map { Line(it.getString("sku"), it.getString("name"), it.getInt("quantity"), it.getLong("line_cents")) },
            subtotal = quote.getLong("subtotal_cents"),
            discount = quote.optJSONObject("discount")?.let { Discount(it.getString("code"), it.getInt("percent"), it.getLong("cents")) },
            vat = quote.getLong("tax_cents"),
            total = quote.getLong("total_cents"),
        )
    }
}

private fun <T> JSONArray.map(of: (JSONObject) -> T): List<T> = (0 until length()).map { of(getJSONObject(it)) }

/** The status and body of the answer to a call. */
private suspend fun Call.answer(): Pair<Int, String> = suspendCancellableCoroutine { waiting: CancellableContinuation<Pair<Int, String>> ->
    waiting.invokeOnCancellation { cancel() }
    enqueue(object : Callback {
        override fun onFailure(call: Call, e: IOException) = waiting.resumeWithException(e)

        override fun onResponse(call: Call, response: Response) {
            val answer = try {
                response.use { it.code to it.body!!.string() }
            } catch (e: IOException) {
                return waiting.resumeWithException(e)
            }
            waiting.resume(answer)
        }
    })
}
