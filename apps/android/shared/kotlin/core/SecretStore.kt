package io.github.veloxmediastudio.velox.core

import android.content.Context
import android.content.SharedPreferences
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import android.security.keystore.UserNotAuthenticatedException
import android.util.Base64
import uniffi.velox_ffi.FfiSecretStore
import uniffi.velox_ffi.FfiSecretStoreException
import java.security.KeyStore
import java.security.KeyStoreException
import java.security.NoSuchProviderException
import java.security.ProviderException
import java.util.concurrent.locks.ReentrantLock
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import kotlin.concurrent.withLock

/** In-memory FfiSecretStore for unit tests and debug scenarios. */
class MemorySecretStore : FfiSecretStore {
    private val lock = ReentrantLock()
    private val secrets = linkedMapOf<String, String>()

    override fun load(reference: String): String? = lock.withLock { secrets[reference] }

    override fun save(reference: String, secret: String) {
        lock.withLock { secrets[reference] = secret }
    }

    override fun delete(reference: String) {
        lock.withLock { secrets.remove(reference) }
    }

    override fun list(): List<String> = lock.withLock { secrets.keys.sorted() }
}

/**
 * Android Keystore-backed FfiSecretStore.
 *
 * Encrypts each source credential with an AES-256-GCM key held in the
 * hardware-backed AndroidKeyStore and stores only the IV+ciphertext in a
 * private SharedPreferences file. Never writes plaintext passwords to SQLite.
 */
class AndroidSecretStore(context: Context) : FfiSecretStore {
    private val prefs: SharedPreferences =
        context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
    private val lock = ReentrantLock()

    override fun load(reference: String): String? = lock.withLock {
        val encoded = prefs.getString(reference, null) ?: return null
        try {
            val raw = Base64.decode(encoded, Base64.NO_WRAP)
            if (raw.size <= GCM_IV_LEN) {
                throw FfiSecretStoreException.Failed()
            }
            val iv = raw.copyOfRange(0, GCM_IV_LEN)
            val ciphertext = raw.copyOfRange(GCM_IV_LEN, raw.size)
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(Cipher.DECRYPT_MODE, getOrCreateKey(), GCMParameterSpec(GCM_TAG_BITS, iv))
            String(cipher.doFinal(ciphertext), Charsets.UTF_8)
        } catch (e: FfiSecretStoreException) {
            throw e
        } catch (e: Throwable) {
            throw mapKeystoreError(e)
        }
    }

    override fun save(reference: String, secret: String) {
        lock.withLock {
            try {
                val cipher = Cipher.getInstance(TRANSFORMATION)
                cipher.init(Cipher.ENCRYPT_MODE, getOrCreateKey())
                val iv = cipher.iv
                val ciphertext = cipher.doFinal(secret.toByteArray(Charsets.UTF_8))
                val payload = ByteArray(iv.size + ciphertext.size)
                System.arraycopy(iv, 0, payload, 0, iv.size)
                System.arraycopy(ciphertext, 0, payload, iv.size, ciphertext.size)
                val encoded = Base64.encodeToString(payload, Base64.NO_WRAP)
                if (!prefs.edit().putString(reference, encoded).commit()) {
                    throw FfiSecretStoreException.Failed()
                }
            } catch (e: FfiSecretStoreException) {
                throw e
            } catch (e: Throwable) {
                throw mapKeystoreError(e)
            }
        }
    }

    override fun delete(reference: String) {
        lock.withLock {
            prefs.edit().remove(reference).commit()
        }
    }

    override fun list(): List<String> = lock.withLock {
        prefs.all.keys.sorted()
    }

    private fun getOrCreateKey(): SecretKey {
        val ks = KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }
        val existing = ks.getKey(KEY_ALIAS, null) as? SecretKey
        if (existing != null) return existing

        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, ANDROID_KEYSTORE)
        val spec = KeyGenParameterSpec.Builder(
            KEY_ALIAS,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
        )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .build()
        generator.init(spec)
        return generator.generateKey()
    }

    private fun mapKeystoreError(error: Throwable): FfiSecretStoreException = when (error) {
        is UserNotAuthenticatedException,
        is KeyPermanentlyInvalidatedException,
        -> FfiSecretStoreException.Locked()
        is KeyStoreException,
        is NoSuchProviderException,
        is ProviderException,
        -> FfiSecretStoreException.Unavailable()
        else -> FfiSecretStoreException.Failed()
    }

    companion object {
        private const val ANDROID_KEYSTORE = "AndroidKeyStore"
        private const val KEY_ALIAS = "velox_source_secrets_v1"
        private const val PREFS_NAME = "velox_source_secrets"
        private const val TRANSFORMATION = "AES/GCM/NoPadding"
        private const val GCM_IV_LEN = 12
        private const val GCM_TAG_BITS = 128
    }
}
