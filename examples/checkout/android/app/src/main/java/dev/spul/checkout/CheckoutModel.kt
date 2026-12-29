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
 * What the checkout shows, and what each button does. Answers can come in any
 * order, so each changes the state as it is by then: `state` is only read once
 * the answer is there.
 */
class CheckoutModel(val shop: Shop, private val saved: SharedPreferences) : ViewModel() {
    var state by mutableStateOf(Checkout())
        private set

    init {
        start()
    }

    fun start() {
        viewModelScope.launch {
            trying(::unableToStart) {
                val (products, cards) = coroutineScope {
                    val products = async { shop.products() }
                    val cards = async { shop.cards() }
                    products.await() to cards.await()
                }
                val cart = savedCart() ?: newCart()
                state = state.copy(products = products, cards = cards, cart = cart, problem = null)
            }
        }
    }

    fun add(product: Product) = setQuantity(product.sku) { it + 1 }

    fun removeOne(line: Line) = setQuantity(line.sku) { it - 1 }

    fun applyCode(code: String) = change { shop.applyCode(it.id, code) }

    fun removeCode() = change { shop.removeCode(it.id) }

    fun choose(card: Card) {
        state = state.copy(card = card.id)
    }

    fun pay() {
        val (cart, card) = (state.cart ?: return) to (state.card ?: return)
        viewModelScope.launch {
            trying {
                val order = shop.pay(cart.id, card)
                saved.edit { remove(CART) }
                state = state.copy(order = order, problem = null)
            }
        }
    }

    fun startOver() {
        viewModelScope.launch {
            trying {
                val cart = newCart()
                state = state.copy(cart = cart, order = null, card = null, problem = null)
            }
        }
    }

    /** The quantity is read when the button is pressed, from the cart as the last answer left it. */
    private fun setQuantity(sku: String, to: (Int) -> Int) = change { cart ->
        shop.setQuantity(cart.id, sku, to(cart.lines.find { it.sku == sku }?.quantity ?: 0))
    }

    private fun change(run: suspend (Cart) -> Cart) {
        val cart = state.cart ?: return
        viewModelScope.launch {
            trying {
                val changed = run(cart)
                state = state.copy(cart = changed, problem = null)
            }
        }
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
    private suspend fun trying(explain: (Exception) -> String = ::unableToAsk, run: suspend () -> Unit) {
        val problem = try {
            return run()
        } catch (e: Refused) {
            if (e.error == "cart_closed") {
                return trying(explain) {
                    val cart = newCart()
                    state = state.copy(cart = cart, card = null, problem = explain(e))
                }
            }
            explain(e)
        } catch (e: IOException) {
            explain(e)
        } catch (e: JSONException) {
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
