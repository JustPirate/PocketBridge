package com.pocketbridge.worker.concurrency

import com.google.common.truth.Truth.assertThat
import com.pocketbridge.worker.runtime.TaskRuntime
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.junit.Test
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.DataOutputStream
import java.io.IOException
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

class ConcurrencyTeardownStressTest {

    /**
     * Test 1: Simulates UsbAccessoryManager's AtomicBoolean isConnected guard
     * under massive concurrent disconnect calls (50 concurrent threads).
     * Verifies that compareAndSet(true, false) executes exactly once and
     * exactly one thread triggers teardown, with zero race conditions.
     */
    @Test
    fun testRapidDisconnectAtomicBooleanThreadSafety() {
        val threadCount = 50
        val isConnected = AtomicBoolean(true)
        val teardownExecutionCount = AtomicInteger(0)
        val latch = CountDownLatch(threadCount)
        val executor = Executors.newFixedThreadPool(threadCount)

        for (i in 0 until threadCount) {
            executor.submit {
                try {
                    // Simulates disconnect() logic from UsbAccessoryManager.kt
                    if (isConnected.compareAndSet(true, false)) {
                        teardownExecutionCount.incrementAndGet()
                    }
                } finally {
                    latch.countDown()
                }
            }
        }

        val completed = latch.await(5, TimeUnit.SECONDS)
        executor.shutdown()

        assertThat(completed).isTrue()
        assertThat(isConnected.get()).isFalse()
        assertThat(teardownExecutionCount.get()).isEqualTo(1)
    }

    /**
     * Test 2: Simulates rapid interleaved connect/disconnect calls across multiple threads
     * verifying that state transitions never leave isConnected in an invalid state.
     */
    @Test
    fun testRapidInterleavedConnectDisconnect() {
        val iterations = 1000
        val isConnected = AtomicBoolean(false)
        val connectSuccessCount = AtomicInteger(0)
        val disconnectSuccessCount = AtomicInteger(0)

        val executor = Executors.newFixedThreadPool(8)
        val latch = CountDownLatch(iterations * 2)

        for (i in 0 until iterations) {
            executor.submit {
                try {
                    if (isConnected.compareAndSet(false, true)) {
                        connectSuccessCount.incrementAndGet()
                    }
                } finally {
                    latch.countDown()
                }
            }
            executor.submit {
                try {
                    if (isConnected.compareAndSet(true, false)) {
                        disconnectSuccessCount.incrementAndGet()
                    }
                } finally {
                    latch.countDown()
                }
            }
        }

        latch.await(5, TimeUnit.SECONDS)
        executor.shutdown()

        // At end, total connects must equal total disconnects or total disconnects + 1 (if currently connected)
        val diff = connectSuccessCount.get() - disconnectSuccessCount.get()
        assertThat(diff).isIn(0..1)
        assertThat(isConnected.get()).isEqualTo(diff == 1)
    }

    /**
     * Test 3: TaskRuntime concurrency under multi-threaded register, cancel, unregister.
     * Verifies that cancelling orphaned jobs is thread-safe and idempotent.
     */
    @Test
    fun testTaskRuntimeOrphanedJobCancellation() = runBlocking {
        val runtime = TaskRuntime()
        val jobCount = 50
        val cancelledCount = AtomicInteger(0)
        val jobs = mutableListOf<Job>()

        val scope = CoroutineScope(Dispatchers.Default + SupervisorJob())

        for (i in 0 until jobCount) {
            val jobId = "job-$i"
            val job = scope.launch {
                try {
                    delay(10000) // Simulate long compute
                } finally {
                    cancelledCount.incrementAndGet()
                }
            }
            jobs.add(job)
            runtime.registerJob(jobId, job)
            assertThat(runtime.hasActiveJob(jobId)).isTrue()
        }

        // Simulate session termination: cancel all jobs in runtime
        for (i in 0 until jobCount) {
            val jobId = "job-$i"
            val cancelled = runtime.cancelJob(jobId)
            assertThat(cancelled).isTrue()
        }

        // Give coroutines a moment to process cancellation
        delay(100)

        assertThat(cancelledCount.get()).isEqualTo(jobCount)
        for (i in 0 until jobCount) {
            assertThat(runtime.hasActiveJob("job-$i")).isFalse()
            assertThat(jobs[i].isCancelled).isTrue()
        }

        scope.cancel()
    }

