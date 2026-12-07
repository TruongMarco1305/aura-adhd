package dev.dioxus.main

import android.app.Activity
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.util.Log
import android.speech.tts.TextToSpeech
import android.view.KeyEvent
import android.webkit.JavascriptInterface
import android.webkit.WebView
import java.util.Locale
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

// The template adds this alias with the app id filled in; this file is copied verbatim, so it is written out here.
typealias BuildConfig = com.aura.app.BuildConfig

private const val GOOGLE_ENGINE = "com.google.android.tts"

/**
 * Reads text aloud with the phone's own speech engine. The WebView has no `speechSynthesis`, so the page calls
 * this as `AuraTts.speak(text, volume)`. It answers "vi" (Vietnamese voice), "other" (another language's voice,
 * Vietnamese is not installed) or "fail" (no speech engine, or it did not start).
 */
class AuraTts(activity: Activity) {
    private val appContext = activity.applicationContext
    private val ui = Handler(Looper.getMainLooper())
    private val ready = CountDownLatch(1)
    @Volatile private var started = false
    @Volatile private var engine: TextToSpeech? = null
    private val vietnamese = Locale("vi", "VN")

    init {
        // Google's engine has Vietnamese; the phone's default one (e.g. the maker's own) often does not.
        connect(GOOGLE_ENGINE)
    }

    private fun connect(pkg: String?) {
        try {
            // The callback is posted to the UI thread, so `engine` is assigned by the time it runs.
            val listener = TextToSpeech.OnInitListener { status -> ui.post { onInit(pkg, status) } }
            engine = if (pkg == null) TextToSpeech(appContext, listener) else TextToSpeech(appContext, listener, pkg)
        } catch (e: Exception) {
            Log.w("AuraTts", "cannot start engine ${pkg ?: "default"}: $e")
            if (pkg != null) connect(null) else ready.countDown()
        }
    }

    private fun onInit(pkg: String?, status: Int) {
        Log.i("AuraTts", "engine ${pkg ?: "default"} init status=$status")
        if (status == TextToSpeech.SUCCESS) {
            started = true
            ready.countDown()
            return
        }
        engine?.shutdown()
        engine = null
        if (pkg != null) connect(null) else ready.countDown()
    }

    @JavascriptInterface
    fun speak(text: String, volume: Float): String {
        // The first call may have to wait for the engine to connect; the page's JS thread is not the UI thread.
        // Wait first: the engine may be swapped for the default one while Google's is being tried.
        val connected = ready.await(4, TimeUnit.SECONDS)
        val tts = engine
        if (!connected || tts == null || !started) {
            Log.w("AuraTts", "engine not ready (started=$started)")
            return "fail"
        }
        val hasVietnamese = tts.isLanguageAvailable(vietnamese) >= TextToSpeech.LANG_AVAILABLE
        tts.setLanguage(if (hasVietnamese) vietnamese else Locale.getDefault())
        val params = Bundle().apply { putFloat(TextToSpeech.Engine.KEY_PARAM_VOLUME, volume.coerceIn(0f, 1f)) }
        val result = tts.speak(text, TextToSpeech.QUEUE_FLUSH, params, "aura")
        Log.i("AuraTts", "speak result=$result vietnamese=$hasVietnamese text=${text.take(30)}")
        return if (result != TextToSpeech.SUCCESS) "fail" else if (hasVietnamese) "vi" else "other"
    }

    fun shutdown() {
        engine?.stop()
        engine?.shutdown()
    }
}

/**
 * The app keeps its own screen history (the Rust router), so the WebView never has a page to go back to
 * and the default Back key would close the app. Ask the page first: it goes back itself, or says "exit".
 */
class MainActivity : WryActivity() {
    private var page: WebView? = null
    private var tts: AuraTts? = null

    override val handleBackNavigation: Boolean = false

    override fun onWebViewCreate(webView: WebView) {
        page = webView
        try {
            val speech = AuraTts(this)
            tts = speech
            webView.addJavascriptInterface(speech, "AuraTts")
        } catch (e: Exception) {
            // Reading aloud is optional; the app must still start.
            Log.w("AuraTts", "could not set up speech: $e")
        }
    }

    override fun onDestroy() {
        tts?.shutdown()
        super.onDestroy()
    }

    override fun onKeyDown(keyCode: Int, event: KeyEvent?): Boolean {
        val web = page
        if (keyCode == KeyEvent.KEYCODE_BACK && web != null) {
            if (event?.repeatCount == 0) {
                // JSON result: "exit" arrives with its quotes. No answer (page not ready) also closes the app.
                web.evaluateJavascript("window.__auraBack ? window.__auraBack() : 'exit'") { result ->
                    if (result != "\"handled\"") finish()
                }
            }
            return true
        }
        return super.onKeyDown(keyCode, event)
    }
}
