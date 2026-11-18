package com.pocketbridge.worker.protocol

import com.google.gson.Gson
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.EOFException
import java.io.InputStream
import java.io.OutputStream
import java.security.MessageDigest
import kotlin.math.min

object FrameCodec {
    const val MAX_ENVELOPE_SIZE = 4 * 1024 * 1024 // 4 MB
    const val CHUNK_SIZE = 64 * 1024 // 64 KB

    fun writeEnvelope(out: DataOutputStream, envelope: Envelope, gson: Gson) {
        val jsonBytes = gson.toJson(envelope).toByteArray(Charsets.UTF_8)
        if (jsonBytes.size > MAX_ENVELOPE_SIZE) {
            throw IllegalArgumentException("Envelope exceeds maximum size: ${jsonBytes.size} bytes (max $MAX_ENVELOPE_SIZE)")
        }
        out.writeInt(jsonBytes.size)
        out.write(jsonBytes)
        out.flush()
    }

    fun readEnvelope(input: DataInputStream, gson: Gson): Envelope {
        val length = input.readInt()
        if (length < 0 || length > MAX_ENVELOPE_SIZE) {
            throw IllegalArgumentException("Invalid envelope length: $length (max $MAX_ENVELOPE_SIZE)")
        }
        val buffer = ByteArray(length)
        input.readFully(buffer)
        val jsonStr = String(buffer, Charsets.UTF_8)
        return gson.fromJson(jsonStr, Envelope::class.java)
    }

    /**
     * Reads [totalBytes] from [input] and immediately echoes them to [output] using a 64KB buffer.
     * Computes SHA-256 incrementally on the fly without extra memory allocations.
     * Keeps memory consumption strictly O(1) regardless of payload size (1MB, 10MB, 100MB).
     *
     * @param expectedSha256 Optional pre-computed SHA-256 hex string to verify for parity.
     * @throws EOFException if the input stream terminates before [totalBytes] are read.
     * @throws SecurityException if [expectedSha256] is provided and does not match the computed hash.
     * @return Lowercase hex-encoded SHA-256 digest of the streamed bytes.
     */
    fun streamEcho(
        input: InputStream,
        output: OutputStream,
        totalBytes: Long,
        expectedSha256: String? = null
    ): String {
        val md = MessageDigest.getInstance("SHA-256")
        val buffer = ByteArray(CHUNK_SIZE)
        var remaining = totalBytes
        while (remaining > 0) {
            val toRead = min(remaining, CHUNK_SIZE.toLong()).toInt()
            var readTotal = 0
            while (readTotal < toRead) {
                val n = input.read(buffer, readTotal, toRead - readTotal)
                if (n == -1) {
                    throw EOFException("Unexpected EOF while streaming echo: read $readTotal of $toRead bytes, $remaining bytes remaining")
                }
                readTotal += n
            }
            md.update(buffer, 0, toRead)
            output.write(buffer, 0, toRead)
            remaining -= toRead
        }
        output.flush()

        val computedSha256 = md.digest().joinToString("") { "%02x".format(it) }
        if (!expectedSha256.isNullOrBlank()) {
            if (!computedSha256.equals(expectedSha256, ignoreCase = true)) {
                throw SecurityException("SHA-256 parity verification failed! Expected: $expectedSha256, computed: $computedSha256")
            }
        }
        return computedSha256
    }

    /**
     * Drains and hashes [totalBytes] from [input] without writing to output.
     * Used for one-way verification transfers in O(1) memory.
     */
    fun streamDigest(input: InputStream, totalBytes: Long): String {
        val md = MessageDigest.getInstance("SHA-256")
        val buffer = ByteArray(CHUNK_SIZE)
        var remaining = totalBytes
        while (remaining > 0) {
            val toRead = min(remaining, CHUNK_SIZE.toLong()).toInt()
            var readTotal = 0
            while (readTotal < toRead) {
                val n = input.read(buffer, readTotal, toRead - readTotal)
                if (n == -1) {
                    throw EOFException("Unexpected EOF while streaming digest: read $readTotal of $toRead bytes, $remaining bytes remaining")
                }
                readTotal += n
            }
            md.update(buffer, 0, toRead)
            remaining -= toRead
        }
        return md.digest().joinToString("") { "%02x".format(it) }
    }
}
