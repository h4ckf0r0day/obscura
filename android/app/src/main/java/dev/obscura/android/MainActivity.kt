package dev.obscura.android

import android.app.Activity
import android.os.Bundle
import android.graphics.Color
import android.view.View
import android.webkit.WebChromeClient
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.TextView

class MainActivity : Activity() {
 private val dark = Color.rgb(15,18,25)
 private val surface = Color.rgb(25,30,40)
 private val accent = Color.rgb(64,190,190)
 private lateinit var address: EditText
 private lateinit var status: TextView
 private lateinit var browser: WebView
 private var jsEnabled = false

 override fun onCreate(savedInstanceState: Bundle?) {
  super.onCreate(savedInstanceState)
  window.statusBarColor = dark
  window.navigationBarColor = dark
  val root = LinearLayout(this).apply { orientation=LinearLayout.VERTICAL; setBackgroundColor(dark); setPadding(dp(12),dp(12),dp(12),dp(8)) }
  root.addView(TextView(this).apply { text="OBSCURA"; textSize=24f; setTextColor(accent) })
  root.addView(TextView(this).apply { text="Private mobile browser"; textSize=12f; setTextColor(Color.LTGRAY); setPadding(0,dp(3),0,dp(10)) })
  address=EditText(this).apply { hint="Enter website"; setSingleLine(); setTextColor(Color.WHITE); setHintTextColor(Color.GRAY); setBackgroundColor(surface); textSize=14f }
  root.addView(address,LinearLayout.LayoutParams(-1,dp(48)))
  val row=LinearLayout(this).apply { orientation=LinearLayout.HORIZONTAL }
  fun button(label:String, action:()->Unit)=Button(this).apply { text=label; setTextColor(Color.WHITE); setBackgroundColor(surface); setOnClickListener{action()} }
  row.addView(button("Go"){navigate()},LinearLayout.LayoutParams(0,dp(46),1f))
  row.addView(button("Back"){if(browser.canGoBack()) browser.goBack()},LinearLayout.LayoutParams(0,dp(46),1f))
  row.addView(button("Stop"){browser.stopLoading();status.text="Loading stopped"},LinearLayout.LayoutParams(0,dp(46),1f))
  row.addView(button("JS"){jsEnabled=!jsEnabled;browser.settings.javaScriptEnabled=jsEnabled;status.text="JavaScript "+if(jsEnabled)"enabled" else "disabled"},LinearLayout.LayoutParams(0,dp(46),1f))
  root.addView(row)
  status=TextView(this).apply{ text="Ready"; setTextColor(accent); setPadding(0,dp(8),0,dp(6)); textSize=12f }
  root.addView(status)
  browser=WebView(this).apply{
   setBackgroundColor(Color.WHITE)
   settings.javaScriptEnabled=false
   settings.domStorageEnabled=true
   settings.loadsImagesAutomatically=true
   settings.useWideViewPort=true
   settings.loadWithOverviewMode=true
   webViewClient=object:WebViewClient(){
    override fun onPageStarted(view:WebView,url:String,favicon:android.graphics.Bitmap?){status.text="Loading…"; address.setText(url)}
    override fun onPageFinished(view:WebView,url:String){status.text="Loaded"; address.setText(url)}
    override fun onReceivedError(view:WebView,request:android.webkit.WebResourceRequest,error:android.webkit.WebResourceError){if(request.isForMainFrame)status.text="Page error: "+error.description}
   }
   webChromeClient=WebChromeClient()
  }
  root.addView(browser,LinearLayout.LayoutParams(-1,0,1f))
  setContentView(root)
  if(savedInstanceState!=null) browser.restoreState(savedInstanceState)
 }
 private fun navigate(){
  var target=address.text.toString().trim()
  if(target.isEmpty()){status.text="Enter a website";return}
  if(!target.startsWith("http://")&&!target.startsWith("https://")) target="https://$target"
  browser.loadUrl(target)
 }
 override fun onSaveInstanceState(outState:Bundle){browser.saveState(outState);super.onSaveInstanceState(outState)}
 override fun onDestroy(){browser.destroy();super.onDestroy()}
 private fun dp(v:Int)=(v*resources.displayMetrics.density).toInt()
}