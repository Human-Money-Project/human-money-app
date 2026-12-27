package human.money.app

import android.content.ClipData
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.OpenableColumns
import android.util.Log
import android.view.View
import android.view.WindowManager
import android.webkit.JavascriptInterface
import android.webkit.WebView
import androidx.activity.OnBackPressedCallback
import androidx.activity.enableEdgeToEdge
import androidx.core.content.FileProvider
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import java.io.File
import java.io.FileOutputStream
import java.util.UUID

class MainActivity : TauriActivity() {
  private var tauriWebView: WebView? = null
  private val locationHelper = LocationHelper(this) { tauriWebView }
  @Volatile private var alwaysBlockScreenshots: Boolean = false
  @Volatile private var sensitiveScreenActive: Boolean = false

  companion object {
    private const val PREFS_SECURITY = "humoco_android_security"
    private const val PREF_BLOCK_SCREENSHOTS = "always_block_screenshots"
    private const val SHARE_OUT_SUBDIR = "share_out"
    private const val INCOMING_LAUNCH_SUBDIR = "incoming_launch"
    private const val MAX_LAUNCH_FILE_BYTES: Long = 64L * 1024L * 1024L
    private const val MAX_INCOMING_MULTI_ITEMS = 8
    private const val EXTRA_STAGED_DONE = "humoco_staged_done"
    private val SUPPORTED_EXTENSIONS = setOf(
      "transfer",
      "hmcbundle",
      "hmc",
      "hmcpost",
      "ask",
      "humocoreq",
      "sig",
      "humocosig",
      "wot",
      "hmcwot",
      "standard",
      "toml",
      "hmcs",
      "hmcproof",
      "hmcard",
      "humoco",
      "hmcbackup",
      "hmcrec"
    )
  }

  private fun applyScreenshotPolicy() {
    runOnUiThread {
      applyScreenshotPolicyNow()
    }
  }

  private fun applyScreenshotPolicyNow() {
    if (isFinishing || isDestroyed) return
    val shouldSecure = alwaysBlockScreenshots || sensitiveScreenActive
    if (shouldSecure) {
      window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
    } else {
      window.clearFlags(WindowManager.LayoutParams.FLAG_SECURE)
    }
  }

  inner class HumocoAndroidBridge {
    @JavascriptInterface
    fun isAvailable(): Boolean = true

    @JavascriptInterface
    fun isScreenshotProtectionEnabled(): Boolean = alwaysBlockScreenshots

    @JavascriptInterface
    fun setScreenshotProtectionEnabled(enabled: Boolean): Boolean {
      return try {
        getSharedPreferences(PREFS_SECURITY, MODE_PRIVATE)
          .edit()
          .putBoolean(PREF_BLOCK_SCREENSHOTS, enabled)
          .apply()
        alwaysBlockScreenshots = enabled
        applyScreenshotPolicy()
        true
      } catch (err: Throwable) {
        Log.w("HuMoCoSecurity", "setScreenshotProtectionEnabled($enabled) failed: ${err.message}", err)
        false
      }
    }

    @JavascriptInterface
    fun setSensitiveScreenActive(active: Boolean) {
      sensitiveScreenActive = active
      applyScreenshotPolicy()
    }

    @JavascriptInterface
    fun requestDeviceLocation(requestId: String, mode: String): Boolean =
      locationHelper.requestLocation(requestId, mode)

    @JavascriptInterface
    fun cancelDeviceLocation(requestId: String) {
      locationHelper.cancelLocation(requestId)
    }

    @JavascriptInterface
    fun openAndroidSettings(target: String): Boolean =
      locationHelper.openSettings(target)

    @JavascriptInterface
    fun shareStagedFile(relativePath: String, chooserTitle: String): Boolean {
      return try {
        val shareRoot = File(cacheDir, SHARE_OUT_SUBDIR).canonicalFile
        val target = File(shareRoot, relativePath).canonicalFile
        val rootPrefix = shareRoot.path + File.separator
        if (!target.path.startsWith(rootPrefix) || !target.isFile) {
          return false
        }
        val authority = "${BuildConfig.APPLICATION_ID}.fileprovider"
        val uri = FileProvider.getUriForFile(this@MainActivity, authority, target)
        val label = chooserTitle.ifBlank { target.name }
        val sendIntent = Intent(Intent.ACTION_SEND).apply {
          type = "application/octet-stream"
          putExtra(Intent.EXTRA_STREAM, uri)
          putExtra(Intent.EXTRA_SUBJECT, target.name)
          putExtra(Intent.EXTRA_TITLE, label)
          clipData = ClipData.newRawUri(target.name, uri)
          addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }
        val chooser = Intent.createChooser(sendIntent, label)
        runOnUiThread {
          if (!isFinishing && !isDestroyed) {
            startActivity(chooser)
          }
        }
        true
      } catch (err: Throwable) {
        Log.w("HuMoCoShare", "shareStagedFile failed for '$relativePath': ${err.message}", err)
        false
      }
    }
  }

