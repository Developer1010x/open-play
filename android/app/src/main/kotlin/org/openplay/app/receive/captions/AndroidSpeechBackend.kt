package org.openplay.app.receive.captions

import android.Manifest
import android.annotation.TargetApi
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.media.AudioFormat
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.os.SystemClock
import android.speech.RecognitionListener
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer
import android.system.Os
import android.system.OsConstants
import java.util.concurrent.atomic.AtomicBoolean
import org.openplay.core.captions.FedPipe
import org.openplay.core.captions.LiveCaptions
import org.openplay.core.captions.Notice
import org.openplay.core.captions.PumpEnd
import org.openplay.core.captions.RecognizerRequest
import org.openplay.core.captions.RecognizerRestarts
import org.openplay.core.captions.SpeechBackend
import org.openplay.core.captions.pumpAudio

/**
 * Android's **on-device** `SpeechRecognizer`, fed the cast's sound through a pipe
 * (`EXTRA_AUDIO_SOURCE`, API 33). It is only ever made with
 * `createOnDeviceSpeechRecognizer`, never `createSpeechRecognizer`, which may
 * send audio to a server. The app must not hold `RECORD_AUDIO` here: a
 * recogniser that ignores the pipe could then open the microphone.
 *
 * One listening session is one sentence or so; [RecognizerRestarts] decides
 * whether to start the next, and gives up on a recogniser that does not take the
 * sound. Audio that arrives between two sessions waits in
 * the captions' queue. Everything but the pipe's writer runs on the main thread.
 *
 * What is said is handed to [LiveCaptions] and goes nowhere else: nothing here
 * logs, prints or keeps it.
 */
@TargetApi(33)
class AndroidSpeechBackend(private val context: Context) : SpeechBackend {
    private class Session(val read: ParcelFileDescriptor, val pipe: FedPipe) {
        val stopped = AtomicBoolean(false)
    }

    private val main = Handler(Looper.getMainLooper())
    private val restarts = RecognizerRestarts()
    private var recognizer: SpeechRecognizer? = null
    private var captions: LiveCaptions? = null
    private var session: Session? = null
    private val again = Runnable { listen() }

    override fun start(captions: LiveCaptions) {
        this.captions = captions
        try {
            recognizer = SpeechRecognizer.createOnDeviceSpeechRecognizer(context).also { it.setRecognitionListener(listener) }
        } catch (_: RuntimeException) {
            return giveUp(Notice.RECOGNITION_PROBLEM)
        }
        listen()
    }

    override fun stop() {
        captions = null
        main.removeCallbacks(again)
        closeSession()
        val r = recognizer ?: return
        recognizer = null
        // A recogniser service that died makes these throw; it is gone either way.
        runCatching { r.cancel() }
        runCatching { r.destroy() }
    }

    private fun listen() {
        val to = captions ?: return
        val r = recognizer ?: return
        // Asked again for every session: the permission can be given in the meantime.
        if (context.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) {
            return giveUp(Notice.MICROPHONE_ALLOWED)
        }
        try {
            val (read, write) = ParcelFileDescriptor.createPipe()
            val mine = Session(read, FedPipe(FdPipe(write), pipeCapacity()))
            session = mine
            pump(to, mine)
            restarts.started(SystemClock.elapsedRealtime())
            r.startListening(request(read))
        } catch (_: Exception) {
            giveUp(Notice.RECOGNITION_PROBLEM)
        }
    }

    private fun request(audio: ParcelFileDescriptor) = Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH)
        .putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
        .putExtra(RecognizerIntent.EXTRA_PREFER_OFFLINE, RecognizerRequest.PREFER_OFFLINE)
        .putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, RecognizerRequest.PARTIAL_RESULTS)
        .putExtra(RecognizerIntent.EXTRA_AUDIO_SOURCE, audio)
        .putExtra(RecognizerIntent.EXTRA_AUDIO_SOURCE_ENCODING, AudioFormat.ENCODING_PCM_16BIT)
        .putExtra(RecognizerIntent.EXTRA_AUDIO_SOURCE_SAMPLING_RATE, RecognizerRequest.SAMPLE_RATE)
        .putExtra(RecognizerIntent.EXTRA_AUDIO_SOURCE_CHANNEL_COUNT, RecognizerRequest.CHANNELS)

    /** What a Linux pipe holds unread by default: 16 pages. */
    private fun pipeCapacity() = 16 * Os.sysconf(OsConstants._SC_PAGESIZE).toInt()

    /** The writer of one session's pipe. It owns the writing end and closes it. */
    private fun pump(to: LiveCaptions, mine: Session) {
        Thread({
            val end = pumpAudio(to, mine.pipe, mine.stopped::get)
            if (end == PumpEnd.STALLED) main.post { if (session === mine) giveUp(Notice.RECOGNITION_PROBLEM) }
        }, "openplay-captions").apply { isDaemon = true }.start()
    }

    /**
     * Stops the writer and closes our reading end. Kept open until now because the
     * recogniser is handed the intent some time after `startListening` returns.
     */
    private fun closeSession() {
        val s = session ?: return
        session = null
        s.stopped.set(true)
        runCatching { s.read.close() }
    }

    private fun giveUp(why: Notice) {
        val to = captions ?: return
        // Calls stop() through LiveCaptions; stop() here too in case captions were already off.
        to.onRecognizerGone(problem = true, why = why)
        stop()
    }

    private fun over(proposed: RecognizerRestarts.Next) {
        val fed = session?.pipe?.fed == true
        closeSession()
        when (val next = restarts.judge(proposed, fed)) {
            is RecognizerRestarts.Next.Again -> main.postDelayed(again, next.delayMs)
            is RecognizerRestarts.Next.GiveUp -> giveUp(next.why)
        }
    }

    private fun words(results: Bundle?): String? =
        results?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)?.firstOrNull()

    /** Callbacks with no session open are late ones of a session already dealt with. */
    private val listener = object : RecognitionListener {
        override fun onReadyForSpeech(params: Bundle?) {
            if (session != null) captions?.onRecognizerReady()
        }

        override fun onPartialResults(partialResults: Bundle?) {
            if (session == null) return
            val text = words(partialResults)
            if (text.isNullOrEmpty()) return
            restarts.heard()
            captions?.onText(text, final = false)
        }

        override fun onResults(results: Bundle?) {
            if (session == null) return
            captions?.onText(words(results) ?: "", final = true)
            over(restarts.results())
        }

        override fun onError(error: Int) {
            if (session == null) return
            over(restarts.error(error, SystemClock.elapsedRealtime()))
        }

        override fun onBeginningOfSpeech() {}

        override fun onEndOfSpeech() {}

        override fun onRmsChanged(rmsdB: Float) {}

        override fun onBufferReceived(buffer: ByteArray?) {}

        override fun onEvent(eventType: Int, params: Bundle?) {}
    }
}
