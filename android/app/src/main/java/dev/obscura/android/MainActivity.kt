package dev.obscura.android

import android.app.Activity
import android.os.Bundle
import android.graphics.Color
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView

class MainActivity : Activity() {
 private val dark = Color.rgb(15, 18, 25)
 private val surface = Color.rgb(25, 30, 40)
 private val accent = Color.rgb(64, 190, 190)
 private lateinit var url: EditText
 private lateinit var status: TextView
 private lateinit var page: TextView

 override fun onCreate(savedInstanceState: Bundle?) {
  super.onCreate(savedInstanceState)
  window.statusBarColor = dark
  window.navigationBarColor = dark
  val root = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL; setBackgroundColor(dark); setPadding(dp(16), dp(18), dp(16), dp(12)) }
  root.addView(TextView(this).apply { text = "OBSCURA"; textSize = 24f; setTextColor(accent); letterSpacing = .15f })
  root.addView(TextView(this).apply { text = "Android port • engine development"; textSize = 12f; setTextColor(Color.LTGRAY); setPadding(0, dp(4), 0, dp(14)) })
  url = EditText(this).apply { hint = "Enter URL"; setSingleLine(true); setTextColor(Color.WHITE); setHintTextColor(Color.GRAY); setBackgroundColor(surface) }
  root.addView(url, LinearLayout.LayoutParams(-1, dp(48)))
  val row = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
  listOf("Go", "Stop", "JS").forEach { label ->
   val b = Button(this).apply { text = label; setTextColor(Color.WHITE); setBackgroundColor(surface); setOnClickListener { showEngineMissing() } }
   row.addView(b, LinearLayout.LayoutParams(0, dp(48), 1f))
  }
  root.addView(row)
  status = TextView(this).apply { text = "Status: native engine pending"; setTextColor(accent); setPadding(0, dp(14), 0, dp(8)) }
  root.addView(status)
  val scroll = ScrollView(this).apply { setBackgroundColor(surface) }
  page = TextView(this).apply { text = "Native Rust/V8 runtime is not connected yet. This is the Android UI scaffold only, not a browser engine."; setTextColor(Color.WHITE); textSize = 14f; setPadding(dp(14), dp(14), dp(14), dp(14)) }
  scroll.addView(page)
  root.addView(scroll, LinearLayout.LayoutParams(-1, 0, 1f))
  setContentView(root)
 }
 private fun showEngineMissing() { status.text = "Engine unavailable"; page.text = "Browser actions remain disabled until the actual Obscura engine and JNI bridge are integrated." }
 private fun dp(v: Int) = (v * resources.displayMetrics.density).toInt()
}
