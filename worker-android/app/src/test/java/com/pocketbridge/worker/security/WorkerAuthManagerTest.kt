package com.pocketbridge.worker.security

import com.google.common.truth.Truth.assertThat
import com.google.gson.Gson
import com.pocketbridge.worker.protocol.AuthProofPayload
import org.junit.Test
import java.util.concurrent.atomic.AtomicLong

class WorkerAuthManagerTest {

    private fun computeClientProof(
        key: ByteArray,
        nonce: String,
        clientId: String,
        workerId: String
    ): String {
        val msg = (nonce + clientId + workerId).toByteArray(Charsets.UTF_8)
        return WorkerAuthManager.bytesToHex(WorkerAuthManager.hmacSha256(key, msg))
    }

    private fun derivePairedToken(
        kPair: ByteArray,
        nonce: String,
        clientNonce: String,
        clientId: String,
        workerId: String
    ): ByteArray {
        val msg = ("DERIVE:" + nonce + clientNonce + clientId + workerId).toByteArray(Charsets.UTF_8)
        return WorkerAuthManager.hmacSha256(kPair, msg)
    }

    @Test
    fun testInitialPairingAndSubsequentPairedTokenAuth() {
        val now = AtomicLong(1_000_000L)
        val store = InMemoryPeerStore()
        val auth = WorkerAuthManager(store = store, clock = { now.get() })

        val code = auth.getActivePairingCode()
        assertThat(code).matches("^\\d{6}$")

        val challenge = auth.createChallenge()
        assertThat(challenge.nonce).hasLength(64)
        assertThat(challenge.workerId).isEqualTo(auth.workerId)

        val clientId = "host-laptop-01"
        val clientNonce = "a".repeat(64)
        val kPair = WorkerAuthManager.derivePairingKey(code)
        val proofHex = computeClientProof(kPair, challenge.nonce, clientId, auth.workerId)

        val result = auth.verifyProof(
            challenge.nonce,
            AuthProofPayload(
                clientId = clientId,
                clientNonce = clientNonce,
                authMode = "pairing_code",
                proofHex = proofHex
            )
        )

        assertThat(result.authenticated).isTrue()
        assertThat(result.workerId).isEqualTo(auth.workerId)
        assertThat(result.lockedOutSecs).isEqualTo(0L)
        assertThat(auth.isClientPaired(clientId)).isTrue()
        assertThat(auth.pairedClientCount()).isEqualTo(1)

        // Verify server_proof independently
        val pairedToken = derivePairedToken(kPair, challenge.nonce, clientNonce, clientId, auth.workerId)
        val expectedServerProof = WorkerAuthManager.bytesToHex(
            WorkerAuthManager.hmacSha256(
                pairedToken,
                (clientNonce + challenge.nonce + auth.workerId).toByteArray(Charsets.UTF_8)
            )
        )
        assertThat(result.serverProof).isEqualTo(expectedServerProof)

        // Re-create WorkerAuthManager from same PeerKeyStore to verify persisted peer lookup
        val authReloaded = WorkerAuthManager(store = store, clock = { now.get() })
        assertThat(authReloaded.workerId).isEqualTo(auth.workerId)
        assertThat(authReloaded.isClientPaired(clientId)).isTrue()

        val challenge2 = authReloaded.createChallenge()
        val clientNonce2 = "b".repeat(64)
        val tokenProofHex = computeClientProof(pairedToken, challenge2.nonce, clientId, authReloaded.workerId)
        val result2 = authReloaded.verifyProof(
            challenge2.nonce,
            AuthProofPayload(
                clientId = clientId,
                clientNonce = clientNonce2,
                authMode = "paired_token",
                proofHex = tokenProofHex
            )
        )
        assertThat(result2.authenticated).isTrue()
        val expectedServerProof2 = WorkerAuthManager.bytesToHex(
            WorkerAuthManager.hmacSha256(
                pairedToken,
                (clientNonce2 + challenge2.nonce + authReloaded.workerId).toByteArray(Charsets.UTF_8)
            )
        )
        assertThat(result2.serverProof).isEqualTo(expectedServerProof2)
    }

    @Test
    fun testLockoutAfterFiveFailedAttemptsAndUnlockAfter60Seconds() {
        val now = AtomicLong(10_000_000L)
        val auth = WorkerAuthManager(store = InMemoryPeerStore(), clock = { now.get() })
        val challenge = auth.createChallenge()
        val wrongKey = WorkerAuthManager.derivePairingKey("000000")
        val clientNonce = "c".repeat(64)

        for (attempt in 1..4) {
            val res = auth.verifyProof(
                challenge.nonce,
                AuthProofPayload(
                    clientId = "bad-host",
                    clientNonce = clientNonce,
                    authMode = "pairing_code",
                    proofHex = computeClientProof(wrongKey, challenge.nonce, "bad-host", auth.workerId)
                )
            )
            assertThat(res.authenticated).isFalse()
            assertThat(res.lockedOutSecs).isEqualTo(0L)
        }

        // 5th failure triggers 60s lockout
        val fifth = auth.verifyProof(
            challenge.nonce,
            AuthProofPayload(
                clientId = "bad-host",
                clientNonce = clientNonce,
                authMode = "pairing_code",
                proofHex = computeClientProof(wrongKey, challenge.nonce, "bad-host", auth.workerId)
            )
        )
        assertThat(fifth.authenticated).isFalse()
        assertThat(fifth.lockedOutSecs).isEqualTo(60L)

        // Even the valid code must fail while locked out
        val validKey = WorkerAuthManager.derivePairingKey(auth.getActivePairingCode())
        val duringLockout = auth.verifyProof(
            challenge.nonce,
            AuthProofPayload(
                clientId = "good-host",
                clientNonce = clientNonce,
                authMode = "pairing_code",
                proofHex = computeClientProof(validKey, challenge.nonce, "good-host", auth.workerId)
            )
        )
        assertThat(duringLockout.authenticated).isFalse()
        assertThat(duringLockout.lockedOutSecs).isGreaterThan(0L)

        // Advance clock by 60 seconds -> unlocked
        now.addAndGet(60_000L)
        val afterLockout = auth.verifyProof(
            challenge.nonce,
            AuthProofPayload(
                clientId = "good-host",
                clientNonce = clientNonce,
                authMode = "pairing_code",
                proofHex = computeClientProof(validKey, challenge.nonce, "good-host", auth.workerId)
            )
        )
        assertThat(afterLockout.authenticated).isTrue()
    }

