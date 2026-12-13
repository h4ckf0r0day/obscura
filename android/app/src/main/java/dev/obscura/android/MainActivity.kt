package dev.obscura.android

import android.app.Activity
import android.os.Bundle
import android.graphics.Color
import android.view.KeyEvent
import android.view.inputmethod.EditorInfo
import android.webkit.WebChromeClient
import android.webkit.WebView
import android.webkit.WebViewClient
import android.webkit.WebResourceRequest
import android.webkit.WebResourceError
import android.webkit.SslErrorHandler
import android.net.http.SslError
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.TextView

class MainActivity : Activity() {
    private val dark = Color.rgb(12, 15, 22)
    private val surface = Color.rgb(27, 32, 43)
    private val accent = Color.rgb(67, 204, 194)
    private lateinit var address: EditText
    private lateinit var status: TextView
    private lateinit var browser: WebView
    private var jsEnabled = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.statusBarColor = dark
        window.navigationBarColor = dark
        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(dark)
            setPadding(dp(12), dp(10), dp(12), dp(8))
        }
        root.addView(TextView(this).apply { text = "OBSCURA"; textSize = 23f; setTextColor(accent) })
        root.addView(TextView(this).apply {
            text = "Mobile browser  •  Private by design"
            textSize = 12f; setTextColor(Color.LTGRAY); setPadding(0, dp(2), 0, dp(9))
        })
        address = EditText(this).apply {
            hint = "Search or enter a website"; setSingleLine(); imeOptions = EditorInfo.IME_ACTION_GO
            setTextColor(Color.WHITE); setHintTextColor(Color.rgb(145, 155, 170)); setBackgroundColor(surface)
            textSize = 14f; setPadding(dp(12), 0, dp(12), 0)
            setOnEditorActionListener { _, actionId, event ->
                if (actionId == EditorInfo.IME_ACTION_GO || (event?.keyCode == KeyEvent.KEYCODE_ENTER && event.action == KeyEvent.ACTION_DOWN)) { navigate(); true } else false
            }
        }
        root.addView(address, LinearLayout.LayoutParams(-1, dp(48)))
        val nav = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        fun button(label: String, action: () -> Unit) = Button(this).apply {
            text = label; textSize = 12f; setTextColor(Color.WHITE); setBackgroundColor(surface)
            setPadding(dp(2), 0, dp(2), 0); setOnClickListener { action() }
        }
        nav.addView(button("←") { if (browser.canGoBack()) browser.goBack() else showHome() }, LinearLayout.LayoutParams(0, dp(44), 1f))
        nav.addView(button("→") { if (browser.canGoForward()) browser.goForward() }, LinearLayout.LayoutParams(0, dp(44), 1f))
        nav.addView(button("↻") { browser.reload() }, LinearLayout.LayoutParams(0, dp(44), 1f))
        nav.addView(button("Home") { showHome() }, LinearLayout.LayoutParams(0, dp(44), 1f))
        nav.addView(button("JS OFF/ON") {
            jsEnabled = !jsEnabled; browser.settings.javaScriptEnabled = jsEnabled
            status.text = "JavaScript " + if (jsEnabled) "enabled" else "disabled"
        }, LinearLayout.LayoutParams(0, dp(44), 1f))
        root.addView(nav)
        status = TextView(this).apply { text = "Ready"; setTextColor(accent); setPadding(0, dp(7), 0, dp(6)); textSize = 11f }
        root.addView(status)
        browser = WebView(this).apply {
            setBackgroundColor(Color.WHITE); settings.javaScriptEnabled = false; settings.domStorageEnabled = true
            settings.loadsImagesAutomatically = true; settings.useWideViewPort = true; settings.loadWithOverviewMode = true
            settings.javaScriptCanOpenWindowsAutomatically = false; settings.safeBrowsingEnabled = true
            webViewClient = object : WebViewClient() {
                override fun onPageStarted(view: WebView, url: String, favicon: android.graphics.Bitmap?) { status.text = "Loading…"; if (url != "about:blank") address.setText(url) }
                override fun onPageFinished(view: WebView, url: String) { status.text = "Loaded"; if (url != "about:blank") address.setText(url) }
                override fun onReceivedError(view: WebView, request: WebResourceRequest, error: WebResourceError) { if (request.isForMainFrame) status.text = "Load failed: " + error.description }
                override fun onReceivedHttpError(view: WebView, request: WebResourceRequest, response: android.webkit.WebResourceResponse) { if (request.isForMainFrame) status.text = "HTTP " + response.statusCode }
                override fun onReceivedSslError(view: WebView, handler: SslErrorHandler, error: SslError) { handler.cancel(); status.text = "SSL error. Secure page blocked." }
            }
            webChromeClient = WebChromeClient()
        }
        root.addView(browser, LinearLayout.LayoutParams(-1, 0, 1f))
        setContentView(root)
        if (savedInstanceState != null && browser.restoreState(savedInstanceState) != null) status.text = "Restored" else showHome()
    }

    private fun showHome() {
        address.setText(""); status.text = "Home"
        browser.loadDataWithBaseURL("https://obscura.local/", homeHtml, "text/html", "UTF-8", null)
    }

    private val homeHtml = """
        <!doctype html><meta name="viewport" content="width=device-width,initial-scale=1">
        <style>*{box-sizing:border-box}body{margin:0;background:#0c0f16;color:#eef3f8;font:16px system-ui;padding:24px}.mark{color:#43ccc2;font-size:30px;font-weight:800;letter-spacing:3px}p{color:#aab4c4;line-height:1.55}.card{background:#1b202b;border:1px solid #2c3544;border-radius:16px;padding:18px;margin:14px 0}h2{font-size:18px;margin:8px 0}small{color:#8995a8}</style>
        <div class="mark">OBSCURA</div><p>Your lightweight mobile browsing workspace.</p>
        <div class="card"><h2>Quick start</h2><p>Enter a website or search in the address field above, then tap Go or press Enter.</p></div>
        <div class="card"><h2>Privacy controls</h2><p>JavaScript is disabled by default. Enable it only for sites that need interactive content.</p></div>
        <small>Android build • Mobile navigation</small>
    """.trimIndent()

    private fun navigate() {
        val input = address.text.toString().trim()
        if (input.isBlank()) { status.text = "Enter a site or search term"; return }
        val target = when {
            input.startsWith("https://", true) || input.startsWith("http://", true) -> input
            input.contains(" ") || !input.contains(".") -> "https://www.google.com/search?q=" + android.net.Uri.encode(input)
            else -> "https://$input"
        }
        try {
            val uri = android.net.Uri.parse(target)
            if (uri.scheme != "http" && uri.scheme != "https") { status.text = "Only HTTP and HTTPS addresses are supported"; return }
            status.text = "Opening…"; browser.loadUrl(target)
        } catch (_: Exception) { status.text = "Invalid address. Try a website or search." }
    }

    override fun onSaveInstanceState(outState: Bundle) { browser.saveState(outState); super.onSaveInstanceState(outState) }
    override fun onDestroy() { browser.stopLoading(); browser.destroy(); super.onDestroy() }
    private fun dp(value: Int) = (value * resources.displayMetrics.density).toInt()
}
