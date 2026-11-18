package com.pocketbridge.worker

import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.hardware.usb.UsbAccessory
import android.hardware.usb.UsbManager
import android.os.Build
import android.os.IBinder
import android.os.ParcelFileDescriptor
import android.util.Log
import com.google.gson.Gson
import com.pocketbridge.worker.plugin.WorkerPluginManager
import com.pocketbridge.worker.profiler.DeviceProfiler
import com.pocketbridge.worker.profiler.ThermalMonitor
import com.pocketbridge.worker.protocol.BenchmarkEchoPayload
import com.pocketbridge.worker.protocol.BenchmarkEchoReplyPayload
import com.pocketbridge.worker.protocol.CancelJobPayload
import com.pocketbridge.worker.protocol.ChunkTransformParams
import com.pocketbridge.worker.protocol.DataAnalyticsParams
import com.pocketbridge.worker.protocol.Envelope
import com.pocketbridge.worker.protocol.FrameCodec
import com.pocketbridge.worker.protocol.HeartbeatPayload
import com.pocketbridge.worker.protocol.HelloPayload
import com.pocketbridge.worker.protocol.ImageBatchParams
import com.pocketbridge.worker.protocol.JobAcceptedPayload
import com.pocketbridge.worker.protocol.JobCancelledPayload
import com.pocketbridge.worker.protocol.JobErrorPayload
import com.pocketbridge.worker.protocol.JobProgressPayload
import com.pocketbridge.worker.protocol.JobRejectedPayload
import com.pocketbridge.worker.protocol.JobStartedPayload
import com.pocketbridge.worker.protocol.MessageKind
import com.pocketbridge.worker.protocol.ResultManifestPayload
import com.pocketbridge.worker.protocol.SubmitJobPayload
import com.pocketbridge.worker.receiver.PowerStateReceiver
import com.pocketbridge.worker.runtime.ChunkTransformEngine
import com.pocketbridge.worker.runtime.DataAnalyticsEngine
import com.pocketbridge.worker.runtime.ImageBatchEngine
import com.pocketbridge.worker.runtime.TaskRuntime
import com.pocketbridge.worker.service.WakeLockManager
import com.pocketbridge.worker.service.WorkerNotification
import com.pocketbridge.worker.usb.UsbAccessoryManager
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import java.io.BufferedInputStream
import java.io.BufferedOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.EOFException
import java.io.FileInputStream
import java.io.FileOutputStream
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap

class WorkerService : Service(), UsbAccessoryManager.Listener {

    companion object {
        private const val TAG = "WorkerService"
        const val PORT = 9876
        const val CHANNEL_ID = "pocketbridge_worker_channel"
        const val NOTIFICATION_ID = 1001

        const val ACTION_START = "com.pocketbridge.worker.START"
        const val ACTION_STOP = "com.pocketbridge.worker.STOP"
        const val ACTION_CHECK_ACCESSORY = "com.pocketbridge.worker.CHECK_ACCESSORY"
        const val ACTION_ACCESSORY_ATTACHED = "com.pocketbridge.worker.ACCESSORY_ATTACHED"

        private val _isRunning = MutableStateFlow(false)
        val isRunning: StateFlow<Boolean> = _isRunning

        private val _statusText = MutableStateFlow("Stopped")
        val statusText: StateFlow<String> = _statusText

        private val _activeTransport = MutableStateFlow("NONE")
        val activeTransport: StateFlow<String> = _activeTransport

        private val _recentLog = MutableStateFlow<List<String>>(emptyList())
        val recentLog: StateFlow<List<String>> = _recentLog

        fun log(msg: String) {
            Log.i(TAG, msg)
            val current = _recentLog.value.toMutableList()
            current.add(msg)
            if (current.size > 50) current.removeAt(0)
            _recentLog.value = current
        }
    }

