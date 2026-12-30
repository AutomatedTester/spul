package dev.spul.checkout

import android.content.Context
import android.content.SharedPreferences
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import okhttp3.Dispatcher
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Protocol
import okhttp3.Response
import okhttp3.ResponseBody.Companion.toResponseBody
import okio.Buffer
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import org.junit.runner.RunWith
import java.io.IOException

/** What the checkout does with the shop's answers, in whatever order people press its buttons. */
@RunWith(AndroidJUnit4::class)
class CheckoutModelTest {
    /** The shop's answers to come, by request: a status and a body. A request with none is not answered at all. */
    private val answers = mutableMapOf(
        "GET /api/products" to (200 to """{"products":[{"sku":"MUG","name":"Enamel mug","unit_cents":1200}]}"""),
        "GET /api/cards" to (200 to """{"cards":[{"id":1,"brand":"Visa","last4":"4242","expiry":"12/2030","expired":false}]}"""),
        "POST /api/carts" to (201 to cart(1)),
        "PUT /api/carts/1/items/MUG" to (200 to cart(1, mugs = 1)),
        "POST /api/carts/1/checkout" to (201 to ORDER),
    )
    private val asked = mutableListOf<String>()
    private val sent = mutableListOf<String>()

    /** Requests under way. Each is answered when a test says so. */
    private val waiting = mutableListOf<Runnable>()
    private var hold = false

    private val saved: SharedPreferences =
        ApplicationProvider.getApplicationContext<Context>().getSharedPreferences("test", Context.MODE_PRIVATE)

    private fun open(): CheckoutModel {
        val requests = object : AtOnce() {
            override fun execute(work: Runnable) {
                if (hold) waiting += work else work.run()
            }
        }
        val client = OkHttpClient.Builder().dispatcher(Dispatcher(requests)).addInterceptor { chain ->
            val asks = "${chain.request().method} ${chain.request().url.encodedPath}"
            asked += asks
            sent += Buffer().also { chain.request().body?.writeTo(it) }.readUtf8()
            val (status, body) = answers[asks] ?: throw IOException("no route")
            Response.Builder().request(chain.request()).protocol(Protocol.HTTP_1_1).code(status).message("")
                .body(body.toResponseBody("application/json".toMediaType())).build()
        }.build()
        return CheckoutModel(Shop(client, "http://shop.test/".toHttpUrl()), saved)
    }

    /** Answers what is under way, and what is asked for because of it. */
    private fun answer() {
        while (waiting.isNotEmpty()) waiting.removeAt(0).run()
    }

    private fun CheckoutModel.addMug() = add(state.products.single())
    private fun CheckoutModel.chooseVisa() = choose(state.cards.single())

    @Test fun aCardChosenBeforeAnAnswerComesStaysChosen() {
        val checkout = open()
        hold = true
        checkout.addMug()
        checkout.chooseVisa()
        waiting.single().run()
        assertEquals(1L, checkout.state.card)
        assertEquals(1, checkout.state.cart!!.lines.single().quantity)
    }

    @Test fun aSecondTapOnPayDoesNothing() {
        val checkout = open()
        checkout.addMug()
        checkout.chooseVisa()
        hold = true
        checkout.pay()
        checkout.pay()
        answer()
        assertEquals(1001L, checkout.state.order?.number)
        assertNull(checkout.state.problem)
        assertEquals(1, asked.count { it == "POST /api/carts/1/checkout" })
    }

    @Test fun aChangeTappedAfterPayLeavesTheConfirmation() {
        val checkout = open()
        checkout.addMug()
        checkout.chooseVisa()
        hold = true
        checkout.pay()
        checkout.addMug()
        answer()
        assertEquals(1001L, checkout.state.order?.number)
        assertNull(checkout.state.problem)
        assertEquals("POST /api/carts/1/checkout", asked.last())
    }

    @Test fun onlyTheTotalThatWasShownIsPaid() {
        val checkout = open()
        checkout.addMug()
        checkout.chooseVisa()
        hold = true
        answers["PUT /api/carts/1/items/MUG"] = 200 to cart(1, mugs = 2)
        checkout.addMug()
        checkout.pay()
        answer()
        assertNull(checkout.state.order)
        assertEquals(2, checkout.state.cart!!.lines.single().quantity)
        checkout.pay()
        answer()
        assertEquals(1001L, checkout.state.order?.number)
    }

    @Test fun nothingIsPaidAfterAChangeThatFailed() {
        val checkout = open()
        checkout.addMug()
        checkout.chooseVisa()
        hold = true
        answers["PUT /api/carts/1/items/MUG"] = 502 to """{"error":"pricing_unavailable"}"""
        checkout.addMug()
        checkout.pay()
        answer()
        assertNull(checkout.state.order)
        assertEquals("Prices are unavailable just now. Try again in a moment.", checkout.state.problem)
        checkout.pay()
        answer()
        assertEquals(1001L, checkout.state.order?.number)
    }

    @Test fun aProblemStaysWhenWhatWasTappedAfterItWorks() {
        val checkout = open()
        hold = true
        checkout.addMug()
        checkout.applyCode("WELCOME10")
        answers -= "PUT /api/carts/1/items/MUG"
        answers["PUT /api/carts/1/code"] = 200 to cart(1)
        answer()
        assertEquals("PUT /api/carts/1/code", asked.last())
        assertEquals("The checkout could not reach the shop: no route", checkout.state.problem)
    }

