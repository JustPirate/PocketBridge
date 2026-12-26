package com.pocketbridge.worker.security

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Log
import com.google.gson.Gson
import com.google.gson.annotations.SerializedName
import com.pocketbridge.worker.protocol.AuthChallengePayload
import com.pocketbridge.worker.protocol.AuthProofPayload
import com.pocketbridge.worker.protocol.AuthResultPayload
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.File
import java.security.KeyStore
import java.security.MessageDigest
import java.security.SecureRandom
import java.util.Locale
import java.util.UUID
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.Mac
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec

data class PairedPeerRecord(
    @SerializedName("client_id") val clientId: String,
    @SerializedName("paired_token_hex") val pairedTokenHex: String,
    @SerializedName("paired_at_ms") val pairedAtMs: Long
)

data class PersistedAuthState(
    @SerializedName("worker_id") val workerId: String = "",
    @SerializedName("peers") val peers: MutableMap<String, PairedPeerRecord> = mutableMapOf()
)

interface PeerKeyStore {
    fun loadState(): PersistedAuthState?
    fun saveState(state: PersistedAuthState)
}

class InMemoryPeerStore(initial: PersistedAuthState? = null) : PeerKeyStore {
    private var state: PersistedAuthState? = initial?.let {
        PersistedAuthState(it.workerId, it.peers.toMutableMap())
    }

    @Synchronized
    override fun loadState(): PersistedAuthState? = state?.let {
        PersistedAuthState(it.workerId, it.peers.toMutableMap())
    }

    @Synchronized
    override fun saveState(state: PersistedAuthState) {
        this.state = PersistedAuthState(state.workerId, state.peers.toMutableMap())
    }
}

class AndroidKeyStorePeerStore(
    private val context: Context,
    private val fileName: String = "paired_peers.enc",
    private val keyAlias: String = "pocketbridge_paired_peers_v1"
) : PeerKeyStore {
    private val gson = Gson()

    companion object {
        private const val TAG = "AndroidKeyStorePeerStore"
        private const val ANDROID_KEYSTORE = "AndroidKeyStore"
        private const val TRANSFORMATION = "AES/GCM/NoPadding"
        private const val GCM_TAG_BITS = 128
        private const val FORMAT_VERSION: Byte = 1
    }

    private fun getOrCreateSecretKey(): SecretKey {
        val ks = KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }
        val existing = ks.getKey(keyAlias, null) as? SecretKey
        if (existing != null) return existing

        val keyGen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, ANDROID_KEYSTORE)
        val spec = KeyGenParameterSpec.Builder(
            keyAlias,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT
        )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .build()
        keyGen.init(spec)
        return keyGen.generateKey()
    }

    @Synchronized
    override fun loadState(): PersistedAuthState? {
        val file = File(context.filesDir, fileName)
        if (!file.exists()) return null

        return try {
            val raw = file.readBytes()
            DataInputStream(ByteArrayInputStream(raw)).use { dis ->
                val version = dis.readByte()
                if (version != FORMAT_VERSION) return null
                val ivLen = dis.readInt()
                if (ivLen <= 0 || ivLen > 64) return null
                val iv = ByteArray(ivLen)
                dis.readFully(iv)
                val cipherLen = dis.readInt()
                if (cipherLen <= 0 || cipherLen > 4 * 1024 * 1024) return null
                val ciphertext = ByteArray(cipherLen)
                dis.readFully(ciphertext)

                val cipher = Cipher.getInstance(TRANSFORMATION)
                cipher.init(Cipher.DECRYPT_MODE, getOrCreateSecretKey(), GCMParameterSpec(GCM_TAG_BITS, iv))
                val plaintext = cipher.doFinal(ciphertext)
                val json = String(plaintext, Charsets.UTF_8)
                gson.fromJson(json, PersistedAuthState::class.java)
            }
        } catch (e: Exception) {
            Log.e(TAG, "Failed to load encrypted paired peers: ${e.message}")
            null
        }
    }

    @Synchronized
    override fun saveState(state: PersistedAuthState) {
        val jsonBytes = gson.toJson(state).toByteArray(Charsets.UTF_8)
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, getOrCreateSecretKey())
        val iv = cipher.iv
        val ciphertext = cipher.doFinal(jsonBytes)

        val bout = ByteArrayOutputStream()
        DataOutputStream(bout).use { dos ->
            dos.writeByte(FORMAT_VERSION.toInt())
            dos.writeInt(iv.size)
            dos.write(iv)
            dos.writeInt(ciphertext.size)
            dos.write(ciphertext)
        }

        val targetFile = File(context.filesDir, fileName)
        val tmpFile = File(context.filesDir, "$fileName.tmp")
        tmpFile.writeBytes(bout.toByteArray())
        if (!tmpFile.renameTo(targetFile)) {
            targetFile.writeBytes(bout.toByteArray())
            tmpFile.delete()
        }
    }
}

