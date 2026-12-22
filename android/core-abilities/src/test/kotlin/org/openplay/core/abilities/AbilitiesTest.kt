package org.openplay.core.abilities

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNotEquals
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.openplay.core.protocol.AbilityAction
import org.openplay.core.protocol.AbilityMessage
import org.openplay.core.protocol.RememberedSenders

/** Two paired devices, as ids the way the apps build them (Rust's tests/common). */
const val LAPTOP = "openplay-0123456789abcdef0123456789abcdef"
const val PHONE = "openplay-fedcba9876543210fedcba9876543210"

class FakeRemembered : RememberedDevices {
    val ids = HashSet<String>()

    override fun isRemembered(deviceId: String) = deviceId in ids
}

/**
 * The Rust unit tests of `crates/abilities/openplay-abilities/tests/consent.rs`
 * that cover the grant and prompt rules, one for one (same names in camel
 * case where they fit). The decision table in [AbilityFixturesTest] covers
 * the same rules against Rust's own answers.
 */
class AbilitiesTest {
    private val remembered = FakeRemembered()
    private val a = Abilities(remembered)

    private fun ask(device: String, name: String, ability: Ability, scope: Scope = Scope.SESSION): ConsentPrompt =
        (a.request(device, name, ability, scope) as RequestResult.Prompted).prompt

    private fun refusal(device: String, name: String, ability: Ability, scope: Scope = Scope.SESSION): RequestError =
        (a.request(device, name, ability, scope) as RequestResult.Refused).error

    private fun allow(device: String, ability: Ability, scope: Scope = Scope.SESSION): Outcome =
        a.decide(ask(device, "Laptop", ability, scope).id, true)

    @Test
    fun `a request prompts and grants nothing yet`() {
        val prompt = ask(LAPTOP, "Bhavana's laptop", Ability.INPUT)
        assertEquals("Bhavana's laptop", prompt.displayName)
        assertEquals(Ability.INPUT, prompt.ability)
        assertEquals(
            "Bhavana's laptop (name chosen by the sender) wants to use its keyboard and mouse to control this " +
                "computer. It will be able to do anything you can do here",
            prompt.text,
        )
        assertEquals(prompt, a.prompt)
        assertFalse(a.isGranted(LAPTOP, Ability.INPUT))
    }

    @Test
    fun `allow grants for this session only`() {
        val grant = (allow(LAPTOP, Ability.CLIPBOARD, Scope.DEFAULT) as Outcome.Granted).grant
        assertEquals(Scope.SESSION, grant.scope)
        assertTrue(a.isGranted(LAPTOP, Ability.CLIPBOARD))
        assertNull(a.prompt, "the answered prompt is gone")
        for (other in Ability.entries.filter { it != Ability.CLIPBOARD }) {
            assertFalse(a.isGranted(LAPTOP, other), "$other was not asked for")
        }
        assertFalse(a.isGranted(PHONE, Ability.CLIPBOARD))
    }

    @Test
    fun `deny grants nothing`() {
        val id = ask(LAPTOP, "Laptop", Ability.FILES).id
        assertEquals(Outcome.Denied(LAPTOP, Ability.FILES), a.decide(id, false))
        assertFalse(a.isGranted(LAPTOP, Ability.FILES))
        assertNull(a.prompt)
    }

    @Test
    fun `session end clears session grants`() {
        allow(LAPTOP, Ability.INPUT)
        allow(PHONE, Ability.INPUT)
        a.endSession(LAPTOP)
        assertFalse(a.isGranted(LAPTOP, Ability.INPUT))
        assertTrue(a.isGranted(PHONE, Ability.INPUT), "another device's session is untouched")
    }

    @Test
    fun `stop on either side revokes`() {
        val senderHolds = HashSet<Ability>()
        for (ability in listOf(Ability.INPUT, Ability.CLIPBOARD)) {
            senderHolds += (allow(LAPTOP, ability) as Outcome.Granted).grant.ability
        }
        assertEquals(2, senderHolds.size)
        // Stop pressed here: revoke, tell the sender.
        assertTrue(a.stop(LAPTOP, Ability.INPUT))
        senderHolds -= Ability.INPUT
        assertFalse(a.isGranted(LAPTOP, Ability.INPUT))
        // Stop pressed on the sender: it arrives as an ability stop message.
        val fromSender = AbilityMessage(Ability.CLIPBOARD.wire, AbilityAction.Stop)
        senderHolds -= Ability.CLIPBOARD
        assertTrue(a.stop(LAPTOP, fromSender.ability!!))
        assertFalse(a.isGranted(LAPTOP, Ability.CLIPBOARD))
        assertTrue(senderHolds.isEmpty())
        assertFalse(a.stop(LAPTOP, Ability.CLIPBOARD), "a second Stop finds nothing")
    }

    @Test
    fun `a second request while a prompt is open gets busy`() {
        val first = ask(LAPTOP, "Laptop", Ability.INPUT)
        assertEquals(RequestError.Busy, refusal(PHONE, "Phone", Ability.CLIPBOARD))
        assertEquals(RequestError.Busy, refusal(LAPTOP, "Renamed", Ability.CLIPBOARD))
        assertEquals(first, a.prompt, "the prompt on screen did not change under the person's click")
        a.decide(first.id, false)
        ask(PHONE, "Phone", Ability.CLIPBOARD)
    }

