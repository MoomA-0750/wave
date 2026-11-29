package xyz.mooma0750.wave.ai

import kotlinx.coroutines.async
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.yield
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ReplaceConfirmationTest {
    @Test
    fun theAnswerFromTheScreenDecides() =
        runBlocking {
            val gate = ReplaceConfirmation()
            val result = async { gate.confirm(3) }
            while (gate.pending.value == null) yield()
            assertEquals(3, gate.pending.value!!.count)
            gate.pending.value!!.answer(true)
            assertTrue(result.await())
            assertNull(gate.pending.value)

            val declined = async { gate.confirm(2) }
            while (gate.pending.value == null) yield()
            gate.pending.value!!.answer(false)
            assertFalse(declined.await())
        }

    @Test
    fun noAnswerCountsAsDeclined() =
        runBlocking {
            val gate = ReplaceConfirmation(timeoutMs = 50)
            assertFalse(gate.confirm(1))
            assertNull(gate.pending.value)
        }

    @Test
    fun theDeclinedMessageTellsClaudeWhatToOfferInstead() {
        assertTrue(ReplaceConfirmation.DECLINED.contains("nothing was done"))
        assertTrue(ReplaceConfirmation.DECLINED.contains("show_songs or add_to_queue"))
    }
}
