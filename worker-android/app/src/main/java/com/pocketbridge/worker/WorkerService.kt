package com.pocketbridge.worker

import android.app.Service
import android.content.Intent
import android.content.pm.ServiceInfo
import android.hardware.usb.UsbAccessory
import android.hardware.usb.UsbManager
import android.os.Build
import android.os.IBinder
import android.os.ParcelFileDescriptor
import android.util.Log
import com.pocketbridge.worker.network.LanDiscoveryManager
import com.pocketbridge.worker.plugin.WorkerPluginManager
import com.pocketbridge.worker.profiler.DeviceProfiler
import com.pocketbridge.worker.profiler.ThermalMonitor
import com.pocketbridge.worker.protocol.HeartbeatPayload
import com.pocketbridge.worker.receiver.PowerStateReceiver
import com.pocketbridge.worker.runtime.AndroidMediaCodecBackend
import com.pocketbridge.worker.runtime.AndroidWebViewBackend
import com.pocketbridge.worker.runtime.ProcessRpcServerBackend
import com.pocketbridge.worker.runtime.TaskRuntime
import com.pocketbridge.worker.security.AndroidKeyStorePeerStore
import com.pocketbridge.worker.security.WorkerAuthManager
import com.pocketbridge.worker.service.WakeLockManager
import com.pocketbridge.worker.service.WorkerNotification
import com.pocketbridge.worker.service.WorkerSessionHandler
import com.pocketbridge.worker.usb.UsbAccessoryManager
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import java.io.FileInputStream
import java.io.FileOutputStream
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.ServerSocket
import java.net.Socket
import java.util.concurrent.atomic.AtomicInteger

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
        const val ACTION_PAUSE = "com.pocketbridge.worker.PAUSE"
        const val ACTION_RESUME = "com.pocketbridge.worker.RESUME"
        const val ACTION_TOGGLE_LAN = "com.pocketbridge.worker.TOGGLE_LAN"
        const val ACTION_REGENERATE_PAIR_CODE = "com.pocketbridge.worker.REGENERATE_PAIR_CODE"

        private const val AOA_NORMAL_SESSION_MIN_MS = 500L
        private const val AOA_NORMAL_RESCAN_DELAY_MS = 150L
        private const val AOA_RAPID_RESCAN_BASE_DELAY_MS = 300L
        private const val AOA_MAX_RAPID_RETRIES = 5

        private val _isRunning = MutableStateFlow(false)
        val isRunning: StateFlow<Boolean> = _isRunning

        private val _statusText = MutableStateFlow("Stopped")
        val statusText: StateFlow<String> = _statusText

        private val _activeTransport = MutableStateFlow("NONE")
        val activeTransport: StateFlow<String> = _activeTransport

        private val _isPaused = MutableStateFlow(false)
        val isPaused: StateFlow<Boolean> = _isPaused

        private val _isLanEnabled = MutableStateFlow(false)
        val isLanEnabled: StateFlow<Boolean> = _isLanEnabled

        private val _pairingCode = MutableStateFlow("------")
        val pairingCode: StateFlow<String> = _pairingCode

        private val _lanAddresses = MutableStateFlow<List<String>>(emptyList())
        val lanAddresses: StateFlow<List<String>> = _lanAddresses

        private val _pairedClientCount = MutableStateFlow(0)
        val pairedClientCount: StateFlow<Int> = _pairedClientCount

        private val _workerId = MutableStateFlow("")
        val workerId: StateFlow<String> = _workerId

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
    private val taskRuntime = TaskRuntime()
    private val rpcBackend = ProcessRpcServerBackend()
    private var serverSocket: ServerSocket? = null
    private var tcpAcceptJob: Job? = null
    private val activeTcpClients = AtomicInteger(0)
    private val startTimeMs = System.currentTimeMillis()

    private lateinit var wakeLockManager: WakeLockManager
    private lateinit var thermalMonitor: ThermalMonitor
    private lateinit var pluginManager: WorkerPluginManager
    private lateinit var authManager: WorkerAuthManager
    private lateinit var lanDiscoveryManager: LanDiscoveryManager
    private lateinit var sessionHandler: WorkerSessionHandler
    private val powerStateReceiver = PowerStateReceiver()

    private var usbAccessoryManager: UsbAccessoryManager? = null
    @Volatile
    private var aoaSessionJob: Job? = null
    @Volatile
    private var aoaRescanJob: Job? = null
    private val aoaRapidRetryCount = AtomicInteger(0)

    override fun onCreate() {
        super.onCreate()
        pluginManager = WorkerPluginManager(this)
        wakeLockManager = WakeLockManager(this)
        thermalMonitor = ThermalMonitor(this).apply { start() }
        powerStateReceiver.register(this)
        WorkerNotification.createNotificationChannel(this)

        authManager = WorkerAuthManager(AndroidKeyStorePeerStore(this))
        _workerId.value = authManager.workerId
        _pairingCode.value = authManager.getActivePairingCode()
        _pairedClientCount.value = authManager.pairedClientCount()

        serviceScope.launch {
            authManager.pairingCodeFlow.collect { code ->
                _pairingCode.value = code
            }
        }
        serviceScope.launch {
            authManager.pairedClientCountFlow.collect { count ->
                _pairedClientCount.value = count
            }
        }

        lanDiscoveryManager = LanDiscoveryManager(this)
        serviceScope.launch {
            lanDiscoveryManager.lanAddresses.collect { addrs ->
                _lanAddresses.value = addrs
            }
        }

        sessionHandler = WorkerSessionHandler(
            authManager = authManager,
            pluginManager = pluginManager,
            taskRuntime = taskRuntime,
            rpcBackend = rpcBackend,
            webRendererBackend = AndroidWebViewBackend(this),
            mediaCodecBackend = AndroidMediaCodecBackend(),
            nativeLibDir = applicationInfo.nativeLibraryDir,
            requireAuth = true,
            agentVersion = BuildConfig.VERSION_NAME,
            isPausedProvider = { _isPaused.value },
            heartbeatProvider = { buildHeartbeat() },
            onWakeLockAcquire = { jobId -> wakeLockManager.acquire(jobId) },
            onWakeLockRelease = { jobId -> wakeLockManager.release(jobId) },
            onProgressNotification = { adapterId, fraction, elapsed ->
                WorkerNotification.updateProgressNotification(
                    this@WorkerService,
                    adapterId,
                    fraction,
                    elapsed,
                    thermalMonitor.statusString.value,
                    PowerStateReceiver.batteryPercent.value
                )
            },
            onIdleNotification = {
                WorkerNotification.updateIdle(this@WorkerService, currentStandbyStatus())
            },
            onLog = { msg -> log(msg) }
        )

        usbAccessoryManager = UsbAccessoryManager(this, this)
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_STOP -> {
                stopWorker()
                stopSelf()
                return START_NOT_STICKY
            }

            ACTION_PAUSE -> {
                _isPaused.value = true
                val status = currentStandbyStatus()
                _statusText.value = status
                WorkerNotification.updateIdle(this, status)
                log("Worker compute PAUSED by user (heartbeats remain active)")
                return START_STICKY
            }

            ACTION_RESUME -> {
                _isPaused.value = false
                val status = currentStandbyStatus()
                _statusText.value = status
                WorkerNotification.updateIdle(this, status)
                log("Worker compute RESUMED by user")
                return START_STICKY
            }

            ACTION_REGENERATE_PAIR_CODE -> {
                val newCode = authManager.regeneratePairingCode()
                _pairingCode.value = newCode
                log("Generated new pairing code (15s rotation grace active)")
                return START_STICKY
            }

            ACTION_TOGGLE_LAN -> {
                val nextLan = !_isLanEnabled.value
                _isLanEnabled.value = nextLan
                if (nextLan) {
                    lanDiscoveryManager.startAdvertising(PORT, authManager.workerId)
                    log("LAN pairing enabled: advertising _pocketbridge._tcp. on 0.0.0.0:$PORT")
                } else {
                    lanDiscoveryManager.stopAdvertising()
                    log("LAN pairing disabled: binding 127.0.0.1:$PORT only")
                }
                if (_isRunning.value) {
                    restartTcpServer()
                }
                return START_STICKY
            }
        }

        startForegroundServiceNotification()
        if (tcpAcceptJob == null || tcpAcceptJob?.isActive != true) {
            restartTcpServer()
        }
        if (_isLanEnabled.value && !lanDiscoveryManager.isAdvertising()) {
            lanDiscoveryManager.startAdvertising(PORT, authManager.workerId)
            log("LAN pairing active: advertising _pocketbridge._tcp. on 0.0.0.0:$PORT")
        }
        usbAccessoryManager?.start()

        if (intent?.action == UsbManager.ACTION_USB_ACCESSORY_ATTACHED ||
            intent?.action == ACTION_CHECK_ACCESSORY ||
            intent?.action == ACTION_ACCESSORY_ATTACHED
        ) {
            aoaRapidRetryCount.set(0)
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
        lanDiscoveryManager.stopAdvertising()
        rpcBackend.stop()
        powerStateReceiver.unregister(this)
        thermalMonitor.stop()
        wakeLockManager.releaseAll()
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    private fun buildHeartbeat(): HeartbeatPayload {
        val profile = DeviceProfiler.collect(this@WorkerService)
        val uptime = System.currentTimeMillis() - startTimeMs
        return HeartbeatPayload(
            uptimeMs = uptime,
            memoryUsedBytes = profile.ramTotalBytes - profile.ramAvailableBytes,
            memoryTotalBytes = profile.ramTotalBytes,
            batteryPercent = PowerStateReceiver.batteryPercent.value ?: profile.batteryPercent,
            batteryCharging = PowerStateReceiver.isCharging.value ?: profile.batteryCharging,
            temperatureCelsius = PowerStateReceiver.temperatureCelsius.value?.toDouble(),
            thermalStatus = thermalMonitor.statusString.value
        )
    }

    private fun bindAddressString(): String = if (_isLanEnabled.value) "0.0.0.0" else "127.0.0.1"

    private fun currentStandbyStatus(): String {
        val base = when (_activeTransport.value) {
            "AOA" -> "Connected via USB AOA 2.0"
            "TCP" -> "Connected via TCP (Port $PORT)"
            else -> "Listening on ${bindAddressString()}:$PORT"
        }
        return if (_isPaused.value) "$base [PAUSED]" else base
    }

    private fun startForegroundServiceNotification() {
        val standby = currentStandbyStatus()
        val notification = WorkerNotification.buildIdleNotification(this, standby)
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
        _statusText.value = standby
        lanDiscoveryManager.refreshAddresses()
        log("Foreground service started v${BuildConfig.VERSION_NAME} (${getString(R.string.service_running)}) on ${bindAddressString()}:$PORT")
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
        aoaRescanJob?.cancel()
        aoaRescanJob = null
        val previousJob = aoaSessionJob
        val sessionStartMs = System.currentTimeMillis()
        var closedFromOnClose = false

        lateinit var currentJob: Job
        currentJob = serviceScope.launch(Dispatchers.IO, start = CoroutineStart.LAZY) {
            _activeTransport.value = "AOA"
            val status = currentStandbyStatus()
            _statusText.value = status
            WorkerNotification.updateIdle(this@WorkerService, status)

            try {
                sessionHandler.handleSession(
                    rawInput = inputStream,
                    rawOutput = outputStream,
                    sessionName = "AOA(${accessory.model})",
                    scope = this,
                    isCancelled = { !isActive },
                    onClose = {
                        closedFromOnClose = true
                        usbAccessoryManager?.disconnectIfMatch(pfd, "AOA session closed")
                    }
                )
            } finally {
                val isCurrentSession = (aoaSessionJob === currentJob)
                if (isCurrentSession) {
                    aoaSessionJob = null
                    if (_activeTransport.value == "AOA") {
                        _activeTransport.value = if (activeTcpClients.get() > 0) "TCP" else "NONE"
                        val nextStatus = currentStandbyStatus()
                        _statusText.value = nextStatus
                        WorkerNotification.updateIdle(this@WorkerService, nextStatus)
                        log("AOA session ended; reverted to ${if (activeTcpClients.get() > 0) "TCP" else "TCP standby"}")
                    }
                }

                val detachedByBroadcast = usbAccessoryManager?.wasDetachedByBroadcast() == true
                val shouldRescan = isCurrentSession &&
                    _isRunning.value &&
                    serviceScope.isActive &&
                    !detachedByBroadcast &&
                    (closedFromOnClose || isActive) &&
                    usbAccessoryManager?.hasAttachedMatchingAccessory() == true

                if (shouldRescan) {
                    val sessionDurationMs = System.currentTimeMillis() - sessionStartMs
                    val delayMs = if (sessionDurationMs >= AOA_NORMAL_SESSION_MIN_MS) {
                        aoaRapidRetryCount.set(0)
                        AOA_NORMAL_RESCAN_DELAY_MS
                    } else {
                        val attempt = aoaRapidRetryCount.incrementAndGet()
                        if (attempt > AOA_MAX_RAPID_RETRIES) {
                            log("AOA rapid reconnect limit ($AOA_MAX_RAPID_RETRIES) reached; stopping auto-rescan")
                            null
                        } else {
                            AOA_RAPID_RESCAN_BASE_DELAY_MS shl (attempt - 1)
                        }
                    }

                    if (delayMs != null) {
                        aoaRescanJob?.cancel()
                        aoaRescanJob = serviceScope.launch(Dispatchers.IO) {
                            delay(delayMs)
                            if (isActive &&
                                _isRunning.value &&
                                usbAccessoryManager?.wasDetachedByBroadcast() != true &&
                                usbAccessoryManager?.hasAttachedMatchingAccessory() == true
                            ) {
                                log("Re-scanning AOA accessory after session end (delay=${delayMs}ms)")
                                usbAccessoryManager?.scanAndConnect()
                            }
                        }
                    }
                }
            }
        }

        aoaSessionJob = currentJob
        previousJob?.cancel()
        currentJob.start()
    }

    override fun onAccessoryDisconnected() {
        log("AOA Accessory disconnected")
        aoaSessionJob?.cancel()
        if (usbAccessoryManager?.wasDetachedByBroadcast() == true) {
            aoaRescanJob?.cancel()
            aoaRescanJob = null
            aoaRapidRetryCount.set(0)
        }
        wakeLockManager.releaseAll()

        if (_activeTransport.value == "AOA") {
            _activeTransport.value = if (activeTcpClients.get() > 0) "TCP" else "NONE"
            val status = currentStandbyStatus()
            _statusText.value = status
            WorkerNotification.updateIdle(this, status)
        }
    }

    override fun onPermissionDenied(accessory: UsbAccessory) {
        log("AOA Permission Denied for ${accessory.model}")
        _statusText.value = "AOA Permission Denied"
    }

    // -------------------------------------------------------------------------
    // TCP Server Loop (127.0.0.1:9876 or 0.0.0.0:9876 when LAN enabled)
    // -------------------------------------------------------------------------

    @Synchronized
    private fun restartTcpServer() {
        tcpAcceptJob?.cancel()
        try {
            serverSocket?.close()
        } catch (_: Exception) {
        }
        serverSocket = null

        val bindIp = bindAddressString()
        if (_isRunning.value) {
            val status = currentStandbyStatus()
            _statusText.value = status
            WorkerNotification.updateIdle(this, status)
        }

        tcpAcceptJob = serviceScope.launch(Dispatchers.IO) {
            try {
                val ss = ServerSocket().apply {
                    reuseAddress = true
                    bind(InetSocketAddress(InetAddress.getByName(bindIp), PORT), 50)
                }
                serverSocket = ss
                log("TCP Server listening on $bindIp:$PORT")

                while (isActive && !ss.isClosed) {
                    val clientSocket = ss.accept()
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
        activeTcpClients.incrementAndGet()
        if (_activeTransport.value != "AOA") {
            _activeTransport.value = "TCP"
            val status = currentStandbyStatus()
            _statusText.value = status
            WorkerNotification.updateIdle(this, status)
        }

        try {
            sessionHandler.handleSession(
                rawInput = socket.getInputStream(),
                rawOutput = socket.getOutputStream(),
                sessionName = "TCP(${socket.remoteSocketAddress})",
                scope = serviceScope,
                isCancelled = { !serviceScope.isActive || socket.isClosed },
                onClose = {
                    try { socket.close() } catch (_: Exception) {}
                }
            )
        } finally {
            try { socket.close() } catch (_: Exception) {}
            val remaining = activeTcpClients.decrementAndGet().coerceAtLeast(0)
            if (remaining == 0 && _isRunning.value && _activeTransport.value == "TCP") {
                _activeTransport.value = "NONE"
                val status = currentStandbyStatus()
                _statusText.value = status
                WorkerNotification.updateIdle(this, status)
            }
        }
    }

    private fun stopWorker() {
        _isRunning.value = false
        _statusText.value = "Stopped"
        _activeTransport.value = "NONE"
        log("Stopping worker service...")
        aoaRescanJob?.cancel()
        aoaRescanJob = null
        aoaSessionJob?.cancel()
        aoaSessionJob = null
        aoaRapidRetryCount.set(0)
        lanDiscoveryManager.stopAdvertising()
        rpcBackend.stop()
        tcpAcceptJob?.cancel()
        try { serverSocket?.close() } catch (_: Exception) {}
        serverSocket = null
        serviceScope.cancel()
        WorkerNotification.updateIdle(this, "Worker Stopped")
    }
}
