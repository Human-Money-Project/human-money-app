package human.money.app

import android.app.Activity
import android.content.Context
import android.os.Build
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import android.security.keystore.StrongBoxUnavailableException
import android.util.Base64
import androidx.biometric.BiometricManager
import androidx.biometric.BiometricPrompt
import androidx.core.content.ContextCompat
import androidx.fragment.app.FragmentActivity
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.security.InvalidAlgorithmParameterException
import java.security.InvalidKeyException
import java.security.KeyStore
import java.security.UnrecoverableKeyException
import java.util.Arrays
import javax.crypto.AEADBadTagException
import javax.crypto.BadPaddingException
import javax.crypto.Cipher
import javax.crypto.IllegalBlockSizeException
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

@InvokeArg
class BiometricEnrollArgs {
    lateinit var alias: String
    lateinit var secretB64: String
    lateinit var title: String
    lateinit var subtitle: String
    lateinit var negativeText: String
}

@InvokeArg
class BiometricUnwrapArgs {
    lateinit var alias: String
    lateinit var ivB64: String
    lateinit var ciphertextB64: String
    lateinit var title: String
    lateinit var subtitle: String
    lateinit var negativeText: String
    var priorAttempts: Int = 0
    var maxAttempts: Int = 5
}

@InvokeArg
class BiometricWipeArgs {
    lateinit var alias: String
}

@InvokeArg
class DeviceIdSealArgs {
    lateinit var plaintext: String
}

@InvokeArg
class DeviceIdUnsealArgs {
    lateinit var ivB64: String
    lateinit var ciphertextB64: String
}

@TauriPlugin
class BiometricPlugin(private val activity: Activity) : Plugin(activity) {
    companion object {
        private const val KEYSTORE_PROVIDER = "AndroidKeyStore"
        private const val CIPHER_TRANSFORMATION = "AES/GCM/NoPadding"
        private const val GCM_TAG_BITS = 128

        private const val ERR_UNAVAILABLE = "BIOMETRIC_UNAVAILABLE"
        private const val ERR_CANCELLED = "BIOMETRIC_CANCELLED"
        private const val ERR_INVALIDATED = "BIOMETRIC_INVALIDATED"
        private const val ERR_LOCKOUT = "BIOMETRIC_LOCKOUT"

        private const val PREFS_NAME = "humoco_bio_strikes"
        private const val PREF_PREFIX = "strikes_"

        private const val DEVICE_ID_KEY_ALIAS = "humoco_device_id_v1"
        private const val ERR_DEVICE_ID_MISSING = "DEVICE_ID_CLONE_OR_MISSING"
        private const val ERR_DEVICE_ID_TRANSIENT = "DEVICE_ID_TRANSIENT_ERROR"
    }

