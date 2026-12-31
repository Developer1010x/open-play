package org.openplay.app.receive

import android.app.Activity
import android.graphics.Color
import android.net.ConnectivityManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.WindowInsets
import android.view.WindowInsetsController
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView
import org.openplay.BuildConfig
import org.openplay.app.about.AboutActivity
import org.openplay.app.about.AboutText
import org.openplay.app.receive.captions.CaptionsControls
import org.openplay.app.receive.links.AbilityQuestion
import org.openplay.app.receive.links.AndroidLinks
import org.openplay.app.receive.links.GrantView
import org.openplay.app.ui.LinkEntry
import org.openplay.app.ui.RecentsPicture
import org.openplay.app.receive.links.LinkView
import org.openplay.app.receive.links.LinksView
import org.openplay.app.receive.links.TransferStage
import org.openplay.app.receive.links.TransferView
import org.openplay.app.ui.ButtonStyle
import org.openplay.app.ui.Kit
import org.openplay.app.ui.Node
import org.openplay.app.ui.TextStyle
import org.openplay.app.ui.show
import org.openplay.core.abilities.Ability
import org.openplay.R
import org.openplay.core.net.ArmedKey
import org.openplay.core.net.QuestionSlot
import org.openplay.core.protocol.GateStatus
import org.openplay.core.protocol.ReachText
import org.openplay.core.reach.ReachView
import org.openplay.core.reach.ReachWording
import org.webrtc.EglBase
import org.webrtc.RendererCommon
import org.webrtc.SurfaceViewRenderer
import java.net.Inet4Address

/**
 * The receiver's pages, shared by both builds: waiting (name, address, short
 * fingerprint, "Forget remembered devices"), the Allow prompt, the code, and
 * the cast itself. Like the desktop receiver (`window/prompt.rs`): the prompt says the
 * name is the sender's choice, "Remember this device" starts unticked for each
 * prompt, and Allow and Deny work only 800 ms after the prompt appears
 * ([QuestionSlot]). Nothing here answers for the person. A request that came
 * through a relay says so, and has no "Remember this device".
 *
 * [openReach] opens the Reach page; null in a build that does not offer
 * receiving through a relay (the board), whose waiting page then has no button.
 */