class WorkerAuthManager(
    private val store: PeerKeyStore,
    private val clock: () -> Long = { System.currentTimeMillis() },
    private val random: SecureRandom = SecureRandom()
) {
    companion object {
        const val PAIRING_CODE_TTL_MS = 5 * 60 * 1000L
        const val ROTATION_GRACE_MS = 15 * 1000L
        const val MAX_FAILED_ATTEMPTS = 5
        const val LOCKOUT_DURATION_MS = 60 * 1000L

        fun sha256(bytes: ByteArray): ByteArray {
            return MessageDigest.getInstance("SHA-256").digest(bytes)
        }

        fun hmacSha256(key: ByteArray, msg: ByteArray): ByteArray {
            val mac = Mac.getInstance("HmacSHA256")
            mac.init(SecretKeySpec(key, "HmacSHA256"))
            return mac.doFinal(msg)
        }

        fun derivePairingKey(pairingCode: String): ByteArray {
            return sha256("PB-PAIR-V2:$pairingCode".toByteArray(Charsets.UTF_8))
        }

        fun bytesToHex(bytes: ByteArray): String {
            return bytes.joinToString("") { "%02x".format(Locale.US, it) }
        }

        fun hexToBytes(hex: String): ByteArray? {
            if (hex.length % 2 != 0) return null
            val out = ByteArray(hex.length / 2)
            for (i in out.indices) {
                val hi = Character.digit(hex[i * 2], 16)
                val lo = Character.digit(hex[i * 2 + 1], 16)
                if (hi == -1 || lo == -1) return null
                out[i] = ((hi shl 4) or lo).toByte()
            }
            return out
        }
    }

    private val persisted: PersistedAuthState
    val workerId: String

    private var activeCode: String = ""
    private var activeCodeExpiresAtMs: Long = 0L
    private var previousCode: String? = null
    private var previousCodeExpiresAtMs: Long = 0L

    private var failedAttempts: Int = 0
    private var lockoutUntilMs: Long = 0L

    private val _pairingCodeFlow = MutableStateFlow("")
    val pairingCodeFlow: StateFlow<String> = _pairingCodeFlow

    private val _pairedClientCountFlow = MutableStateFlow(0)
    val pairedClientCountFlow: StateFlow<Int> = _pairedClientCountFlow

    init {
        val loaded = store.loadState()
        persisted = if (loaded != null && loaded.workerId.isNotBlank()) {
            loaded
        } else {
            val fresh = PersistedAuthState(workerId = UUID.randomUUID().toString())
            store.saveState(fresh)
            fresh
        }
        workerId = persisted.workerId
        _pairedClientCountFlow.value = persisted.peers.size
        regeneratePairingCode()
    }

    @Synchronized
    fun getActivePairingCode(): String {
        val now = clock()
        if (activeCode.isBlank() || now >= activeCodeExpiresAtMs) {
            generateFreshCodeLocked(now, preserveGrace = false)
        }
        return activeCode
    }

    @Synchronized
    fun regeneratePairingCode(): String {
        val now = clock()
        generateFreshCodeLocked(now, preserveGrace = true)
        return activeCode
    }

    private fun generateFreshCodeLocked(now: Long, preserveGrace: Boolean) {
        if (preserveGrace && activeCode.isNotBlank() && now < activeCodeExpiresAtMs) {
            previousCode = activeCode
            previousCodeExpiresAtMs = minOf(activeCodeExpiresAtMs, now + ROTATION_GRACE_MS)
        } else if (!preserveGrace) {
            previousCode = null
            previousCodeExpiresAtMs = 0L
        }
        val num = random.nextInt(1_000_000)
        activeCode = String.format(Locale.US, "%06d", num)
        activeCodeExpiresAtMs = now + PAIRING_CODE_TTL_MS
        _pairingCodeFlow.value = activeCode
    }

    @Synchronized
    fun remainingLockoutSecs(now: Long = clock()): Long {
        if (now >= lockoutUntilMs) return 0L
        return ((lockoutUntilMs - now) + 999L) / 1000L
    }

    @Synchronized
    fun createChallenge(): AuthChallengePayload {
        val now = clock()
        if (activeCode.isBlank() || now >= activeCodeExpiresAtMs) {
            generateFreshCodeLocked(now, preserveGrace = false)
        }
        val nonceBytes = ByteArray(32)
        random.nextBytes(nonceBytes)
        return AuthChallengePayload(
            nonce = bytesToHex(nonceBytes),
            workerId = workerId,
            authMethods = listOf("paired_token", "pairing_code"),
            pairingRequired = true,
            lockedOutSecs = remainingLockoutSecs(now)
        )
    }

    @Synchronized
    fun verifyProof(challengeNonce: String, proof: AuthProofPayload): AuthResultPayload {
        val now = clock()
        val lockoutSecs = remainingLockoutSecs(now)
        if (lockoutSecs > 0L) {
            return AuthResultPayload(
                authenticated = false,
                workerId = workerId,
                error = "Too many failed authentication attempts; locked out for ${lockoutSecs}s",
                lockedOutSecs = lockoutSecs
            )
        }

        val clientId = proof.clientId
        val clientNonce = proof.clientNonce
        val authMode = proof.authMode
        val proofHex = proof.proofHex

        if (clientId.isNullOrBlank() || clientNonce.isNullOrBlank() || proofHex.isNullOrBlank()) {
            return recordFailure("Missing client_id, client_nonce, or proof_hex", now)
        }

        val proofBytes = hexToBytes(proofHex)
            ?: return recordFailure("Invalid hex encoding in proof_hex", now)

        val msgBytes = (challengeNonce + clientId + workerId).toByteArray(Charsets.UTF_8)

        when (authMode) {
            "pairing_code" -> {
                val candidates = mutableListOf<Pair<String, Boolean>>()
                if (activeCode.isNotBlank() && now < activeCodeExpiresAtMs) {
                    candidates.add(activeCode to true)
                }
                val prev = previousCode
                if (!prev.isNullOrBlank() && now < previousCodeExpiresAtMs) {
                    candidates.add(prev to false)
                }

                for ((candidateCode, isNewCode) in candidates) {
                    val kPair = derivePairingKey(candidateCode)
                    val expected = hmacSha256(kPair, msgBytes)
                    if (MessageDigest.isEqual(expected, proofBytes)) {
                        val deriveMsg = ("DERIVE:" + challengeNonce + clientNonce + clientId + workerId)
                            .toByteArray(Charsets.UTF_8)
                        val pairedToken = hmacSha256(kPair, deriveMsg)
                        val pairedTokenHex = bytesToHex(pairedToken)

                        persisted.peers[clientId] = PairedPeerRecord(
                            clientId = clientId,
                            pairedTokenHex = pairedTokenHex,
                            pairedAtMs = now
                        )
                        store.saveState(persisted)
                        _pairedClientCountFlow.value = persisted.peers.size

                        failedAttempts = 0
                        lockoutUntilMs = 0L
                        if (isNewCode) {
                            previousCode = null
                            previousCodeExpiresAtMs = 0L
                        }

                        val serverProof = bytesToHex(
                            hmacSha256(
                                pairedToken,
                                (clientNonce + challengeNonce + workerId).toByteArray(Charsets.UTF_8)
                            )
                        )
                        return AuthResultPayload(
                            authenticated = true,
                            workerId = workerId,
                            serverProof = serverProof
                        )
                    }
                }
                return recordFailure("Invalid or expired pairing code", now)
            }

            "paired_token" -> {
                val peer = persisted.peers[clientId]
                    ?: return recordFailure("Unknown client_id; pairing required", now)
                val pairedToken = hexToBytes(peer.pairedTokenHex)
                    ?: return recordFailure("Corrupt stored peer token", now)
                val expected = hmacSha256(pairedToken, msgBytes)
                if (MessageDigest.isEqual(expected, proofBytes)) {
                    failedAttempts = 0
                    lockoutUntilMs = 0L
                    val serverProof = bytesToHex(
                        hmacSha256(
                            pairedToken,
                            (clientNonce + challengeNonce + workerId).toByteArray(Charsets.UTF_8)
                        )
                    )
                    return AuthResultPayload(
                        authenticated = true,
                        workerId = workerId,
                        serverProof = serverProof
                    )
                }
                return recordFailure("Invalid paired token proof", now)
            }

            else -> return recordFailure("Unsupported auth_mode: ${authMode ?: "null"}", now)
        }
    }

    private fun recordFailure(reason: String, now: Long): AuthResultPayload {
        failedAttempts += 1
        var lockedSecs = 0L
        if (failedAttempts >= MAX_FAILED_ATTEMPTS) {
            lockoutUntilMs = now + LOCKOUT_DURATION_MS
            failedAttempts = 0
            lockedSecs = LOCKOUT_DURATION_MS / 1000L
        }
        return AuthResultPayload(
            authenticated = false,
            workerId = workerId,
            error = reason,
            lockedOutSecs = lockedSecs
        )
    }

    @Synchronized
    fun isClientPaired(clientId: String): Boolean = persisted.peers.containsKey(clientId)

    @Synchronized
    fun pairedClientCount(): Int = persisted.peers.size
}
