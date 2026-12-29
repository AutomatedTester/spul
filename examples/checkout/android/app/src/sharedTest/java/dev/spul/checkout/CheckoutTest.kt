package dev.spul.checkout

import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.performImeAction
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextInput
import androidx.test.espresso.action.ViewActions.click
import androidx.test.espresso.assertion.ViewAssertions.matches
import androidx.test.espresso.matcher.ViewMatchers.isDisplayed
import androidx.test.ext.junit.runners.AndroidJUnit4
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

/** The web client's suite (`examples/checkout/suite`), on Android. */
@RunWith(AndroidJUnit4::class)
class CheckoutTest {
    @get:Rule val checkout = CheckoutRule()

    @Test fun theCatalogueListsEveryProductWithItsPrice() {
        checkout.open("client--the-catalogue-lists-every-product-with-its-price")
        checkout.title().assertIsDisplayed()
        checkout.add("House blend beans, 250 g").performScrollTo().assertIsDisplayed()
        checkout.add("Enamel mug").performScrollTo().assertIsDisplayed()
        checkout.add("Paper filters, pack of 100").performScrollTo().assertIsDisplayed()
        checkout.add("Hand grinder").performScrollTo().assertIsDisplayed()
        checkout.note("Your cart is empty.").performScrollTo().assertIsDisplayed()
    }

    @Test fun addingProductsFillsTheCartAndPricesItWithVat() {
        checkout.open("client--adding-products-fills-the-cart-and-prices-it-with-VAT")
        checkout.add("Enamel mug").tap()
        checkout.add("Enamel mug").tap()
        checkout.add("House blend beans, 250 g").tap()
        checkout.line("2 × Enamel mug, £24.00").performScrollTo().assertIsDisplayed()
        checkout.line("1 × House blend beans, 250 g, £8.50").performScrollTo().assertIsDisplayed()
        checkout.total("Subtotal £32.50").performScrollTo().assertIsDisplayed()
        checkout.total("VAT £6.50").performScrollTo().assertIsDisplayed()
        checkout.total("Total £39.00").performScrollTo().assertIsDisplayed()
    }

    @Test fun removingTheLastOfAProductTakesItsLineAway() {
        checkout.open("client--removing-the-last-of-a-product-takes-its-line-away")
        checkout.add("Hand grinder").tap()
        checkout.line("1 × Hand grinder, £39.95").performScrollTo().assertIsDisplayed()
        checkout.removeOne("Hand grinder").tap()
        checkout.line("1 × Hand grinder, £39.95").assertDoesNotExist()
        checkout.note("Your cart is empty.").performScrollTo().assertIsDisplayed()
    }

    @Test fun aCartWithThreeItemsOpensAsItWasLeft() {
        checkout.open("a-cart-with-three-items-opens-as-it-was-left", cart = 1)
        checkout.line("1 × House blend beans, 250 g, £8.50").performScrollTo().assertIsDisplayed()
        checkout.line("1 × Enamel mug, £12.00").performScrollTo().assertIsDisplayed()
        checkout.line("1 × Paper filters, pack of 100, £4.50").performScrollTo().assertIsDisplayed()
        checkout.total("Total £30.00").performScrollTo().assertIsDisplayed()
    }

    @Test fun aDiscountCodeTakesItsPercentageOffBeforeVat() {
        checkout.open("client--a-discount-code-takes-its-percentage-off-before-VAT")
        checkout.add("Enamel mug").tap()
        checkout.add("Enamel mug").tap()
        checkout.code().performScrollTo().performTextInput("welcome10")
        checkout.applyCode().tap()
        checkout.note("WELCOME10 applied.").performScrollTo().assertIsDisplayed()
        checkout.total("Discount WELCOME10 (10%) −£2.40").performScrollTo().assertIsDisplayed()
        checkout.total("VAT £4.32").performScrollTo().assertIsDisplayed()
        checkout.total("Total £25.92").performScrollTo().assertIsDisplayed()
    }