  private val backCallback = object : OnBackPressedCallback(true) {
    override fun handleOnBackPressed() {
      val webView = tauriWebView
      if (webView == null) {
        if (!moveTaskToBack(true)) {
          isEnabled = false
          onBackPressedDispatcher.onBackPressed()
          if (!isFinishing) {
            isEnabled = true
          }
        }
        return
      }

      webView.evaluateJavascript(
        "(function(){ return Boolean(window.__humocoHandleBack && window.__humocoHandleBack()); })()"
      ) { result ->
        if (isFinishing || isDestroyed) return@evaluateJavascript
        if (result != "true") {
          if (!moveTaskToBack(true)) {
            isEnabled = false
            onBackPressedDispatcher.onBackPressed()
            if (!isFinishing) {
              isEnabled = true
            }
          }
        }
      }
    }
  }

  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
    handleIncomingIntent(intent)

    // Allow screenshots by default; enforce FLAG_SECURE immediately on cold start if opted in.
    alwaysBlockScreenshots = getSharedPreferences(PREFS_SECURITY, MODE_PRIVATE)
      .getBoolean(PREF_BLOCK_SCREENSHOTS, false)
    applyScreenshotPolicyNow()

    val contentView = findViewById<View>(android.R.id.content)
    ViewCompat.setOnApplyWindowInsetsListener(contentView) { view, windowInsets ->
      val insets = windowInsets.getInsets(
        WindowInsetsCompat.Type.systemBars() or
          WindowInsetsCompat.Type.displayCutout() or
          WindowInsetsCompat.Type.ime()
      )
      view.setPadding(insets.left, insets.top, insets.right, insets.bottom)
      WindowInsetsCompat.CONSUMED
    }

