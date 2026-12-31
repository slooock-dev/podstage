package io.github.slooock_dev.podstage

import android.app.Activity
import android.app.AlertDialog
import android.content.ActivityNotFoundException
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.text.InputType
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.WindowInsets
import android.webkit.RenderProcessGoneDetail
import android.webkit.ValueCallback
import android.webkit.WebChromeClient
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.Toast
import android.window.OnBackInvokedDispatcher
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import org.json.JSONException
import org.json.JSONObject

/** The refresh rate of the activity's display mode in Hz, 0 where it has no display. */
@Suppress("DEPRECATION")
internal fun Activity.displayHz(): Float =
    (if (Build.VERSION.SDK_INT >= 30) display else windowManager.defaultDisplay)?.mode?.refreshRate ?: 0f

/**
 * The host's web UI in a WebView, plus what a browser cannot do: play the
 * browser stream in [PlayActivity] (the page needs a secure context, which
 * plain http is not) and start the stream in Moonlight for Android (package
 * com.limelight).
 *
 * The page reaches the app through one object, `podstageAndroid`, that
 * WebViewCompat injects only into frames of the stored host origin. Where the
 * WebView runs document start scripts, the object also has `canPlay()` and
 * `play(ticketJson)`, the latter as the message `{"play": <ticket>}`. The
 * message `{"name": <host name>, "app": <app name>}` becomes an explicit
 * intent to Moonlight's exported ShortcutTrampoline with the extras `Name`
 * and `AppName`. The trampoline finds the host by its name among Moonlight's
 * paired computers and the app in Moonlight's cached app list: a host that
 * was never paired in Moonlight or whose app list Moonlight never loaded
 * ends in Moonlight's own error dialog.
 *
 * The WebView loads the stored origin only; links to any other origin open
 * outside the app, so no other page can see the bridge.
 */
class MainActivity : Activity() {

    private lateinit var root: FrameLayout
    private var web: WebView? = null
    private var origin = ""
    private var dialog: AlertDialog? = null
    private var afterPermission: (() -> Unit)? = null
    private var chooser: ValueCallback<Array<Uri>>? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        root = FrameLayout(this)
        setContentView(root)
        fitSystemBars()
        handleBack()
        val stored = getSharedPreferences(PREFS, MODE_PRIVATE).getString(KEY_ORIGIN, null)
        if (stored == null || intent.action == ACTION_CHANGE_HOST) {
            askHost(stored)
        } else {
            withLocalNetwork { show(stored, "$stored/") }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        if (intent.action == ACTION_CHANGE_HOST) askHost(origin.ifEmpty { null })
    }

    override fun onResume() {
        super.onResume()
        web?.onResume()
    }

    override fun onPause() {
        web?.onPause()
        super.onPause()
    }

    override fun onDestroy() {
        dialog?.dismiss()
        web?.destroy()
        super.onDestroy()
    }

    // -- host address ------------------------------------------------------------

    /** Asks for the host address; [current] is kept on cancel. */
    private fun askHost(current: String?) {
        val field = EditText(this).apply {
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
            hint = getString(R.string.host_hint)
            setText(current ?: "http://")
            setSelection(text.length)
        }
        val box = FrameLayout(this).apply {
            val pad = (20 * resources.displayMetrics.density).toInt()
            setPadding(pad, 0, pad, 0)
            addView(field)
        }
        showDialog(
            AlertDialog.Builder(this)
                .setTitle(R.string.host_title)
                .setMessage(R.string.host_message)
                .setView(box)
                .setPositiveButton(R.string.connect) { _, _ ->
                    val parsed = parseHost(field.text.toString())
                    if (parsed == null) {
                        Toast.makeText(this, R.string.bad_host, Toast.LENGTH_LONG).show()
                        askHost(current)
                    } else {
                        getSharedPreferences(PREFS, MODE_PRIVATE).edit()
                            .putString(KEY_ORIGIN, parsed.first).apply()
                        withLocalNetwork { show(parsed.first, parsed.second) }
                    }
                }
                .setNegativeButton(R.string.cancel) { d, _ -> d.cancel() }
                .setOnCancelListener {
                    when {
                        current == null -> finish()
                        web == null -> withLocalNetwork { show(current, "$current/") }
                    }
                }
        )
    }

    private fun unreachable(detail: String) {
        val denied = Build.VERSION.SDK_INT >= 37 &&
            checkSelfPermission(LOCAL_NETWORK) != PackageManager.PERMISSION_GRANTED
        val message = if (denied) "$origin\n$detail\n\n${getString(R.string.no_local_network)}"
        else "$origin\n$detail"
        showDialog(
            AlertDialog.Builder(this)
                .setTitle(R.string.unreachable_title)
                .setMessage(message)
                .setPositiveButton(R.string.retry) { _, _ -> web?.reload() }
                .setNeutralButton(R.string.change_host) { _, _ -> askHost(origin) }
        )
    }

    private fun showDialog(builder: AlertDialog.Builder) {
        dialog?.dismiss()
        dialog = builder.show()
    }

