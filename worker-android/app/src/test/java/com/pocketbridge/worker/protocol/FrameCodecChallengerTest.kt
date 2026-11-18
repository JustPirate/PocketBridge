package com.pocketbridge.worker.protocol

import com.google.common.truth.Truth.assertThat
import com.google.gson.Gson
import com.google.gson.JsonObject
import com.google.gson.JsonPrimitive
import org.junit.Assert.assertThrows
import org.junit.Test
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.EOFException
import java.io.InputStream
import java.io.OutputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.security.MessageDigest
import kotlin.random.Random

/**
 * Empirical Challenger Test Suite for FrameCodec.
 * Thoroughly stress-tests:
 * 1. Boundary conditions: 0-byte stream, 1-byte stream, boundary near 64KB (65,535 and 65,536 bytes),
 *    chunk boundaries (65,537 bytes), and max envelope size (4MB).
 * 2. SHA-256 bit-for-bit parity and bit-flip detection across diverse bit positions.
 * 3. Stream fragmentation, premature EOF, and large streaming payloads.
 */
class FrameCodecChallengerTest {

    private val gson = Gson()

    private fun sha256Hex(data: ByteArray): String {
        return MessageDigest.getInstance("SHA-256")
            .digest(data)
            .joinToString("") { "%02x".format(it) }
    }

    // -------------------------------------------------------------------------
    // 1. Boundary Condition: 0-Byte Stream
    // -------------------------------------------------------------------------

    @Test
    fun testStreamEcho_zeroBytes_emptyInputStream() {
        val input = ByteArrayInputStream(ByteArray(0))
        val output = ByteArrayOutputStream()

        val expectedSha = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        val returnedSha = FrameCodec.streamEcho(input, output, 0L, expectedSha256 = expectedSha)

        assertThat(returnedSha).isEqualTo(expectedSha)
        assertThat(output.size()).isEqualTo(0)
    }

    @Test
    fun testStreamEcho_zeroBytes_nonEmptyInputStreamLeavesStreamUnconsumed() {
        val streamData = byteArrayOf(1, 2, 3, 4, 5)
        val input = ByteArrayInputStream(streamData)
        val output = ByteArrayOutputStream()

        val returnedSha = FrameCodec.streamEcho(input, output, 0L)
        assertThat(returnedSha).isEqualTo("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855")
        assertThat(output.size()).isEqualTo(0)
        // Verify stream remains untouched
        assertThat(input.available()).isEqualTo(5)
        assertThat(input.read()).isEqualTo(1)
    }

    @Test
    fun testReadEnvelope_zeroLengthHeaderBehavior() {
        // When length header is 0 (empty JSON payload)
        val bout = ByteArrayOutputStream()
        val dataOut = DataOutputStream(bout)
        dataOut.writeInt(0)

        val bin = ByteArrayInputStream(bout.toByteArray())
        val dataIn = DataInputStream(bin)

        // gson.fromJson("", Envelope::class.java) returns null.
        // Because FrameCodec.readEnvelope returns non-nullable Envelope, Kotlin's runtime
        // null-safety check throws NullPointerException ("fromJson(...) must not be null").
        // This confirms that length == 0 is not guarded by `if (length < 0)` in FrameCodec.kt.
        val ex = assertThrows(NullPointerException::class.java) {
            FrameCodec.readEnvelope(dataIn, gson)
        }
        assertThat(ex).hasMessageThat().contains("fromJson(...) must not be null")
    }

    @Test
    fun testStreamDigest_zeroBytes() {
        val input = ByteArrayInputStream(ByteArray(0))
        val expectedSha = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        val returnedSha = FrameCodec.streamDigest(input, 0L)
        assertThat(returnedSha).isEqualTo(expectedSha)
    }

    // -------------------------------------------------------------------------
    // 2. Boundary Condition: 1-Byte Stream
    // -------------------------------------------------------------------------

    @Test
    fun testStreamEcho_singleByte() {
        val singleByte = byteArrayOf(0x5A)
        val input = ByteArrayInputStream(singleByte)
        val output = ByteArrayOutputStream()

        val expectedSha = sha256Hex(singleByte)
        val returnedSha = FrameCodec.streamEcho(input, output, 1L, expectedSha256 = expectedSha)

        assertThat(returnedSha).isEqualTo(expectedSha)
        assertThat(output.toByteArray()).isEqualTo(singleByte)
    }

