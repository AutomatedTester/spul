package dev.spul.checkout

import android.content.Context
import android.widget.Button
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.IdlingResource
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.SemanticsNodeInteraction
import androidx.compose.ui.test.hasAnyAncestor
import androidx.compose.ui.test.hasContentDescriptionExactly
import androidx.compose.ui.test.hasSetTextAction
import androidx.compose.ui.test.hasTextExactly
import androidx.compose.ui.test.isHeading
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.text.AnnotatedString
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewModelScope
import androidx.test.core.app.ActivityScenario
import androidx.test.core.app.ApplicationProvider
import androidx.test.espresso.Espresso.onView
import androidx.test.espresso.ViewInteraction
import androidx.test.espresso.matcher.ViewMatchers.isAssignableFrom
import androidx.test.espresso.matcher.ViewMatchers.withText
import kotlinx.coroutines.Job
import kotlinx.coroutines.job
import okhttp3.mockwebserver.MockWebServer
import org.hamcrest.Matchers.allOf
import org.junit.Assert.assertEquals
import org.junit.rules.TestRule
import org.junit.runner.Description
import org.junit.runners.model.Statement

/**
 * The checkout, described by meaning as the web client's suite does
 * (`examples/checkout/harness/checkout.ts`): each element is a role and an
 * accessible name. A step is over once the checkout has no work under way and
 * nothing is left to draw, so no test waits or tries again.
 */
class CheckoutRule : TestRule {
    private val compose = createEmptyComposeRule()
    private val server = MockWebServer()
    private val app = ApplicationProvider.getApplicationContext<CheckoutApp>()

    /** Opens the checkout with the shop's answers from a tape. */
    fun open(tape: String, cart: Long? = null, also: Map<String, String> = emptyMap()) {
        val answers = Tape(tape, also)
        server.dispatcher = answers
        app.shop = Shop(client(), server.url("/"))
        val saved = app.getSharedPreferences("checkout", Context.MODE_PRIVATE).edit().clear()
        if (cart != null) saved.putLong("cart", cart)
        saved.commit()
        this.answers = answers
        scenario = ActivityScenario.launch(MainActivity::class.java).onActivity {
            work = ViewModelProvider(it)[CheckoutModel::class.java].viewModelScope.coroutineContext.job
        }
    }

    private var answers: Tape? = null

    /** What the checkout is doing: a request, and what it does with the answer. */
    @Volatile private var work: Job? = null

    /** What else has to be so before a step is over. */
    @Volatile var ready = { true }
    private var scenario: ActivityScenario<MainActivity>? = null

    fun title() = compose.onNode(isHeading() and hasTextExactly("Checkout"))

    fun add(product: String) = button("Add $product", inside = "Products")

    fun line(text: String) = item(text, inside = "Cart")
    fun removeOne(product: String) = button("Remove one $product", inside = "Cart")
    fun total(text: String) = item(text, inside = "Totals")
    fun note(text: String) = compose.onNode(hasTextExactly(text))

    fun code() = compose.onNode(hasSetTextAction() and SemanticsMatcher("is named Discount code") { node ->
        node.config.getOrElseNullable(SemanticsProperties.Text) { null }.orEmpty().any { it.text == "Discount code" }
    })
    fun applyCode() = button("Apply code")
    fun removeCode(code: String) = button("Remove code $code")
    fun card(label: String) = compose.onNode(role(Role.RadioButton) and hasTextExactly(label))
    fun pay(amount: String) = button("Pay $amount")
    fun problem(text: String) = compose.onNode(SemanticsMatcher.keyIsDefined(SemanticsProperties.LiveRegion) and hasTextExactly(text))

    // The order's screen is made of Views.
    fun order(text: String): ViewInteraction = settled { onView(withText(text)) }
    fun orderButton(name: String): ViewInteraction = settled { onView(allOf(isAssignableFrom(Button::class.java), withText(name))) }

    fun <T> settled(then: () -> T): T {
        compose.waitForIdle()
        return then()
    }

    private fun role(role: Role) = SemanticsMatcher.expectValue(SemanticsProperties.Role, role)

    private fun list(name: String) = SemanticsMatcher.keyIsDefined(SemanticsProperties.CollectionInfo) and hasContentDescriptionExactly(name)

    private fun button(name: String, inside: String? = null): SemanticsNodeInteraction {
        val it = role(Role.Button) and hasTextExactly(name)
        return compose.onNode(if (inside == null) it else it and hasAnyAncestor(list(inside)))
    }

    private fun item(name: String, inside: String) =
        compose.onNode(SemanticsMatcher.keyIsDefined(SemanticsProperties.CollectionItemInfo) and hasContentDescriptionExactly(name) and hasAnyAncestor(list(inside)))

    override fun apply(base: Statement, description: Description): Statement = compose.apply(object : Statement() {
        override fun evaluate() {
            val working = object : IdlingResource {
                override val isIdleNow get() = ready() && work?.children?.none() ?: true
            }
            compose.registerIdlingResource(working)
            server.start()
            try {
                base.evaluate()
                compose.waitForIdle()
                assertEquals("requests that the tape does not have", emptyList<String>(), answers?.unanswered)
                assertEquals("requests on the tape that were not made", emptyList<String>(), answers?.unasked())
            } finally {
                try {
                    picture(description.methodName)
                } finally {
                    scenario?.close()
                    server.shutdown()
                    compose.unregisterIdlingResource(working)
                }
            }
        }
    }, description)
}

fun SemanticsNodeInteraction.tap() = performScrollTo().performClick()

// A field is written in as a screen reader does it, and does not get the focus.
// With it the keyboard comes up, in its own time, which no test can see the end
// of, and moves what a test is about to tap.
fun SemanticsNodeInteraction.type(text: String) = performSemanticsAction(SemanticsActions.SetText) { it(AnnotatedString(text)) }

/** The keyboard's Done. */
fun SemanticsNodeInteraction.done() = performSemanticsAction(SemanticsActions.OnImeAction)
