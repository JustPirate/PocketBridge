package com.pocketbridge.worker.usb

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.hardware.usb.UsbAccessory
import android.hardware.usb.UsbManager
import android.os.Build
import android.os.ParcelFileDescriptor
import android.util.Log
import androidx.core.content.ContextCompat
import java.io.FileInputStream
import java.io.FileOutputStream
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Manages the Android Open Accessory (AOA 2.0) lifecycle, dynamic permission
 * negotiations, stream instantiation, and disconnect event handling.
 */
class UsbAccessoryManager(
    private val context: Context,
    private val listener: Listener
) {
    interface Listener {
        fun onAccessoryConnected(
            accessory: UsbAccessory,
            pfd: ParcelFileDescriptor,
            inputStream: FileInputStream,
            outputStream: FileOutputStream
        )
        fun onAccessoryDisconnected()
        fun onPermissionDenied(accessory: UsbAccessory)
    }

    companion object {
        private const val TAG = "UsbAccessoryManager"
        const val ACTION_USB_PERMISSION = "com.pocketbridge.worker.USB_PERMISSION"

        // Authoritative AOA accessory descriptor matching constants
        const val MATCH_MANUFACTURER = "PocketBridge"
        const val MATCH_MODEL = "PocketBridge Worker"
        const val MATCH_MODEL_ALT = "PocketBridge-Host"
        const val MATCH_VERSION = "1.0"
    }

    private val usbManager: UsbManager =
        context.getSystemService(Context.USB_SERVICE) as UsbManager

    private var activeAccessory: UsbAccessory? = null
    private var activePfd: ParcelFileDescriptor? = null
    private var activeInputStream: FileInputStream? = null
    private var activeOutputStream: FileOutputStream? = null

    private val isConnected = AtomicBoolean(false)
    private val isReceiverRegistered = AtomicBoolean(false)
    private val detachedByBroadcast = AtomicBoolean(false)

    private val usbReceiver = object : BroadcastReceiver() {
        override fun onReceive(ctx: Context?, intent: Intent?) {
            if (intent == null) return
            val action = intent.action

            when (action) {
                ACTION_USB_PERMISSION -> {
                    val accessory = getAccessoryExtra(intent)
                    val granted = intent.getBooleanExtra(UsbManager.EXTRA_PERMISSION_GRANTED, false)
                    Log.i(TAG, "USB Permission broadcast received: granted=$granted, accessory=$accessory")

                    if (accessory != null) {
                        if (granted) {
                            openAccessoryInternal(accessory)
                        } else {
                            Log.w(TAG, "USB permission denied by user for accessory: ${accessory.description}")
                            listener.onPermissionDenied(accessory)
                        }
                    }
                }

                UsbManager.ACTION_USB_ACCESSORY_DETACHED -> {
                    val accessory = getAccessoryExtra(intent)
                    Log.i(TAG, "USB Accessory detached broadcast received: $accessory")
                    if (accessory != null && (activeAccessory == null || matches(accessory))) {
                        detachedByBroadcast.set(true)
                        disconnect("Detached broadcast received")
                    } else if (accessory == null && isConnected.get()) {
                        detachedByBroadcast.set(true)
                        disconnect("Detached broadcast received with null accessory")
                    }
                }
            }
        }
    }

    /**
     * Registers the broadcast receiver for permission callbacks and detach events,
     * and scans for currently attached accessories.
     */
    @Synchronized
    fun start() {
        registerReceiver()
        scanAndConnect()
    }

    /**
     * Unregisters broadcast listeners and cleanly disconnects any active accessory.
     */
    @Synchronized
    fun stop() {
        unregisterReceiver()
        disconnect("Manager stopped")
    }

    /**
     * Scans currently connected accessories from UsbManager and connects to a matching device.
     */
    @Synchronized
    fun scanAndConnect() {
        if (isConnected.get()) {
            Log.d(TAG, "Already connected to an accessory; skipping scan.")
            return
        }

        val accessories = usbManager.accessoryList
        if (accessories.isNullOrEmpty()) {
            Log.d(TAG, "No USB accessories detected in accessoryList")
            return
        }

        Log.i(TAG, "Discovered ${accessories.size} USB accessories attached")
        for (acc in accessories) {
            Log.d(TAG, "Accessory found: mfg='${acc.manufacturer}', model='${acc.model}', ver='${acc.version}'")
            if (matches(acc)) {
                connect(acc)
                return
            }
        }
        Log.w(TAG, "No attached accessory matched PocketBridge filter")
    }

    /**
     * Handles an ACTION_USB_ACCESSORY_ATTACHED intent forwarded from MainActivity or WorkerService.
     */
    @Synchronized
    fun handleAttachedIntent(intent: Intent) {
        val accessory = getAccessoryExtra(intent) ?: return
        Log.i(TAG, "Handling attached intent for accessory: $accessory")
        if (matches(accessory)) {
            detachedByBroadcast.set(false)
            connect(accessory)
        }
    }

    /**
     * Returns true if UsbManager currently reports at least one attached matching AOA accessory.
     */
    fun hasAttachedMatchingAccessory(): Boolean {
        return try {
            usbManager.accessoryList?.any { matches(it) } == true
        } catch (e: Exception) {
            Log.w(TAG, "Error inspecting accessoryList: ${e.message}")
            false
        }
    }

    fun wasDetachedByBroadcast(): Boolean = detachedByBroadcast.get()

    /**
     * Connects to the specified accessory. If permission is needed, initiates dynamic request.
     */
    @Synchronized
    fun connect(accessory: UsbAccessory) {
        if (usbManager.hasPermission(accessory)) {
            Log.i(TAG, "Permission already granted for accessory: ${accessory.model}")
            openAccessoryInternal(accessory)
        } else {
            Log.i(TAG, "Requesting permission for accessory: ${accessory.model}")
            requestPermission(accessory)
        }
    }

    private fun requestPermission(accessory: UsbAccessory) {
        val permissionIntent = Intent(ACTION_USB_PERMISSION).apply {
            setPackage(context.packageName)
        }

        val flags = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            PendingIntent.FLAG_MUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        } else {
            PendingIntent.FLAG_UPDATE_CURRENT
        }

        val pendingIntent = PendingIntent.getBroadcast(
            context,
            0,
            permissionIntent,
            flags
        )
        usbManager.requestPermission(accessory, pendingIntent)
    }

    @Synchronized
    private fun openAccessoryInternal(accessory: UsbAccessory) {
        detachedByBroadcast.set(false)
        if (isConnected.get()) {
            disconnect("Reopening accessory")
        }

        var openedPfd: ParcelFileDescriptor? = null
        try {
            val pfd = usbManager.openAccessory(accessory)
            if (pfd == null) {
                Log.e(TAG, "usbManager.openAccessory returned null for accessory: $accessory")
                return
            }
            openedPfd = pfd

            val fd = pfd.fileDescriptor
            val inStream = FileInputStream(fd)
            val outStream = FileOutputStream(fd)

            activeAccessory = accessory
            activePfd = pfd
            activeInputStream = inStream
            activeOutputStream = outStream
            isConnected.set(true)

            Log.i(TAG, "Successfully opened AOA accessory (fd=${pfd.fd}). Notifying listener.")
            listener.onAccessoryConnected(accessory, pfd, inStream, outStream)

        } catch (e: Exception) {
            Log.e(TAG, "Failed to open accessory ParcelFileDescriptor: ${e.message}", e)
            if (openedPfd != null && activePfd !== openedPfd) {
                try {
                    openedPfd.close()
                } catch (_: Exception) {
                }
            }
            disconnect("Open failed: ${e.message}")
        }
    }

    /**
     * Disconnects only if [pfd] is still the active ParcelFileDescriptor instance.
     * Prevents an older cancelled session from closing a newly opened AOA descriptor.
     */
    @Synchronized
    fun disconnectIfMatch(pfd: ParcelFileDescriptor, reason: String = "AOA session closed"): Boolean {
        if (activePfd !== pfd) {
            Log.d(TAG, "Ignoring disconnectIfMatch($reason): stale PFD (active=${activePfd != null})")
            return false
        }
        disconnect(reason)
        return true
    }

    /**
     * Idempotently tears down the active AOA connection, closes streams and descriptors,
     * and notifies the listener.
     */
    @Synchronized
    fun disconnect(reason: String = "Normal disconnect") {
        if (!isConnected.compareAndSet(true, false)) {
            return
        }

        Log.i(TAG, "Disconnecting AOA accessory (Reason: $reason)...")

        try {
            activeInputStream?.close()
        } catch (e: Exception) {
            Log.w(TAG, "Error closing activeInputStream: ${e.message}")
        }
        activeInputStream = null

        try {
            activeOutputStream?.close()
        } catch (e: Exception) {
            Log.w(TAG, "Error closing activeOutputStream: ${e.message}")
        }
        activeOutputStream = null

        try {
            activePfd?.close()
        } catch (e: Exception) {
            Log.w(TAG, "Error closing activePfd: ${e.message}")
        }
        activePfd = null
        activeAccessory = null

        listener.onAccessoryDisconnected()
    }

    private fun registerReceiver() {
        if (isReceiverRegistered.compareAndSet(false, true)) {
            val filter = IntentFilter().apply {
                addAction(ACTION_USB_PERMISSION)
                addAction(UsbManager.ACTION_USB_ACCESSORY_DETACHED)
            }

            ContextCompat.registerReceiver(
                context,
                usbReceiver,
                filter,
                ContextCompat.RECEIVER_NOT_EXPORTED
            )
            Log.d(TAG, "USB BroadcastReceiver registered successfully with RECEIVER_NOT_EXPORTED")
        }
    }

    private fun unregisterReceiver() {
        if (isReceiverRegistered.compareAndSet(true, false)) {
            try {
                context.unregisterReceiver(usbReceiver)
                Log.d(TAG, "USB BroadcastReceiver unregistered")
            } catch (e: Exception) {
                Log.w(TAG, "Error unregistering USB receiver: ${e.message}")
            }
        }
    }

    fun matches(accessory: UsbAccessory): Boolean {
        val mfgMatch = accessory.manufacturer.equals(MATCH_MANUFACTURER, ignoreCase = true)
        val modelMatch = accessory.model.equals(MATCH_MODEL, ignoreCase = true) ||
                accessory.model.equals(MATCH_MODEL_ALT, ignoreCase = true)
        return mfgMatch && modelMatch
    }

    @Suppress("DEPRECATION")
    private fun getAccessoryExtra(intent: Intent): UsbAccessory? {
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            intent.getParcelableExtra(UsbManager.EXTRA_ACCESSORY, UsbAccessory::class.java)
        } else {
            intent.getParcelableExtra(UsbManager.EXTRA_ACCESSORY)
        }
    }
}