    /**
     * Test 4: Resource teardown pattern verification.
     * Verifies that when handleSession finally block executes:
     * - All active jobs in sessionJobIds are cancelled via taskRuntime
     * - sessionJobIds is cleared
     * - Simulated wake locks are released
     */
    @Test
    fun testHandleSessionTeardownCancelsAllOrphanedJobsAndReleasesLocks() = runBlocking {
        val runtime = TaskRuntime()
        val sessionJobIds = ConcurrentHashMap.newKeySet<String>()
        val heldWakeLocks = ConcurrentHashMap.newKeySet<String>()

        val scope = CoroutineScope(Dispatchers.Default + SupervisorJob())
        val jobCount = 20

        for (i in 0 until jobCount) {
            val jobId = "compute-$i"
            sessionJobIds.add(jobId)
            heldWakeLocks.add(jobId)

            val job = scope.launch {
                try {
                    delay(30000)
                } finally {
                    heldWakeLocks.remove(jobId)
                    runtime.unregisterJob(jobId)
                    sessionJobIds.remove(jobId)
                }
            }
            runtime.registerJob(jobId, job)
        }

        assertThat(sessionJobIds.size).isEqualTo(jobCount)
        assertThat(heldWakeLocks.size).isEqualTo(jobCount)

        // Simulate session termination (e.g. AOA disconnected or EOF)
        // This mirrors lines 695-700 in WorkerService.kt:
        for (jobId in sessionJobIds) {
            runtime.cancelJob(jobId)
            heldWakeLocks.remove(jobId)
        }
        sessionJobIds.clear()

        // Wait for coroutines to complete cancellation
        delay(100)

        assertThat(sessionJobIds).isEmpty()
        assertThat(heldWakeLocks).isEmpty()
        for (i in 0 until jobCount) {
            assertThat(runtime.hasActiveJob("compute-$i")).isFalse()
        }

        scope.cancel()
    }

    /**
     * Test 5: Verify TCP Server resilience:
     * When AOA is connected, TCP Server continues to listen and can accept connections.
     * When AOA is disconnected, TCP server remains operational and can accept new connections.
     */
    @Test
    fun testTcpServerContinuesListeningWhenAoaDisconnects() = runBlocking {
        val scope = CoroutineScope(Dispatchers.IO + SupervisorJob())
        val serverSocket = ServerSocket(0, 50, InetAddress.getByName("127.0.0.1"))
        val boundPort = serverSocket.localPort

        val acceptedCount = AtomicInteger(0)
        val activeTransport = AtomicBoolean(false) // false = NONE/TCP, true = AOA

        // Start server loop similar to WorkerService.startTcpServer
        val serverJob = scope.launch {
            while (serverSocket.isBound && !serverSocket.isClosed) {
                try {
                    val client = serverSocket.accept()
                    acceptedCount.incrementAndGet()
                    client.close()
                } catch (e: Exception) {
                    break
                }
            }
        }

        // Connection 1: Connect via TCP before AOA
        Socket("127.0.0.1", boundPort).use { s ->
            assertThat(s.isConnected).isTrue()
        }
        delay(50)
        assertThat(acceptedCount.get()).isEqualTo(1)

        // Simulate AOA Connection
        activeTransport.set(true)

        // Connection 2: Connect via TCP WHILE AOA is active
        Socket("127.0.0.1", boundPort).use { s ->
            assertThat(s.isConnected).isTrue()
        }
        delay(50)
        assertThat(acceptedCount.get()).isEqualTo(2)

        // Simulate AOA Disconnection
        activeTransport.set(false)

        // Connection 3: Connect via TCP AFTER AOA disconnects
        Socket("127.0.0.1", boundPort).use { s ->
            assertThat(s.isConnected).isTrue()
        }
        delay(50)
        assertThat(acceptedCount.get()).isEqualTo(3)

        // Clean up
        serverSocket.close()
        serverJob.cancel()
        scope.cancel()
    }

