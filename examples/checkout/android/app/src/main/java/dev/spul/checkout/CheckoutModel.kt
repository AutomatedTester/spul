package dev.spul.checkout

import android.content.Context
import android.content.SharedPreferences
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.content.edit
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider.AndroidViewModelFactory.Companion.APPLICATION_KEY
import androidx.lifecycle.viewModelScope
import androidx.lifecycle.viewmodel.initializer
import androidx.lifecycle.viewmodel.viewModelFactory
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import org.json.JSONException
import java.io.IOException

data class Checkout(
    val products: List<Product> = emptyList(),
    val cards: List<Card> = emptyList(),
    val cart: Cart? = null,
    val card: Long? = null,
    val problem: String? = null,
    val order: Order? = null,
)

/**
 * What the checkout shows, and what each button does. A button can be pressed
 * while the shop has yet to answer another, so what they do takes turns: each
 * begins with the state as the last answer left it, and does nothing if what
 * it was pressed for is gone. The web client asks at once.
 */
class CheckoutModel(val shop: Shop, private val saved: SharedPreferences) : ViewModel() {
    var state by mutableStateOf(Checkout())
        private set

    private val turn = Mutex()

    /** How many of the things that were asked for have failed. */
    private var failures = 0

    init {
        start()
    }

    fun start() = inTurn(::unableToStart) {
        if (state.cart != null) return@inTurn
        state = state.copy(problem = null)
        val (products, cards) = coroutineScope {
            val products = async { shop.products() }
            val cards = async { shop.cards() }
            products.await() to cards.await()
        }
        val cart = savedCart() ?: newCart()
        state = state.copy(products = products, cards = cards, cart = cart)
    }

    fun add(product: Product) = setQuantity(product.sku) { it + 1 }

    fun removeOne(line: Line) = setQuantity(line.sku) { it - 1 }

    fun applyCode(code: String) = change { shop.applyCode(it.id, code) }

    fun removeCode() = change { shop.removeCode(it.id) }

    fun choose(card: Card) {
        state = state.copy(card = card.id)
    }

    /**
     * Does nothing if the cart was changed, or something failed, between the
     * tap and its turn: the person has yet to see that. The shop charges for
     * the cart as it has it.
     */
    fun pay() {
        val (cart, card) = (state.cart ?: return) to (state.card ?: return)
        val before = failures
        inTurn {
            if (state.order != null || state.cart != cart || failures != before) return@inTurn
            val order = shop.pay(cart.id, card)
            saved.edit { remove(CART) }
            state = state.copy(order = order, problem = null)
        }
    }

    fun startOver() = inTurn {
        if (state.order == null) return@inTurn
        val cart = newCart()
        state = state.copy(cart = cart, order = null, card = null, problem = null)
    }

    private fun setQuantity(sku: String, to: (Int) -> Int) = change { cart ->
        val now = cart.lines.find { it.sku == sku }?.quantity ?: 0
        if (to(now) < 0) cart else shop.setQuantity(cart.id, sku, to(now))
    }

    private fun change(run: suspend (Cart) -> Cart) {
        val id = state.cart?.id
        val before = failures
        inTurn {
            val cart = state.cart
            if (cart == null || cart.id != id || state.order != null) return@inTurn
            val changed = run(cart)
            // What has failed since the tap is not put right by this.
            state = state.copy(cart = changed, problem = if (failures == before) null else state.problem)
        }
    }

    private fun inTurn(explain: (Exception) -> String = ::unableToAsk, run: suspend () -> Unit) {
        viewModelScope.launch { turn.withLock { trying(explain, run) } }
    }

    private suspend fun savedCart(): Cart? {
        val id = saved.getLong(CART, 0)
        return try {
            if (id == 0L) null else shop.cart(id)
        } catch (e: Refused) {
            null
        }
    }

    private suspend fun newCart(): Cart = shop.newCart().also { saved.edit { putLong(CART, it.id) } }

    /** Shows why a request failed, in the words of `explain`. A cart paid for elsewhere is replaced with a new one. */
    private suspend fun trying(explain: (Exception) -> String, run: suspend () -> Unit) {
        val problem = try {
            return run()
        } catch (e: Refused) {
            failures++
            if (e.error == "cart_closed") {
                return trying(explain) {
                    val cart = newCart()
                    state = state.copy(cart = cart, card = null, problem = explain(e))
                }
            }
            explain(e)
        } catch (e: IOException) {
            failures++
            explain(e)
        } catch (e: JSONException) {
            failures++
            explain(e)
        }
        state = state.copy(problem = problem)
    }

    private fun unableToAsk(e: Exception): String =
        if (e is Refused) e.message!! else "The checkout could not reach the shop: ${e.message}"

    private fun unableToStart(e: Exception): String = "The checkout could not start: ${if (e is Refused) e.error else e.message}"

    companion object {
        private const val CART = "cart"

        /** The cart is remembered, as the web client does in its localStorage. */
        val Factory = viewModelFactory {
            initializer {
                val app = checkNotNull(this[APPLICATION_KEY]) as CheckoutApp
                CheckoutModel(app.shop, app.getSharedPreferences("checkout", Context.MODE_PRIVATE))
            }
        }
    }
}
