package org.openplay.app.share

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.media.projection.MediaProjectionManager
import android.os.Build
import android.os.Bundle
import android.text.Editable
import android.text.InputType
import android.text.TextWatcher
import android.view.View
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.Switch
import android.widget.TextView
import org.openplay.BuildConfig
import org.openplay.app.receive.ReceiverController
import org.openplay.app.ui.ButtonStyle
import org.openplay.app.ui.Kit
import org.openplay.app.ui.LinkEntry
import org.openplay.app.ui.RecentsPicture
import org.openplay.app.ui.TextStyle
import org.openplay.core.links.pickup.LinkOffer
import org.openplay.core.links.pickup.linkForDisplay
import org.openplay.core.net.ArmedKey
import org.openplay.core.net.QuestionSlot
import org.openplay.core.reach.ReachTarget
import org.openplay.core.reach.ReachWording
import org.openplay.core.sender.PickUpShare
import org.openplay.core.sender.ReceiverTarget

/**
 * "Share screen" (#190, #192), phone build only: pick a receiver found on the
 * network, or type an address (then the code is the only check, and the page
 * says so), or "Reach ID..." for a receiver on another network (EXPERIMENTAL:
 * the ID, the relay, an optional STUN server, one cast); "Share phone sound" (off by default, Android 10+), "Stop after";
 * then Android's own screen-capture dialog, every time (no stored token). While
 * the receiver shows a code, a field takes it; Stop ends the share.
 */
class ShareActivity : Activity() {
    private lateinit var kit: Kit
    private lateinit var status: TextView
    private lateinit var receivers: LinearLayout
    private lateinit var address: EditText
    private lateinit var sound: Switch
    private lateinit var stopAfter: EditText
    private lateinit var codeRow: LinearLayout
    private lateinit var code: EditText
    private lateinit var stop: Button
    private lateinit var choose: LinearLayout
    private lateinit var extras: LinearLayout
    private lateinit var abilityStatus: TextView
    private lateinit var notices: Switch
    private var showingNotices = false
    private lateinit var browser: NsdBrowser
    private lateinit var scroll: View

    /** The computer's link that waits, above everything else. */
    private lateinit var question: LinearLayout
    /** Which question is drawn: [PickUpShare.View.question]. */
    private var asked: Any? = null
    private val arming = ArmedKey()

    /** The recents picture is stored by Android: off while a link is on this page or in the box. */
    private lateinit var recents: RecentsPicture
    private var answers: List<Button> = emptyList()
    private lateinit var links: LinearLayout
    private lateinit var linksStatus: TextView
    private lateinit var linksStart: Button
    private lateinit var linksStop: Button
    private lateinit var linksRelayed: TextView
    private lateinit var linkEntry: LinkEntry
    private var pending: ReceiverTarget? = null
    private var tone: TestTone? = null

    private val listener: (ShareState.View) -> Unit = ::show
    private val abilities: (AbilitiesState.View) -> Unit = ::showAbilities

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setTitle("Share screen")
        kit = Kit(this)
        recents = RecentsPicture.of(this)
        val column = kit.column()
        column.addView(kit.header(this, "Share screen"))
        question = kit.card().apply { visibility = View.GONE }
        kit.put(column, question, 16)
        val now = kit.card()
        status = kit.label(TextStyle.BODY)
        now.addView(status)

        codeRow = kit.row()
        code = kit.field("6-digit code").apply {
            inputType = InputType.TYPE_CLASS_NUMBER or InputType.TYPE_NUMBER_VARIATION_PASSWORD
            imeOptions = EditorInfo.IME_ACTION_DONE
            setOnEditorActionListener { _, _, _ ->
                sendCode()
                true
            }
        }
        kit.share(codeRow, code)
        kit.share(codeRow, kit.button("Send code", ButtonStyle.PRIMARY) { sendCode() })
        kit.put(now, codeRow)
        stop = kit.button("Stop sharing", ButtonStyle.DANGER) { ShareService.stop(this) }
        kit.put(now, stop)
        kit.put(column, now, 16)