    private val serviceScope = CoroutineScope(Dispatchers.IO + SupervisorJob())
    private val gson = Gson()
    private val taskRuntime = TaskRuntime()
    private var serverSocket: ServerSocket? = null
    private val startTimeMs = System.currentTimeMillis()

    private lateinit var wakeLockManager: WakeLockManager
    private lateinit var thermalMonitor: ThermalMonitor
    private lateinit var pluginManager: WorkerPluginManager
    private val powerStateReceiver = PowerStateReceiver()

    private var usbAccessoryManager: UsbAccessoryManager? = null
    private var aoaSessionJob: Job? = null

    override fun onCreate() {
        super.onCreate()
        pluginManager = WorkerPluginManager(this)
        wakeLockManager = WakeLockManager(this)
        thermalMonitor = ThermalMonitor(this).apply { start() }
        powerStateReceiver.register(this)
        WorkerNotification.createNotificationChannel(this)

        usbAccessoryManager = UsbAccessoryManager(this, this)
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            stopWorker()
            stopSelf()
            return START_NOT_STICKY
        }

        startForegroundServiceNotification()
        startTcpServer()
        usbAccessoryManager?.start()

        if (intent?.action == UsbManager.ACTION_USB_ACCESSORY_ATTACHED ||
            intent?.action == ACTION_CHECK_ACCESSORY ||
            intent?.action == ACTION_ACCESSORY_ATTACHED
        ) {
            if (intent.hasExtra(UsbManager.EXTRA_ACCESSORY)) {
                usbAccessoryManager?.handleAttachedIntent(intent)
            } else {
                usbAccessoryManager?.scanAndConnect()
            }
        }