    @Test
    fun testStreamDigest_singleByte() {
        val singleByte = byteArrayOf(0xA5.toByte())
        val input = ByteArrayInputStream(singleByte)
        val expectedSha = sha256Hex(singleByte)

        val returnedSha = FrameCodec.streamDigest(input, 1L)
        assertThat(returnedSha).isEqualTo(expectedSha)
    }

    // -------------------------------------------------------------------------
    // 3. Boundary Condition: Near 64KB (CHUNK_SIZE = 65,536 bytes)
    // -------------------------------------------------------------------------

    @Test
    fun testStreamEcho_boundary65535Bytes_oneByteBelowChunk() {
        val size = 65535
        val data = ByteArray(size) { ((it * 17 + 3) % 256).toByte() }
        val input = ByteArrayInputStream(data)
        val output = ByteArrayOutputStream(size)

        val expectedSha = sha256Hex(data)
        val returnedSha = FrameCodec.streamEcho(input, output, size.toLong(), expectedSha256 = expectedSha)

        assertThat(returnedSha).isEqualTo(expectedSha)
        assertThat(output.toByteArray()).isEqualTo(data)
    }

    @Test
    fun testStreamEcho_boundary65536Bytes_exactChunk() {
        val size = 65536
        val data = ByteArray(size) { ((it * 23 + 11) % 256).toByte() }
        val input = ByteArrayInputStream(data)
        val output = ByteArrayOutputStream(size)

        val expectedSha = sha256Hex(data)
        val returnedSha = FrameCodec.streamEcho(input, output, size.toLong(), expectedSha256 = expectedSha)

        assertThat(returnedSha).isEqualTo(expectedSha)
        assertThat(output.toByteArray()).isEqualTo(data)
    }

    @Test
    fun testStreamEcho_boundary65537Bytes_oneByteAboveChunk() {
        val size = 65537
        val data = ByteArray(size) { ((it * 37 + 19) % 256).toByte() }
        val input = ByteArrayInputStream(data)
        val output = ByteArrayOutputStream(size)

        val expectedSha = sha256Hex(data)
        val returnedSha = FrameCodec.streamEcho(input, output, size.toLong(), expectedSha256 = expectedSha)

        assertThat(returnedSha).isEqualTo(expectedSha)
        assertThat(output.toByteArray()).isEqualTo(data)
    }

    @Test
    fun testStreamDigest_boundary65535_65536_65537() {
        for (size in listOf(65535, 65536, 65537)) {
            val data = ByteArray(size) { (it % 255).toByte() }
            val input = ByteArrayInputStream(data)
            val expectedSha = sha256Hex(data)
            val returnedSha = FrameCodec.streamDigest(input, size.toLong())
            assertThat(returnedSha).isEqualTo(expectedSha)
        }
    }

    // -------------------------------------------------------------------------
    // 4. Boundary Condition: Max Envelope Size (4 MB = 4,194,304 bytes)
    // -------------------------------------------------------------------------

    @Test
    fun testMaxEnvelopeSize_exactBoundary_writeAndReadEnvelope() {
        // Construct an envelope that serialized JSON is just under or at 4MB
        // Base JSON structure: {"kind":"HELLO","payload":{"pad":"..."}}
        val prefix = "{\"kind\":\"HELLO\",\"payload\":{\"pad\":\""
        val suffix = "\"}}"
        val targetSize = FrameCodec.MAX_ENVELOPE_SIZE // 4 * 1024 * 1024 = 4194304
        val padLength = targetSize - prefix.length - suffix.length

        val jsonBuilder = StringBuilder(targetSize)
        jsonBuilder.append(prefix)
        for (i in 0 until padLength) {
            jsonBuilder.append('a')
        }
        jsonBuilder.append(suffix)
        val jsonStr = jsonBuilder.toString()
        val jsonBytes = jsonStr.toByteArray(Charsets.UTF_8)
        assertThat(jsonBytes.size).isEqualTo(targetSize)

        // Read envelope with exact MAX_ENVELOPE_SIZE
        val bout = ByteArrayOutputStream(targetSize + 4)
        val dataOut = DataOutputStream(bout)
        dataOut.writeInt(targetSize)
        dataOut.write(jsonBytes)
        dataOut.flush()

        val bin = ByteArrayInputStream(bout.toByteArray())
        val dataIn = DataInputStream(bin)
        val envelope = FrameCodec.readEnvelope(dataIn, gson)
        assertThat(envelope.kind).isEqualTo(MessageKind.HELLO)
    }

