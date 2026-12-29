package dev.spul.checkout

import android.webkit.WebChromeClient
import android.webkit.WebView
import androidx.test.espresso.Espresso.onView
import androidx.test.espresso.action.ViewActions.click
import androidx.test.espresso.matcher.ViewMatchers.isAssignableFrom
import androidx.test.espresso.web.assertion.WebViewAssertions.webMatches
import androidx.test.espresso.web.model.Atoms.castOrDie
import androidx.test.espresso.web.model.Atoms.script
import androidx.test.espresso.web.sugar.Web.onWebView
import androidx.test.ext.junit.runners.AndroidJUnit4
import org.hamcrest.Matchers.containsString
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

/**
 * What the page shows. Espresso's own `webContent` parses the page as bytes,
 * and loses each character that is not ASCII, such as £.
 */
private val shown = script("function shown() { return document.body.innerText; }", castOrDie(String::class.java))

/** The receipt is a web page, which only a device can show. */
@RunWith(AndroidJUnit4::class)
class ReceiptTest {
    @get:Rule val checkout = CheckoutRule()

    @Test fun theReceiptIsAWebPageThatAsksTheShopForTheOrder() {
        checkout.open(
            "client--paying-with-a-saved-card-confirms-the-order-and-promises-a-receipt",
            also = mapOf("GET /api/orders/1001" to "POST /api/carts/1/checkout"),
        )
        checkout.add("House blend beans, 250 g").tap()
        checkout.card("Visa ending 4242, expires 12/2030").tap()
        checkout.pay("£10.20").tap()
        // The page has its title once it has the order.
        var title = ""
        checkout.settled {
            onView(isAssignableFrom(WebView::class.java)).check { view, _ ->
                (view as WebView).webChromeClient = object : WebChromeClient() {
                    override fun onReceivedTitle(view: WebView, now: String) {
                        title = now
                    }
                }
            }
        }
        checkout.orderButton("View receipt").perform(click())
        checkout.ready = { title == "Receipt for order 1001" || title == "No receipt" }
        checkout.settled {
            for (text in listOf("Receipt for order 1001", "1 × House blend beans, 250 g", "£10.20", "Paid with Visa ending 4242.")) {
                onWebView().check(webMatches(shown, containsString(text)))
            }
        }
    }
}
