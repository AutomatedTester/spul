package dev.spul.checkout

import androidx.test.ext.junit.runners.AndroidJUnit4
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class WordsTest {
    @Test fun penceAreReadAsPounds() {
        assertEquals("£0.05", pounds(5))
        assertEquals("£18.36", pounds(1836))
        assertEquals("£1,234.50", pounds(123450))
    }

    @Test fun aRefusalThatHasNoWordsOfItsOwnGivesItsName() {
        assertEquals("Your cart is empty.", explain(JSONObject("""{"error":"cart_empty"}""")))
        assertEquals("Something went wrong (bad_quantity).", explain(JSONObject("""{"error":"bad_quantity"}""")))
    }
}