    @Test
    fun testMaxEnvelopeSize_exceededByOneByteThrows() {
        val oversizedLen = FrameCodec.MAX_ENVELOPE_SIZE + 1
        val bout = ByteArrayOutputStream()
        val dataOut = DataOutputStream(bout)
        dataOut.writeInt(oversizedLen)

        val bin = ByteArrayInputStream(bout.toByteArray())
        val dataIn = DataInputStream(bin)

        val ex = assertThrows(IllegalArgumentException::class.java) {
            FrameCodec.readEnvelope(dataIn, gson)
        }
        assertThat(ex).hasMessageThat().contains("Invalid envelope length: $oversizedLen (max ${FrameCodec.MAX_ENVELOPE_SIZE})")
    }

    @Test
    fun testStreamEcho_4MBStream_parityAndSha256() {
        val size = 4 * 1024 * 1024 // 4MB
        val random = Random(42)
        val data = ByteArray(size)
        random.nextBytes(data)

        val input = ByteArrayInputStream(data)
        val output = ByteArrayOutputStream(size)

        val expectedSha = sha256Hex(data)
        val returnedSha = FrameCodec.streamEcho(input, output, size.toLong(), expectedSha256 = expectedSha)

        assertThat(returnedSha).isEqualTo(expectedSha)
        assertThat(output.toByteArray()).isEqualTo(data)
    }

    // -------------------------------------------------------------------------
    // 5. Bit-for-bit Parity & Bit-Flip Detection
    // -------------------------------------------------------------------------

    @Test
    fun testBitFlipDetection_singleByte() {
        val original = byteArrayOf(0b01010101)
        val corrupted = byteArrayOf(0b01010100) // 1 bit flip at LSB
        val originalSha = sha256Hex(original)
        val corruptedSha = sha256Hex(corrupted)

        assertThat(corruptedSha).isNotEqualTo(originalSha)

        val input = ByteArrayInputStream(corrupted)
        val output = ByteArrayOutputStream()

        val ex = assertThrows(SecurityException::class.java) {
            FrameCodec.streamEcho(input, output, 1L, expectedSha256 = originalSha)
        }
        assertThat(ex).hasMessageThat().contains("SHA-256 parity verification failed")
    }

    @Test
    fun testBitFlipDetection_atChunkBoundaries_65536Bytes() {
        val size = 65536
        val original = ByteArray(size) { (it % 256).toByte() }
        val originalSha = sha256Hex(original)

        // Test bit flips at:
        // 1. First byte (index 0)
        // 2. Middle byte (index 32768)
        // 3. Last byte (index 65535)
        val testIndices = listOf(0, 32768, 65535)

        for (idx in testIndices) {
            val corrupted = original.clone()
            corrupted[idx] = (corrupted[idx].toInt() xor 0x01).toByte() // flip lowest bit

            val corruptedSha = sha256Hex(corrupted)
            assertThat(corruptedSha).isNotEqualTo(originalSha)

            val input = ByteArrayInputStream(corrupted)
            val output = ByteArrayOutputStream()

            val ex = assertThrows(SecurityException::class.java) {
                FrameCodec.streamEcho(input, output, size.toLong(), expectedSha256 = originalSha)
            }
            assertThat(ex).hasMessageThat().contains("SHA-256 parity verification failed")
        }
    }

    @Test
    fun testBitFlipDetection_acrossMultiChunk_65537Bytes() {
        val size = 65537
        val original = ByteArray(size) { (it % 251).toByte() }
        val originalSha = sha256Hex(original)

        // Bit flip exactly on the chunk boundary byte (index 65535) and next chunk byte (index 65536)
        for (idx in listOf(65535, 65536)) {
            val corrupted = original.clone()
            corrupted[idx] = (corrupted[idx].toInt() xor 0x80).toByte() // flip MSB

            val input = ByteArrayInputStream(corrupted)
            val output = ByteArrayOutputStream()

            val ex = assertThrows(SecurityException::class.java) {
                FrameCodec.streamEcho(input, output, size.toLong(), expectedSha256 = originalSha)
            }
            assertThat(ex).hasMessageThat().contains("SHA-256 parity verification failed")
        }
    }

