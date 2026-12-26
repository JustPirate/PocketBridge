package com.pocketbridge.worker.protocol

import com.google.common.truth.Truth.assertThat
import com.google.gson.Gson
import org.junit.Assert.assertThrows
import org.junit.Test
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.EOFException
import java.io.IOException
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.security.MessageDigest

class FrameCodecTest {

    private val gson = Gson()

    @Test
    fun testEnvelopeRoundTrip() {
        val hello = HelloPayload(
            agentName = "pocketbridge-test",
            agentVersion = "1.0.0",
            protocolVersionMin = 1,
            protocolVersionMax = 2,
            role = "worker"
        )
        val originalEnvelope = Envelope(
            kind = MessageKind.HELLO,
            payload = gson.toJsonTree(hello)
        )

        val bout = ByteArrayOutputStream()
        val dataOut = DataOutputStream(bout)
        FrameCodec.writeEnvelope(dataOut, originalEnvelope, gson)

        val bin = ByteArrayInputStream(bout.toByteArray())
        val dataIn = DataInputStream(bin)
        val decodedEnvelope = FrameCodec.readEnvelope(dataIn, gson)

        assertThat(decodedEnvelope.kind).isEqualTo(MessageKind.HELLO)
        val decodedHello = gson.fromJson(decodedEnvelope.payload, HelloPayload::class.java)
        assertThat(decodedHello.agentName).isEqualTo("pocketbridge-test")
        assertThat(decodedHello.protocolVersionMax).isEqualTo(2)
        assertThat(decodedHello.role).isEqualTo("worker")
    }

    @Test
    fun testLengthPrefixIsBigEndian() {
        val originalEnvelope = Envelope(
            kind = MessageKind.GOODBYE,
            payload = null
        )

        val bout = ByteArrayOutputStream()
        val dataOut = DataOutputStream(bout)
        FrameCodec.writeEnvelope(dataOut, originalEnvelope, gson)

        val bytes = bout.toByteArray()
        assertThat(bytes.size).isAtLeast(4)

        // Decode first 4 bytes using Big Endian buffer
        val lengthFromHeader = ByteBuffer.wrap(bytes, 0, 4).order(ByteOrder.BIG_ENDIAN).int
        val actualJsonLength = bytes.size - 4

        assertThat(lengthFromHeader).isEqualTo(actualJsonLength)
    }

    @Test
    fun testReadOversizedFrameThrowsIllegalArgumentException() {
        val oversizedLen = FrameCodec.MAX_ENVELOPE_SIZE + 1
        val bout = ByteArrayOutputStream()
        val dataOut = DataOutputStream(bout)
        dataOut.writeInt(oversizedLen)

        val bin = ByteArrayInputStream(bout.toByteArray())
        val dataIn = DataInputStream(bin)

        val ex = assertThrows(IllegalArgumentException::class.java) {
            FrameCodec.readEnvelope(dataIn, gson)
        }
        assertThat(ex).hasMessageThat().contains("Invalid envelope length")
    }

    @Test
    fun testReadNegativeLengthThrowsIllegalArgumentException() {
        val bout = ByteArrayOutputStream()
        val dataOut = DataOutputStream(bout)
        dataOut.writeInt(-1)

        val bin = ByteArrayInputStream(bout.toByteArray())
        val dataIn = DataInputStream(bin)

        val ex = assertThrows(IllegalArgumentException::class.java) {
            FrameCodec.readEnvelope(dataIn, gson)
        }
        assertThat(ex).hasMessageThat().contains("Invalid envelope length: -1")
    }

    @Test
    fun testStreamEchoBitForBitParityAndSha256() {
        // 256 KB test payload across multiple 64 KB chunks
        val testPayload = ByteArray(256 * 1024) { ((it * 31 + 7) % 256).toByte() }
        val input = ByteArrayInputStream(testPayload)
        val output = ByteArrayOutputStream()

        val expectedSha256 = MessageDigest.getInstance("SHA-256")
            .digest(testPayload)
            .joinToString("") { "%02x".format(it) }

        val echoedSha256 = FrameCodec.streamEcho(input, output, testPayload.size.toLong())

        assertThat(echoedSha256).isEqualTo(expectedSha256)
        assertThat(output.toByteArray()).isEqualTo(testPayload)
    }

