package io.github.slooock_dev.podstage

import android.app.Activity
import android.content.Intent
import android.os.Build
import android.os.Bundle
import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.view.WindowInsets
import android.view.WindowInsetsController
import android.view.WindowManager
import android.webkit.ConsoleMessage
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.Toast
import android.window.OnBackInvokedDispatcher
import androidx.webkit.WebViewAssetLoader
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import org.json.JSONException
import org.json.JSONObject

/**
 * The browser stream: the page under `assets/play`, served from the app's own
 * asset origin `https://appassets.androidplatform.net`. That origin is a
 * secure context (WebTransport and the video decoder need one) and the one the
 * host's stream admits.
 *
 * The page gets its ticket over `podstagePlayer`, injected into that origin
 * only. The ticket's token shows the session's picture and sends it input: it
 * is held in memory alone, and the page's console is dropped, since a failed
 * connection names the URL with the token in it.
 */
class PlayActivity : Activity() {

    private var web: WebView? = null
    private var ticket: String? = null

    /** The page shows its end screen: gamepad buttons act on its button again. */
    private var ended = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        ticket = pending
        pending = null
        // Recreated after the process died: the ticket is gone, and was single use.
        if (ticket == null || !WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER)) {
            finish()
            return
        }
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        val loader = WebViewAssetLoader.Builder()
            .addPathHandler("/assets/", WebViewAssetLoader.AssetsPathHandler(this))
            .build()
        val view = WebView(this)
        view.settings.apply {
            javaScriptEnabled = true
            domStorageEnabled = true
            mediaPlaybackRequiresUserGesture = false
            allowFileAccess = false
            allowContentAccess = false
        }
        view.webViewClient = object : WebViewClient() {
            override fun shouldInterceptRequest(view: WebView, request: WebResourceRequest): WebResourceResponse? =
                loader.shouldInterceptRequest(request.url)

            override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest) = true

            // A decoder or memory crash of the renderer ends the stream only:
            // back to MainActivity.
            override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
                web = null
                (view.parent as? ViewGroup)?.removeView(view)
                view.destroy()
                finish()
                return true
            }
        }
        view.webChromeClient = object : WebChromeClient() {
            override fun onConsoleMessage(message: ConsoleMessage) = true
        }
        WebViewCompat.addWebMessageListener(view, APP, setOf(ORIGIN)) { _, message, _, isMainFrame, reply ->
            if (!isMainFrame) return@addWebMessageListener
            when (typeOf(message.data)) {
                "ready" -> ticket?.let {
                    reply.postMessage(it)
                    ticket = null
                }
                "ended" -> ended = true
                "close" -> finish()
            }
        }
        web = view
        setContentView(view)
        fullScreen()
        if (Build.VERSION.SDK_INT >= 33) {
            onBackInvokedDispatcher.registerOnBackInvokedCallback(OnBackInvokedDispatcher.PRIORITY_DEFAULT) { back() }
        }
        view.requestFocus()
        view.loadUrl("$ORIGIN/assets/play/index.html?hz=${displayHz()}")
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus) fullScreen()
    }

    /** A stream left for another app ends; the session keeps running. */
    override fun onStop() {
        super.onStop()
        val view = web ?: return
        view.evaluateJavascript("window.podstageLeave && window.podstageLeave()") { finish() }
    }

    override fun onDestroy() {
        web?.destroy()
        web = null
        super.onDestroy()
    }

    // The page reads gamepads itself. Unconsumed, Android would turn their
    // buttons and sticks into Back and arrow keys on top.
    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        val handled = super.dispatchKeyEvent(event)
        return handled || (!ended && KeyEvent.isGamepadButton(event.keyCode))
    }

    override fun dispatchGenericMotionEvent(event: MotionEvent): Boolean {
        val handled = super.dispatchGenericMotionEvent(event)
        return handled || (!ended && event.isFromSource(InputDevice.SOURCE_JOYSTICK))
    }

    @Deprecated("API < 33 only; onCreate covers the rest")
    override fun onBackPressed() {
        back()
    }

    /** The first back shows the stream's bar, the next leaves. */
    private fun back() {
        val view = web ?: return finish()
        view.evaluateJavascript("Boolean(window.podstageBack && window.podstageBack())") { handled ->
            if (handled != "true") finish()
        }
    }

    @Suppress("DEPRECATION")
    private fun fullScreen() {
        if (Build.VERSION.SDK_INT >= 30) {
            window.insetsController?.let {
                it.systemBarsBehavior = WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
                it.hide(WindowInsets.Type.systemBars())
            }
        } else {
            window.decorView.systemUiVisibility = View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY or
                View.SYSTEM_UI_FLAG_FULLSCREEN or View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
        }
    }

    private fun typeOf(data: String?): String = try {
        JSONObject(data ?: "{}").optString("type")
    } catch (_: JSONException) {
        ""
    }

    companion object {
        private const val ORIGIN = "https://appassets.androidplatform.net"
        private const val APP = "podstagePlayer"

        /** The ticket of the next start, handed over in memory, never in an Intent. */
        private var pending: String? = null

        fun start(from: Activity, ticket: String) {
            pending = ticket
            try {
                from.startActivity(Intent(from, PlayActivity::class.java))
            } catch (e: RuntimeException) {
                pending = null
                throw e
            }
        }
    }
}