    /**
     * Android 17 blocks LAN traffic of an app targeting API 37 until the
     * user grants ACCESS_LOCAL_NETWORK; the WebView inherits that. A denial
     * still runs [then]: the load fails and [unreachable] says so.
     */
    private fun withLocalNetwork(then: () -> Unit) {
        if (Build.VERSION.SDK_INT < 37 ||
            checkSelfPermission(LOCAL_NETWORK) == PackageManager.PERMISSION_GRANTED
        ) {
            then()
            return
        }
        afterPermission = then
        requestPermissions(arrayOf(LOCAL_NETWORK), 1)
    }

    override fun onRequestPermissionsResult(
        requestCode: Int, permissions: Array<out String>, grantResults: IntArray,
    ) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        val then = afterPermission
        afterPermission = null
        then?.invoke()
    }

    // -- web view ----------------------------------------------------------------

    /** A fresh WebView on [host] (the bridge is bound to one origin), opening [url]. */
    private fun show(host: String, url: String) {
        web?.let {
            root.removeView(it)
            it.destroy()
        }
        origin = host
        val view = WebView(this)
        view.settings.apply {
            javaScriptEnabled = true
            domStorageEnabled = true
            allowFileAccess = false
            allowContentAccess = false
        }
        view.webViewClient = Client()
        view.webChromeClient = Chrome()
        if (WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER)) {
            try {
                WebViewCompat.addWebMessageListener(view, BRIDGE, setOf(host)) { _, message, source, isMainFrame, _ ->
                    if (isMainFrame && originOf(source) == origin) onMessage(message.data)
                }
            } catch (_: IllegalArgumentException) {
                // An origin Chromium cannot parse as a rule (a host name it
                // knows only in punycode): kept stored, every start would end here.
                view.destroy()
                web = null
                Toast.makeText(this, R.string.bad_host, Toast.LENGTH_LONG).show()
                askHost(null)
                return
            }
            if (WebViewFeature.isFeatureSupported(WebViewFeature.DOCUMENT_START_SCRIPT)) {
                WebViewCompat.addDocumentStartJavaScript(view, playBridge(canPlay(), displayHz()), setOf(host))
            }
        }
        root.addView(view, MATCH_PARENT, MATCH_PARENT)
        web = view
        view.loadUrl(url)
    }

    /**
     * WebTransport with a pinned certificate hash needs Chromium 100. The web
     * UI is plain http, so it cannot tell by itself.
     */
    private fun canPlay(): Boolean {
        val version = WebViewCompat.getCurrentWebViewPackage(this)?.versionName ?: return false
        return (version.substringBefore('.').toIntOrNull() ?: 0) >= MIN_PLAY_WEBVIEW
    }

    private inner class Client : WebViewClient() {
        /**
         * A renderer that died takes the app along unless every view on it says
         * otherwise. The dead view cannot be used again: a new one starts over.
         */
        override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
            if (view === web) {
                root.removeView(view)
                view.destroy()
                web = null
                root.post { if (!isDestroyed) show(origin, "$origin/") }
            }
            return true
        }

        /** Other origins never load here; a tapped http(s) link opens in the browser. */
        override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
            if (originOf(request.url) == origin) return false
            val scheme = request.url.scheme?.lowercase()
            if ((scheme == "http" || scheme == "https") && request.hasGesture()) {
                try {
                    startActivity(Intent(Intent.ACTION_VIEW, request.url))
                } catch (_: RuntimeException) {
                    // no browser, or one that refuses: the page stays
                }
            }
            return true
        }

        override fun onReceivedError(
            view: WebView, request: WebResourceRequest, error: WebResourceError,
        ) {
            if (request.isForMainFrame) unreachable(error.description.toString())
        }
    }

    /** `<input type="file">` (art upload in Manage): the system picker. */
    private inner class Chrome : WebChromeClient() {
        override fun onShowFileChooser(
            view: WebView, callback: ValueCallback<Array<Uri>>, params: FileChooserParams,
        ): Boolean {
            // An unanswered callback leaves every later chooser dead.
            chooser?.onReceiveValue(null)
            chooser = callback
            try {
                @Suppress("DEPRECATION")
                startActivityForResult(params.createIntent(), PICK_FILE)
            } catch (_: ActivityNotFoundException) {
                chooser = null
                callback.onReceiveValue(null)
            }
            return true
        }
    }

    @Deprecated("startActivityForResult of android.app.Activity, no AndroidX here")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        @Suppress("DEPRECATION")
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode != PICK_FILE) return
        chooser?.onReceiveValue(WebChromeClient.FileChooserParams.parseResult(resultCode, data))
        chooser = null
    }

    private fun onMessage(data: String?) {
        val msg = try {
            JSONObject(data ?: return)
        } catch (_: JSONException) {
            return
        }
        if (msg.has("play")) play(msg.optString("play")) else openMoonlight(msg)
    }

    /** The ticket goes to [PlayActivity] in memory: an Intent's extras outlive it. */
    private fun play(ticket: String) {
        if (ticket.isEmpty() || ticket.length > TICKET_MAX) return
        PlayActivity.start(this, ticket)
    }

    private fun openMoonlight(msg: JSONObject) {
        val name = msg.optString("name")
        val app = msg.optString("app")
        if (name.isEmpty() || app.isEmpty() || name.length > FIELD_MAX || app.length > FIELD_MAX) return
        val intent = Intent()
            .setClassName(MOONLIGHT, "$MOONLIGHT.ShortcutTrampoline")
            .putExtra("Name", name)
            .putExtra("AppName", app)
        try {
            startActivity(intent)
        } catch (_: ActivityNotFoundException) {
            Toast.makeText(this, R.string.no_moonlight, Toast.LENGTH_LONG).show()
        }
    }

    // -- window ------------------------------------------------------------------

    /** From API 30 the content runs edge to edge (API 35 enforces it) and is padded by the bars. */
    private fun fitSystemBars() {
        if (Build.VERSION.SDK_INT < 30) return
        @Suppress("DEPRECATION")
        if (Build.VERSION.SDK_INT < 35) window.setDecorFitsSystemWindows(false)
        root.setOnApplyWindowInsetsListener { v, insets ->
            val bars = insets.getInsets(
                WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout() or WindowInsets.Type.ime()
            )
            v.setPadding(bars.left, bars.top, bars.right, bars.bottom)
            WindowInsets.CONSUMED
        }
    }

    /**
     * Back is the page's own Escape first (focus.mjs: leave a field, close
     * the top dialog, click the view's back control). Play and Manage keep
     * no history, so without this every back would close the app.
     */
    private fun handleBack() {
        if (Build.VERSION.SDK_INT >= 33) {
            onBackInvokedDispatcher.registerOnBackInvokedCallback(
                OnBackInvokedDispatcher.PRIORITY_DEFAULT
            ) { back() }
        }
    }

    @Deprecated("API < 33 only; handleBack covers the rest")
    override fun onBackPressed() {
        back()
    }

    private fun back() {
        val view = web ?: return finish()
        view.evaluateJavascript(PAGE_BACK) { handled ->
            when {
                handled == "true" -> Unit
                view.canGoBack() -> view.goBack()
                else -> finish()
            }
        }
    }

    companion object {
        const val ACTION_CHANGE_HOST = "io.github.slooock_dev.podstage.CHANGE_HOST"
        private const val PREFS = "host"
        private const val KEY_ORIGIN = "origin"
        private const val BRIDGE = "podstageAndroid"
        private const val MOONLIGHT = "com.limelight"
        private const val LOCAL_NETWORK = "android.permission.ACCESS_LOCAL_NETWORK"
        private const val DEFAULT_PORT = 47800
        private const val FIELD_MAX = 256
        private const val PICK_FILE = 2
        private const val TICKET_MAX = 4096

        private const val MIN_PLAY_WEBVIEW = 100

        /** Runs before the page's scripts, after the bridge object exists. */
        private fun playBridge(canPlay: Boolean, hz: Float) = "(() => { const port = window.$BRIDGE; " +
            "if (!port || window !== window.top) return; " +
            "window.$BRIDGE = { postMessage: (m) => port.postMessage(m), canPlay: () => $canPlay, " +
            "refreshRate: () => $hz, " +
            "play: (ticket) => port.postMessage(JSON.stringify({ play: String(ticket) })) }; })()"
        private const val PAGE_BACK = "(() => { const e = new KeyboardEvent('keydown', " +
            "{ key: 'Escape', bubbles: true, cancelable: true }); " +
            "(document.activeElement || document.body).dispatchEvent(e); " +
            "return e.defaultPrevented; })()"

        /** `scheme://host[:port]` of an http(s) URL, the port left out when it is the default. */
        fun originOf(uri: Uri): String? {
            val scheme = uri.scheme?.lowercase() ?: return null
            if (scheme != "http" && scheme != "https") return null
            val host = uri.host?.lowercase()?.takeIf { it.isNotEmpty() } ?: return null
            val bracketed = if (':' in host && !host.startsWith("[")) "[$host]" else host
            val default = if (scheme == "https") 443 else 80
            val port = uri.port.takeIf { it != -1 && it != default }
            return if (port == null) "$scheme://$bracketed" else "$scheme://$bracketed:$port"
        }

        /**
         * `(origin, first url)` of a typed address: `http://` is added when
         * no scheme was typed, and then port 47800 when none was typed. A
         * path (an invite link) is opened once; only the origin is stored.
         */
        fun parseHost(text: String): Pair<String, String>? {
            var typed = text.trim()
            if (typed.isEmpty()) return null
            val schemeTyped = "://" in typed
            if (!schemeTyped) typed = "http://$typed"
            val uri = Uri.parse(typed)
            if (uri.userInfo != null) return null
            var found = originOf(uri) ?: return null
            if (!schemeTyped && uri.port == -1) found = "$found:$DEFAULT_PORT"
            val path = uri.encodedPath.orEmpty()
            return found to if (path.isEmpty() || path == "/") "$found/" else found + path
        }
    }
}