    @Test
    fun testStreamEchoZeroBytes() {
        val input = ByteArrayInputStream(ByteArray(0))
        val output = ByteArrayOutputStream()

        val emptySha256 = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        val returnedSha256 = FrameCodec.streamEcho(input, output, 0L)

        assertThat(returnedSha256).isEqualTo(emptySha256)
        assertThat(output.size()).isEqualTo(0)
    }

    @Test
    fun testStreamEchoWithMatchingExpectedSha256() {
        val testPayload = "Hello PocketBridge AOA 2.0 Streaming".toByteArray(Charsets.UTF_8)
        val input = ByteArrayInputStream(testPayload)
        val output = ByteArrayOutputStream()

        val expectedSha256 = MessageDigest.getInstance("SHA-256")
            .digest(testPayload)
            .joinToString("") { "%02x".format(it) }

        val echoedSha256 = FrameCodec.streamEcho(
            input = input,
            output = output,
            totalBytes = testPayload.size.toLong(),
            expectedSha256 = expectedSha256
        )

        assertThat(echoedSha256).isEqualTo(expectedSha256)
        assertThat(output.toByteArray()).isEqualTo(testPayload)
    }

    @Test
    fun testStreamEchoWithMismatchedExpectedSha256ThrowsSecurityException() {
        val testPayload = "Hello PocketBridge AOA 2.0 Streaming".toByteArray(Charsets.UTF_8)
        val input = ByteArrayInputStream(testPayload)
        val output = ByteArrayOutputStream()

        val wrongSha256 = "0000000000000000000000000000000000000000000000000000000000000000"

        val ex = assertThrows(SecurityException::class.java) {
            FrameCodec.streamEcho(
                input = input,
                output = output,
                totalBytes = testPayload.size.toLong(),
                expectedSha256 = wrongSha256
            )
        }
        assertThat(ex).hasMessageThat().contains("SHA-256 parity verification failed")
    }

    @Test
    fun testStreamEchoPrematureEofThrowsEOFException() {
        val shortPayload = ByteArray(128)
        val input = ByteArrayInputStream(shortPayload)
        val output = ByteArrayOutputStream()

        val ex = assertThrows(EOFException::class.java) {
            FrameCodec.streamEcho(input, output, 1024L)
        }
        assertThat(ex).hasMessageThat().contains("Unexpected EOF while streaming echo")
    }

    @Test
    fun testStreamDigestMatchesStreamEchoSha256() {
        val testPayload = ByteArray(128 * 1024) { (it % 251).toByte() }
        val input1 = ByteArrayInputStream(testPayload)
        val input2 = ByteArrayInputStream(testPayload)
        val output = ByteArrayOutputStream()

        val echoSha = FrameCodec.streamEcho(input1, output, testPayload.size.toLong())
        val digestSha = FrameCodec.streamDigest(input2, testPayload.size.toLong())

        assertThat(digestSha).isEqualTo(echoSha)
    }

    @Test
    fun testReadEnvelopeRejectsNullJson() {
        val jsonBytes = "null".toByteArray(Charsets.UTF_8)
        val bout = ByteArrayOutputStream()
        DataOutputStream(bout).use { dos ->
            dos.writeInt(jsonBytes.size)
            dos.write(jsonBytes)
        }
        val dataIn = DataInputStream(ByteArrayInputStream(bout.toByteArray()))
        val ex = assertThrows(IOException::class.java) {
            FrameCodec.readEnvelope(dataIn, gson)
        }
        assertThat(ex).hasMessageThat().contains("Malformed or null JSON envelope")
    }

    @Test
    fun testReadEnvelopeRejectsBlankKindAndMissingKind() {
        for (json in listOf("""{"kind":""}""", """{"kind":"   "}""", """{"protocol_version":2}""")) {
            val jsonBytes = json.toByteArray(Charsets.UTF_8)
            val bout = ByteArrayOutputStream()
            DataOutputStream(bout).use { dos ->
                dos.writeInt(jsonBytes.size)
                dos.write(jsonBytes)
            }
            val dataIn = DataInputStream(ByteArrayInputStream(bout.toByteArray()))
            val ex = assertThrows(IOException::class.java) {
                FrameCodec.readEnvelope(dataIn, gson)
            }
            assertThat(ex).hasMessageThat().contains("Envelope kind must not be null or blank")
        }
    }
}