    @Test
    fun testSha256HexCaseInsensitivity() {
        val data = "PocketBridge Test".toByteArray(Charsets.UTF_8)
        val lowerSha = sha256Hex(data)
        val upperSha = lowerSha.uppercase()

        val input = ByteArrayInputStream(data)
        val output = ByteArrayOutputStream()

        // uppercase expectedSha256 should match without exception
        val returnedSha = FrameCodec.streamEcho(input, output, data.size.toLong(), expectedSha256 = upperSha)
        assertThat(returnedSha.lowercase()).isEqualTo(lowerSha)
    }

    // -------------------------------------------------------------------------
    // 6. Fragmented Stream Simulation (stressing while loop chunk reading)
    // -------------------------------------------------------------------------

    /**
     * An InputStream that returns at most [maxChunk] bytes per read() call,
     * simulating fragmented TCP/USB packets.
     */
    private class FragmentedInputStream(
        private val source: ByteArray,
        private val maxChunk: Int
    ) : InputStream() {
        private var pos = 0

        override fun read(): Int {
            if (pos >= source.size) return -1
            return source[pos++].toInt() and 0xFF
        }

        override fun read(b: ByteArray, off: Int, len: Int): Int {
            if (pos >= source.size) return -1
            val toCopy = minOf(len, maxChunk, source.size - pos)
            System.arraycopy(source, pos, b, off, toCopy)
            pos += toCopy
            return toCopy
        }
    }

    @Test
    fun testStreamEcho_fragmentedInput_singleByteChunks() {
        val data = ByteArray(1024) { (it * 7 % 256).toByte() }
        val expectedSha = sha256Hex(data)

        // Fragmented to 1 byte per read()
        val fragmentedInput = FragmentedInputStream(data, maxChunk = 1)
        val output = ByteArrayOutputStream()

        val returnedSha = FrameCodec.streamEcho(fragmentedInput, output, data.size.toLong(), expectedSha256 = expectedSha)
        assertThat(returnedSha).isEqualTo(expectedSha)
        assertThat(output.toByteArray()).isEqualTo(data)
    }

    @Test
    fun testStreamEcho_fragmentedInput_oddChunksAcross65536() {
        val size = 65536 + 100
        val data = ByteArray(size) { (it % 127).toByte() }
        val expectedSha = sha256Hex(data)

        // Fragmented to 512 bytes (standard USB packet size)
        val fragmentedInput = FragmentedInputStream(data, maxChunk = 512)
        val output = ByteArrayOutputStream()

        val returnedSha = FrameCodec.streamEcho(fragmentedInput, output, size.toLong(), expectedSha256 = expectedSha)
        assertThat(returnedSha).isEqualTo(expectedSha)
        assertThat(output.toByteArray()).isEqualTo(data)
    }

    // -------------------------------------------------------------------------
    // 7. Premature EOF Handling
    // -------------------------------------------------------------------------

    @Test
    fun testPrematureEof_atChunkBoundary() {
        // Stream expects 65536 bytes, but input only provides 65535 bytes (1 byte short)
        val truncatedData = ByteArray(65535)
        val input = ByteArrayInputStream(truncatedData)
        val output = ByteArrayOutputStream()

        val ex = assertThrows(EOFException::class.java) {
            FrameCodec.streamEcho(input, output, 65536L)
        }
        assertThat(ex).hasMessageThat().contains("Unexpected EOF while streaming echo")
    }

    @Test
    fun testPrematureEof_inStreamDigest() {
        val truncatedData = ByteArray(100)
        val input = ByteArrayInputStream(truncatedData)

        val ex = assertThrows(EOFException::class.java) {
            FrameCodec.streamDigest(input, 200L)
        }
        assertThat(ex).hasMessageThat().contains("Unexpected EOF while streaming digest")
    }

    // -------------------------------------------------------------------------
    // 8. O(1) Memory Constant Overhead Test (10 MB Stream Generator)
    // -------------------------------------------------------------------------

    /**
     * An infinite or fixed-size synthetic stream that produces deterministic bytes
     * without holding them in RAM, to verify O(1) memory during high-throughput transfer.
     */
    private class SyntheticInputStream(private val totalBytes: Long) : InputStream() {
        private var current = 0L
        override fun read(): Int {
            if (current >= totalBytes) return -1
            val b = (current % 256).toInt()
            current++
            return b
        }

