package org.openplay.app.receive.links

import java.nio.file.Files
import java.nio.file.Path
import java.security.MessageDigest
import org.junit.jupiter.api.Assertions.assertArrayEquals
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.io.TempDir
import org.openplay.core.abilities.Abilities
import org.openplay.core.abilities.Ability
import org.openplay.core.abilities.RememberedDevices
import org.openplay.core.abilities.RequestResult
import org.openplay.core.abilities.Scope
import org.openplay.core.links.DataChannel
import org.openplay.core.links.LinkAbility
import org.openplay.core.links.LinkGrants
import org.openplay.core.links.SendResult
import org.openplay.core.links.clipboard.Arrived
import org.openplay.core.links.clipboard.ClipboardItem
import org.openplay.core.links.clipboard.ClipboardLink
import org.openplay.core.links.clipboard.ClipboardMode
import org.openplay.core.links.clipboard.SendFrames
import org.openplay.core.links.files.FilesSendChannel
import org.openplay.core.links.files.SendPlan
import org.openplay.core.links.files.Sender
import org.openplay.core.links.files.SenderEvent
import org.openplay.core.links.pickup.LinkOpener
import org.openplay.core.protocol.AbilityAction
import org.openplay.core.protocol.AbilityDenyReason
import org.openplay.core.protocol.AbilityMessage
import org.openplay.core.protocol.Admitted
import org.openplay.core.protocol.ConnectionId
import org.openplay.core.protocol.SignalingMessage

/**
 * [LinksHub] on a desktop JVM with fake channels and a fake device side: ability questions and
 * grants, Quick Send from offer to saved file, Shared Clipboard, Pick Up links, Stop and the session's end.
 */
class LinksHubTest {
    @TempDir
    lateinit var tmp: Path

    private val replies = ArrayList<Pair<ConnectionId, SignalingMessage>>()
    private val clipboard = ArrayList<String>()
    private val opened = ArrayList<String>()
    private var now = 0L
    private val logged = ArrayList<String>()
    private lateinit var exportedTo: Path

    private fun hub(): LinksHub {
        exportedTo = Files.createDirectories(tmp.resolve("Downloads"))
        val files = ReceivedFiles(
            root = tmp.resolve("staging"),
            exporter = AndroidFreeExporter(exportedTo),
            worker = { it.run() },
        )
        return LinksHub(
            reply = { c, m -> replies += c to m },
            clock = { now },
            files = files,
            platform = object : LinksHub.Platform {
                override fun putOnClipboard(text: String) {
                    clipboard += text
                }

                override val opener = LinkOpener { opened += it }
            },
            post = { it() },
            onChange = {},
            log = { logged += it },
        ).also { it.admittedChanged(listOf(alice, bob)) }
    }

    /** The app-folder exporter: plain files, no Android. */
    private class AndroidFreeExporter(base: Path) : ReceivedFiles.Exporter by AndroidLinks.AppFolderExporter(base, "test folder")

    private fun ask(hub: LinksHub, c: ConnectionId, kind: String, action: AbilityAction = AbilityAction.Request) =
        hub.onAbility(c, AbilityMessage(kind, action))

    private fun answers(c: ConnectionId) = replies.filter { it.first == c }.map { (it.second as SignalingMessage.Ability).ability }

    private fun allow(hub: LinksHub, c: ConnectionId, kind: String) {
        ask(hub, c, kind)
        val q = (hub.current.question)!!
        hub.decideAbility(c, q.prompt, true)
    }

    @Test
    fun `a question from a sender that came through a relay says so`() {
        val hub = hub()
        hub.admittedChanged(listOf(alice, bob, Admitted(3, "Far laptop", 30u, false, true)))
        ask(hub, 1, "clipboard")
        assertFalse(hub.current.question!!.viaRelay)
        hub.decideAbility(1, hub.current.question!!.prompt, false)
        ask(hub, 3, "clipboard")
        assertTrue(hub.current.question!!.viaRelay)
    }