    /**
     * Test 6: Adversarial Challenge on Cancelled Job Stream Write:
     * When a session terminates, dataOut is closed by handleSession.finally.
     * If a cancelled job attempts to write a CANCELLED envelope to dataOut,
     * verify whether it throws IOException and whether that exception leaks or is contained.
     */
    @Test
    fun testCancelledJobWritingToClosedStreamBehavior() = runBlocking {
        val server = ServerSocket(0, 1, InetAddress.getByName("127.0.0.1"))
        val client = Socket("127.0.0.1", server.localPort)
        val serverClient = server.accept()

        val dataOut = DataOutputStream(serverClient.getOutputStream())

        // Close the connection immediately, simulating cable pull or session termination
        client.close()
        serverClient.close()
        server.close()

        val uncaughtExceptionOccurred = AtomicBoolean(false)
        val finallyExecuted = AtomicBoolean(false)

        val job = launch(Dispatchers.IO) {
            try {
                // Simulate compute work cancelled
                throw kotlinx.coroutines.CancellationException("Session cancelled")
            } catch (e: kotlinx.coroutines.CancellationException) {
                try {
                    // This mirrors lines 473-475 in WorkerService.kt:
                    dataOut.writeInt(42)
                    dataOut.flush()
                } catch (ioe: IOException) {
                    uncaughtExceptionOccurred.set(true)
                }
            } finally {
                finallyExecuted.set(true)
            }
        }

        job.join()
        assertThat(uncaughtExceptionOccurred.get()).isTrue()
        assertThat(finallyExecuted.get()).isTrue()
    }

    /**
     * Test 7: Adversarial Reproduction of WorkerService.kt Lines 473-475:
     * When a compute job is cancelled during session teardown, dataOut is closed.
     * In WorkerService.kt, catch (e: CancellationException) calls FrameCodec.writeEnvelope(dataOut, ...)
     * WITHOUT a nested try/catch for IOException.
     * This test demonstrates that writing to closed dataOut inside catch (CancellationException)
     * causes an unhandled IOException to leak to the thread's UncaughtExceptionHandler!
     */
    @Test
    fun testWorkerServiceCancelledJobLeakingIOExceptionToUncaughtExceptionHandler() = runBlocking {
        val server = ServerSocket(0, 1, InetAddress.getByName("127.0.0.1"))
        val client = Socket("127.0.0.1", server.localPort)
        val serverClient = server.accept()

        val dataOut = DataOutputStream(serverClient.getOutputStream())

        // Close connection immediately (simulating USB disconnect or socket reset)
        client.close()
        serverClient.close()
        server.close()

        val leakedException = AtomicBoolean(false)
        val prevHandler = Thread.getDefaultUncaughtExceptionHandler()

        // Set uncaught exception handler to capture leaking exception
        Thread.setDefaultUncaughtExceptionHandler { _, throwable ->
            if (throwable is IOException || throwable.cause is IOException) {
                leakedException.set(true)
            }
        }

        try {
            val serviceScope = CoroutineScope(Dispatchers.IO + SupervisorJob())

            val job = serviceScope.launch {
                try {
                    // Simulate compute job in progress, then cancelled
                    throw kotlinx.coroutines.CancellationException("Session terminated")
                } catch (e: kotlinx.coroutines.CancellationException) {
                    // EXACT code from WorkerService.kt lines 473-475 (no try-catch for IOException):
                    dataOut.writeInt(42)
                    dataOut.flush()
                } finally {
                    // Resource cleanup
                }
            }

            job.join()
            // Wait briefly for coroutine unhandled exception handler to dispatch
            delay(100)

            assertThat(leakedException.get()).isTrue()
        } finally {
            Thread.setDefaultUncaughtExceptionHandler(prevHandler)
        }
    }
}