class ReceiverScreen(
    private val activity: Activity,
    private val role: String,
    private val extras: List<Pair<Int, () -> Unit>> = emptyList(),
    private val openReach: (() -> Unit)? = null,
) {
    private val main = Handler(Looper.getMainLooper())
    private val slot = QuestionSlot()
    private val kit = Kit(activity)
    /** The recents picture is stored by Android: off while a link is on this page or in a box. */
    private val recents = RecentsPicture.of(activity)
    private val content = kit.column().apply { gravity = Gravity.CENTER_VERTICAL }
    private val pages: View = kit.page(content)

    /** What [content] shows. Another page is built afresh, so a press begun on one never counts on the next. */
    private var pageKey: Any? = null

    /**
     * The cast (#188, #189): black, the video in the middle at its own aspect
     * ratio (letterboxed or pillarboxed, never cropped or stretched), and a bar
     * with the status and End over it. A tap on the video shows or hides the bar.
     */
    private val videoBox = FrameLayout(activity)
    private val castStatus = TextView(activity).apply {
        setTextColor(Color.WHITE)
        textSize = 16f
        setPadding(dp(12), 0, dp(12), 0)
    }
    private var castEnd: () -> Unit = {}
    /** Live captions of the cast on screen (#194). A notice brings the bars up. */
    private val captions: CaptionsControls = CaptionsControls(activity, kit, recents) { showBars(true) }
    private val castBar = LinearLayout(activity).apply {
        orientation = LinearLayout.VERTICAL
        setBackgroundColor(Color.argb(0x99, 0, 0, 0))
        setPadding(dp(8), dp(8), dp(8), dp(8))
        val row = LinearLayout(activity).apply {
            gravity = Gravity.CENTER_VERTICAL
            addView(castStatus, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f))
            addView(captions.button)
            addView(kit.button("End", ButtonStyle.DANGER) { castEnd() })
        }
        addView(row, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT))
        addView(captions.reason)
        setOnApplyWindowInsetsListener { v, insets ->
            @Suppress("DEPRECATION")
            v.setPadding(dp(8) + insets.systemWindowInsetLeft, dp(8) + insets.systemWindowInsetTop, dp(8) + insets.systemWindowInsetRight, dp(8))
            insets
        }
    }
    /** Over the video, at the bottom: a transfer's progress, Send clipboard, Stop, and the last note. */
    private val linksBar = LinearLayout(activity).apply {
        orientation = LinearLayout.VERTICAL
        gravity = Gravity.CENTER_HORIZONTAL
        setBackgroundColor(Color.argb(0x99, 0, 0, 0))
        setPadding(dp(8), dp(4), dp(8), dp(4))
        visibility = View.GONE
    }
    /** The bottom of the cast: the captions above the links bar. */
    private val lowerBars = LinearLayout(activity).apply {
        orientation = LinearLayout.VERTICAL
        addView(captions.band, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT))
        addView(linksBar, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT))
        // As the top bar: clear of the system bars, which are at the bottom here.
        setOnApplyWindowInsetsListener { v, insets ->
            @Suppress("DEPRECATION")
            v.setPadding(insets.systemWindowInsetLeft, 0, insets.systemWindowInsetRight, insets.systemWindowInsetBottom)
            insets
        }
    }
    private val castLayer = FrameLayout(activity).apply {
        setBackgroundColor(Color.BLACK)
        visibility = View.GONE
        addView(videoBox, FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT))
        addView(castBar, FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT, Gravity.TOP))
        addView(lowerBars, FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT, Gravity.BOTTOM))
        setOnClickListener { showBars(castBar.visibility != View.VISIBLE) }
    }

    /**
     * The bars go by themselves: the picture is then all there is to draw, and
     * nothing covers it. They stay while the links bar has something in it.
     */
    private val hideBars = Runnable { if (linksBar.childCount == 0) showBars(false) }

    private fun showBars(on: Boolean) {
        main.removeCallbacks(hideBars)
        castBar.visibility = if (on) View.VISIBLE else View.GONE
        linksBar.visibility = if (on && linksBar.childCount > 0) View.VISIBLE else View.GONE
        if (on) main.postDelayed(hideBars, BARS_MS)
    }

    private var renderer: SurfaceViewRenderer? = null
    /** The engine's EglBase the view was made with; a new engine means a new view. */
    private var rendererEgl: EglBase? = null

    private var wasWide = kit.wide

    val view: View = FrameLayout(activity).apply {
        // Turning the device can make room for two columns, or take it away.
        addOnLayoutChangeListener { v, _, _, _, _, _, _, _, _ ->
            if (kit.wide != wasWide) {
                wasWide = kit.wide
                v.post { render(last) }
            }
        }
        addView(pages, FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT))
        addView(castLayer, FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT))
    }

    /** Where the saving code puts received files on this device. */
    private val filesSavedIn by lazy { AndroidLinks.exporter(activity).where }

    /** The links question on screen: its buttons work only after [QuestionSlot.ARM_AFTER_MS]. */
    private val linksArm = ArmedKey()

    /** Only the phone sends links; the board shows the ones it gets. */
    private val sendsLinks = BuildConfig.FLAVOR == "phone"

    /** The "Send link" box of each sender Pick Up is on with: it keeps what is typed while pages change. */
    private val linkEntries = HashMap<Long, LinkEntry>()

    private var remember = false
    private var rememberFor: QuestionSlot.Question? = null
    private var note: String? = null

    /** "Forget remembered devices" was pressed and its question is on the waiting page. */
    private var confirmForget = false
    private var last: ReceiverController.State = ReceiverController.State.Starting
    private val rearm = Runnable { render(last) }

    val listener: (ReceiverController.State) -> Unit = { render(it) }

    /** The activity is coming to the front again: a question that waited is disarmed. */
    fun attach() {
        slot.rearm()
        linksArm.rearm()
    }

    /** The activity stopped: let go of the video view (it is made again on the next state). */
    fun detach() {
        main.removeCallbacks(rearm)
        // Leaving the screen turns captions off and lets the recogniser go.
        captions.leave()
        hideCast()
        confirmForget = false
    }

    private fun render(state: ReceiverController.State) {
        last = state
        main.removeCallbacks(rearm)
        val running = state as? ReceiverController.State.Running
        forgetLinks(running?.links?.grants.orEmpty())
        recents.hold(RecentsPicture.Reason.LINK_QUESTION, running?.links?.link != null)
        val cast = running?.casts?.firstOrNull()
        // A prompt or code for another sender, or a links question, always comes first: it needs the person.
        val shown = cast != null && running.egl != null && running.status == GateStatus.Waiting && !running.links.asks
        // Captions only run while their picture is on screen.
        captions.follow(cast?.connection?.takeIf { shown }, cast != null && cast.connection in running.sounding)
        if (cast != null && running.egl != null && shown) {
            showCast(cast, running.egl)
        } else {
            hideCast()
        }
        when (state) {
            ReceiverController.State.Starting -> {
                slot.show(GateStatus.Waiting)
                page("starting", title("Starting…"))
            }
            is ReceiverController.State.Failed -> {
                slot.show(GateStatus.Waiting)
                page("failed", title("OpenPlay cannot receive"), text(state.reason))
            }
            is ReceiverController.State.Running -> running(state)
        }
    }

    /** One card in the middle: a question, a code or a message. */
    private fun page(key: Any, vararg nodes: Node?) = showPage(key, listOf(Node.Group(Node.Kind.CARD, nodes.filterNotNull())))

    private fun showPage(key: Any, nodes: List<Node>, twoColumns: Boolean = false) {
        content.twoColumns = twoColumns
        if (key != pageKey) {
            pageKey = key
            content.removeAllViews()
        }
        kit.show(content, nodes + muted("${activity.getString(R.string.app_name)} ${BuildConfig.VERSION_NAME} ($role)"))
    }

    /** A box whose Pick Up stopped is emptied and dropped: a link typed for one grant is not kept for the next. */
    private fun forgetLinks(grants: List<GrantView>) {
        val on = grants.filter { it.ability == Ability.LINK && it.connected }.map { it.connection }.toSet()
        linkEntries.keys.filter { it !in on }.forEach { linkEntries.remove(it)?.forget() }
        holdForBoxes()
    }

    private fun holdForBoxes() = recents.hold(RecentsPicture.Reason.LINK_BOX, linkEntries.values.any { it.holdsText() })

    private fun running(state: ReceiverController.State.Running) {
        val question = slot.show(state.status)
        if (question != rememberFor) {
            // Each prompt starts unticked; a tick never carries to the next sender.
            remember = false
            rememberFor = question
        }
        // One question at a time: the gate's first, then the links' (never together).
        val links = state.links
        val linksKey: Any? = when {
            question != null -> null
            links.question != null -> links.question.prompt
            links.transfer?.stage is TransferStage.Offered -> links.transfer.stage.offer
            links.link != null -> links.link.id
            else -> null
        }
        linksArm.show(linksKey)
        // A question about forgetting does not wait behind another page.
        if (state.status != GateStatus.Waiting || linksKey != null || state.admitted.isNotEmpty()) confirmForget = false
        when (val status = state.status) {
            is GateStatus.PendingConsent -> prompt(status, question)
            is GateStatus.ShowingCode -> code(status)
            GateStatus.Waiting -> when {
                links.question != null -> abilityQuestion(links.question)
                links.transfer?.stage is TransferStage.Offered -> offer(links.transfer, links.transfer.stage)
                links.link != null -> linkQuestion(links.link)
                state.admitted.isNotEmpty() -> connected(state)
                else -> waiting(state)
            }
        }
        if (question != null && !slot.armed(question)) main.postDelayed(rearm, slot.msUntilArmed() + 20)
        if (linksKey != null && !linksArmed(linksKey)) main.postDelayed(rearm, linksArm.msUntilArmed() + 20)
        // The countdown on the Reach card.
        if (state.reach is ReachView.Ready || state.reach is ReachView.Pause) main.postDelayed(rearm, 1_000)
    }

    private fun linksArmed(key: Any?) = linksArm.armed(key)

    /** A tap counts only for the question on screen, once its buttons are armed. */
    private fun linksAnswer(key: Any?, action: () -> Unit) {
        if (!linksArmed(key)) return
        linksArm.answered()
        action()
    }

    private fun abilityQuestion(q: AbilityQuestion) {
        val armed = linksArmed(q.prompt)
        fun decide(allow: Boolean) = linksAnswer(q.prompt) { ReceiverController.decideAbility(q.connection, q.prompt, allow) }
        page(
            "ability" to q.prompt,
            title(
                when (q.ability) {
                    Ability.FILES -> "Allow files from this device?"
                    Ability.CLIPBOARD -> "Share clipboards with this device?"
                    Ability.LINK -> if (sendsLinks) "Send web links to and from this device?" else "Allow this device to send links?"
                    else -> "Allow this?"
                },
            ),
            name(q.text),
            text("The name is chosen by the sender. This lasts until the cast ends."),
            when (q.ability) {
                Ability.FILES -> text(AndroidLinks.filesQuestion(filesSavedIn))
                Ability.CLIPBOARD -> text(
                    "Text it sends goes on this device's clipboard. Android lets an app read the clipboard only while it is on " +
                        "screen, so text from here goes only when you press Send clipboard.",
                )
                Ability.LINK -> text("Each link is shown to you first and opens only if you press Open.")
                else -> null
            },
            overInternet(q.viaRelay, clipboard = q.ability == Ability.CLIPBOARD),
            yesNo("Allow", "Deny", armed) { decide(it) },
        )
    }

    private fun offer(t: TransferView, o: TransferStage.Offered) = page(
        "offer" to o.offer,
        title("Accept these files?"),
        name(o.text),
        // Names were cleaned by the transfer rules (sanitizeFileName) before they reach the screen.
        *o.names.map { (name, size) -> text("$name (${bytes(size)})") }.toTypedArray(),
        if (o.count > o.names.size) text("and ${o.count - o.names.size} more") else null,
        text("Total ${bytes(o.total)}. Files are saved, never opened."),
        overInternet(t.viaRelay),
        yesNo("Accept", "Decline", linksArmed(o.offer)) { yes ->
            linksAnswer(o.offer) { ReceiverController.decideTransfer(t.connection, o.offer, yes) }
        },
    )

    private fun linkQuestion(l: LinkView) = page(
        "link" to l.id,
        title("Open this link?"),
        muted("From ${l.sender} (name chosen by the sender)"),
        name(l.host),
        Node.Text(TextStyle.LINK, l.shownUrl),
        if (l.lookAlike) Node.Text(TextStyle.WARNING, "Careful: this address may imitate another one.") else null,
        if (l.localNetwork) Node.Text(TextStyle.WARNING, "This address may be on this device or your local network.") else null,
        text("Nothing opens unless you press Open."),
        overInternet(l.viaRelay),
        // Right above the buttons, so that Open is never on screen without the host.
        Node.Text(TextStyle.HOST_AT_ANSWER, l.host),
        // Dismiss first, so that the first button in focus order opens nothing.
        yesNo("Open", "Dismiss", linksArmed(l.id), noFirst = true) { yes -> linksAnswer(l.id) { ReceiverController.decideLink(l.id, yes) } },
    )

    /** The warning on a question from a sender that came through a relay. */
    private fun overInternet(viaRelay: Boolean, clipboard: Boolean = false): Node? =
        if (viaRelay) {
            Node.Text(TextStyle.WARNING, if (clipboard) ReachWording.CLIPBOARD_VIA_INTERNET else ReachWording.VIA_INTERNET)
        } else {
            null
        }

    /** Progress, results, Send clipboard and Stop, for the page or the bar over the video. */
    private fun linksControls(links: LinksView): List<Node> {
        val out = mutableListOf<Node>()
        fun buttons(vararg b: Node) = out.add(Node.Group(Node.Kind.ROW, *b))
        // First, so that a box being typed in does not move when other lines come and go.
        if (sendsLinks) {
            for (g in links.grants.filter { it.ability == Ability.LINK }) {
                if (!g.connected) {
                    out += text("Pick Up allowed for ${g.sender}. Waiting for it to connect.")
                    continue
                }
                out += text("Send a link to ${g.sender}")
                val entry = linkEntries.getOrPut(g.connection) {
                    LinkEntry(activity, kit, { holdForBoxes() }) { typed -> ReceiverController.sendLink(g.connection, typed) }
                }
                // Keyed by the box itself: a new grant's box never leaves the old one in its place.
                out += Node.Custom(entry) { entry.view }
                if (g.viaRelay) out += Node.Text(TextStyle.WARNING, "${ReachWording.VIA_INTERNET} Links cross the internet.")
            }
        }
        links.transfer?.let { t ->
            fun ok() = Node.Action("OK", key = "transfer") { ReceiverController.dismissTransfer() }
            when (val stage = t.stage) {
                is TransferStage.Offered -> {}
                is TransferStage.Receiving -> {
                    out += text("Receiving files from ${t.sender}: ${bytes(stage.written)} of ${bytes(stage.total)}")
                    buttons(Node.Action("Cancel", key = t.connection) { ReceiverController.cancelTransfer(t.connection) })
                }
                TransferStage.Saving -> out += text("Saving the files from ${t.sender}…")
                is TransferStage.Saved -> {
                    out += text("${stage.count} file${if (stage.count == 1) "" else "s"} from ${t.sender} saved in ${stage.where}.")
                    buttons(ok())
                }
                is TransferStage.Ended -> {
                    out += text(stage.text)
                    buttons(ok())
                }
            }
        }
        for (g in links.grants) {
            fun stop(label: String) = Node.Action(label, key = g.connection) { ReceiverController.stopAbility(g.connection, g.ability) }
            when (g.ability) {
                Ability.CLIPBOARD -> {
                    out += text(if (g.connected) "Clipboard shared with ${g.sender}" else "Clipboard sharing with ${g.sender} is starting…")
                    val send = Node.Action("Send clipboard", key = g.connection, viewId = SEND_CLIPBOARD_VIEW_ID, guarded = true) {
                        // Read on the press: Android allows it only while this app is on screen.
                        ReceiverController.sendClipboard(g.connection, AndroidLinks.readClipboard(activity))
                    }
                    if (g.connected) buttons(send, stop("Stop clipboard")) else buttons(stop("Stop clipboard"))
                }
                Ability.FILES -> buttons(stop("Stop files"))
                Ability.LINK -> buttons(stop("Stop links"))
                else -> {}
            }
        }
        links.note?.let { out += text(it) }
        return out
    }

    private fun bytes(n: ULong): String {
        val v = n.toDouble()
        return when {
            n < 1024uL -> "$n bytes"
            n < 1024uL * 1024uL -> "%.1f KB".format(java.util.Locale.ROOT, v / 1024)
            n < 1024uL * 1024uL * 1024uL -> "%.1f MB".format(java.util.Locale.ROOT, v / (1024 * 1024))
            else -> "%.2f GB".format(java.util.Locale.ROOT, v / (1024.0 * 1024 * 1024))
        }
    }

    private fun waiting(state: ReceiverController.State.Running) {
        val (w, h) = realSize()
        val (sw, sh) = CastStatus.secondScreenSize(w, h)
        val ready = Node.Group(
            Node.Kind.CARD,
            Node.Text(TextStyle.GOOD, "● Ready to receive"),
            Node.Text(TextStyle.NAME, state.name),
            text("A computer on this network can find this device in its OpenPlay list."),
            section("Address"),
            Node.Text(TextStyle.MONO, addresses().joinToString("\n") { "$it:${state.port}" }.ifEmpty { "no network" }),
        )
        val actions = Node.Group(
            Node.Kind.STACK,
            extras.mapIndexed { i, (label, onClick) ->
                // One button stands out: the first.
                Node.Action(activity.getString(label), if (i == 0) ButtonStyle.PRIMARY else ButtonStyle.SECONDARY, onClick = onClick)
            } +
                listOfNotNull(
                    openReach?.takeIf { state.reach == ReachView.Off }?.let { open ->
                        Node.Action(ReachWording.RECEIVER_SWITCH, onClick = open)
                    },
                    state.reachNote?.let { text(it) },
                ) +
                forgetNodes() +
                listOfNotNull(note?.let { text(it) }) +
                Node.Action(AboutText.TITLE) { AboutActivity.open(activity) },
        )
        val details = Node.Group(
            Node.Kind.CARD,
            section("Second Screen"),
            muted("Screen: ${maxOf(w, h)} x ${minOf(w, h)}. Leave the size on Automatic on the computer (an older OpenPlay there: pick $sw x $sh) and hold this device sideways."),
            section("Fingerprint"),
            Node.Text(TextStyle.MONO, shortFingerprint(state.fingerprint)),
        )
        val reach = reachCard(state)
        showPage(
            Triple("waiting", kit.wide, reach != null),
            if (kit.wide) {
                listOf(Node.Group(Node.Kind.ROW, Node.Group(Node.Kind.STACK, listOfNotNull(ready, reach)), Node.Group(Node.Kind.STACK, actions, details)))
            } else {
                listOfNotNull(ready, reach, actions, details)
            },
            twoColumns = kit.wide,
        )
    }

    /** The button, or once pressed the question with Forget and Cancel: one more press forgets. */
    private fun forgetNodes(): List<Node> {
        fun ask(on: Boolean) {
            confirmForget = on
            note = null
            render(last)
        }
        if (!confirmForget) return listOf(Node.Action(ForgetWording.BUTTON) { ask(true) })
        return listOf(
            text(ForgetWording.QUESTION),
            Node.Group(
                Node.Kind.ROW,
                // Cancel first, so that the first button in focus order forgets nothing.
                Node.Action(ForgetWording.CANCEL) { ask(false) },
                Node.Action(ForgetWording.FORGET, ButtonStyle.DANGER) {
                    ask(false)
                    ReceiverController.forgetRemembered { ok ->
                        note = if (ok) ForgetWording.DONE else ForgetWording.FAILED
                        render(last)
                    }
                },
            ),
        )
    }

    /** While Reach is on: its ID to give away, or why there is none, and the way to turn it off. */
    private fun reachCard(state: ReceiverController.State.Running): Node? {
        val view = state.reach
        if (view == ReachView.Off) return null
        return Node.Group(
            Node.Kind.CARD,
            listOfNotNull(
                (view as? ReachView.Ready)?.let { muted(ReachWording.ID_TITLE) },
                (view as? ReachView.Ready)?.let { Node.Text(TextStyle.REACH_ID, it.id.toText()) },
                text(ReachWording.status(view, System.nanoTime() / 1_000_000)),
                Node.Action("Turn Reach off") { ReceiverController.reachOff() },
            ),
        )
    }

    private fun prompt(status: GateStatus.PendingConsent, question: QuestionSlot.Question?) = page(
        "prompt" to question,
        title("Allow this device to cast?"),
        // The gate has already refused any name with hidden or misleading characters (checkName).
        name(status.senderName),
        text("The name is chosen by the sender. Allow only a device you know."),
        // Over a relay nothing is remembered, so there is nothing to tick.
        if (status.viaRelay) {
            Node.Text(TextStyle.WARNING, ReachText.PROMPT)
        } else {
            Node.Check("Remember this device (no code next time)", remember, question) { remember = it }
        },
        yesNo("Allow", "Deny", slot.armed(question)) { answer(status.connection, status.prompt, question, it) },
    )

    private fun answer(connection: Long, prompt: org.openplay.core.protocol.PromptId, question: QuestionSlot.Question?, accept: Boolean) {
        // A tap that arrives before the buttons were armed, or for a question no longer shown, does nothing.
        if (!slot.armed(question)) return
        ReceiverController.decide(connection, prompt, accept, accept && remember)
        remember = false
    }

    private fun code(status: GateStatus.ShowingCode) {
        val code = status.code
        page(
            "code" to status.prompt,
            title("Type this code on ${status.senderName}"),
            Node.Text(TextStyle.CODE, "${code.substring(0, code.length / 2)} ${code.substring(code.length / 2)}"),
            if (status.viaRelay) Node.Text(TextStyle.WARNING, ReachText.CODE) else null,
            // As the desktop's Cancel: saying no is never held back.
            Node.Action("Cancel") {
                ReceiverController.decide(status.connection, status.prompt, accept = false, remember = false)
            },
        )
    }

    private fun connected(state: ReceiverController.State.Running) = page(
        "connected",
        title("Connected"),
        *state.admitted.flatMap { sender ->
            listOf(
                name(sender.displayName),
                text(CastStatus.text(CastPhase.CONNECTING, sender.displayName)),
                Node.Action("End", ButtonStyle.DANGER, key = sender.connection) { ReceiverController.endSession(sender.connection) },
            )
        }.toTypedArray(),
        *linksControls(state.links).toTypedArray(),
        reachCard(state),
        state.reachNote?.let { text(it) },
    )

    private fun showCast(cast: CastSessions.Cast, egl: EglBase) {
        // By identity: eglBaseContext is a new wrapper on every call, the EglBase is not.
        if (renderer != null && rendererEgl !== egl) hideCast()
        val r = renderer ?: SurfaceViewRenderer(activity).also { r ->
            r.init(egl.eglBaseContext, null)
            r.setScalingType(RendererCommon.ScalingType.SCALE_ASPECT_FIT)
            r.setEnableHardwareScaler(true)
            // Wrapped and centred: the view measures itself to the frame's aspect inside the screen.
            videoBox.addView(r, FrameLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT, Gravity.CENTER))
            renderer = r
            rendererEgl = egl
            android.util.Log.i("OpenPlay", "cast view shown")
            ReceiverController.VideoOut.target = r
            showBars(true)
        }
        r.contentDescription = "Cast from ${cast.sender}"
        castStatus.text = CastStatus.text(cast.phase, cast.sender)
        (last as? ReceiverController.State.Running)?.let { state ->
            kit.show(linksBar, linksControls(state.links))
            linksBar.visibility = if (linksBar.childCount > 0 && castBar.visibility == View.VISIBLE) View.VISIBLE else View.GONE
        }
        castEnd = { ReceiverController.endSession(cast.connection) }
        castLayer.visibility = View.VISIBLE
        // Nothing is drawn behind the video.
        pages.visibility = View.GONE
        immersive(true)
    }

    private fun hideCast() {
        val r = renderer ?: return
        ReceiverController.VideoOut.target = null
        videoBox.removeView(r)
        r.release()
        android.util.Log.i("OpenPlay", "cast view released")
        renderer = null
        rendererEgl = null
        main.removeCallbacks(hideBars)
        castLayer.visibility = View.GONE
        pages.visibility = View.VISIBLE
        immersive(false)
    }

    /** The cast fills the screen: system bars hidden, back with a swipe from the edge. */
    private fun immersive(on: Boolean) {
        val window = activity.window
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            val c = window.insetsController ?: return
            if (on) {
                c.hide(WindowInsets.Type.systemBars())
                c.systemBarsBehavior = WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            } else {
                c.show(WindowInsets.Type.systemBars())
            }
        } else {
            @Suppress("DEPRECATION")
            window.decorView.systemUiVisibility = if (on) {
                // The LAYOUT flags give the cast the bars' space too. With LAYOUT_STABLE alone the
                // bars hide but their space stays kept, and the picture is scaled to what is left
                // (1280x728 of a 1280x800 tablet), which blurs every pixel.
                View.SYSTEM_UI_FLAG_FULLSCREEN or View.SYSTEM_UI_FLAG_HIDE_NAVIGATION or
                    View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN or View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION or
                    View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY or View.SYSTEM_UI_FLAG_LAYOUT_STABLE
            } else {
                0
            }
        }
    }

    /** The display's full size in pixels, bars included. */
    private fun realSize(): Pair<Int, Int> {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            val b = activity.windowManager.maximumWindowMetrics.bounds
            return b.width() to b.height()
        }
        val p = android.graphics.Point()
        @Suppress("DEPRECATION")
        activity.windowManager.defaultDisplay.getRealSize(p)
        return p.x to p.y
    }

    private fun addresses(): List<String> {
        val cm = activity.getSystemService(ConnectivityManager::class.java) ?: return emptyList()
        val props = cm.getLinkProperties(cm.activeNetwork) ?: return emptyList()
        return props.linkAddresses.map { it.address }
            .filter { !it.isLoopbackAddress && !it.isLinkLocalAddress }
            .sortedBy { if (it is Inet4Address) 0 else 1 }
            .map { a -> a.hostAddress?.let { if (a is Inet4Address) it else "[$it]" } ?: "" }
            .filter { it.isNotEmpty() }
    }

    private fun title(s: String) = Node.Text(TextStyle.TITLE, s)

    private fun name(s: String) = Node.Text(TextStyle.ACCENT_NAME, s)

    private fun text(s: String) = Node.Text(TextStyle.BODY, s)

    private fun muted(s: String) = Node.Text(TextStyle.MUTED, s)

    private fun section(s: String) = Node.Text(TextStyle.SECTION, s)

    private fun yesNo(yes: String, no: String, armed: Boolean, noFirst: Boolean = false, answer: (Boolean) -> Unit): Node {
        val grant = Node.Action(yes, ButtonStyle.PRIMARY, armed, guarded = true) { answer(true) }
        val refuse = Node.Action(no, enabled = armed) { answer(false) }
        return Node.Group(Node.Kind.ROW, if (noFirst) listOf(refuse, grant) else listOf(grant, refuse))
    }

    private fun dp(v: Int) = (v * activity.resources.displayMetrics.density).toInt()

    companion object {
        /** How long the bars stay over the video after a tap. */
        private const val BARS_MS = 5_000L

        /**
         * A fixed id for "Send clipboard", so a test script can find it in
         * `dumpsys activity top` while the video draws (uiautomator cannot dump then).
         */
        const val SEND_CLIPBOARD_VIEW_ID = 0x0C11B0A1

        /** The first and last four bytes, enough to compare by eye with a sender. */
        fun shortFingerprint(fp: String): String {
            val parts = fp.split(':')
            return if (parts.size <= 8) fp else parts.take(4).joinToString(":") + " … " + parts.takeLast(4).joinToString(":")
        }
    }
}
