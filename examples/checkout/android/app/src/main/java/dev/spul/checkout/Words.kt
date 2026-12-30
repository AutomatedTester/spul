package dev.spul.checkout

import org.json.JSONObject
import java.util.Locale

/** Pence as pounds, such as `£18.36`. */
fun pounds(cents: Long): String = "£%,d.%02d".format(Locale.UK, cents / 100, cents % 100)

/** What a person reads for a refusal. */
fun explain(refusal: JSONObject): String = when (val error = refusal.optString("error")) {
    "unknown_code" -> "${refusal.optString("code")} is not a discount code."
    "code_needs_more" -> "${refusal.optString("code")} needs a subtotal of ${pounds(refusal.optLong("min_subtotal_cents"))} or more."
    "card_expired" -> refusal.getJSONObject("card").run {
        "Your ${getString("brand")} ending ${getString("last4")} expired in ${getString("expiry")}. Choose another card."
    }
    "cart_empty" -> "Your cart is empty."
    "cart_closed" -> "That cart has already been paid for, so this is a new one."
    "pricing_unavailable" -> "Prices are unavailable just now. Try again in a moment."
    else -> "Something went wrong ($error)."
}