    @Test
    fun `nothing is granted and no channel is kept until a person allows`() {
        val hub = hub()
        ask(hub, 1, "files")
        val q = (hub.current.question)!!
        assertEquals(Ability.FILES, q.ability)
        assertEquals("Alice laptop wants to send you files", q.text)
        assertFalse(hub.accepts(1, "files"), "asking is not allowing")
        assertTrue(answers(1).isEmpty(), "no answer before the person")
        hub.decideAbility(1, q.prompt, true)
        assertTrue(hub.accepts(1, "files"))
        assertFalse(hub.accepts(1, "clipboard"), "one ability's yes is not another's")
        assertFalse(hub.accepts(2, "files"), "nor another sender's")
        assertEquals(listOf(AbilityMessage("files", AbilityAction.Grant)), answers(1))
        assertNull(hub.current.question)
    }

    @Test
    fun `a no stands for the cast, and a stranger gets nothing`() {
        val hub = hub()
        ask(hub, 1, "clipboard")
        hub.decideAbility(1, hub.current.question!!.prompt, false)
        ask(hub, 1, "clipboard")
        assertNull(hub.current.question, "not asked again")
        assertEquals(
            List(2) { AbilityMessage("clipboard", AbilityAction.Deny(AbilityDenyReason.DENIED)) },
            answers(1),
        )
        ask(hub, 9, "files") // not admitted
        assertTrue(answers(9).isEmpty())
        assertFalse(hub.accepts(9, "files"))
    }

    @Test
    fun `one question at a time - another gets busy, the same one asked twice waits`() {
        val hub = hub()
        ask(hub, 1, "files")
        ask(hub, 1, "files")
        assertTrue(answers(1).isEmpty())
        ask(hub, 1, "link")
        ask(hub, 2, "clipboard")
        assertEquals(listOf(AbilityMessage("link", AbilityAction.Deny(AbilityDenyReason.BUSY))), answers(1))
        assertEquals(listOf(AbilityMessage("clipboard", AbilityAction.Deny(AbilityDenyReason.BUSY))), answers(2))
        assertEquals(Ability.FILES, hub.current.question!!.ability)
    }

    @Test
    fun `an ability this build lacks is unsupported`() {
        val hub = hub()
        ask(hub, 1, "camera")
        ask(hub, 1, "future_thing")
        ask(hub, 1, "camera", AbilityAction.Stop)
        assertEquals(
            listOf("camera", "future_thing").map { AbilityMessage(it, AbilityAction.Deny(AbilityDenyReason.UNSUPPORTED)) },
            answers(1),
        )
    }

    @Test
    fun `a question taken back three times is not asked again`() {
        val hub = hub()
        repeat(3) {
            ask(hub, 1, "files")
            ask(hub, 1, "files", AbilityAction.Stop)
        }
        ask(hub, 1, "files")
        assertNull(hub.current.question)
        assertEquals(listOf(AbilityMessage("files", AbilityAction.Deny(AbilityDenyReason.DENIED))), answers(1))
    }

    @Test
    fun `a channel whose grant ended while it opened is closed`() {
        val hub = hub()
        val pair = Wire("files")
        hub.onChannel(1, pair.receiver)
        assertTrue(pair.receiver.closed)
    }

    @Test
    fun `a file arrives only after Accept, intact, and leaves nothing behind`() {
        val hub = hub()
        allow(hub, 1, "files")
        val source = tmp.resolve("notes.txt")
        val content = ByteArray(200_000) { (it * 31 + 7).toByte() }
        Files.write(source, content)
        val pair = Wire("files")
        hub.onChannel(1, pair.receiver)
        val events = ArrayList<SenderEvent>()
        val send = FilesSendChannel(pair.sender, Sender(SendPlan.fromPaths(listOf(source)))) { events += it }
        send.attach()
        send.start()
        pair.pump()
        val offered = hub.current.transfer!!.stage as TransferStage.Offered
        assertEquals(listOf("notes.txt" to 200_000uL), offered.names)
        assertEquals(0, Files.list(exportedTo).count(), "nothing written before Accept")
        hub.decideTransfer(1, offered.offer, true)
        repeat(50) {
            pair.pump()
            send.retry()
        }
        assertEquals(listOf(SenderEvent.Accepted, SenderEvent.Done), events.filter { it != SenderEvent.Nothing })
        val stage = hub.current.transfer!!.stage
        assertEquals(TransferStage.Saved(1, "test folder"), stage)
        assertArrayEquals(sha256(content), sha256(Files.readAllBytes(exportedTo.resolve("notes.txt"))))
        assertEquals(0, Files.list(tmp.resolve("staging")).count(), "the transfer's folder is gone")
    }