    @Test
    fun `an answer for another prompt changes nothing`() {
        val old = ask(LAPTOP, "Laptop", Ability.INPUT).id
        a.decide(old, false)
        val current = ask(PHONE, "Phone", Ability.INPUT).id
        assertNotEquals(old, current)
        assertEquals(Outcome.Stale, a.decide(old, true))
        assertFalse(a.isGranted(PHONE, Ability.INPUT))
        assertEquals(current, a.prompt?.id)
    }

    @Test
    fun `an asker that leaves frees the prompt`() {
        val id = ask(LAPTOP, "Laptop", Ability.INPUT).id
        assertFalse(a.withdraw(PHONE), "only the asker's own prompt is removed")
        assertTrue(a.withdraw(LAPTOP))
        assertNull(a.prompt)
        assertEquals(Outcome.Stale, a.decide(id, true))
        assertFalse(a.isGranted(LAPTOP, Ability.INPUT))
        ask(PHONE, "Phone", Ability.INPUT)
        a.endSession(PHONE)
        assertNull(a.prompt)
    }

    @Test
    fun `always is refused for input and remote view`() {
        remembered.ids += LAPTOP
        for (ability in listOf(Ability.INPUT, Ability.REMOTE_VIEW)) {
            assertEquals(RequestError.AlwaysNotOffered(ability), refusal(LAPTOP, "Laptop", ability, Scope.ALWAYS))
            assertNull(a.prompt, "a refused request shows nothing")
        }
    }

    @Test
    fun `always is offered only for link and files`() {
        assertEquals(listOf(Ability.FILES, Ability.LINK), Ability.entries.filter { it.allowsAlways })
    }

    @Test
    fun `always needs a remembered device and survives the session`() {
        assertEquals(RequestError.NotRemembered, refusal(LAPTOP, "Laptop", Ability.LINK, Scope.ALWAYS))
        remembered.ids += LAPTOP
        assertEquals(Scope.ALWAYS, (allow(LAPTOP, Ability.LINK, Scope.ALWAYS) as Outcome.Granted).grant.scope)
        a.endSession(LAPTOP)
        assertTrue(a.isGranted(LAPTOP, Ability.LINK))
        assertTrue(a.stop(LAPTOP, Ability.LINK), "Stop still revokes an always grant")
        assertFalse(a.isGranted(LAPTOP, Ability.LINK))
        allow(LAPTOP, Ability.FILES, Scope.ALWAYS)
        a.forgetDevice(LAPTOP)
        assertTrue(a.grants.isEmpty())
    }

    @Test
    fun `always falls back to session if the device is forgotten mid prompt`() {
        remembered.ids += LAPTOP
        val id = ask(LAPTOP, "Laptop", Ability.FILES, Scope.ALWAYS).id
        remembered.ids -= LAPTOP
        val grant = (a.decide(id, true) as Outcome.Granted).grant
        assertEquals(Scope.SESSION, grant.scope, "never more than was shown")
    }

    @Test
    fun `a name the receiver would refuse gets no prompt`() {
        for (bad in listOf("", "   ", "Evil\u202Epot", "line\nbreak", "n".repeat(65))) {
            assertTrue(refusal(LAPTOP, bad, Ability.CAST) is RequestError.Invalid, "'$bad' must be refused")
        }
        assertTrue(refusal("", "Laptop", Ability.CAST) is RequestError.Invalid)
        assertNull(a.prompt)
    }

    @Test
    fun `asking again for a granted ability shows no prompt`() {
        allow(LAPTOP, Ability.NOTICES)
        assertEquals(RequestError.AlreadyGranted, refusal(LAPTOP, "Laptop", Ability.NOTICES))
    }

    @Test
    fun `wire names are stable`() {
        assertEquals(
            listOf(
                "cast", "audio", "second_screen", "input", "clipboard",
                "files", "link", "notices", "camera", "remote_view",
            ),
            Ability.entries.map { it.wire },
        )
        for (ability in Ability.entries) assertEquals(ability, Ability.fromWire(ability.wire))
        assertNull(Ability.fromWire("keyboard"))
        assertEquals("always", Scope.ALWAYS.wire)
        assertNull(AbilityMessage("keyboard", AbilityAction.Request).ability)
    }

    @Test
    fun `payloads never show in toString`() {
        assertEquals("Key { .. }", InputEvent.Key(30, true).toString())
        assertFalse(Notice("Bank", "Your code is 123456").toString().contains("123456"))
    }

    @Test
    fun `remembered devices over the gate's store wipe the secret and read a throw as not remembered`() {
        val handed = ArrayList<ByteArray>()
        val store = object : RememberedSenders {
            override fun secret(senderId: String): ByteArray? = when (senderId) {
                LAPTOP -> "abcd".toByteArray().also { handed += it }
                PHONE -> throw IllegalStateException("unreadable")
                else -> null
            }

            override fun remember(senderId: String, secret: ByteArray) = error("not called")
        }
        val devices = RememberedDevices.of(store)
        assertTrue(devices.isRemembered(LAPTOP))
        assertTrue(handed.single().all { it == 0.toByte() }, "the copy is wiped")
        assertFalse(devices.isRemembered(PHONE))
        assertFalse(devices.isRemembered("openplay-unknown"))
    }
}
