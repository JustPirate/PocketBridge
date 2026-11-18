package com.pocketbridge.worker.runtime

import com.google.common.truth.Truth.assertThat
import com.google.gson.Gson
import com.pocketbridge.worker.protocol.DataAnalyticsParams
import com.pocketbridge.worker.protocol.ImageBatchParams
import kotlinx.coroutines.runBlocking
import org.junit.Test

class EngineOffsetTest {

    private val gson = Gson()

    @Test
    fun testImageBatchEngineHonorsStartImageIndex() = runBlocking {
        val (sha0, _, bytes0) = ImageBatchEngine.execute(
            imageCount = 2,
            width = 32,
            height = 32,
            seed = 0xCAFEBABE,
            operation = "grayscale_invert",
            startImageIndex = 0,
            onProgress = {}
        )

        val (sha2, _, bytes2) = ImageBatchEngine.execute(
            imageCount = 2,
            width = 32,
            height = 32,
            seed = 0xCAFEBABE,
            operation = "grayscale_invert",
            startImageIndex = 2,
            onProgress = {}
        )

        assertThat(sha0).isNotEmpty()
        assertThat(sha2).isNotEmpty()
        assertThat(bytes0).isGreaterThan(0L)
        assertThat(bytes2).isEqualTo(bytes0)
        assertThat(sha0).isNotEqualTo(sha2)
    }

    @Test
    fun testImageBatchLargeOffsetNoOverflow() = runBlocking {
        // startImageIndex = 12_000_000 should execute cleanly without integer overflow / crash
        val (shaLarge, _, bytesLarge) = ImageBatchEngine.execute(
            imageCount = 1,
            width = 16,
            height = 16,
            seed = 12345L,
            operation = "grayscale_invert",
            startImageIndex = 12_000_000,
            onProgress = {}
        )

        assertThat(shaLarge).isNotEmpty()
        assertThat(bytesLarge).isEqualTo(16L * 16L * 3L)
    }

    @Test
    fun testDataAnalyticsEngineHonorsStartIndex() = runBlocking {
        val res0 = DataAnalyticsEngine.execute(
            recordCount = 1000L,
            seed = 0xDEADBEEFL,
            filterMin = 0L,
            filterMax = Long.MAX_VALUE,
            startIndex = 0L,
            onProgress = {}
        )

        val res1000 = DataAnalyticsEngine.execute(
            recordCount = 1000L,
            seed = 0xDEADBEEFL,
            filterMin = 0L,
            filterMax = Long.MAX_VALUE,
            startIndex = 1000L,
            onProgress = {}
        )

        assertThat(res0.sha256Hex).isNotEmpty()
        assertThat(res1000.sha256Hex).isNotEmpty()
        assertThat(res0.totalPassed).isGreaterThan(0L)
        assertThat(res1000.totalPassed).isGreaterThan(0L)
        assertThat(res0.sha256Hex).isNotEqualTo(res1000.sha256Hex)
    }

    @Test
    fun testJsonDeserializationPreservesOffsets() {
        val jsonImage = """{"image_count": 5, "start_image_index": 42}"""
        val imageParams = gson.fromJson(jsonImage, ImageBatchParams::class.java)
        assertThat(imageParams.imageCount).isEqualTo(5)
        assertThat(imageParams.startImageIndex).isEqualTo(42)

        val jsonData = """{"record_count": 2000, "start_index": 500000}"""
        val dataParams = gson.fromJson(jsonData, DataAnalyticsParams::class.java)
        assertThat(dataParams.recordCount).isEqualTo(2000L)
        assertThat(dataParams.startIndex).isEqualTo(500000L)
    }

    @Test
    fun testSingleImagePixelGenerationDiffersWithOffset() {
        val pixels0 = ImageBatchEngine.processSingleImage(
            imgIdx = 0,
            w = 16,
            h = 16,
            seed = 42L,
            operation = "grayscale_invert"
        )
        val pixels1 = ImageBatchEngine.processSingleImage(
            imgIdx = 1,
            w = 16,
            h = 16,
            seed = 42L,
            operation = "grayscale_invert"
        )

        assertThat(pixels0.size).isEqualTo(16 * 16 * 3)
        assertThat(pixels1.size).isEqualTo(16 * 16 * 3)
        assertThat(pixels0).isNotEqualTo(pixels1)
    }