    @Test
    fun `Decline writes nothing and Stop closes the channel and refuses the next`() {
        val hub = hub()
        allow(hub, 1, "files")
        val source = tmp.resolve("a.bin").also { Files.write(it, byteArrayOf(1, 2, 3)) }
        val pair = Wire("files")
        hub.onChannel(1, pair.receiver)
        val send = FilesSendChannel(pair.sender, Sender(SendPlan.fromPaths(listOf(source))))
        send.attach()
        send.start()
        pair.pump()
        val offered = hub.current.transfer!!.stage as TransferStage.Offered
        hub.decideTransfer(1, offered.offer, false)
        pair.pump()
        assertNull(hub.current.transfer)
        assertEquals(0, Files.list(exportedTo).count())

        replies.clear()
        hub.stopByUser(1, Ability.FILES)
        assertFalse(hub.accepts(1, "files"))
        assertTrue(pair.receiver.closed)
        assertEquals(listOf(AbilityMessage("files", AbilityAction.Stop)), answers(1))
        val again = Wire("files")
        hub.onChannel(1, again.receiver)
        assertTrue(again.receiver.closed, "no grant, no channel")
        ask(hub, 1, "files")
        assertNull(hub.current.question, "Stop here stands for the cast")
    }

    @Test
    fun `the session ending closes every channel and ends every grant`() {
        val hub = hub()
        allow(hub, 1, "files")
        allow(hub, 1, "clipboard")
        allow(hub, 1, "link")
        val pairs = listOf("files", "clipboard", "link").map { Wire(it).also { p -> hub.onChannel(1, p.receiver) } }
        assertTrue(pairs.none { it.receiver.closed })
        hub.endSession(1)
        assertTrue(pairs.all { it.receiver.closed })
        assertFalse(hub.accepts(1, "files") || hub.accepts(1, "clipboard") || hub.accepts(1, "link"))
        assertTrue(hub.current.grants.isEmpty())
    }

    @Test
    fun `stopping receiving ends every sender's links`() {
        val hub = hub()
        allow(hub, 1, "files")
        val files = Wire("files").also { hub.onChannel(1, it.receiver) }
        hub.endAll()
        assertTrue(files.receiver.closed)
        assertFalse(hub.accepts(1, "files"))
        assertTrue(hub.current.grants.isEmpty())
    }

    @Test
    fun `the admitted list losing a sender ends its session`() {
        val hub = hub()
        allow(hub, 1, "clipboard")
        hub.admittedChanged(listOf(bob))
        assertFalse(hub.accepts(1, "clipboard"))
    }

    @Test
    fun `clipboard text goes on the clipboard, and a sensitive copy is never sent`() {
        val hub = hub()
        allow(hub, 1, "clipboard")
        val pair = Wire("clipboard")
        hub.onChannel(1, pair.receiver)
        val theirs = ClipboardLink("receiver", ClipboardMode.ON_DEMAND)
        val frames = theirs.sendNow(grantedTo("receiver", Ability.CLIPBOARD), ClipboardItem.text("hello phone"), 1) as SendFrames.Frames
        frames.frames.forEach { pair.sender.send(it) }
        pair.pump()
        assertEquals(listOf("hello phone"), clipboard)

        hub.sendClipboard(1, "a secret", sensitive = true)
        assertEquals("That copy is marked as sensitive and was not sent.", hub.current.note)
        assertTrue(pair.receiver.sent.isEmpty())

        hub.sendClipboard(1, "from the phone", sensitive = false)
        val got = pair.receiver.sent.map { theirs.onFrame(grantedTo("receiver", Ability.CLIPBOARD), it, 2) }
        assertEquals(Arrived.Text::class, got.last()::class)
        assertEquals("from the phone", (got.last() as Arrived.Text).text)
    }