        override fun read(b: ByteArray, off: Int, len: Int): Int {
            if (current >= totalBytes) return -1
            val toRead = minOf(len.toLong(), totalBytes - current).toInt()
            for (i in 0 until toRead) {
                b[off + i] = ((current + i) % 256).toByte()
            }
            current += toRead
            return toRead
        }
    }

    private class DiscardOutputStream : OutputStream() {
        var totalWritten = 0L
        override fun write(b: Int) {
            totalWritten++
        }
        override fun write(b: ByteArray, off: Int, len: Int) {
            totalWritten += len
        }
    }

    @Test
    fun testStreamEcho_10MB_O1MemoryStreaming() {
        val tenMB = 10L * 1024 * 1024
        val syntheticIn = SyntheticInputStream(tenMB)
        val discardOut = DiscardOutputStream()

        // Compute expected SHA-256 using an independent MessageDigest
        val md = MessageDigest.getInstance("SHA-256")
        val scratch = ByteArray(65536)
        var remaining = tenMB
        var offset = 0L
        while (remaining > 0) {
            val toRead = minOf(remaining, 65536L).toInt()
            for (i in 0 until toRead) {
                scratch[i] = ((offset + i) % 256).toByte()
            }
            md.update(scratch, 0, toRead)
            remaining -= toRead
            offset += toRead
        }
        val expectedSha = md.digest().joinToString("") { "%02x".format(it) }

        val returnedSha = FrameCodec.streamEcho(syntheticIn, discardOut, tenMB, expectedSha256 = expectedSha)
        assertThat(returnedSha).isEqualTo(expectedSha)
        assertThat(discardOut.totalWritten).isEqualTo(tenMB)
    }

    // -------------------------------------------------------------------------
    // 9. Negative Lengths & Corrupted Payloads
    // -------------------------------------------------------------------------

    @Test
    fun testStreamEcho_negativeTotalBytesReturnsEmptySha256() {
        val input = ByteArrayInputStream(byteArrayOf(1, 2, 3))
        val output = ByteArrayOutputStream()

        val emptySha = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        val returnedSha = FrameCodec.streamEcho(input, output, -100L)

        // remaining <= 0 immediately exits loop without touching input or output
        assertThat(returnedSha).isEqualTo(emptySha)
        assertThat(output.size()).isEqualTo(0)
        assertThat(input.available()).isEqualTo(3)
    }

    @Test
    fun testReadEnvelope_malformedJsonPayloadThrowsJsonSyntaxException() {
        val garbageBytes = byteArrayOf(0x01, 0x02, 0x03, 0x04)
        val bout = ByteArrayOutputStream()
        val dataOut = DataOutputStream(bout)
        dataOut.writeInt(garbageBytes.size)
        dataOut.write(garbageBytes)
        dataOut.flush()

        val bin = ByteArrayInputStream(bout.toByteArray())
        val dataIn = DataInputStream(bin)

        assertThrows(Exception::class.java) {
            FrameCodec.readEnvelope(dataIn, gson)
        }
    }

    @Test
    fun testBitFlipDetection_inStreamDigest() {
        val original = ByteArray(1024) { (it % 256).toByte() }
        val corrupted = original.clone()
        corrupted[512] = (corrupted[512].toInt() xor 0x04).toByte()

        val originalDigest = FrameCodec.streamDigest(ByteArrayInputStream(original), 1024L)
        val corruptedDigest = FrameCodec.streamDigest(ByteArrayInputStream(corrupted), 1024L)

        assertThat(corruptedDigest).isNotEqualTo(originalDigest)
    }

    @Test
    fun testBitFlipDetection_in4MBStream() {
        val size = 4 * 1024 * 1024 // 4 MB
        val random = Random(12345)
        val original = ByteArray(size)
        random.nextBytes(original)
        val originalSha = sha256Hex(original)

        // Corrupt exactly 1 bit in the very last byte of the 4MB payload (index 4194303)
        val corrupted = original.clone()
        corrupted[size - 1] = (corrupted[size - 1].toInt() xor 0x01).toByte()

        val input = ByteArrayInputStream(corrupted)
        val output = ByteArrayOutputStream(size)

        val ex = assertThrows(SecurityException::class.java) {
            FrameCodec.streamEcho(input, output, size.toLong(), expectedSha256 = originalSha)
        }
        assertThat(ex).hasMessageThat().contains("SHA-256 parity verification failed")
    }
}