    @Test
    fun testImageBatchDiverseOffsetPermutations() = runBlocking {
        // 1. Diverse offsets with distinct residues modulo 256 (including boundary 0, small, odd, large)
        val distinctResidueOffsets = listOf(
            0,
            1,
            2,
            7,
            13,
            64,
            127,
            255,
            11_963_698, // multiplication threshold (% 256 == 50)
            12_000_003, // large offset (% 256 == 3)
            12_000_019, // large offset (% 256 == 19)
            50_000_000, // large offset (% 256 == 128)
            100_000_023 // large offset (% 256 == 23)
        )

        val hashes = mutableSetOf<String>()
        val hexRegex = Regex("^[a-f0-9]{64}$")

        for (offset in distinctResidueOffsets) {
            val (sha, _, bytes) = ImageBatchEngine.execute(
                imageCount = 2,
                width = 16,
                height = 16,
                seed = 0x12345678L,
                operation = "grayscale_invert",
                startImageIndex = offset,
                onProgress = {}
            )

            assertThat(sha).matches(hexRegex.toPattern())
            assertThat(bytes).isEqualTo(2L * 16L * 16L * 3L)
            assertThat(hashes.add(sha)).isTrue() // each distinct residue must produce a unique hash
        }

        assertThat(hashes.size).isEqualTo(distinctResidueOffsets.size)

        // 2. Offsets that are multiples of 256 (congruent mod 256)
        // Mathematically, pixel PRNG: (imgIdx * K) mod 256 has period 256.
        // Verify large multiples of 256 execute cleanly without overflow and match period 256.
        val congruentOffsets = listOf(0, 256, 1024, 65536, 12_000_000, 500_000_000)
        val baseSha = hashes.first() // offset 0
        for (offset in congruentOffsets) {
            val (sha, _, bytes) = ImageBatchEngine.execute(
                imageCount = 2,
                width = 16,
                height = 16,
                seed = 0x12345678L,
                operation = "grayscale_invert",
                startImageIndex = offset,
                onProgress = {}
            )
            assertThat(sha).matches(hexRegex.toPattern())
            assertThat(bytes).isEqualTo(2L * 16L * 16L * 3L)
            assertThat(sha).isEqualTo(baseSha)
        }
    }

    @Test
    fun testImageBatchOperationsWithOffsets() = runBlocking {
        val operations = listOf("grayscale_invert", "box_blur_3x3", "downscale_half")
        val hexRegex = Regex("^[a-f0-9]{64}$")

        for (op in operations) {
            val (shaBase, _, bytesBase) = ImageBatchEngine.execute(
                imageCount = 2,
                width = 32,
                height = 32,
                seed = 999999L,
                operation = op,
                startImageIndex = 0,
                onProgress = {}
            )

            val (shaOffset, _, bytesOffset) = ImageBatchEngine.execute(
                imageCount = 2,
                width = 32,
                height = 32,
                seed = 999999L,
                operation = op,
                startImageIndex = 42_000,
                onProgress = {}
            )

            assertThat(shaBase).matches(hexRegex.toPattern())
            assertThat(shaOffset).matches(hexRegex.toPattern())
            assertThat(bytesBase).isEqualTo(bytesOffset)
            assertThat(shaBase).isNotEqualTo(shaOffset)

            if (op == "downscale_half") {
                // Downscaled to half width and half height
                assertThat(bytesBase).isEqualTo(2L * 16L * 16L * 3L)
            } else {
                assertThat(bytesBase).isEqualTo(2L * 32L * 32L * 3L)
            }
        }
    }

    @Test
    fun testImageBatchSingleImageParityAcrossDiverseOffsets() = runBlocking {
        val testOffsets = listOf(0, 1, 99, 12345, 11_963_698, 12_000_000, 200_000_000)

        for (offset in testOffsets) {
            val (batchSha, _, _) = ImageBatchEngine.execute(
                imageCount = 1,
                width = 16,
                height = 16,
                seed = 0xBADC0FFEL,
                operation = "grayscale_invert",
                startImageIndex = offset,
                onProgress = {}
            )

            val singlePixels = ImageBatchEngine.processSingleImage(
                imgIdx = offset,
                w = 16,
                h = 16,
                seed = 0xBADC0FFEL,
                operation = "grayscale_invert"
            )

            val md = java.security.MessageDigest.getInstance("SHA-256")
            val expectedSha = md.digest(singlePixels).joinToString("") { "%02x".format(it) }

            assertThat(batchSha).isEqualTo(expectedSha)
        }
    }