    @Test
    fun `a link is shown and opens only on Open, once`() {
        val hub = hub()
        allow(hub, 1, "link")
        val pair = Wire("link")
        hub.onChannel(1, pair.receiver)
        pair.sender.send("https://Example.org/a?b=1".toByteArray())
        pair.pump()
        val link = (hub.current.link)!!
        assertEquals("https://example.org/a?b=1", link.url)
        assertEquals("Alice laptop (name chosen by the sender) wants to open example.org", link.text)
        assertTrue(opened.isEmpty(), "never opened by itself")
        hub.decideLink(link.id, true)
        hub.decideLink(link.id, true)
        assertEquals(listOf("https://example.org/a?b=1"), opened)
        assertNull(hub.current.link)
    }

    @Test
    fun `a hostile link is refused before any prompt, and three in a row close the channel`() {
        val hub = hub()
        allow(hub, 1, "link")
        val pair = Wire("link")
        hub.onChannel(1, pair.receiver)
        replies.clear()
        for (bad in listOf("javascript:alert(1)", "file:///etc/passwd", "https://user:pw@example.org/")) {
            pair.sender.send(bad.toByteArray())
            pair.pump()
            assertNull(hub.current.link)
        }
        assertTrue(opened.isEmpty())
        assertTrue(pair.receiver.closed)
        assertFalse(hub.accepts(1, "link"))
        assertEquals(listOf(AbilityMessage("link", AbilityAction.Stop)), answers(1))
    }

    @Test
    fun `Dismiss opens nothing, and a link waiting is not replaced`() {
        val hub = hub()
        allow(hub, 1, "link")
        val pair = Wire("link")
        hub.onChannel(1, pair.receiver)
        pair.sender.send("https://first.example/".toByteArray())
        pair.sender.send("https://second.example/".toByteArray())
        pair.pump()
        val link = hub.current.link!!
        assertEquals("https://first.example/", link.url)
        assertEquals("Another link from Alice laptop was not shown: one is waiting already.", hub.current.note)
        hub.decideLink(link.id, false)
        assertNull(hub.current.link, "the second was dropped, not queued")
        hub.tick()
        assertNull(hub.current.link)
        assertTrue(opened.isEmpty())
    }

    @Test
    fun `three links dismissed in a row stop Pick Up for the cast, and an Open starts the count again`() {
        val hub = hub()
        allow(hub, 1, "link")
        val pair = Wire("link")
        hub.onChannel(1, pair.receiver)
        replies.clear()
        fun answer(open: Boolean) {
            // Past the limit of five links in ten seconds.
            now += 3_000
            pair.sender.send("https://example.org/".toByteArray())
            pair.pump()
            hub.decideLink(hub.current.link!!.id, open)
        }
        answer(false)
        answer(false)
        answer(true)
        answer(false)
        answer(false)
        assertTrue(answers(1).isEmpty(), "two in a row are not three")
        assertFalse(pair.receiver.closed)
        answer(false)
        assertTrue(pair.receiver.closed)
        assertFalse(hub.accepts(1, "link"))
        assertEquals(listOf(AbilityMessage("link", AbilityAction.Stop)), answers(1))
        replies.clear()
        ask(hub, 1, "link")
        assertNull(hub.current.question, "not asked again in this cast")
        assertEquals(listOf(AbilityMessage("link", AbilityAction.Deny(AbilityDenyReason.DENIED))), answers(1))
    }