    @Test
    fun testPairingCodeRotationGraceWindowAndTtlExpiration() {
        val now = AtomicLong(20_000_000L)
        val auth = WorkerAuthManager(store = InMemoryPeerStore(), clock = { now.get() })

        val oldCode = auth.getActivePairingCode()
        val newCode = auth.regeneratePairingCode()

        // Within 15s grace window, oldCode still works
        now.addAndGet(10_000L)
        val challenge1 = auth.createChallenge()
        val oldKey = WorkerAuthManager.derivePairingKey(oldCode)
        val resGrace = auth.verifyProof(
            challenge1.nonce,
            AuthProofPayload(
                clientId = "host-grace",
                clientNonce = "1".repeat(64),
                authMode = "pairing_code",
                proofHex = computeClientProof(oldKey, challenge1.nonce, "host-grace", auth.workerId)
            )
        )
        assertThat(resGrace.authenticated).isTrue()

        // After 15s grace window expires, oldCode is rejected while newCode works
        val rotatedAgain = auth.regeneratePairingCode()
        now.addAndGet(16_000L)
        val challenge2 = auth.createChallenge()
        val staleKey = WorkerAuthManager.derivePairingKey(newCode)
        val resExpiredGrace = auth.verifyProof(
            challenge2.nonce,
            AuthProofPayload(
                clientId = "host-stale",
                clientNonce = "2".repeat(64),
                authMode = "pairing_code",
                proofHex = computeClientProof(staleKey, challenge2.nonce, "host-stale", auth.workerId)
            )
        )
        assertThat(resExpiredGrace.authenticated).isFalse()

        val activeKey = WorkerAuthManager.derivePairingKey(rotatedAgain)
        val resValidNew = auth.verifyProof(
            challenge2.nonce,
            AuthProofPayload(
                clientId = "host-fresh",
                clientNonce = "3".repeat(64),
                authMode = "pairing_code",
                proofHex = computeClientProof(activeKey, challenge2.nonce, "host-fresh", auth.workerId)
            )
        )
        assertThat(resValidNew.authenticated).isTrue()

        // Advance past 5-minute TTL -> code rotates automatically
        now.addAndGet(WorkerAuthManager.PAIRING_CODE_TTL_MS + 1000L)
        val challenge3 = auth.createChallenge()
        val expiredTtlRes = auth.verifyProof(
            challenge3.nonce,
            AuthProofPayload(
                clientId = "host-ttl",
                clientNonce = "4".repeat(64),
                authMode = "pairing_code",
                proofHex = computeClientProof(activeKey, challenge3.nonce, "host-ttl", auth.workerId)
            )
        )
        // Only if randomly generated identical 6-digit code would it match; otherwise rejected
        if (auth.getActivePairingCode() != rotatedAgain) {
            assertThat(expiredTtlRes.authenticated).isFalse()
        }
    }

    @Test
    fun testExplicitJsonNullFieldsInAuthProofFailCleanlyAndCountTowardLockout() {
        val now = AtomicLong(30_000_000L)
        val auth = WorkerAuthManager(store = InMemoryPeerStore(), clock = { now.get() })
        val challenge = auth.createChallenge()
        val gson = Gson()

        val malformedPayloads = listOf(
            """{"client_id":null,"client_nonce":"a","auth_mode":"pairing_code","proof_hex":"00"}""",
            """{"client_id":"h1","client_nonce":null,"auth_mode":"pairing_code","proof_hex":"00"}""",
            """{"client_id":"h1","client_nonce":"a","auth_mode":null,"proof_hex":"00"}""",
            """{"client_id":"h1","client_nonce":"a","auth_mode":"pairing_code","proof_hex":null}""",
            """{"client_id":null,"client_nonce":null,"auth_mode":null,"proof_hex":null}"""
        )

        malformedPayloads.forEachIndexed { idx, json ->
            val proof = gson.fromJson(json, AuthProofPayload::class.java)
            val res = auth.verifyProof(challenge.nonce, proof)
            assertThat(res.authenticated).isFalse()
            assertThat(res.error).isNotEmpty()
            if (idx < 4) {
                assertThat(res.lockedOutSecs).isEqualTo(0L)
            } else {
                assertThat(res.lockedOutSecs).isEqualTo(60L)
            }
        }
    }
}