    @Test
    fun testDataAnalyticsDiverseOffsets() = runBlocking {
        val testOffsets = listOf(
            0L,
            1L,
            2L,
            17L,
            1024L,
            65536L,
            1_000_000L,
            100_000_000L,
            10_000_000_000L,
            1_000_000_000_000L
        )

        val hashes = mutableSetOf<String>()
        val hexRegex = Regex("^[a-f0-9]{64}$")

        for (offset in testOffsets) {
            val res = DataAnalyticsEngine.execute(
                recordCount = 2000L,
                seed = 0x1234567890ABCDEFL,
                filterMin = 0L,
                filterMax = Long.MAX_VALUE,
                startIndex = offset,
                onProgress = {}
            )

            assertThat(res.sha256Hex).matches(hexRegex.toPattern())
            assertThat(res.totalPassed).isGreaterThan(0L)
            assertThat(hashes.add(res.sha256Hex)).isTrue()
        }

        assertThat(hashes.size).isEqualTo(testOffsets.size)
    }

    @Test
    fun testDataAnalyticsPartitionEquivalenceAcrossChunks() = runBlocking {
        val seed = 0x1122334455667788L
        val min = 0L
        val max = Long.MAX_VALUE

        // Monolithic run: 10,000 records starting at 0
        val monolithic = DataAnalyticsEngine.execute(
            recordCount = 10_000L,
            seed = seed,
            filterMin = min,
            filterMax = max,
            startIndex = 0L,
            onProgress = {}
        )

        // 3-chunk partition: 3000 + 4500 + 2500 = 10,000 records
        val chunk1 = DataAnalyticsEngine.execute(
            recordCount = 3_000L,
            seed = seed,
            filterMin = min,
            filterMax = max,
            startIndex = 0L,
            onProgress = {}
        )
        val chunk2 = DataAnalyticsEngine.execute(
            recordCount = 4_500L,
            seed = seed,
            filterMin = min,
            filterMax = max,
            startIndex = 3_000L,
            onProgress = {}
        )
        val chunk3 = DataAnalyticsEngine.execute(
            recordCount = 2_500L,
            seed = seed,
            filterMin = min,
            filterMax = max,
            startIndex = 7_500L,
            onProgress = {}
        )

        // Record count conservation
        assertThat(chunk1.totalPassed + chunk2.totalPassed + chunk3.totalPassed)
            .isEqualTo(monolithic.totalPassed)

        // XOR accumulator homomorphism
        val combinedXor = chunk1.xorAccum xor chunk2.xorAccum xor chunk3.xorAccum
        assertThat(combinedXor).isEqualTo(monolithic.xorAccum)
    }

    @Test
    fun testJsonDeserializationDefaultOffsets() {
        // When offset parameters are missing, they should default to 0
        val jsonImageDefault = """{"image_count": 10, "width": 64, "height": 64}"""
        val imageParams = gson.fromJson(jsonImageDefault, ImageBatchParams::class.java)
        assertThat(imageParams.imageCount).isEqualTo(10)
        assertThat(imageParams.startImageIndex).isEqualTo(0)

        val jsonDataDefault = """{"record_count": 5000}"""
        val dataParams = gson.fromJson(jsonDataDefault, DataAnalyticsParams::class.java)
        assertThat(dataParams.recordCount).isEqualTo(5000L)
        assertThat(dataParams.startIndex).isEqualTo(0L)

        // Large offset values
        val jsonImageLarge = """{"image_count": 10, "start_image_index": 500000000}"""
        val imageParamsLarge = gson.fromJson(jsonImageLarge, ImageBatchParams::class.java)
        assertThat(imageParamsLarge.startImageIndex).isEqualTo(500000000)

        val jsonDataLarge = """{"record_count": 5000, "start_index": 10000000000}"""
        val dataParamsLarge = gson.fromJson(jsonDataLarge, DataAnalyticsParams::class.java)
        assertThat(dataParamsLarge.startIndex).isEqualTo(10000000000L)
    }
}