    @Test
    fun `a typed link goes out on a press, checked and normalised, and is never called opened`() {
        val hub = hub()
        allow(hub, 1, "link")
        assertFalse(hub.current.grants.single().connected, "no channel yet, no box")
        val pair = Wire("link")
        val got = ArrayList<String>()
        pair.sender.setOnMessage { got += String(it, Charsets.UTF_8) }
        hub.onChannel(1, pair.receiver)
        assertTrue(hub.current.grants.single().connected)
        pair.pump()
        assertTrue(got.isEmpty(), "nothing is sent by itself")
        hub.sendLink(1, "  HTTPS://Example.org:443/a?b=1 ")
        pair.pump()
        assertEquals(listOf("https://example.org/a?b=1"), got)
        assertEquals("Link sent to Alice laptop. It opens there only if someone presses Open.", hub.current.note)
        assertTrue(opened.isEmpty())
        for (bad in listOf("javascript:alert(1)", "not a link", "https://user@example.org/")) {
            hub.sendLink(1, bad)
            assertTrue(hub.current.note!!.startsWith("This cannot be sent: "), bad)
        }
        hub.sendLink(2, "https://example.org/")
        assertEquals("Links are no longer shared with that device.", hub.current.note, "the other sender has no grant")
        pair.pump()
        assertEquals(1, got.size)
        assertFalse(logged.any { "example" in it }, "no link in a log")
    }

    @Test
    fun `five links in ten seconds go out, and a busy channel keeps one until it takes it`() {
        val hub = hub()
        allow(hub, 1, "link")
        val pair = Wire("link")
        hub.onChannel(1, pair.receiver)
        pair.receiver.busy = true
        hub.sendLink(1, "https://example.org/0")
        assertTrue(pair.receiver.sent.isEmpty())
        pair.receiver.busy = false
        hub.tick()
        assertEquals(1, pair.receiver.sent.size)
        for (n in 1..5) hub.sendLink(1, "https://example.org/$n")
        assertEquals(5, pair.receiver.sent.size)
        assertEquals("Too many links in a short time. Wait a few seconds.", hub.current.note)
    }

    @Test
    fun `Stop, a no and a channel the computer closes each leave nothing to send to`() {
        val hub = hub()
        ask(hub, 1, "link")
        hub.decideAbility(1, hub.current.question!!.prompt, false)
        val refused = Wire("link")
        hub.onChannel(1, refused.receiver)
        hub.sendLink(1, "https://example.org/")
        assertTrue(refused.receiver.closed)
        assertTrue(refused.receiver.sent.isEmpty())

        allow(hub, 2, "link")
        val pair = Wire("link")
        hub.onChannel(2, pair.receiver)
        replies.clear()
        hub.channelClosed(2, pair.receiver)
        assertEquals(listOf(AbilityMessage("link", AbilityAction.Stop)), answers(2))
        assertFalse(hub.accepts(2, "link"), "the permission was the open channel")
        assertTrue(hub.current.grants.isEmpty())
        hub.sendLink(2, "https://example.org/")
        assertTrue(pair.receiver.sent.isEmpty())
    }

    @Test
    fun `the question has the host and the sender apart, and a long link is cut for the screen but opened whole`() {
        val hub = hub()
        allow(hub, 1, "link")
        val pair = Wire("link")
        hub.onChannel(1, pair.receiver)
        val long = "https://example.org:8443/" + "a".repeat(600) + "?end=1"
        pair.sender.send(long.toByteArray())
        pair.pump()
        val link = hub.current.link!!
        assertEquals("example.org:8443", link.host)
        assertEquals("Alice laptop", link.sender)
        assertEquals(long, link.url)
        assertTrue(link.shownUrl.length <= 160, "cut for the screen")
        assertTrue(link.shownUrl.startsWith("https://example.org:8443/"))
        assertTrue(link.shownUrl.contains("\u2026") && link.shownUrl.endsWith("?end=1"), "both ends are kept")
        hub.decideLink(link.id, true)
        assertEquals(listOf(long), opened)
    }

    @Test
    fun `no link that arrives is in a log or the note`() {
        val hub = hub()
        allow(hub, 1, "link")
        val pair = Wire("link")
        hub.onChannel(1, pair.receiver)
        for (raw in listOf("https://secret.example/path", "https://secret.example/second", "ftp://secret.example/")) {
            pair.sender.send(raw.toByteArray())
        }
        pair.pump()
        assertFalse(hub.current.note!!.contains("secret"))
        hub.decideLink(hub.current.link!!.id, true)
        assertTrue(logged.isNotEmpty())
        assertFalse(logged.any { "secret" in it || "://" in it })
        assertFalse(hub.current.toString().contains("secret"))
    }