        // While sharing: the phone abilities, each asked of the computer only
        // when the person chooses it (#199, #191, #198).
        extras = kit.card()
        extras.addView(kit.label(TextStyle.SECTION, "While sharing"))
        kit.put(extras, kit.button("Control the computer", ButtonStyle.PRIMARY) { startActivity(Intent(this, ControlActivity::class.java)) })
        kit.put(extras, kit.button("Use as webcam") { startActivity(Intent(this, org.openplay.app.webcam.WebcamActivity::class.java)) })
        notices = kit.switch("Send notifications to the computer").apply {
            isChecked = false
            setOnCheckedChangeListener { _, on ->
                if (showingNotices) return@setOnCheckedChangeListener
                val a = ShareAbilities.current
                if (on) a?.askNotices() else a?.stopNotices()
            }
        }
        kit.put(extras, notices)
        kit.put(
            extras,
            kit.label(
                TextStyle.MUTED,
                "Only apps you chose in Notice Sync are sent (none at first), and only while this switch is on. " +
                    "Private notifications go as their short public version; secret ones never.",
            ),
            0,
        )
        abilityStatus = kit.label(TextStyle.BODY)
        kit.put(extras, abilityStatus)
        kit.put(extras, linksSection())
        kit.put(column, extras, 16)

        choose = kit.stack()
        val found = kit.card()
        found.addView(kit.label(TextStyle.SECTION, "Receivers on this network"))
        receivers = kit.stack()
        found.addView(receivers)
        choose.addView(found)

        val options = kit.card()
        options.addView(kit.label(TextStyle.SECTION, "Options"))
        sound = kit.switch("Share phone sound").apply {
            isChecked = false
            isEnabled = PlaybackAudio.supported
            if (BuildConfig.DEBUG && intent.getBooleanExtra(EXTRA_SOUND, false) && PlaybackAudio.supported) isChecked = true
        }
        kit.put(options, sound, 4)
        kit.put(
            options,
            kit.label(
                TextStyle.MUTED,
                if (PlaybackAudio.supported) {
                    "Only what apps play, never the microphone. Apps that do not allow capture, and calls, stay silent."
                } else {
                    "Sharing sound needs Android 10 or later."
                },
            ),
            0,
        )
        stopAfter = kit.field("Stop after (minutes, empty for no limit)").apply { inputType = InputType.TYPE_CLASS_NUMBER }
        kit.put(options, stopAfter)
        kit.put(choose, options, 16)

        val typed = kit.card()
        typed.addView(kit.label(TextStyle.SECTION, "Or type its address"))
        address = kit.field("Address, for example 192.168.1.20").apply {
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
            if (BuildConfig.DEBUG) intent.getStringExtra(EXTRA_ADDRESS)?.let { setText(it) }
        }
        kit.put(typed, address)
        kit.put(typed, kit.button("Share to this address") {
            val target = ReceiverTarget.Manual.parse(address.text.toString())
            if (target == null) status.text = "That is not an address" else share(target)
        })
        kit.put(typed, kit.label(TextStyle.MUTED, "A receiver added by address is not checked by its certificate: the code shown on it is the check."))
        kit.put(choose, typed, 16)
        kit.put(choose, reachCard(), 16)
        kit.put(column, choose, 16)