        return START_STICKY
    }

    override fun onDestroy() {
        stopWorker()
        usbAccessoryManager?.stop()
        powerStateReceiver.unregister(this)
        thermalMonitor.stop()
        wakeLockManager.releaseAll()
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    private fun startForegroundServiceNotification() {
        val notification = WorkerNotification.buildIdleNotification(this, "Listening on 127.0.0.1:$PORT")
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            val type = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE
            } else {
                0
            }
            startForeground(WorkerNotification.NOTIFICATION_ID, notification, type)
        } else {
            startForeground(WorkerNotification.NOTIFICATION_ID, notification)
        }
        _isRunning.value = true
        _statusText.value = "Listening on 127.0.0.1:$PORT"
        log("Foreground service started on port $PORT (Power & Thermal monitors active)")
    }

    // -------------------------------------------------------------------------
    // UsbAccessoryManager.Listener implementation
    // -------------------------------------------------------------------------

    override fun onAccessoryConnected(
        accessory: UsbAccessory,
        pfd: ParcelFileDescriptor,
        inputStream: FileInputStream,
        outputStream: FileOutputStream
    ) {
        log("AOA Connected: ${accessory.model} (${accessory.manufacturer})")

        aoaSessionJob?.cancel()

        aoaSessionJob = serviceScope.launch(Dispatchers.IO) {
            _activeTransport.value = "AOA"
            _statusText.value = "Connected via USB AOA 2.0"
            WorkerNotification.updateIdle(this@WorkerService, "Connected via USB AOA 2.0")

            try {
                handleSession(
                    rawInput = inputStream,
                    rawOutput = outputStream,
                    sessionName = "AOA(${accessory.model})",
                    isCancelled = { !isActive },
                    onClose = {
                        usbAccessoryManager?.disconnect("AOA session closed")
                    }
                )
            } finally {
                if (_activeTransport.value == "AOA") {
                    _activeTransport.value = "NONE"
                    _statusText.value = "Listening on 127.0.0.1:$PORT"
                    WorkerNotification.updateIdle(this@WorkerService, "Listening on 127.0.0.1:$PORT")
                    log("AOA session ended; reverted to TCP standby")
                }
            }
        }
    }

    override fun onAccessoryDisconnected() {
        log("AOA Accessory disconnected")
        aoaSessionJob?.cancel()
        wakeLockManager.releaseAll()

        if (_activeTransport.value == "AOA") {
            _activeTransport.value = "NONE"
            _statusText.value = "Listening on 127.0.0.1:$PORT"
            WorkerNotification.updateIdle(this, "Listening on 127.0.0.1:$PORT")
        }
    }

    override fun onPermissionDenied(accessory: UsbAccessory) {
        log("AOA Permission Denied for ${accessory.model}")
        _statusText.value = "AOA Permission Denied"
    }

    // -------------------------------------------------------------------------
    // TCP Server Loop (Port 9876 for ADB socket tunnel fallback)
    // -------------------------------------------------------------------------

    private fun startTcpServer() {
        serviceScope.launch(Dispatchers.IO) {
            try {
                serverSocket = ServerSocket(PORT, 50, InetAddress.getByName("127.0.0.1"))
                log("TCP Server listening on 127.0.0.1:$PORT")

                while (isActive) {
                    val clientSocket = serverSocket?.accept() ?: break
                    val remoteAddress = clientSocket.remoteSocketAddress?.toString() ?: "unknown"
                    log("Accepted client connection from $remoteAddress")

                    launch(Dispatchers.IO) {
                        handleClient(clientSocket)
                    }
                }
            } catch (e: Exception) {
                if (isActive) {
                    log("TCP Server socket error: ${e.message}")
                }
            }
        }
    }

    private suspend fun handleClient(socket: Socket) {
        if (_activeTransport.value != "AOA") {
            _activeTransport.value = "TCP"
            _statusText.value = "Connected via TCP (Port $PORT)"
            WorkerNotification.updateIdle(this, "Connected via TCP (Port $PORT)")
        }

        try {
            handleSession(
                rawInput = socket.getInputStream(),
                rawOutput = socket.getOutputStream(),
                sessionName = "TCP(${socket.remoteSocketAddress})",
                isCancelled = { !serviceScope.isActive || socket.isClosed },
                onClose = {
                    try { socket.close() } catch (_: Exception) {}
                }
            )
        } finally {
            try { socket.close() } catch (_: Exception) {}
            if (_activeTransport.value == "TCP") {
                _activeTransport.value = "NONE"
                _statusText.value = "Listening on 127.0.0.1:$PORT"
                WorkerNotification.updateIdle(this, "Listening on 127.0.0.1:$PORT")
            }
        }
    }

    // -------------------------------------------------------------------------
    // Decoupled Transport Session Engine (Shared between AOA and TCP)
    // -------------------------------------------------------------------------

    private suspend fun handleSession(
        rawInput: InputStream,
        rawOutput: OutputStream,
        sessionName: String,
        isCancelled: () -> Boolean = { false },
        onClose: () -> Unit = {}
    ) {
        log("[$sessionName] Starting transport session")
        val dataIn = DataInputStream(BufferedInputStream(rawInput, FrameCodec.CHUNK_SIZE))
        val dataOut = DataOutputStream(BufferedOutputStream(rawOutput, FrameCodec.CHUNK_SIZE))
        val sessionJobIds = ConcurrentHashMap.newKeySet<String>()

        try {
            while (serviceScope.isActive && !isCancelled()) {
                val envelope = try {
                    FrameCodec.readEnvelope(dataIn, gson)
                } catch (e: EOFException) {
                    log("[$sessionName] Client disconnected cleanly (EOF)")
                    break
                } catch (e: IOException) {
                    log("[$sessionName] Transport I/O disconnect: ${e.message}")
                    break
                }

                val rxTime = System.currentTimeMillis()

                when (envelope.kind) {
                    MessageKind.HELLO -> {
                        log("[$sessionName] Received HELLO handshake from host")
                        val helloReply = HelloPayload(
                            agentName = "pocketbridge-android",
                            agentVersion = "0.1.0",
                            protocolVersionMin = 1,
                            protocolVersionMax = 1,
                            role = "worker"
                        )
                        val replyEnv = Envelope(
                            kind = MessageKind.HELLO,
                            payload = gson.toJsonTree(helloReply)
                        )
                        synchronized(dataOut) {
                            FrameCodec.writeEnvelope(dataOut, replyEnv, gson)
                        }
                    }

                    MessageKind.HEARTBEAT -> {
                        val profile = DeviceProfiler.collect(this@WorkerService)
                        val uptime = System.currentTimeMillis() - startTimeMs
                        val hbReply = HeartbeatPayload(
                            uptimeMs = uptime,
                            memoryUsedBytes = profile.ramTotalBytes - profile.ramAvailableBytes,
                            memoryTotalBytes = profile.ramTotalBytes,
                            batteryPercent = PowerStateReceiver.batteryPercent.value ?: profile.batteryPercent,
                            batteryCharging = PowerStateReceiver.isCharging.value ?: profile.batteryCharging,
                            temperatureCelsius = PowerStateReceiver.temperatureCelsius.value?.toDouble(),
                            thermalStatus = thermalMonitor.statusString.value
                        )
                        val replyEnv = Envelope(
                            kind = MessageKind.HEARTBEAT,
                            payload = gson.toJsonTree(hbReply)
                        )
                        synchronized(dataOut) {
                            FrameCodec.writeEnvelope(dataOut, replyEnv, gson)
                        }
                    }

                    MessageKind.BENCHMARK_ECHO -> {
                        val echoPayload = gson.fromJson(envelope.payload, BenchmarkEchoPayload::class.java)
                        val bytesToEcho = echoPayload.binarySizeBytes

                        val txTime = System.currentTimeMillis()
                        val echoReply = BenchmarkEchoReplyPayload(
                            sequence = echoPayload.sequence,
                            binarySizeBytes = bytesToEcho,
                            originalSentAtUnixMs = echoPayload.sentAtUnixMs,
                            workerReceivedAtUnixMs = rxTime,
                            workerRepliedAtUnixMs = txTime
                        )
                        val replyEnv = Envelope(
                            kind = MessageKind.BENCHMARK_ECHO_REPLY,
                            payload = gson.toJsonTree(echoReply)
                        )
                        synchronized(dataOut) {
                            FrameCodec.writeEnvelope(dataOut, replyEnv, gson)
                        }

                        if (bytesToEcho > 0) {
                            val echoedSha = FrameCodec.streamEcho(
                                input = dataIn,
                                output = dataOut,
                                totalBytes = bytesToEcho,
                                expectedSha256 = echoPayload.sha256
                            )
                            log("[$sessionName] Streamed echo of $bytesToEcho bytes (sha256=$echoedSha)")
                        }
                    }

                    MessageKind.SUBMIT_JOB -> {
                        val submit = gson.fromJson(envelope.payload, SubmitJobPayload::class.java)
                        log("[$sessionName] Received SUBMIT_JOB: id=${submit.jobId}, adapter=${submit.adapterId}")

                        val isBuiltInStandard = WorkerPluginManager.isBuiltInAdapter(submit.adapterId) ||
                            submit.adapterId == ChunkTransformEngine.ADAPTER_ID ||
                            submit.adapterId == ImageBatchEngine.ADAPTER_ID ||
                            submit.adapterId == DataAnalyticsEngine.ADAPTER_ID
                        if (!isBuiltInStandard && !pluginManager.isPluginInstalled(submit.adapterId)) {
                            val errMsg = "Plugin '${submit.adapterId}' is not installed on worker phone. Install it from host using 'pocketbridge plugin install <id>'."
                            log("[$sessionName] Job rejected: $errMsg")
                            val rej = JobRejectedPayload(submit.jobId, errMsg, "PLUGIN_NOT_INSTALLED")
                            val rejEnv = Envelope(kind = MessageKind.JOB_REJECTED, payload = gson.toJsonTree(rej))
                            synchronized(dataOut) {
                                FrameCodec.writeEnvelope(dataOut, rejEnv, gson)
                            }
                        } else {
                            sessionJobIds.add(submit.jobId)

                            when (submit.adapterId) {
                                ChunkTransformEngine.ADAPTER_ID -> {
                                    val attemptId = UUID.randomUUID().toString()
                                    val accept = JobAcceptedPayload(submit.jobId, attemptId)
                                    val acceptEnv = Envelope(kind = MessageKind.JOB_ACCEPTED, payload = gson.toJsonTree(accept))
                                    synchronized(dataOut) {
                                        FrameCodec.writeEnvelope(dataOut, acceptEnv, gson)
                                    }

                                    val started = JobStartedPayload(submit.jobId)
                                    val startedEnv = Envelope(kind = MessageKind.JOB_STARTED, payload = gson.toJsonTree(started))
                                    synchronized(dataOut) {
                                        FrameCodec.writeEnvelope(dataOut, startedEnv, gson)
                                    }

                                    val params = gson.fromJson(submit.inputParameters, ChunkTransformParams::class.java)

                                    val job = serviceScope.launch(Dispatchers.IO) {
                                        wakeLockManager.acquire(submit.jobId)
                                        try {
                                            val (sha256Hex, computeMs) = ChunkTransformEngine.execute(
                                                recordCount = params.recordCount,
                                                rounds = params.rounds,
                                                seed = params.seed,
                                                onProgress = { fraction ->
                                                    val elapsed = System.currentTimeMillis() - accept.acceptedAtUnixMs
                                                    WorkerNotification.updateProgressNotification(
                                                        this@WorkerService,
                                                        submit.adapterId,
                                                        fraction,
                                                        elapsed,
                                                        thermalMonitor.statusString.value,
                                                        PowerStateReceiver.batteryPercent.value
                                                    )
                                                    val prog = JobProgressPayload(
                                                        jobId = submit.jobId,
                                                        progressFraction = fraction,
                                                        elapsedComputeMs = elapsed
                                                    )
                                                    val progEnv = Envelope(kind = MessageKind.JOB_PROGRESS, payload = gson.toJsonTree(prog))
                                                    synchronized(dataOut) {
                                                        FrameCodec.writeEnvelope(dataOut, progEnv, gson)
                                                    }
                                                }
                                            )

                                            val manifest = ResultManifestPayload(
                                                jobId = submit.jobId,
                                                adapterId = submit.adapterId,
                                                status = "succeeded",
                                                outputSizeBytes = params.recordCount * 8,
                                                outputSha256 = sha256Hex,
                                                computeDurationMs = computeMs,
                                                recordsProcessed = params.recordCount
                                            )
                                            val manifestEnv = Envelope(kind = MessageKind.RESULT_MANIFEST, payload = gson.toJsonTree(manifest))
                                            synchronized(dataOut) {
                                                FrameCodec.writeEnvelope(dataOut, manifestEnv, gson)
                                            }
                                            log("[$sessionName] Job ${submit.jobId} (chunk_transform) finished in ${computeMs}ms (sha=$sha256Hex)")
                                        } catch (e: CancellationException) {
                                            log("[$sessionName] Job ${submit.jobId} cancelled")
                                            val cancelEnv = Envelope(kind = MessageKind.CANCELLED, payload = gson.toJsonTree(JobCancelledPayload(submit.jobId)))
                                            synchronized(dataOut) {
                                                FrameCodec.writeEnvelope(dataOut, cancelEnv, gson)
                                            }
                                        } catch (e: Exception) {
                                            log("[$sessionName] Job ${submit.jobId} failed: ${e.message}")
                                            val err = JobErrorPayload(submit.jobId, "EXECUTION_ERROR", e.message ?: "Unknown error")
                                            val errEnv = Envelope(kind = MessageKind.JOB_ERROR, payload = gson.toJsonTree(err))
                                            synchronized(dataOut) {
                                                FrameCodec.writeEnvelope(dataOut, errEnv, gson)
                                            }
                                        } finally {
                                            wakeLockManager.release(submit.jobId)
                                            WorkerNotification.updateIdle(this@WorkerService, "Listening on 127.0.0.1:$PORT")
                                            taskRuntime.unregisterJob(submit.jobId)
                                            sessionJobIds.remove(submit.jobId)
                                        }
                                    }
                                    taskRuntime.registerJob(submit.jobId, job)
                                }

                                ImageBatchEngine.ADAPTER_ID -> {
                                    val attemptId = UUID.randomUUID().toString()
                                    val accept = JobAcceptedPayload(submit.jobId, attemptId)
                                    val acceptEnv = Envelope(kind = MessageKind.JOB_ACCEPTED, payload = gson.toJsonTree(accept))
                                    synchronized(dataOut) {
                                        FrameCodec.writeEnvelope(dataOut, acceptEnv, gson)
                                    }

                                    val started = JobStartedPayload(submit.jobId)
                                    val startedEnv = Envelope(kind = MessageKind.JOB_STARTED, payload = gson.toJsonTree(started))
                                    synchronized(dataOut) {
                                        FrameCodec.writeEnvelope(dataOut, startedEnv, gson)
                                    }

                                    val params = gson.fromJson(submit.inputParameters, ImageBatchParams::class.java)

                                    val job = serviceScope.launch(Dispatchers.IO) {
                                        wakeLockManager.acquire(submit.jobId)
                                        try {
                                            val (sha256Hex, computeMs, totalBytes) = ImageBatchEngine.execute(
                                                imageCount = params.imageCount,
                                                width = params.width,
                                                height = params.height,
                                                seed = params.seed,
                                                operation = params.operation,
                                                startImageIndex = params.startImageIndex,
                                                onProgress = { fraction ->
                                                    val elapsed = System.currentTimeMillis() - accept.acceptedAtUnixMs
                                                    WorkerNotification.updateProgressNotification(
                                                        this@WorkerService,
                                                        submit.adapterId,
                                                        fraction,
                                                        elapsed,
                                                        thermalMonitor.statusString.value,
                                                        PowerStateReceiver.batteryPercent.value
                                                    )
                                                    val prog = JobProgressPayload(
                                                        jobId = submit.jobId,
                                                        progressFraction = fraction,
                                                        elapsedComputeMs = elapsed
                                                    )
                                                    val progEnv = Envelope(kind = MessageKind.JOB_PROGRESS, payload = gson.toJsonTree(prog))
                                                    synchronized(dataOut) {
                                                        FrameCodec.writeEnvelope(dataOut, progEnv, gson)
                                                    }
                                                }
                                            )

                                            val manifest = ResultManifestPayload(
                                                jobId = submit.jobId,
                                                adapterId = submit.adapterId,
                                                status = "succeeded",
                                                outputSizeBytes = totalBytes,
                                                outputSha256 = sha256Hex,
                                                computeDurationMs = computeMs,
                                                recordsProcessed = params.imageCount.toLong()
                                            )
                                            val manifestEnv = Envelope(kind = MessageKind.RESULT_MANIFEST, payload = gson.toJsonTree(manifest))
                                            synchronized(dataOut) {
                                                FrameCodec.writeEnvelope(dataOut, manifestEnv, gson)
                                            }
                                            log("[$sessionName] Job ${submit.jobId} (image_batch) finished in ${computeMs}ms (sha=$sha256Hex)")
                                        } catch (e: CancellationException) {
                                            log("[$sessionName] Job ${submit.jobId} cancelled")
                                            val cancelEnv = Envelope(kind = MessageKind.CANCELLED, payload = gson.toJsonTree(JobCancelledPayload(submit.jobId)))
                                            synchronized(dataOut) {
                                                FrameCodec.writeEnvelope(dataOut, cancelEnv, gson)
                                            }
                                        } catch (e: Exception) {
                                            log("[$sessionName] Job ${submit.jobId} failed: ${e.message}")
                                            val err = JobErrorPayload(submit.jobId, "EXECUTION_ERROR", e.message ?: "Unknown error")
                                            val errEnv = Envelope(kind = MessageKind.JOB_ERROR, payload = gson.toJsonTree(err))
                                            synchronized(dataOut) {
                                                FrameCodec.writeEnvelope(dataOut, errEnv, gson)
                                            }
                                        } finally {
                                            wakeLockManager.release(submit.jobId)
                                            WorkerNotification.updateIdle(this@WorkerService, "Listening on 127.0.0.1:$PORT")
                                            taskRuntime.unregisterJob(submit.jobId)
                                            sessionJobIds.remove(submit.jobId)
                                        }
                                    }
                                    taskRuntime.registerJob(submit.jobId, job)
                                }

                                DataAnalyticsEngine.ADAPTER_ID -> {
                                    val attemptId = UUID.randomUUID().toString()
                                    val accept = JobAcceptedPayload(submit.jobId, attemptId)
                                    val acceptEnv = Envelope(kind = MessageKind.JOB_ACCEPTED, payload = gson.toJsonTree(accept))
                                    synchronized(dataOut) {
                                        FrameCodec.writeEnvelope(dataOut, acceptEnv, gson)
                                    }

                                    val started = JobStartedPayload(submit.jobId)
                                    val startedEnv = Envelope(kind = MessageKind.JOB_STARTED, payload = gson.toJsonTree(started))
                                    synchronized(dataOut) {
                                        FrameCodec.writeEnvelope(dataOut, startedEnv, gson)
                                    }

                                    val params = gson.fromJson(submit.inputParameters, DataAnalyticsParams::class.java)

                                    val job = serviceScope.launch(Dispatchers.IO) {
                                        wakeLockManager.acquire(submit.jobId)
                                        try {
                                            val result = DataAnalyticsEngine.execute(
                                                recordCount = params.recordCount,
                                                seed = params.seed,
                                                filterMin = params.filterMin,
                                                filterMax = params.filterMax,
                                                startIndex = params.startIndex,
                                                onProgress = { fraction ->
                                                    val elapsed = System.currentTimeMillis() - accept.acceptedAtUnixMs
                                                    WorkerNotification.updateProgressNotification(
                                                        this@WorkerService,
                                                        submit.adapterId,
                                                        fraction,
                                                        elapsed,
                                                        thermalMonitor.statusString.value,
                                                        PowerStateReceiver.batteryPercent.value
                                                    )
                                                    val prog = JobProgressPayload(
                                                        jobId = submit.jobId,
                                                        progressFraction = fraction,
                                                        elapsedComputeMs = elapsed
                                                    )
                                                    val progEnv = Envelope(kind = MessageKind.JOB_PROGRESS, payload = gson.toJsonTree(prog))
                                                    synchronized(dataOut) {
                                                        FrameCodec.writeEnvelope(dataOut, progEnv, gson)
                                                    }
                                                }
                                            )

                                            val metadataJson = gson.toJsonTree(mapOf(
                                                "record_count" to params.recordCount,
                                                "records_passed" to result.totalPassed,
                                                "total_passed" to result.totalPassed,
                                                "xor_accum" to "0x%016X".format(result.xorAccum)
                                            ))

                                            val manifest = ResultManifestPayload(
                                                jobId = submit.jobId,
                                                adapterId = submit.adapterId,
                                                status = "succeeded",
                                                outputSizeBytes = result.totalPassed * 8,
                                                outputSha256 = result.sha256Hex,
                                                computeDurationMs = result.durationMs,
                                                recordsProcessed = params.recordCount,
                                                metadata = metadataJson
                                            )
                                            val manifestEnv = Envelope(kind = MessageKind.RESULT_MANIFEST, payload = gson.toJsonTree(manifest))
                                            synchronized(dataOut) {
                                                FrameCodec.writeEnvelope(dataOut, manifestEnv, gson)
                                            }
                                            log("[$sessionName] Job ${submit.jobId} (data_analytics) finished in ${result.durationMs}ms (sha=${result.sha256Hex})")
                                        } catch (e: CancellationException) {
                                            log("[$sessionName] Job ${submit.jobId} cancelled")
                                            val cancelEnv = Envelope(kind = MessageKind.CANCELLED, payload = gson.toJsonTree(JobCancelledPayload(submit.jobId)))
                                            synchronized(dataOut) {
                                                FrameCodec.writeEnvelope(dataOut, cancelEnv, gson)
                                            }
                                        } catch (e: Exception) {
                                            log("[$sessionName] Job ${submit.jobId} failed: ${e.message}")
                                            val err = JobErrorPayload(submit.jobId, "EXECUTION_ERROR", e.message ?: "Unknown error")
                                            val errEnv = Envelope(kind = MessageKind.JOB_ERROR, payload = gson.toJsonTree(err))
                                            synchronized(dataOut) {
                                                FrameCodec.writeEnvelope(dataOut, errEnv, gson)
                                            }
                                        } finally {
                                            wakeLockManager.release(submit.jobId)
                                            WorkerNotification.updateIdle(this@WorkerService, "Listening on 127.0.0.1:$PORT")
                                            taskRuntime.unregisterJob(submit.jobId)
                                            sessionJobIds.remove(submit.jobId)
                                        }
                                    }
                                    taskRuntime.registerJob(submit.jobId, job)
                                }

                                else -> {
                                    val errMsg = "Unsupported or unconfigured plugin adapter: ${submit.adapterId}"
                                    val rej = JobRejectedPayload(submit.jobId, errMsg, "UNSUPPORTED_ADAPTER")
                                    val rejEnv = Envelope(kind = MessageKind.JOB_REJECTED, payload = gson.toJsonTree(rej))
                                    synchronized(dataOut) {
                                        FrameCodec.writeEnvelope(dataOut, rejEnv, gson)
                                    }
                                    sessionJobIds.remove(submit.jobId)
                                }
                            }
                        }
                    }

                    MessageKind.CANCEL_JOB -> {
                        val cancelPayload = gson.fromJson(envelope.payload, CancelJobPayload::class.java)
                        log("[$sessionName] Received CANCEL_JOB for ${cancelPayload.jobId}")
                        taskRuntime.cancelJob(cancelPayload.jobId)
                        sessionJobIds.remove(cancelPayload.jobId)
                    }

                    MessageKind.GOODBYE -> {
                        log("[$sessionName] Client sent GOODBYE. Ending session.")
                        break
                    }

                    else -> {
                        log("[$sessionName] Unknown envelope kind: ${envelope.kind}")
                    }
                }
            }
        } catch (e: CancellationException) {
            log("[$sessionName] Session coroutine cancelled")
            throw e
        } catch (e: Exception) {
            log("[$sessionName] Session ended with error: ${e.message}")
        } finally {
            for (jobId in sessionJobIds) {
                log("[$sessionName] Cancelling active job $jobId due to session termination")
                taskRuntime.cancelJob(jobId)
                wakeLockManager.release(jobId)
            }
            sessionJobIds.clear()

            try { dataOut.flush() } catch (_: Exception) {}
            try { dataIn.close() } catch (_: Exception) {}
            try { dataOut.close() } catch (_: Exception) {}

            try {
                onClose()
            } catch (e: Exception) {
                log("[$sessionName] Error executing onClose: ${e.message}")
            }

            log("[$sessionName] Transport session teardown completed.")
        }
    }

    private fun stopWorker() {
        _isRunning.value = false
        _statusText.value = "Stopped"
        _activeTransport.value = "NONE"
        log("Stopping worker service...")
        try { serverSocket?.close() } catch (_: Exception) {}
        serviceScope.cancel()
        WorkerNotification.updateIdle(this, "Worker Stopped")
    }
}