    @Test
    fun `the dismissals are still counted after the sender stops and asks again`() {
        val hub = hub()
        fun channel(): Wire {
            allow(hub, 1, "link")
            return Wire("link").also { hub.onChannel(1, it.receiver) }
        }
        fun dismiss(pair: Wire) {
            now += 3_000
            pair.sender.send("https://example.org/".toByteArray())
            pair.pump()
            hub.decideLink(hub.current.link!!.id, false)
        }
        val first = channel()
        dismiss(first)
        dismiss(first)
        ask(hub, 1, "link", AbilityAction.Stop)
        val second = channel()
        replies.clear()
        dismiss(second)
        assertTrue(second.receiver.closed)
        assertEquals(listOf(AbilityMessage("link", AbilityAction.Stop)), answers(1))
    }

    @Test
    fun `one sender ending leaves another's waiting link`() {
        val hub = hub()
        allow(hub, 1, "link")
        allow(hub, 2, "link")
        val a = Wire("link")
        val b = Wire("link")
        hub.onChannel(1, a.receiver)
        hub.onChannel(2, b.receiver)
        b.sender.send("https://b.example/".toByteArray())
        b.pump()
        hub.endSession(1)
        val link = hub.current.link!!
        assertEquals(2L, link.connection)
        hub.decideLink(link.id, true)
        assertEquals(listOf("https://b.example/"), opened)
    }

    @Test
    fun `a link from a sender that came through a relay says so`() {
        val hub = hub()
        hub.admittedChanged(listOf(alice, bob, Admitted(3, "Far laptop", 30u, false, true)))
        for ((c, relayed) in listOf(1L to false, 3L to true)) {
            allow(hub, c, "link")
            val pair = Wire("link")
            hub.onChannel(c, pair.receiver)
            pair.sender.send("https://example.org/".toByteArray())
            pair.pump()
            assertEquals(relayed, hub.current.link!!.viaRelay)
            hub.decideLink(hub.current.link!!.id, true)
        }
    }

    private fun grantedTo(device: String, ability: Ability): LinkGrants {
        val a = Abilities(RememberedDevices { false })
        val p = (a.request(device, "peer", ability, Scope.SESSION) as RequestResult.Prompted).prompt
        a.decide(p.id, true)
        return LinkGrants { id, l: LinkAbility -> a.isGranted(id, Ability.fromWire(l.wire)!!) }
    }

    private fun sha256(b: ByteArray) = MessageDigest.getInstance("SHA-256").digest(b)

    /** Two ends of an in-memory channel; [pump] delivers queued messages in order. */
    private class Wire(label: String) {
        private val queue = ArrayDeque<Pair<End, ByteArray>>()
        val sender = End(label)
        val receiver = End(label)

        inner class End(override val label: String) : DataChannel {
            var listener: ((ByteArray) -> Unit)? = null
            var closed = false
            var busy = false
            val sent = ArrayList<ByteArray>()
            private val peer get() = if (this === sender) receiver else sender

            override fun send(message: ByteArray): SendResult {
                if (closed || peer.closed) return SendResult.CLOSED
                if (busy) return SendResult.BUSY
                sent += message.copyOf()
                queue.addLast(peer to message.copyOf())
                return SendResult.SENT
            }

            override fun setOnMessage(listener: ((ByteArray) -> Unit)?) {
                this.listener = listener
            }

            override fun close() {
                closed = true
            }
        }

        fun pump() {
            while (queue.isNotEmpty()) {
                val (to, m) = queue.removeFirst()
                if (!to.closed) to.listener?.invoke(m)
            }
        }
    }

    companion object {
        val alice = Admitted(1, "Alice laptop", 30u, false, false)
        val bob = Admitted(2, "Bob laptop", 30u, false, false)
    }
}