        scroll = kit.page(column)
        setContentView(scroll)
        browser = NsdBrowser(this, ::showReceivers)
        if (BuildConfig.DEBUG) TestTone.fromIntent(intent)?.let { tone = it.also(TestTone::start) }
    }

    /** Pick Up (#197): ask, type a link and send it, stop. */
    private fun linksSection(): LinearLayout {
        links = kit.stack()
        links.addView(kit.label(TextStyle.SECTION, "Pick Up"))
        linksStatus = kit.label(TextStyle.BODY)
        kit.put(links, linksStatus, 4)
        linksStart = kit.button("Pick Up") { ShareAbilities.current?.askLinks() }
        kit.put(links, linksStart, 8)
        linkEntry = LinkEntry(this, kit, { recents.hold(RecentsPicture.Reason.LINK_BOX, it) }) { typed ->
            ShareAbilities.current?.sendLink(typed)
        }
        kit.put(links, linkEntry.view, 8)
        linksRelayed = kit.label(TextStyle.WARNING, "${ReachWording.VIA_INTERNET} Links cross the internet.")
        kit.put(links, linksRelayed, 4)
        linksStop = kit.button("Stop links") { ShareAbilities.current?.stopLinks() }
        kit.put(links, linksStop, 8)
        return links
    }

    private fun showLinks(v: AbilitiesState.View) {
        val phase = v.links.phase
        links.visibility = if (v.available) View.VISIBLE else View.GONE
        linksStatus.text = listOfNotNull(
            when (phase) {
                PickUpShare.Phase.OFF -> v.links.status.ifEmpty { "Send a web link to the computer, or get one from it." }
                PickUpShare.Phase.ASKING -> "Waiting for Allow on the computer, for Pick Up..."
                PickUpShare.Phase.OPENING -> "Allowed. Connecting for links..."
                PickUpShare.Phase.ON -> "Pick Up is on"
            },
            v.links.note,
        ).joinToString("\n")
        linksStart.visibility = if (phase == PickUpShare.Phase.OFF) View.VISIBLE else View.GONE
        linkEntry.view.visibility = if (phase == PickUpShare.Phase.ON) View.VISIBLE else View.GONE
        if (phase != PickUpShare.Phase.ON) linkEntry.forget()
        linksRelayed.visibility = if (v.viaRelay && phase == PickUpShare.Phase.ON) View.VISIBLE else View.GONE
        linksStop.visibility = if (phase == PickUpShare.Phase.OFF) View.GONE else View.VISIBLE
        linksStop.text = if (phase == PickUpShare.Phase.ON) "Stop links" else "Cancel"
        recents.hold(RecentsPicture.Reason.LINK_QUESTION, v.links.offer != null)
        ask(v.links.offer, v.links.question, v.viaRelay)
    }

    /** Draws the waiting link, or takes it down. Its buttons work only after [QuestionSlot.ARM_AFTER_MS]. */
    private fun ask(offer: LinkOffer?, key: Any?, viaRelay: Boolean) {
        question.visibility = if (offer == null) View.GONE else View.VISIBLE
        if (key == asked) return
        asked = key
        question.removeAllViews()
        answers = emptyList()
        if (offer == null) return
        question.addView(kit.label(TextStyle.TITLE, "Open this link?"))
        kit.put(question, kit.label(TextStyle.MUTED, "From ${ShareState.view.receiver ?: "the computer"}"), 4)
        kit.put(question, kit.label(TextStyle.ACCENT_NAME, offer.host), 8)
        kit.put(question, kit.label(TextStyle.LINK, linkForDisplay(offer.url)), 8)
        if (viaRelay) kit.put(question, kit.label(TextStyle.WARNING, ReachWording.VIA_INTERNET), 8)
        if (offer.lookAlikeWarning) kit.put(question, kit.label(TextStyle.WARNING, "Careful: this address may imitate another one."), 8)
        if (offer.localNetworkWarning) {
            kit.put(question, kit.label(TextStyle.WARNING, "This address may be on this device or your local network."), 8)
        }
        kit.put(question, kit.label(TextStyle.BODY, "Nothing opens unless you press Open."), 8)
        fun answer(open: Boolean) {
            if (arming.armed(key)) ShareAbilities.current?.decideLink(offer.id, open)
        }
        // Right above the buttons, so that Open is never on screen without the host.
        kit.put(question, kit.label(TextStyle.HOST_AT_ANSWER, offer.host), 8)
        val row = kit.row()
        val dismiss = kit.button("Dismiss") { answer(false) }
        val open = kit.button("Open", ButtonStyle.PRIMARY) { answer(true) }.apply { filterTouchesWhenObscured = true }
        kit.share(row, dismiss)
        kit.share(row, open)
        kit.put(question, row)
        answers = listOf(dismiss, open)
        arm()
        scroll.scrollTo(0, 0)
    }

    /** The buttons go off and come on again after the arming delay: also when the page comes back into view. */
    private fun arm() {
        arming.show(asked)
        arming.rearm()
        answers.forEach { it.isEnabled = false }
        val these = answers
        val key = asked
        question.postDelayed({ if (arming.armed(key)) these.forEach { it.isEnabled = true } }, QuestionSlot.ARM_AFTER_MS + 20)
    }

    /** "Reach ID...": closed till asked for. Nothing is filled in by the app, and nothing typed is saved. */
    private fun reachCard(): LinearLayout {
        val card = kit.card()
        val form = kit.stack().apply { visibility = View.GONE }
        kit.put(card, kit.button("Reach ID...") { form.visibility = if (form.visibility == View.VISIBLE) View.GONE else View.VISIBLE }, 0)
        kit.put(card, form)
        form.addView(kit.label(TextStyle.SECTION, "Cast with a Reach ID (EXPERIMENTAL)"))
        kit.put(form, kit.label(TextStyle.MUTED, ReachWording.SENDER_NOTICE))
        fun field(hint: String, type: Int) = kit.field(hint).apply {
            inputType = InputType.TYPE_CLASS_TEXT or type
            // Out of the saved state and of autofill; the ID is for one cast.
            isSaveEnabled = false
            importantForAutofill = View.IMPORTANT_FOR_AUTOFILL_NO
        }.also { kit.put(form, it) }
        // A "password" keyboard learns nothing and suggests nothing, and the text stays readable.
        val id = field("Reach ID, XXXX-XXXX-XXX", InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD)
        val relay = field("Relay address", InputType.TYPE_TEXT_VARIATION_URI)
        val stun = field("STUN server, none if empty", InputType.TYPE_TEXT_VARIATION_URI)
        val problem = kit.label(TextStyle.WARNING).apply { visibility = View.GONE }
        kit.put(form, problem)
        fun tell(text: String?) {
            problem.text = text.orEmpty()
            problem.visibility = if (text == null) View.GONE else View.VISIBLE
        }
        id.addTextChangedListener(object : TextWatcher {
            override fun beforeTextChanged(s: CharSequence, start: Int, count: Int, after: Int) = Unit

            override fun onTextChanged(s: CharSequence, start: Int, before: Int, count: Int) = Unit

            override fun afterTextChanged(s: Editable) = tell(ReachWording.MISTYPED.takeIf { ReachWording.mistyped(s.toString()) })
        })
        kit.put(
            form,
            kit.button("Cast once", ButtonStyle.PRIMARY) {
                val target = try {
                    ReachTarget.typed(relay.text.toString(), id.text.toString(), stun.text.toString())
                } catch (e: IllegalArgumentException) {
                    tell(e.message)
                    return@button
                }
                id.text.clear()
                share(ReceiverTarget.Reach(target))
            },
        )
        return card
    }

    override fun onStart() {
        super.onStart()
        ShareState.observe(listener)
        AbilitiesState.observe(abilities)
        arm()
        browser.start()
    }

    override fun onStop() {
        browser.stop()
        ShareState.unobserve(listener)
        AbilitiesState.unobserve(abilities)
        super.onStop()
    }

    override fun onDestroy() {
        tone?.stop()
        super.onDestroy()
    }

    private fun sendCode() {
        ShareState.submitCode(code.text.toString())
        code.text.clear()
        getSystemService(InputMethodManager::class.java)?.hideSoftInputFromWindow(code.windowToken, 0)
    }

    private fun show(view: ShareState.View) {
        status.text = view.status.ifEmpty { "Choose where to share this phone's screen." }
        codeRow.visibility = if (view.wantsCode) View.VISIBLE else View.GONE
        stop.visibility = if (view.live) View.VISIBLE else View.GONE
        choose.visibility = if (view.live) View.GONE else View.VISIBLE
        showExtras(AbilitiesState.view)
    }

    /** The abilities, while sharing. They give way to a waiting link: one question at a time. */
    private fun showExtras(v: AbilitiesState.View) {
        val on = ShareState.view.phase == ShareState.Phase.SHARING && v.links.offer == null
        extras.visibility = if (on) View.VISIBLE else View.GONE
    }

    private fun showAbilities(v: AbilitiesState.View) {
        showingNotices = true
        notices.isEnabled = v.available
        notices.isChecked = v.notices != AbilitiesState.Phase.OFF
        showingNotices = false
        val text = listOfNotNull(
            v.noticesText.takeIf { it.isNotEmpty() },
            "Notification access is off in Android's settings, so nothing can be read."
                .takeIf { v.notices == AbilitiesState.Phase.ON && !org.openplay.app.notices.Notices.hasAccess(this) },
        ).joinToString("\n")
        abilityStatus.text = text
        abilityStatus.visibility = if (text.isEmpty()) View.GONE else View.VISIBLE
        showLinks(v)
        showExtras(v)
    }

    /** The discovery reports often; the buttons change only when the list does. */
    private var listed: List<Any>? = null

    private fun showReceivers(all: List<ReceiverTarget.Discovered>) {
        // Never this device itself: it receives too, so it finds its own advert. Sharing to
        // it only makes it ask itself, and refuse everyone else as busy meanwhile.
        val own = (ReceiverController.state as? ReceiverController.State.Running)?.fingerprint
        val list = all.filterNot { it.fingerprint.equals(own, ignoreCase = true) }
        val shown = list.map { Triple(it.name, it.fingerprint, it.addresses) }
        if (shown == listed) return
        listed = shown
        receivers.removeAllViews()
        if (list.isEmpty()) kit.put(receivers, kit.label(TextStyle.BODY, "None found yet. On the computer, open OpenPlay and turn on receiving."))
        for (target in list) kit.put(receivers, kit.button(target.name, ButtonStyle.PRIMARY) { share(target) })
    }

    private fun share(target: ReceiverTarget) {
        if (ShareState.view.live) return
        pending = target
        val wanted = mutableListOf<String>()
        if (sound.isChecked && checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            wanted += Manifest.permission.RECORD_AUDIO
        }
        if (Build.VERSION.SDK_INT >= 33 && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            wanted += Manifest.permission.POST_NOTIFICATIONS
        }
        if (wanted.isNotEmpty()) requestPermissions(wanted.toTypedArray(), REQUEST_PERMISSIONS) else askToCapture()
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<out String>, grantResults: IntArray) {
        if (requestCode != REQUEST_PERMISSIONS) return
        if (sound.isChecked && checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            // Android asks for the recording permission to capture other apps' sound.
            sound.isChecked = false
            status.text = "Sound is off: Android needs the recording permission to capture what apps play."
        }
        askToCapture()
    }

    /** Android's own dialog, every time: a projection is never stored or reused. */
    private fun askToCapture() {
        val manager = getSystemService(MediaProjectionManager::class.java)
        startActivityForResult(manager.createScreenCaptureIntent(), REQUEST_CAPTURE)
    }

    @Deprecated("Activity result API without AndroidX")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        if (requestCode != REQUEST_CAPTURE) return
        val target = pending ?: return
        pending = null
        if (resultCode != RESULT_OK || data == null) {
            status.text = "Screen sharing was not allowed on this phone."
            return
        }
        val minutes = stopAfter.text.toString().toIntOrNull()?.takeIf { it in 1..24 * 60 } ?: 0
        val start = Intent(this, ShareService::class.java)
            .setAction(ShareService.ACTION_START)
            .putExtra(ShareService.EXTRA_PROJECTION, data)
            .putExtra(ShareService.EXTRA_SOUND, sound.isChecked)
            .putExtra(ShareService.EXTRA_STOP_AFTER_MIN, minutes)
        startForegroundService(ShareService.putTarget(start, target))
    }

    companion object {
        /**
         * Debug builds only (adb and tests): fill the address field and turn the
         * sound switch on. A release build ignores both, so another app cannot
         * put an address in front of the user. The share still needs every step.
         */
        const val EXTRA_ADDRESS = "address"
        const val EXTRA_SOUND = "sound"
        private const val REQUEST_CAPTURE = 1
        private const val REQUEST_PERMISSIONS = 2
    }
}
