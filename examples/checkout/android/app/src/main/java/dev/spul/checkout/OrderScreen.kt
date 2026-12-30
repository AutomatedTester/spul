package dev.spul.checkout

import android.annotation.SuppressLint
import android.view.LayoutInflater
import android.view.View
import android.webkit.WebView
import android.widget.Button
import android.widget.FrameLayout
import android.widget.TextView
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.viewinterop.AndroidView

/** An order that was placed. This screen is made of Views, and its receipt is a web page. */
@Composable
fun OrderScreen(order: Order, shop: Shop, startOver: () -> Unit) = AndroidView(
    factory = { LayoutInflater.from(it).inflate(R.layout.order, FrameLayout(it), false) },
    modifier = Modifier.fillMaxWidth(),
    onRelease = { it.findViewById<WebView>(R.id.receipt).destroy() },
) { view ->
    view.findViewById<TextView>(R.id.heading).text = "Order ${order.number} confirmed"
    view.findViewById<TextView>(R.id.paid).text = "You paid ${pounds(order.total)} with your ${order.brand} ending ${order.last4}."
    view.findViewById<TextView>(R.id.emailed).text = "A receipt is on its way to ${order.email}."
    view.findViewById<Button>(R.id.view_receipt).setOnClickListener { showReceipt(view.findViewById(R.id.receipt), order, shop) }
    view.findViewById<Button>(R.id.start_over).setOnClickListener { startOver() }
}

/** The page comes with the app, and asks the shop for the order itself. */
@SuppressLint("SetJavaScriptEnabled")
private fun showReceipt(web: WebView, order: Order, shop: Shop) {
    val page = web.context.assets.open("receipt.html").bufferedReader().use { it.readText() }
    web.settings.javaScriptEnabled = true
    (web.parent as View).visibility = View.VISIBLE
    web.loadDataWithBaseURL("${shop.url}", page.replace("{{number}}", "${order.number}"), "text/html", "utf-8", null)
}
