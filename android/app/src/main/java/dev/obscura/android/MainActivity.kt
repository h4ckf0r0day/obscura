package dev.obscura.android

import android.app.Activity
import android.os.Bundle
import android.graphics.Color
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import java.io.File
import kotlin.concurrent.thread

class MainActivity : Activity() {
 private val dark = Color.rgb(15, 18, 25)
 private val surface = Color.rgb(25, 30, 40)
 private val accent = Color.rgb(64, 190, 190)
 private lateinit var url: EditText
 private lateinit var status: TextView
 private lateinit var page: TextView
 @Volatile private var running: Process? = null

 override fun onCreate(savedInstanceState: Bundle?) {
  super.onCreate(savedInstanceState)
  window.statusBarColor = dark
  window.navigationBarColor = dark
  val root = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL; setBackgroundColor(dark); setPadding(dp(16), dp(18), dp(16), dp(12)) }
  root.addView(TextView(this).apply { text = "OBSCURA"; textSize = 24f; setTextColor(accent); letterSpacing = .15f })
  root.addView(TextView(this).apply { text = "Native Android engine • ARM64"; textSize = 12f; setTextColor(Color.LTGRAY); setPadding(0, dp(4), 0, dp(14)) })
  url = EditText(this).apply { hint = "https://example.com"; setSingleLine(true); setTextColor(Color.WHITE); setHintTextColor(Color.GRAY); setBackgroundColor(surface) }
  root.addView(url, LinearLayout.LayoutParams(-1, dp(48)))
  val row = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
  val go = Button(this).apply { text = "Go"; setTextColor(Color.WHITE); setBackgroundColor(surface); setOnClickListener { startFetch() } }
  val stop = Button(this).apply { text = "Stop"; setTextColor(Color.WHITE); setBackgroundColor(surface); setOnClickListener { running?.destroy(); status.text = "Stopped" } }
  val js = Button(this).apply { text = "JS"; setTextColor(Color.WHITE); setBackgroundColor(surface); setOnClickListener { status.text = "JS evaluation is available in the CLI; UI control is not wired yet." } }
  listOf(go, stop, js).forEach { row.addView(it, LinearLayout.LayoutParams(0, dp(48), 1f)) }
  root.addView(row)
  status = TextView(this).apply { text = "Ready • Native engine bundled in this build"; setTextColor(accent); setPadding(0, dp(14), 0, dp(8)) }
  root.addView(status)
  val scroll = ScrollView(this).apply { setBackgroundColor(surface) }
  page = TextView(this).apply { text = "Enter a URL and tap Go. Obscura's native headless engine will fetch and render the page text."; setTextColor(Color.WHITE); textSize = 14f; setPadding(dp(14), dp(14), dp(14), dp(14)) }
  scroll.addView(page)
  root.addView(scroll, LinearLayout.LayoutParams(-1, 0, 1f))
  setContentView(root)
 }

 private fun startFetch() {
  var target = url.text.toString().trim()
  if (target.isEmpty()) { status.text = "Enter a URL first"; return }
  if (!target.startsWith("http://") && !target.startsWith("https://")) target = "https://$target"
  val requestedUrl = target
  status.text = "Starting native engine…"
  page.text = ""
  thread {
   try {
    val executable = File(filesDir, "obscura")
    if (!executable.exists()) assets.open("obscura").use { input -> executable.outputStream().use { output -> input.copyTo(output) } }
    if (!executable.setExecutable(true, true)) throw IllegalStateException("Cannot mark engine executable")
    val process = ProcessBuilder(executable.absolutePath, "--storage-dir", File(filesDir, "profile").absolutePath, "fetch", requestedUrl, "--dump", "text", "--quiet")
     .redirectErrorStream(true).start()
    running = process
    val output = process.inputStream.bufferedReader().use { it.readText() }
    val exit = process.waitFor()
    running = null
    runOnUiThread {
     status.text = if (exit == 0) "Finished • native engine exit $exit" else "Engine exited with code $exit"
     page.text = output.ifBlank { if (exit == 0) "(Page returned no text)" else "Native engine returned no output." }
    }
   } catch (e: Exception) {
    running = null
    runOnUiThread { status.text = "Engine error"; page.text = e.message ?: e.toString() }
   }
  }
 }

 override fun onDestroy() {
  running?.destroy()
  running = null
  super.onDestroy()
 }
 private fun dp(v: Int) = (v * resources.displayMetrics.density).toInt()
}
