plugins {
 id("com.android.application")
 id("org.jetbrains.kotlin.android")
}
android {
 namespace = "dev.obscura.android"
 compileSdk = 35
 defaultConfig {
  applicationId = "dev.obscura.android"
  minSdk = 26
  targetSdk = 35
  versionCode = 1
  versionName = "0.1.0"
  ndk {
   abiFilters += listOf("arm64-v8a")
  }
 }
}