    private fun strikesPrefs() = activity.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)

    private fun getStrikes(alias: String): Int {
        return try {
            strikesPrefs().getInt(PREF_PREFIX + alias, 0).coerceAtLeast(0)
        } catch (_: Throwable) {
            0
        }
    }

    private fun setStrikes(alias: String, value: Int) {
        try {
            strikesPrefs().edit().putInt(PREF_PREFIX + alias, value.coerceAtLeast(0)).commit()
        } catch (_: Throwable) {
            // Best-effort persistence
        }
    }

    private fun clearStrikes(alias: String) {
        try {
            strikesPrefs().edit().remove(PREF_PREFIX + alias).commit()
        } catch (_: Throwable) {
            // Best-effort cleanup
        }
    }

    private fun isStrongBiometricAvailable(): Boolean {
        val manager = BiometricManager.from(activity)
        return manager.canAuthenticate(BiometricManager.Authenticators.BIOMETRIC_STRONG) ==
            BiometricManager.BIOMETRIC_SUCCESS
    }

    private fun deleteAliasQuietly(alias: String) {
        try {
            val ks = KeyStore.getInstance(KEYSTORE_PROVIDER).apply { load(null) }
            if (ks.containsAlias(alias)) {
                ks.deleteEntry(alias)
            }
        } catch (_: Throwable) {
            // Best-effort cleanup
        }
    }

    private fun buildKeySpec(
        alias: String,
        useStrongBox: Boolean,
        requireUserAuth: Boolean = true
    ): KeyGenParameterSpec {
        val builder = KeyGenParameterSpec.Builder(
            alias,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT
        )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)

        if (requireUserAuth) {
            builder
                .setUserAuthenticationRequired(true)
                .setInvalidatedByBiometricEnrollment(true)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                builder.setUserAuthenticationParameters(0, KeyProperties.AUTH_BIOMETRIC_STRONG)
            }
        }

        if (useStrongBox && Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            builder.setIsStrongBoxBacked(true)
        }
        return builder.build()
    }

    private fun generateHardwareKey(alias: String, requireUserAuth: Boolean = true): SecretKey {
        deleteAliasQuietly(alias)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            try {
                val generator = KeyGenerator.getInstance(
                    KeyProperties.KEY_ALGORITHM_AES,
                    KEYSTORE_PROVIDER
                )
                generator.init(buildKeySpec(alias, useStrongBox = true, requireUserAuth = requireUserAuth))
                return generator.generateKey()
            } catch (_: StrongBoxUnavailableException) {
                // Fall back cleanly to standard TEE-backed AndroidKeyStore
            } catch (_: Throwable) {
                // Some OEMs throw ProviderException when StrongBox is broken or unsupported
            }
        }
        val generator = KeyGenerator.getInstance(
            KeyProperties.KEY_ALGORITHM_AES,
            KEYSTORE_PROVIDER
        )
        generator.init(buildKeySpec(alias, useStrongBox = false, requireUserAuth = requireUserAuth))
        return generator.generateKey()
    }

    private fun loadHardwareKey(alias: String): SecretKey? {
        val ks = KeyStore.getInstance(KEYSTORE_PROVIDER).apply { load(null) }
        if (!ks.containsAlias(alias)) return null
        return ks.getKey(alias, null) as? SecretKey
    }

    private fun mapAuthError(errorCode: Int): String {
        return when (errorCode) {
            BiometricPrompt.ERROR_LOCKOUT,
            BiometricPrompt.ERROR_LOCKOUT_PERMANENT -> ERR_LOCKOUT
            BiometricPrompt.ERROR_USER_CANCELED,
            BiometricPrompt.ERROR_NEGATIVE_BUTTON,
            BiometricPrompt.ERROR_CANCELED -> ERR_CANCELLED
            BiometricPrompt.ERROR_HW_NOT_PRESENT,
            BiometricPrompt.ERROR_HW_UNAVAILABLE,
            BiometricPrompt.ERROR_NO_BIOMETRICS -> ERR_UNAVAILABLE
            else -> "BIOMETRIC_ERROR_$errorCode"
        }
    }

    private fun buildPromptInfo(title: String, subtitle: String, negativeText: String): BiometricPrompt.PromptInfo {
        return BiometricPrompt.PromptInfo.Builder()
            .setTitle(title)
            .setSubtitle(subtitle)
            .setNegativeButtonText(negativeText)
            .setAllowedAuthenticators(BiometricManager.Authenticators.BIOMETRIC_STRONG)
            .build()
    }

    @Command
    fun isAvailable(invoke: Invoke) {
        try {
            val res = JSObject()
            res.put("available", isStrongBiometricAvailable())
            invoke.resolve(res)
        } catch (_: Throwable) {
            val res = JSObject()
            res.put("available", false)
            invoke.resolve(res)
        }
    }

    @Command
    fun enrollSecret(invoke: Invoke) {
        val fragmentActivity = activity as? FragmentActivity
        if (fragmentActivity == null || !isStrongBiometricAvailable()) {
            invoke.reject(ERR_UNAVAILABLE)
            return
        }

        val args = try {
            invoke.parseArgs(BiometricEnrollArgs::class.java)
        } catch (ex: Throwable) {
            invoke.reject("INVALID_ARGS:${ex.message}")
            return
        }

        val cipher = try {
            clearStrikes(args.alias)
            val key = generateHardwareKey(args.alias)
            Cipher.getInstance(CIPHER_TRANSFORMATION).apply {
                init(Cipher.ENCRYPT_MODE, key)
            }
        } catch (ex: Throwable) {
            deleteAliasQuietly(args.alias)
            clearStrikes(args.alias)
            invoke.reject("KEYGEN_FAILED:${ex.message}")
            return
        }

        val promptInfo = buildPromptInfo(args.title, args.subtitle, args.negativeText)
        activity.runOnUiThread {
            val executor = ContextCompat.getMainExecutor(activity)
            val prompt = BiometricPrompt(
                fragmentActivity,
                executor,
                object : BiometricPrompt.AuthenticationCallback() {
                    override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
                        val cryptoCipher = result.cryptoObject?.cipher
                        if (cryptoCipher == null) {
                            deleteAliasQuietly(args.alias)
                            clearStrikes(args.alias)
                            invoke.reject("MISSING_CIPHER")
                            return
                        }
                        var plainBytes: ByteArray? = null
                        try {
                            plainBytes = Base64.decode(args.secretB64, Base64.NO_WRAP)
                            val ciphertext = cryptoCipher.doFinal(plainBytes)
                            val iv = cryptoCipher.iv
                            val out = JSObject()
                            out.put("ivB64", Base64.encodeToString(iv, Base64.NO_WRAP))
                            out.put("ciphertextB64", Base64.encodeToString(ciphertext, Base64.NO_WRAP))
                            invoke.resolve(out)
                        } catch (ex: Throwable) {
                            deleteAliasQuietly(args.alias)
                            clearStrikes(args.alias)
                            invoke.reject("ENCRYPT_FAILED:${ex.message}")
                        } finally {
                            plainBytes?.let { Arrays.fill(it, 0.toByte()) }
                        }
                    }

                    override fun onAuthenticationError(errorCode: Int, errString: CharSequence) {
                        deleteAliasQuietly(args.alias)
                        clearStrikes(args.alias)
                        invoke.reject(mapAuthError(errorCode))
                    }
                }
            )
            try {
                prompt.authenticate(promptInfo, BiometricPrompt.CryptoObject(cipher))
            } catch (ex: Throwable) {
                deleteAliasQuietly(args.alias)
                clearStrikes(args.alias)
                invoke.reject("PROMPT_FAILED:${ex.message}")
            }
        }
    }

    @Command
    fun unwrapSecret(invoke: Invoke) {
        val fragmentActivity = activity as? FragmentActivity
        if (fragmentActivity == null || !isStrongBiometricAvailable()) {
            invoke.reject(ERR_UNAVAILABLE)
            return
        }

        val args = try {
            invoke.parseArgs(BiometricUnwrapArgs::class.java)
        } catch (ex: Throwable) {
            invoke.reject("INVALID_ARGS:${ex.message}")
            return
        }

        val maxAttempts = if (args.maxAttempts > 0) args.maxAttempts else 5
        val baseTotal = maxOf(args.priorAttempts.coerceAtLeast(0), getStrikes(args.alias))
        if (baseTotal >= maxAttempts) {
            deleteAliasQuietly(args.alias)
            clearStrikes(args.alias)
            invoke.reject(ERR_LOCKOUT)
            return
        }

        val cipher = try {
            val key = loadHardwareKey(args.alias)
            if (key == null) {
                clearStrikes(args.alias)
                invoke.reject(ERR_INVALIDATED)
                return
            }
            val ivBytes = Base64.decode(args.ivB64, Base64.NO_WRAP)
            Cipher.getInstance(CIPHER_TRANSFORMATION).apply {
                init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(GCM_TAG_BITS, ivBytes))
            }
        } catch (_: KeyPermanentlyInvalidatedException) {
            deleteAliasQuietly(args.alias)
            clearStrikes(args.alias)
            invoke.reject(ERR_INVALIDATED)
            return
        } catch (ex: Throwable) {
            invoke.reject("CIPHER_INIT_FAILED:${ex.message}")
            return
        }

        val ciphertextBytes = try {
            Base64.decode(args.ciphertextB64, Base64.NO_WRAP)
        } catch (ex: Throwable) {
            invoke.reject("INVALID_CIPHERTEXT:${ex.message}")
            return
        }

        val promptInfo = buildPromptInfo(args.title, args.subtitle, args.negativeText)
        activity.runOnUiThread {
            val executor = ContextCompat.getMainExecutor(activity)
            var settled = false
            var countedInThisPrompt = false
            var currentTotal = baseTotal
            lateinit var promptRef: BiometricPrompt
            promptRef = BiometricPrompt(
                fragmentActivity,
                executor,
                object : BiometricPrompt.AuthenticationCallback() {
                    override fun onAuthenticationFailed() {
                        if (settled || countedInThisPrompt) return
                        countedInThisPrompt = true
                        currentTotal = baseTotal + 1
                        setStrikes(args.alias, currentTotal)
                        if (currentTotal >= maxAttempts) {
                            settled = true
                            deleteAliasQuietly(args.alias)
                            clearStrikes(args.alias)
                            try {
                                promptRef.cancelAuthentication()
                            } catch (_: Throwable) {
                                // Best-effort cancel
                            }
                            invoke.reject(ERR_LOCKOUT)
                        }
                    }

                    override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
                        if (settled) return
                        settled = true
                        clearStrikes(args.alias)
                        val cryptoCipher = result.cryptoObject?.cipher
                        if (cryptoCipher == null) {
                            invoke.reject("MISSING_CIPHER")
                            return
                        }
                        var plainBytes: ByteArray? = null
                        try {
                            plainBytes = cryptoCipher.doFinal(ciphertextBytes)
                            val out = JSObject()
                            out.put("secretB64", Base64.encodeToString(plainBytes, Base64.NO_WRAP))
                            invoke.resolve(out)
                        } catch (_: KeyPermanentlyInvalidatedException) {
                            deleteAliasQuietly(args.alias)
                            clearStrikes(args.alias)
                            invoke.reject(ERR_INVALIDATED)
                        } catch (ex: Throwable) {
                            invoke.reject("DECRYPT_FAILED:${ex.message}")
                        } finally {
                            plainBytes?.let { Arrays.fill(it, 0.toByte()) }
                        }
                    }

                    override fun onAuthenticationError(errorCode: Int, errString: CharSequence) {
                        if (settled) return
                        settled = true
                        val mapped = mapAuthError(errorCode)
                        if (mapped == ERR_LOCKOUT) {
                            deleteAliasQuietly(args.alias)
                            clearStrikes(args.alias)
                            invoke.reject(ERR_LOCKOUT)
                        } else if (mapped == ERR_CANCELLED) {
                            val reported = if (countedInThisPrompt) currentTotal else 0
                            invoke.reject("$ERR_CANCELLED:$reported")
                        } else {
                            invoke.reject(mapped)
                        }
                    }
                }
            )
            try {
                promptRef.authenticate(promptInfo, BiometricPrompt.CryptoObject(cipher))
            } catch (ex: Throwable) {
                if (!settled) {
                    settled = true
                    invoke.reject("PROMPT_FAILED:${ex.message}")
                }
            }
        }
    }

    @Command
    fun resetAttempts(invoke: Invoke) {
        try {
            val args = invoke.parseArgs(BiometricWipeArgs::class.java)
            clearStrikes(args.alias)
            invoke.resolve()
        } catch (ex: Throwable) {
            invoke.reject("RESET_FAILED:${ex.message}")
        }
    }

    @Command
    fun wipeKey(invoke: Invoke) {
        try {
            val args = invoke.parseArgs(BiometricWipeArgs::class.java)
            deleteAliasQuietly(args.alias)
            clearStrikes(args.alias)
            invoke.resolve()
        } catch (ex: Throwable) {
            invoke.reject("WIPE_FAILED:${ex.message}")
        }
    }

    @Command
    fun sealDeviceId(invoke: Invoke) {
        try {
            val args = invoke.parseArgs(DeviceIdSealArgs::class.java)
            val plainBytes = args.plaintext.toByteArray(Charsets.UTF_8)
            val key = generateHardwareKey(DEVICE_ID_KEY_ALIAS, requireUserAuth = false)
            val cipher = Cipher.getInstance(CIPHER_TRANSFORMATION)
            cipher.init(Cipher.ENCRYPT_MODE, key)
            val iv = cipher.iv
            val ciphertext = cipher.doFinal(plainBytes)
            val out = JSObject()
            out.put("ivB64", Base64.encodeToString(iv, Base64.NO_WRAP))
            out.put("ciphertextB64", Base64.encodeToString(ciphertext, Base64.NO_WRAP))
            invoke.resolve(out)
        } catch (ex: Throwable) {
            invoke.reject("$ERR_DEVICE_ID_TRANSIENT:${ex.message}")
        }
    }

    @Command
    fun unsealDeviceId(invoke: Invoke) {
        try {
            val args = invoke.parseArgs(DeviceIdUnsealArgs::class.java)
            val key = loadHardwareKey(DEVICE_ID_KEY_ALIAS)
            if (key == null) {
                invoke.reject(ERR_DEVICE_ID_MISSING)
                return
            }
            val ivBytes = try {
                Base64.decode(args.ivB64, Base64.NO_WRAP)
            } catch (_: IllegalArgumentException) {
                invoke.reject(ERR_DEVICE_ID_MISSING)
                return
            }
            val ciphertextBytes = try {
                Base64.decode(args.ciphertextB64, Base64.NO_WRAP)
            } catch (_: IllegalArgumentException) {
                invoke.reject(ERR_DEVICE_ID_MISSING)
                return
            }
            if (ivBytes.size != 12 || ciphertextBytes.size < 17) {
                invoke.reject(ERR_DEVICE_ID_MISSING)
                return
            }
            val cipher = Cipher.getInstance(CIPHER_TRANSFORMATION)
            cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(GCM_TAG_BITS, ivBytes))
            val plainBytes = cipher.doFinal(ciphertextBytes)
            val out = JSObject()
            out.put("plaintext", String(plainBytes, Charsets.UTF_8))
            invoke.resolve(out)
        } catch (_: AEADBadTagException) {
            invoke.reject(ERR_DEVICE_ID_MISSING)
        } catch (_: BadPaddingException) {
            invoke.reject(ERR_DEVICE_ID_MISSING)
        } catch (_: IllegalBlockSizeException) {
            invoke.reject(ERR_DEVICE_ID_MISSING)
        } catch (_: InvalidKeyException) {
            invoke.reject(ERR_DEVICE_ID_MISSING)
        } catch (_: InvalidAlgorithmParameterException) {
            invoke.reject(ERR_DEVICE_ID_MISSING)
        } catch (_: KeyPermanentlyInvalidatedException) {
            invoke.reject(ERR_DEVICE_ID_MISSING)
        } catch (_: UnrecoverableKeyException) {
            invoke.reject(ERR_DEVICE_ID_MISSING)
        } catch (ex: Throwable) {
            invoke.reject("$ERR_DEVICE_ID_TRANSIENT:${ex.message}")
        }
    }
}