    @Test fun aDiscountCodeCanBeRemoved() {
        checkout.open(
            "client--a-discount-code-takes-its-percentage-off-before-VAT",
            also = mapOf("DELETE /api/carts/1/code" to "PUT /api/carts/1/items/MUG"),
        )
        checkout.add("Enamel mug").tap()
        checkout.add("Enamel mug").tap()
        checkout.code().performScrollTo().performTextInput("welcome10")
        checkout.applyCode().tap()
        checkout.removeCode("WELCOME10").tap()
        checkout.note("WELCOME10 applied.").assertDoesNotExist()
        checkout.applyCode().performScrollTo().assertIsDisplayed()
    }

    @Test fun aCodeTheShopDoesNotKnowIsRefusedByName() {
        checkout.open("client--a-code-the-shop-does-not-know-is-refused-by-name")
        checkout.add("Enamel mug").tap()
        checkout.code().performScrollTo().performTextInput("SAVE99")
        checkout.code().performImeAction() // Done, on the keyboard
        checkout.problem("SAVE99 is not a discount code.").performScrollTo().assertIsDisplayed()
        checkout.total("Total £14.40").performScrollTo().assertIsDisplayed()
    }

    @Test fun aCodeBelowItsLowestTierSaysHowMuchMoreToSpend() {
        checkout.open("client--a-code-below-its-lowest-tier-says-how-much-more-to-spend")
        checkout.add("Hand grinder").tap()
        checkout.code().performScrollTo().performTextInput("BULK")
        checkout.applyCode().tap()
        checkout.problem("BULK needs a subtotal of £50.00 or more.").performScrollTo().assertIsDisplayed()
    }

    @Test fun payingWithASavedCardConfirmsTheOrderAndPromisesAReceipt() {
        checkout.open("client--paying-with-a-saved-card-confirms-the-order-and-promises-a-receipt")
        checkout.add("House blend beans, 250 g").tap()
        checkout.pay("£10.20").performScrollTo().assertIsNotEnabled()
        checkout.card("Visa ending 4242, expires 12/2030").tap()
        checkout.pay("£10.20").tap()
        checkout.order("Order 1001 confirmed").check(matches(isDisplayed()))
        checkout.order("You paid £10.20 with your Visa ending 4242.").check(matches(isDisplayed()))
        checkout.order("A receipt is on its way to sam@example.com.").check(matches(isDisplayed()))
        checkout.orderButton("Start a new order").check(matches(isDisplayed()))
    }

    @Test fun aNewOrderStartsWithAnEmptyCart() {
        checkout.open(
            "client--paying-with-a-saved-card-confirms-the-order-and-promises-a-receipt",
            also = mapOf("POST /api/carts" to "POST /api/carts"),
        )
        checkout.add("House blend beans, 250 g").tap()
        checkout.card("Visa ending 4242, expires 12/2030").tap()
        checkout.pay("£10.20").tap()
        checkout.orderButton("Start a new order").perform(click())
        checkout.note("Your cart is empty.").performScrollTo().assertIsDisplayed()
        checkout.pay("£0.00").performScrollTo().assertIsNotEnabled()
    }

    @Test fun anExpiredCardIsDeclinedAndAnotherCanBeChosen() {
        checkout.open("client--an-expired-card-is-declined-and-another-can-be-chosen")
        checkout.add("Enamel mug").tap()
        checkout.note("Pay with").performScrollTo().assertIsDisplayed()
        checkout.card("Visa ending 0005, expired 11/2025").tap()
        checkout.pay("£14.40").tap()
        checkout.problem("Your Visa ending 0005 expired in 11/2025. Choose another card.").performScrollTo().assertIsDisplayed()
        checkout.card("Mastercard ending 4444, expires 08/2028").tap()
        checkout.pay("£14.40").tap()
        checkout.order("Order 1001 confirmed").check(matches(isDisplayed()))
    }
}
