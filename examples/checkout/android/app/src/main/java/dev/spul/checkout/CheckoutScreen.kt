package dev.spul.checkout

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ElevatedCard
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.CollectionInfo
import androidx.compose.ui.semantics.CollectionItemInfo
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.collectionInfo
import androidx.compose.ui.semantics.collectionItemInfo
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.unit.dp

/** The checkout, in the web client's words. Everything has a role and a name. */
@Composable
fun CheckoutScreen(model: CheckoutModel) {
    val state = model.state
    Scaffold { edges ->
        Column(
            Modifier.padding(edges).consumeWindowInsets(edges).imePadding().verticalScroll(rememberScrollState()).padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            Heading("Checkout", MaterialTheme.typography.headlineMedium)
            state.problem?.let {
                Text(it, Modifier.semantics { liveRegion = LiveRegionMode.Assertive }, color = MaterialTheme.colorScheme.error)
            }
            val cart = state.cart
            when {
                state.order != null -> OrderScreen(state.order, model.shop, model::startOver)
                cart != null -> {
                    Products(state.products, model::add)
                    CartLines(cart, model::removeOne)
                    Code(cart, model::applyCode, model::removeCode)
                    Payment(cart, state.cards, state.card, model::choose, model::pay)
                }
                state.problem == null -> Text("Loading…")
                else -> OutlinedButton(model::start) { Text("Try again") }
            }
        }
    }
}

@Composable
private fun Heading(text: String, style: TextStyle = MaterialTheme.typography.titleMedium) = Text(text, Modifier.semantics { heading() }, style = style)

@Composable
private fun Section(title: String, content: @Composable () -> Unit) {
    ElevatedCard(Modifier.fillMaxWidth()) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Heading(title)
            content()
        }
    }
}

/** A list with a name, for those who hear the screen. */
@Composable
private fun <T> Items(name: String, items: List<T>, item: @Composable (T, Modifier) -> Unit) {
    Column(Modifier.semantics { contentDescription = name; collectionInfo = CollectionInfo(items.size, 1) }) {
        items.forEachIndexed { n, it -> item(it, Modifier.semantics { collectionItemInfo = CollectionItemInfo(n, 1, 0, 1) }) }
    }
}

@Composable
private fun Products(products: List<Product>, add: (Product) -> Unit) = Section("Products") {
    Items("Products", products) { product, modifier ->
        Column(modifier.fillMaxWidth().padding(vertical = 4.dp)) {
            Text("${product.name}, ${pounds(product.cents)}")
            OutlinedButton({ add(product) }) { Text("Add ${product.name}") }
        }
    }
}

@Composable
private fun CartLines(cart: Cart, removeOne: (Line) -> Unit) = Section("Your cart") {
    if (cart.lines.isEmpty()) {
        Text("Your cart is empty.")
        return@Section
    }
    Items("Cart", cart.lines) { line, modifier ->
        Column(modifier.fillMaxWidth().semantics { contentDescription = "${line.quantity} × ${line.name}, ${pounds(line.cents)}" }) {
            Amount("${line.quantity} × ${line.name}", pounds(line.cents))
            OutlinedButton({ removeOne(line) }) { Text("Remove one ${line.name}") }
        }
    }
    val totals = listOfNotNull(
        "Subtotal" to pounds(cart.subtotal),
        cart.discount?.let { "Discount ${it.code} (${it.percent}%)" to "−${pounds(it.cents)}" },
        "VAT" to pounds(cart.vat),
        "Total" to pounds(cart.total),
    )
    Items("Totals", totals) { (label, amount), modifier ->
        Amount(label, amount, modifier.semantics { contentDescription = "$label $amount" }, if (label == "Total") FontWeight.Bold else null)
    }
}

@Composable
private fun Amount(label: String, amount: String, modifier: Modifier = Modifier, weight: FontWeight? = null) =
    Row(modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
        Text(label, Modifier.weight(1f), fontWeight = weight)
        Text(amount, fontWeight = weight)
    }

@Composable
private fun Code(cart: Cart, apply: (String) -> Unit, remove: () -> Unit) = Section("Discount code") {
    if (cart.code != null) {
        Text(if (cart.refusal != null) "${cart.code} is not applied: ${cart.refusal}" else "${cart.code} applied.")
        OutlinedButton(remove) { Text("Remove code ${cart.code}") }
        return@Section
    }
    var code by rememberSaveable { mutableStateOf("") }
    OutlinedTextField(
        code,
        { code = it },
        Modifier.fillMaxWidth(),
        label = { Text("Discount code") },
        singleLine = true,
        keyboardOptions = KeyboardOptions(KeyboardCapitalization.Characters, autoCorrectEnabled = false, imeAction = ImeAction.Done),
        keyboardActions = KeyboardActions {
            defaultKeyboardAction(ImeAction.Done) // hides the keyboard
            apply(code)
        },
    )
    OutlinedButton({ apply(code) }) { Text("Apply code") }
}

@Composable
private fun Payment(cart: Cart, cards: List<Card>, chosen: Long?, choose: (Card) -> Unit, pay: () -> Unit) = Section("Payment") {
    Text("Pay with", style = MaterialTheme.typography.labelLarge)
    Column(Modifier.selectableGroup().semantics { contentDescription = "Pay with" }) {
        for (card in cards) {
            Row(
                Modifier.fillMaxWidth().selectable(card.id == chosen, role = Role.RadioButton) { choose(card) }.padding(vertical = 8.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                RadioButton(card.id == chosen, onClick = null)
                Text("${card.brand} ending ${card.last4}, ${if (card.expired) "expired" else "expires"} ${card.expiry}")
            }
        }
    }
    Button(pay, enabled = cart.lines.isNotEmpty() && chosen != null) { Text("Pay ${pounds(cart.total)}") }
}
