package dev.obscura.android

/** JNI contract. Native implementation will be added with the Rust Android library. */
internal interface EngineBridge {
 fun createSession(profilePath: String): Long
 fun navigate(session: Long, url: String): String
 fun evaluate(session: Long, script: String): String
 fun pageText(session: Long): String
 fun stop(session: Long)
 fun close(session: Long)
}

/** Explicit fail-fast placeholder: no fake browser behavior is exposed. */
internal class NativeEngineBridge : EngineBridge {
 private fun unavailable(): Nothing = throw UnsupportedOperationException("Native Obscura engine/JNI is not integrated.")
 override fun createSession(profilePath: String): Long = unavailable()
 override fun navigate(session: Long, url: String): String = unavailable()
 override fun evaluate(session: Long, script: String): String = unavailable()
 override fun pageText(session: Long): String = unavailable()
 override fun stop(session: Long): Unit = unavailable()
 override fun close(session: Long): Unit = unavailable()
}
