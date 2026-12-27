package human.money.app

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.location.Location
import android.location.LocationManager
import android.net.Uri
import android.os.Build
import android.os.CancellationSignal
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.provider.Settings
import android.util.Log
import android.webkit.WebView
import androidx.activity.result.ActivityResultLauncher
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import androidx.core.location.LocationManagerCompat
import org.json.JSONObject

/**
 * Pure AOSP location helper using AndroidX LocationManagerCompat (zero Google Play Services).
 *
 * Designed to be instantiated as a property on MainActivity so `registerForActivityResult`
 * runs before the Activity reaches STARTED. All mutable request state is confined to the
 * Android main thread via `mainHandler`.
 */
class LocationHelper(
  private val activity: MainActivity,
  private val webViewProvider: () -> WebView?,
) {
  companion object {
    private const val TAG = "HuMoCoLocation"
    private const val MODE_REGION = "region"
    private const val MODE_EXACT = "exact"
    private const val SETTINGS_LOCATION = "location"
    private const val SETTINGS_APP_PERMISSIONS = "app_permissions"

    private const val REGION_CACHE_MAX_AGE_MS = 300_000L
    private const val EXACT_CACHE_MAX_AGE_MS = 60_000L
    private const val EXACT_CACHE_MAX_ACCURACY_M = 100f
    private const val EXACT_ACTIVE_MAX_ACCURACY_M = 150f
    private const val FINE_TIMEOUT_MS = 15_000L
    private const val COARSE_TIMEOUT_MS = 10_000L

    private val REQUEST_ID_REGEX = Regex("^[a-zA-Z0-9_-]{1,64}$")
  }

  private class ActiveRequest(
    val id: String,
    val mode: String,
    var awaitingPermission: Boolean = false,
    var timeoutRunnable: Runnable? = null,
    val signals: MutableList<CancellationSignal> = mutableListOf(),
    var remainingProviders: Int = 0,
  )

  private val mainHandler = Handler(Looper.getMainLooper())
  private var activeRequest: ActiveRequest? = null

  private val permissionLauncher: ActivityResultLauncher<Array<String>> =
    activity.registerForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) {
      onPermissionResult()
    }

  fun requestLocation(requestId: String, mode: String): Boolean {
    if (!REQUEST_ID_REGEX.matches(requestId)) {
      return false
    }
    if (mode != MODE_REGION && mode != MODE_EXACT) {
      return false
    }
    if (activity.isFinishing || activity.isDestroyed) {
      return false
    }

    mainHandler.post {
      startRequestOnMainThread(requestId, mode)
    }
    return true
  }

  fun cancelLocation(requestId: String) {
    if (!REQUEST_ID_REGEX.matches(requestId)) {
      return
    }
    mainHandler.post {
      if (activeRequest?.id == requestId) {
        cancelActiveInternal()
      }
    }
  }

  fun openSettings(target: String): Boolean {
    val intent = when (target) {
      SETTINGS_LOCATION -> Intent(Settings.ACTION_LOCATION_SOURCE_SETTINGS)
      SETTINGS_APP_PERMISSIONS -> Intent(
        Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
        Uri.fromParts("package", activity.packageName, null),
      )
      else -> return false
    }
    if (activity.isFinishing || activity.isDestroyed) {
      return false
    }
    activity.runOnUiThread {
      if (activity.isFinishing || activity.isDestroyed) {
        return@runOnUiThread
      }
      try {
        activity.startActivity(intent)
      } catch (err: Throwable) {
        Log.w(TAG, "openSettings($target) failed: ${err.message}", err)
      }
    }
    return true
  }

  fun destroy() {
    if (Looper.myLooper() == Looper.getMainLooper()) {
      cancelActiveInternal()
    } else {
      mainHandler.post { cancelActiveInternal() }
    }
  }

  private fun startRequestOnMainThread(requestId: String, mode: String) {
    if (activity.isFinishing || activity.isDestroyed) {
      return
    }

    cancelActiveInternal(notifyErrorCode = "cancelled")

    val lm = activity.getSystemService(Context.LOCATION_SERVICE) as? LocationManager
    if (lm == null) {
      deliverError(requestId, "unavailable")
      return
    }
    if (!isLocationEnabledSafe(lm)) {
      deliverError(requestId, "locationDisabled")
      return
    }

    val hasFine = hasPermission(Manifest.permission.ACCESS_FINE_LOCATION)
    val hasCoarse = hasPermission(Manifest.permission.ACCESS_COARSE_LOCATION)
    val req = ActiveRequest(id = requestId, mode = mode)
    activeRequest = req

    val needsPrompt = (!hasFine && !hasCoarse) || (mode == MODE_EXACT && !hasFine)
    if (needsPrompt) {
      req.awaitingPermission = true
      try {
        // Always request coarse and fine together (required on Android 12+ when targeting API >= 31).
        // Never gate on a persisted "already asked" flag so Android 11+ "Only this time" re-prompts cleanly.
        permissionLauncher.launch(
          arrayOf(
            Manifest.permission.ACCESS_COARSE_LOCATION,
            Manifest.permission.ACCESS_FINE_LOCATION,
          )
        )
      } catch (err: Throwable) {
        Log.w(TAG, "permissionLauncher.launch failed: ${err.message}", err)
        finishWithError(req.id, "unavailable")
      }
      return
    }

    fetchLocationInternal(req, lm, hasFine, hasCoarse)
  }

  private fun onPermissionResult() {
    val req = activeRequest ?: return
    if (!req.awaitingPermission) {
      return
    }
    req.awaitingPermission = false

    if (activity.isFinishing || activity.isDestroyed) {
      cancelActiveInternal()
      return
    }

    val hasFine = hasPermission(Manifest.permission.ACCESS_FINE_LOCATION)
    val hasCoarse = hasPermission(Manifest.permission.ACCESS_COARSE_LOCATION)

    if (req.mode == MODE_EXACT && !hasFine) {
      if (hasCoarse) {
        finishWithError(req.id, "exactNeedsFinePermission")
      } else {
        finishWithError(req.id, classifyDeniedPermissionError())
      }
      return
    }
    if (!hasFine && !hasCoarse) {
      finishWithError(req.id, classifyDeniedPermissionError())
      return
    }

    val lm = activity.getSystemService(Context.LOCATION_SERVICE) as? LocationManager
    if (lm == null) {
      finishWithError(req.id, "unavailable")
      return
    }
    fetchLocationInternal(req, lm, hasFine, hasCoarse)
  }

  private fun classifyDeniedPermissionError(): String {
    val showRationale =
      ActivityCompat.shouldShowRequestPermissionRationale(
        activity,
        Manifest.permission.ACCESS_FINE_LOCATION,
      ) || ActivityCompat.shouldShowRequestPermissionRationale(
        activity,
        Manifest.permission.ACCESS_COARSE_LOCATION,
      )
    return if (showRationale) "permissionDenied" else "permissionBlocked"
  }

  private fun fetchLocationInternal(
    req: ActiveRequest,
    lm: LocationManager,
    hasFine: Boolean,
    hasCoarse: Boolean,
  ) {
    if (activeRequest?.id != req.id) {
      return
    }
    if (!isLocationEnabledSafe(lm)) {
      finishWithError(req.id, "locationDisabled")
      return
    }

    val cached = findBestCachedLocation(lm, req.mode, hasFine, hasCoarse)
    if (cached != null) {
      finishWithLocation(req.id, cached)
      return
    }

    val enabledProviders = resolveEnabledActiveProviders(lm, hasFine, hasCoarse)
    if (enabledProviders.isEmpty()) {
      finishWithError(req.id, if (hasFine) "unavailable" else "coarseOnlyUnavailable")
      return
    }

    val timeoutMs = if (hasFine) FINE_TIMEOUT_MS else COARSE_TIMEOUT_MS
    val timeoutRunnable = Runnable {
      if (activeRequest?.id == req.id) {
        finishWithError(req.id, if (hasFine) "timeout" else "coarseOnlyUnavailable")
      }
    }
    req.timeoutRunnable = timeoutRunnable
    req.remainingProviders = enabledProviders.size
    mainHandler.postDelayed(timeoutRunnable, timeoutMs)

    val executor = ContextCompat.getMainExecutor(activity)
    for (provider in enabledProviders) {
      if (activeRequest?.id != req.id) {
        return
      }
      val signal = CancellationSignal()
      req.signals.add(signal)
      try {
        LocationManagerCompat.getCurrentLocation(
          lm,
          provider,
          signal,
          executor,
        ) { location ->
          handleProviderResult(req, location, hasFine)
        }
      } catch (err: SecurityException) {
        Log.w(TAG, "getCurrentLocation($provider) SecurityException: ${err.message}")
        handleProviderResult(req, null, hasFine)
      } catch (err: IllegalArgumentException) {
        Log.w(TAG, "getCurrentLocation($provider) IllegalArgumentException: ${err.message}")
        handleProviderResult(req, null, hasFine)
      } catch (err: Throwable) {
        Log.w(TAG, "getCurrentLocation($provider) failed: ${err.message}")
        handleProviderResult(req, null, hasFine)
      }
    }
  }

  private fun handleProviderResult(req: ActiveRequest, location: Location?, hasFine: Boolean) {
    if (activeRequest?.id != req.id) {
      return
    }
    req.remainingProviders = (req.remainingProviders - 1).coerceAtLeast(0)

    if (location != null && isValidCoords(location)) {
      val acceptable = if (req.mode == MODE_EXACT) {
        location.hasAccuracy() && location.accuracy.isFinite() && location.accuracy <= EXACT_ACTIVE_MAX_ACCURACY_M
      } else {
        true
      }
      if (acceptable) {
        finishWithLocation(req.id, location)
        return
      }
    }

    if (req.remainingProviders == 0) {
      finishWithError(req.id, if (hasFine) "unavailable" else "coarseOnlyUnavailable")
    }
  }

  private fun findBestCachedLocation(
    lm: LocationManager,
    mode: String,
    hasFine: Boolean,
    hasCoarse: Boolean,
  ): Location? {
    val allProviders = getAllProvidersSafe(lm)
    val candidates = mutableListOf<String>()
    if (hasFine) {
      candidates.add(LocationManager.GPS_PROVIDER)
      candidates.add(LocationManager.NETWORK_PROVIDER)
      if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
        candidates.add(LocationManager.FUSED_PROVIDER)
      }
    } else if (hasCoarse) {
      candidates.add(LocationManager.NETWORK_PROVIDER)
      if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
        candidates.add(LocationManager.FUSED_PROVIDER)
      }
      candidates.add(LocationManager.PASSIVE_PROVIDER)
    }

    val maxAgeMs = if (mode == MODE_EXACT) EXACT_CACHE_MAX_AGE_MS else REGION_CACHE_MAX_AGE_MS
    var best: Location? = null
    var bestAgeMs = Long.MAX_VALUE

    for (provider in candidates) {
      if (!allProviders.contains(provider)) continue
      val loc = try {
        lm.getLastKnownLocation(provider)
      } catch (_: SecurityException) {
        null
      } catch (_: IllegalArgumentException) {
        null
      } ?: continue

      if (!isValidCoords(loc)) continue
      val ageMs = computeLocationAgeMs(loc)
      if (ageMs < -5_000L || ageMs > maxAgeMs) continue
      val effectiveAgeMs = ageMs.coerceAtLeast(0L)
      if (mode == MODE_EXACT) {
        if (!loc.hasAccuracy() || !loc.accuracy.isFinite() || loc.accuracy > EXACT_CACHE_MAX_ACCURACY_M) {
          continue
        }
      }

      if (best == null || effectiveAgeMs < bestAgeMs) {
        best = loc
        bestAgeMs = effectiveAgeMs
      }
    }
    return best
  }

  private fun resolveEnabledActiveProviders(
    lm: LocationManager,
    hasFine: Boolean,
    hasCoarse: Boolean,
  ): List<String> {
    val allProviders = getAllProvidersSafe(lm)
    val result = mutableListOf<String>()

    if (hasFine) {
      if (allProviders.contains(LocationManager.GPS_PROVIDER) && isProviderEnabledSafe(lm, LocationManager.GPS_PROVIDER)) {
        result.add(LocationManager.GPS_PROVIDER)
      }
      if (allProviders.contains(LocationManager.NETWORK_PROVIDER) && isProviderEnabledSafe(lm, LocationManager.NETWORK_PROVIDER)) {
        result.add(LocationManager.NETWORK_PROVIDER)
      }
      if (
        result.isEmpty() &&
        Build.VERSION.SDK_INT >= Build.VERSION_CODES.S &&
        allProviders.contains(LocationManager.FUSED_PROVIDER) &&
        isProviderEnabledSafe(lm, LocationManager.FUSED_PROVIDER)
      ) {
        result.add(LocationManager.FUSED_PROVIDER)
      }
    } else if (hasCoarse) {
      if (allProviders.contains(LocationManager.NETWORK_PROVIDER) && isProviderEnabledSafe(lm, LocationManager.NETWORK_PROVIDER)) {
        result.add(LocationManager.NETWORK_PROVIDER)
      }
      if (
        Build.VERSION.SDK_INT >= Build.VERSION_CODES.S &&
        allProviders.contains(LocationManager.FUSED_PROVIDER) &&
        isProviderEnabledSafe(lm, LocationManager.FUSED_PROVIDER)
      ) {
        result.add(LocationManager.FUSED_PROVIDER)
      }
    }

    return result
  }

  private fun getAllProvidersSafe(lm: LocationManager): Set<String> {
    return try {
      lm.allProviders.toSet()
    } catch (_: Throwable) {
      emptySet()
    }
  }

  private fun isProviderEnabledSafe(lm: LocationManager, provider: String): Boolean {
    return try {
      lm.isProviderEnabled(provider)
    } catch (_: Throwable) {
      false
    }
  }

  private fun isLocationEnabledSafe(lm: LocationManager): Boolean {
    return try {
      LocationManagerCompat.isLocationEnabled(lm)
    } catch (_: Throwable) {
      false
    }
  }

  private fun hasPermission(permission: String): Boolean {
    return ContextCompat.checkSelfPermission(activity, permission) == PackageManager.PERMISSION_GRANTED
  }

  private fun computeLocationAgeMs(location: Location): Long {
    val elapsedNanos = location.elapsedRealtimeNanos
    if (elapsedNanos > 0L) {
      val diffNanos = SystemClock.elapsedRealtimeNanos() - elapsedNanos
      return diffNanos / 1_000_000L
    }
    return System.currentTimeMillis() - location.time
  }

  private fun isValidCoords(location: Location): Boolean {
    val lat = location.latitude
    val lon = location.longitude
    return lat.isFinite() && lon.isFinite() && lat in -90.0..90.0 && lon in -180.0..180.0
  }

  private fun cancelActiveInternal(notifyErrorCode: String? = null) {
    val req = activeRequest ?: return
    activeRequest = null
    req.timeoutRunnable?.let { mainHandler.removeCallbacks(it) }
    req.timeoutRunnable = null
    val signalsCopy = req.signals.toList()
    req.signals.clear()
    for (signal in signalsCopy) {
      try {
        signal.cancel()
      } catch (_: Throwable) {
        // Ignore cancellation races
      }
    }
    if (notifyErrorCode != null) {
      deliverError(req.id, notifyErrorCode)
    }
  }

  private fun finishWithLocation(requestId: String, location: Location) {
    if (activeRequest?.id != requestId) return
    cancelActiveInternal()
    val payload = JSONObject().apply {
      put("requestId", requestId)
      put("ok", true)
      put("lat", location.latitude)
      put("lon", location.longitude)
      if (location.hasAccuracy() && location.accuracy.isFinite()) {
        put("accuracy", location.accuracy.toDouble())
      }
    }
    deliverPayload(payload)
  }

  private fun finishWithError(requestId: String, errorCode: String) {
    if (activeRequest?.id != requestId) return
    cancelActiveInternal()
    deliverError(requestId, errorCode)
  }

  private fun deliverError(requestId: String, errorCode: String) {
    val payload = JSONObject().apply {
      put("requestId", requestId)
      put("ok", false)
      put("errorCode", errorCode)
    }
    deliverPayload(payload)
  }

  private fun deliverPayload(payload: JSONObject) {
    val webView = webViewProvider() ?: return
    val json = payload.toString()
    activity.runOnUiThread {
      if (!activity.isFinishing && !activity.isDestroyed) {
        webView.evaluateJavascript(
          "window.__humocoOnAndroidLocationResult && window.__humocoOnAndroidLocationResult($json);",
          null,
        )
      }
    }
  }
}