    @Test fun twoTapsOnAddAreTwoOfTheProduct() {
        val checkout = open()
        hold = true
        checkout.addMug()
        checkout.addMug()
        answer()
        assertEquals(listOf("""{"quantity":1}""", """{"quantity":2}"""), sent.takeLast(2))
    }

    @Test fun twoTapsOnTryAgainStartOneCart() {
        val products = answers.remove("GET /api/products")!!
        val checkout = open()
        answers["GET /api/products"] = products
        hold = true
        checkout.start()
        assertNull("the checkout is loading again", checkout.state.problem)
        checkout.start()
        answer()
        assertEquals(1L, checkout.state.cart?.id)
        assertEquals(1, asked.count { it == "POST /api/carts" })
        assertNull(checkout.state.problem)
    }

    @Test fun twoTapsOnStartANewOrderStartOneCart() {
        val checkout = open()
        checkout.addMug()
        checkout.chooseVisa()
        checkout.pay()
        answers["POST /api/carts"] = 201 to cart(2)
        hold = true
        checkout.startOver()
        checkout.startOver()
        answer()
        assertEquals(2L, checkout.state.cart?.id)
        assertEquals(2, asked.count { it == "POST /api/carts" })
    }

    @Test fun aCartIsRememberedUntilItIsPaidFor() {
        val checkout = open()
        assertEquals(1L, saved.getLong("cart", 0))
        checkout.addMug()
        checkout.chooseVisa()
        checkout.pay()
        assertEquals(0L, saved.getLong("cart", 0))
    }

    @Test fun aRememberedCartThatIsGoneIsReplaced() {
        saved.edit().putLong("cart", 7).commit()
        answers["GET /api/carts/7"] = 404 to """{"error":"unknown_cart"}"""
        val checkout = open()
        assertEquals(1L, checkout.state.cart?.id)
        assertNull(checkout.state.problem)
    }

    @Test fun aCartPaidForElsewhereIsReplaced() {
        val checkout = open()
        checkout.chooseVisa()
        answers["PUT /api/carts/1/items/MUG"] = 409 to """{"error":"cart_closed"}"""
        answers["POST /api/carts"] = 201 to cart(2)
        checkout.addMug()
        assertEquals("That cart has already been paid for, so this is a new one.", checkout.state.problem)
        assertEquals(2L, checkout.state.cart?.id)
        assertNull(checkout.state.card)
    }

    @Test fun aProblemGoesWithTheNextChangeThatWorks() {
        val checkout = open()
        answers -= "PUT /api/carts/1/items/MUG"
        checkout.addMug()
        assertEquals("The checkout could not reach the shop: no route", checkout.state.problem)
        answers["PUT /api/carts/1/items/MUG"] = 200 to cart(1, mugs = 1)
        checkout.addMug()
        assertNull(checkout.state.problem)
    }

    @Test fun aProblemGoesWithThePayment() {
        val checkout = open()
        checkout.chooseVisa()
        checkout.addMug()
        answers["POST /api/carts/1/checkout"] = 503 to """{"error":"pricing_unavailable"}"""
        checkout.pay()
        assertEquals("Prices are unavailable just now. Try again in a moment.", checkout.state.problem)
        answers["POST /api/carts/1/checkout"] = 201 to ORDER
        checkout.pay()
        assertNull(checkout.state.problem)
        assertEquals(1001L, checkout.state.order?.number)
    }

    @Test fun aNewOrderHasNoCardChosen() {
        val checkout = open()
        checkout.addMug()
        checkout.chooseVisa()
        checkout.pay()
        answers["POST /api/carts"] = 201 to cart(2)
        checkout.startOver()
        assertNull(checkout.state.order)
        assertNull(checkout.state.card)
        assertEquals(2L, checkout.state.cart?.id)
    }

    @Test fun aRefusalAtTheStartIsReadAsTheWebClientHasIt() {
        answers["GET /api/products"] = 503 to """{"error":"pricing_unavailable"}"""
        assertEquals("The checkout could not start: pricing_unavailable", open().state.problem)
    }

    @Test fun aStartThatFailedCanBeTriedAgain() {
        val products = answers.remove("GET /api/products")!!
        val checkout = open()
        assertEquals("The checkout could not start: no route", checkout.state.problem)
        answers["GET /api/products"] = products
        checkout.start()
        assertNull(checkout.state.problem)
        assertEquals(1L, checkout.state.cart?.id)
    }

    @Test fun aProductsCodeIsOneStepOfAnAddress() {
        answers["GET /api/products"] = 200 to """{"products":[{"sku":"A/B?","name":"Enamel mug","unit_cents":1200}]}"""
        open().addMug()
        assertEquals("PUT /api/carts/1/items/A%2FB%3F", asked.last())
    }

    private companion object {
        const val ORDER = """{"order":{"number":1001,"total_cents":1440,"card":{"brand":"Visa","last4":"4242"},"email":{"to":"sam@example.com"}}}"""

        fun cart(id: Int, mugs: Int = 0): String {
            val lines = if (mugs == 0) "" else """{"sku":"MUG","name":"Enamel mug","quantity":$mugs,"line_cents":${1200 * mugs}}"""
            return """{"cart":{"id":$id,"code":null,"code_refused":null,"quote":{"lines":[$lines],"subtotal_cents":0,"discount":null,"tax_cents":0,"total_cents":0}}}"""
        }
    }
}