    onBackPressedDispatcher.addCallback(this, backCallback)
  }

  override fun onNewIntent(intent: Intent) {
    super.onNewIntent(intent)
    setIntent(intent)
    handleIncomingIntent(intent)
  }

  override fun onWebViewCreate(webView: WebView) {
    super.onWebViewCreate(webView)
    sensitiveScreenActive = false
    applyScreenshotPolicyNow()
    tauriWebView = webView
    webView.addJavascriptInterface(HumocoAndroidBridge(), "HumocoAndroidBridge")
  }

  override fun onDestroy() {
    locationHelper.destroy()
    super.onDestroy()
  }

  private fun handleIncomingIntent(incomingIntent: Intent?) {
    if (incomingIntent == null || incomingIntent.getBooleanExtra(EXTRA_STAGED_DONE, false)) {
      return
    }
    val action = incomingIntent.action ?: return
    if (action != Intent.ACTION_VIEW && action != Intent.ACTION_SEND && action != Intent.ACTION_SEND_MULTIPLE) {
      return
    }
    incomingIntent.putExtra(EXTRA_STAGED_DONE, true)

    var stagedAny = false
    val uris = linkedSetOf<Uri>()
    when (action) {
      Intent.ACTION_VIEW -> {
        incomingIntent.data?.let { uri ->
          if (
            "https".equals(uri.scheme, ignoreCase = true) &&
            "hmon.me".equals(uri.host, ignoreCase = true) &&
            uri.port == -1 &&
            uri.userInfo == null &&
            uri.encodedQuery == null &&
            !uri.encodedFragment.isNullOrEmpty()
          ) {
            if (stageTextUriToIncomingLaunch(uri.toString())) {
              stagedAny = true
            }
          } else if (!"humoco".equals(uri.scheme, ignoreCase = true)) {
            uris.add(uri)
          }
        }
      }
      Intent.ACTION_SEND -> {
        getParcelableStreamExtra(incomingIntent)?.let { uris.add(it) }
        collectClipDataUris(incomingIntent.clipData, uris)
        val sharedText = incomingIntent.getStringExtra(Intent.EXTRA_TEXT)
        if (
          !sharedText.isNullOrBlank() &&
          (sharedText.contains("https://hmon.me/", ignoreCase = true) ||
            sharedText.contains("humoco://", ignoreCase = true))
        ) {
          // Stage full bounded text so multi-line wrapped base64url links stay intact for TS/Rust unwrapping.
          if (stageTextUriToIncomingLaunch(sharedText)) {
            stagedAny = true
          }
        }
      }
      Intent.ACTION_SEND_MULTIPLE -> {
        getParcelableStreamListExtra(incomingIntent).forEach { uris.add(it) }
        collectClipDataUris(incomingIntent.clipData, uris)
      }
    }

    for (uri in uris.take(MAX_INCOMING_MULTI_ITEMS)) {
      if (stageUriToIncomingLaunch(uri)) {
        stagedAny = true
      }
    }

    if (stagedAny) {
      notifyWebViewIncomingStaged()
    }
  }

  private fun collectClipDataUris(clipData: ClipData?, out: MutableSet<Uri>) {
    if (clipData == null) return
    val limit = minOf(clipData.itemCount, MAX_INCOMING_MULTI_ITEMS)
    for (i in 0 until limit) {
      clipData.getItemAt(i)?.uri?.let { out.add(it) }
    }
  }

  @Suppress("DEPRECATION")
  private fun getParcelableStreamExtra(intent: Intent): Uri? {
    return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
      intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
    } else {
      intent.getParcelableExtra(Intent.EXTRA_STREAM)
    }
  }

  @Suppress("DEPRECATION")
  private fun getParcelableStreamListExtra(intent: Intent): List<Uri> {
    val list = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
      intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri::class.java)
    } else {
      intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM)
    }
    return list ?: emptyList()
  }

  private fun resolveIncomingExtension(uri: Uri): String {
    var displayName: String? = null
    if ("content".equals(uri.scheme, ignoreCase = true)) {
      try {
        contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { cursor ->
          if (cursor.moveToFirst()) {
            val idx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
            if (idx >= 0) {
              displayName = cursor.getString(idx)
            }
          }
        }
      } catch (err: Throwable) {
        Log.w("HuMoCoShare", "OpenableColumns query failed for $uri: ${err.message}")
      }
    }
    val candidate = displayName ?: uri.lastPathSegment ?: ""
    val dotIdx = candidate.lastIndexOf('.')
    if (dotIdx >= 0 && dotIdx + 1 < candidate.length) {
      val ext = candidate.substring(dotIdx + 1).lowercase()
      if (ext in SUPPORTED_EXTENSIONS) {
        return ".$ext"
      }
    }
    return ".humoco"
  }

  private fun stageUriToIncomingLaunch(uri: Uri): Boolean {
    val scheme = uri.scheme?.lowercase() ?: return false
    if (scheme != "content" && scheme != "file") {
      return false
    }
    val incomingDir = File(cacheDir, INCOMING_LAUNCH_SUBDIR)
    if (!incomingDir.exists() && !incomingDir.mkdirs()) {
      return false
    }
    val epochSecs = System.currentTimeMillis() / 1000L
    val id = UUID.randomUUID().toString()
    val ext = resolveIncomingExtension(uri)
    val tmpFile = File(incomingDir, "$epochSecs-$id.tmp")
    val targetFile = File(incomingDir, "$epochSecs-$id$ext")

    return try {
      val input = contentResolver.openInputStream(uri) ?: return false
      var total = 0L
      input.use { stream ->
        FileOutputStream(tmpFile).use { out ->
          val buf = ByteArray(16 * 1024)
          while (true) {
            val read = stream.read(buf)
            if (read <= 0) break
            total += read
            if (total > MAX_LAUNCH_FILE_BYTES) {
              return false
            }
            out.write(buf, 0, read)
          }
          out.fd.sync()
        }
      }
      if (total == 0L || !tmpFile.renameTo(targetFile)) {
        tmpFile.delete()
        false
      } else {
        true
      }
    } catch (err: Throwable) {
      Log.w("HuMoCoShare", "stageUriToIncomingLaunch failed for $uri: ${err.message}", err)
      tmpFile.delete()
      false
    } finally {
      if (tmpFile.exists()) {
        tmpFile.delete()
      }
    }
  }

  private fun stageTextUriToIncomingLaunch(uriText: String): Boolean {
    val trimmed = uriText.trim()
    if (trimmed.isEmpty() || trimmed.toByteArray(Charsets.UTF_8).size > 64 * 1024) {
      return false
    }
    val incomingDir = File(cacheDir, INCOMING_LAUNCH_SUBDIR)
    if (!incomingDir.exists() && !incomingDir.mkdirs()) {
      return false
    }
    val epochSecs = System.currentTimeMillis() / 1000L
    val id = UUID.randomUUID().toString()
    val tmpFile = File(incomingDir, "$epochSecs-$id.tmp")
    val targetFile = File(incomingDir, "$epochSecs-$id.humoco")
    return try {
      FileOutputStream(tmpFile).use { out ->
        out.write(trimmed.toByteArray(Charsets.UTF_8))
        out.fd.sync()
      }
      if (!tmpFile.renameTo(targetFile)) {
        tmpFile.delete()
        false
      } else {
        true
      }
    } catch (err: Throwable) {
      Log.w("HuMoCoShare", "stageTextUriToIncomingLaunch failed: ${err.message}", err)
      tmpFile.delete()
      false
    }
  }

  private fun notifyWebViewIncomingStaged() {
    val webView = tauriWebView ?: return
    runOnUiThread {
      if (!isFinishing && !isDestroyed) {
        webView.evaluateJavascript(
          "window.dispatchEvent(new CustomEvent('humoco:android-incoming'));",
          null
        )
      }
    }
  }
}
