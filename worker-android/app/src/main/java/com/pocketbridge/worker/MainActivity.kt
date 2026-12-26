package com.pocketbridge.worker

import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.PowerManager
import android.provider.Settings
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.pocketbridge.worker.profiler.DeviceProfile
import com.pocketbridge.worker.profiler.DeviceProfiler
import com.pocketbridge.worker.profiler.ThermalMonitor
import com.pocketbridge.worker.receiver.PowerStateReceiver
import kotlinx.coroutines.delay
import java.util.Locale

class MainActivity : ComponentActivity() {

    private fun dispatchServiceAction(actionName: String) {
        val intent = Intent(this, WorkerService::class.java).apply {
            action = actionName
        }
        if (actionName == WorkerService.ACTION_START && Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            startForegroundService(intent)
        } else {
            startService(intent)
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        // Automatically start the worker service on launch if not already running
        if (!WorkerService.isRunning.value) {
            dispatchServiceAction(WorkerService.ACTION_START)
        }

        if (intent?.action == android.hardware.usb.UsbManager.ACTION_USB_ACCESSORY_ATTACHED) {
            val checkIntent = Intent(this, WorkerService::class.java).apply {
                action = WorkerService.ACTION_CHECK_ACCESSORY
                intent.extras?.let { putExtras(it) }
            }
            startService(checkIntent)
        }

        // Request exemption from battery optimizations for uninterrupted background compute
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            val pm = getSystemService(PowerManager::class.java)
            if (pm != null && !pm.isIgnoringBatteryOptimizations(packageName)) {
                try {
                    val optIntent = Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS).apply {
                        data = Uri.parse("package:$packageName")
                    }
                    startActivity(optIntent)
                } catch (e: Exception) {
                    android.util.Log.w("MainActivity", "Cannot request battery optimization: ${e.message}")
                }
            }
        }

        setContent {
            MaterialTheme {
                Surface(
                    modifier = Modifier.fillMaxSize(),
                    color = MaterialTheme.colorScheme.background
                ) {
                    val isRunning by WorkerService.isRunning.collectAsState()
                    val isPaused by WorkerService.isPaused.collectAsState()
                    val isLanEnabled by WorkerService.isLanEnabled.collectAsState()
                    val statusText by WorkerService.statusText.collectAsState()
                    val activeTransport by WorkerService.activeTransport.collectAsState()
                    val pairingCode by WorkerService.pairingCode.collectAsState()
                    val lanAddresses by WorkerService.lanAddresses.collectAsState()
                    val pairedClientCount by WorkerService.pairedClientCount.collectAsState()
                    val workerId by WorkerService.workerId.collectAsState()
                    val logs by WorkerService.recentLog.collectAsState()

                    val batteryPercent by PowerStateReceiver.batteryPercent.collectAsState()
                    val isCharging by PowerStateReceiver.isCharging.collectAsState()
                    val temperatureCelsius by PowerStateReceiver.temperatureCelsius.collectAsState()

                    val thermalMonitor = remember { ThermalMonitor(this@MainActivity) }
                    DisposableEffect(thermalMonitor) {
                        thermalMonitor.start()
                        onDispose { thermalMonitor.stop() }
                    }
                    val thermalStatus by thermalMonitor.statusString.collectAsState()

                    var profile by remember { mutableStateOf(DeviceProfiler.collect(this@MainActivity)) }
                    LaunchedEffect(Unit) {
                        while (true) {
                            profile = DeviceProfiler.collect(this@MainActivity)
                            delay(2000L)
                        }
                    }

                    val clipboard = LocalClipboardManager.current

                    WorkerScreen(
                        isRunning = isRunning,
                        isPaused = isPaused,
                        isLanEnabled = isLanEnabled,
                        statusText = statusText,
                        activeTransport = activeTransport,
                        pairingCode = pairingCode,
                        lanAddresses = lanAddresses,
                        pairedClientCount = pairedClientCount,
                        workerId = workerId,
                        batteryPercent = batteryPercent ?: profile.batteryPercent,
                        isCharging = isCharging ?: profile.batteryCharging,
                        temperatureCelsius = temperatureCelsius,
                        thermalStatus = thermalStatus,
                        profile = profile,
                        logs = logs,
                        onToggleService = {
                            if (isRunning) {
                                dispatchServiceAction(WorkerService.ACTION_STOP)
                            } else {
                                dispatchServiceAction(WorkerService.ACTION_START)
                            }
                        },
                        onTogglePause = {
                            if (isPaused) {
                                dispatchServiceAction(WorkerService.ACTION_RESUME)
                            } else {
                                dispatchServiceAction(WorkerService.ACTION_PAUSE)
                            }
                        },
                        onToggleLan = {
                            dispatchServiceAction(WorkerService.ACTION_TOGGLE_LAN)
                        },
                        onRegeneratePairCode = {
                            dispatchServiceAction(WorkerService.ACTION_REGENERATE_PAIR_CODE)
                        },
                        onCopyPairUri = { uri ->
                            clipboard.setText(AnnotatedString(uri))
                            Toast.makeText(this@MainActivity, "Copied pairing URI", Toast.LENGTH_SHORT).show()
                        }
                    )
                }
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        if (intent.action == android.hardware.usb.UsbManager.ACTION_USB_ACCESSORY_ATTACHED) {
            val checkIntent = Intent(this, WorkerService::class.java).apply {
                action = WorkerService.ACTION_CHECK_ACCESSORY
                intent.extras?.let { putExtras(it) }
            }
            startService(checkIntent)
        }
    }
}

@Composable
fun WorkerScreen(
    isRunning: Boolean,
    isPaused: Boolean,
    isLanEnabled: Boolean,
    statusText: String,
    activeTransport: String,
    pairingCode: String,
    lanAddresses: List<String>,
    pairedClientCount: Int,
    workerId: String,
    batteryPercent: Int?,
    isCharging: Boolean?,
    temperatureCelsius: Float?,
    thermalStatus: String,
    profile: DeviceProfile,
    logs: List<String>,
    onToggleService: () -> Unit,
    onTogglePause: () -> Unit,
    onToggleLan: () -> Unit,
    onRegeneratePairCode: () -> Unit,
    onCopyPairUri: (String) -> Unit
) {
    val primaryHost = if (isLanEnabled && lanAddresses.isNotEmpty()) {
        lanAddresses.first()
    } else {
        "127.0.0.1"
    }
    val pairUri = "pocketbridge://pair?host=$primaryHost&port=${WorkerService.PORT}&code=$pairingCode&id=$workerId"

    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(16.dp)
    ) {
        // App Title
        Text(
            text = "PocketBridge Worker",
            fontSize = 24.sp,
            fontWeight = FontWeight.Bold,
            color = MaterialTheme.colorScheme.primary
        )
        Text(
            text = "Android Compute & Inference Agent (v${BuildConfig.VERSION_NAME})",
            fontSize = 14.sp,
            color = Color.Gray
        )

        Spacer(modifier = Modifier.height(14.dp))

        // Status Card
        val statusBg = when {
            !isRunning -> Color(0xFFFFEBEE)
            isPaused -> Color(0xFFFFF8E1)
            else -> Color(0xFFE8F5E9)
        }
        val statusFg = when {
            !isRunning -> Color(0xFFC62828)
            isPaused -> Color(0xFFEF6C00)
            else -> Color(0xFF2E7D32)
        }
        val statusLabel = when {
            !isRunning -> "SERVICE STOPPED"
            isPaused -> "COMPUTE PAUSED"
            else -> "SERVICE RUNNING"
        }

        Card(
            modifier = Modifier.fillMaxWidth(),
            shape = RoundedCornerShape(12.dp),
            colors = CardDefaults.cardColors(containerColor = statusBg)
        ) {
            Column(modifier = Modifier.padding(16.dp)) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                    modifier = Modifier.fillMaxWidth()
                ) {
                    Text(
                        text = statusLabel,
                        fontWeight = FontWeight.Bold,
                        color = statusFg
                    )
                    Box(
                        modifier = Modifier
                            .background(color = statusFg, shape = RoundedCornerShape(4.dp))
                            .padding(horizontal = 8.dp, vertical = 4.dp)
                    ) {
                        Text(
                            text = "Port ${WorkerService.PORT}",
                            color = Color.White,
                            fontSize = 12.sp,
                            fontWeight = FontWeight.Bold
                        )
                    }
                }
                Spacer(modifier = Modifier.height(8.dp))
                Text(text = statusText, fontSize = 14.sp, color = Color.DarkGray)
                Spacer(modifier = Modifier.height(4.dp))
                Text(
                    text = "USB AOA: ${if (activeTransport == "AOA") "Connected" else "Standby"} • Paired Clients: $pairedClientCount",
                    fontSize = 12.sp,
                    color = Color.DarkGray
                )
            }
        }

        Spacer(modifier = Modifier.height(12.dp))

        // Service + Pause/Resume Controls
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            Button(
                onClick = onToggleService,
                modifier = Modifier.weight(1f),
                colors = ButtonDefaults.buttonColors(
                    containerColor = if (isRunning) Color(0xFFD32F2F) else Color(0xFF1976D2)
                ),
                shape = RoundedCornerShape(8.dp)
            ) {
                Text(
                    text = if (isRunning) "Stop Service" else "Start Service",
                    fontSize = 14.sp,
                    fontWeight = FontWeight.Bold
                )
            }

            Button(
                onClick = onTogglePause,
                enabled = isRunning,
                modifier = Modifier.weight(1f),
                colors = ButtonDefaults.buttonColors(
                    containerColor = if (isPaused) Color(0xFF2E7D32) else Color(0xFFEF6C00)
                ),
                shape = RoundedCornerShape(8.dp)
            ) {
                Text(
                    text = if (isPaused) "Resume Compute" else "Pause Compute",
                    fontSize = 14.sp,
                    fontWeight = FontWeight.Bold
                )
            }
        }

        Spacer(modifier = Modifier.height(14.dp))

        // Pairing & Transport Card
        Card(
            modifier = Modifier.fillMaxWidth(),
            shape = RoundedCornerShape(12.dp),
            colors = CardDefaults.cardColors(containerColor = Color(0xFFE3F2FD))
        ) {
            Column(modifier = Modifier.padding(16.dp)) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    Text(
                        text = "Host Pairing",
                        fontWeight = FontWeight.Bold,
                        fontSize = 16.sp,
                        color = Color(0xFF0D47A1)
                    )
                    OutlinedButton(onClick = onRegeneratePairCode) {
                        Text(text = "New Code", fontSize = 12.sp)
                    }
                }

                Spacer(modifier = Modifier.height(6.dp))
                Text(
                    text = pairingCode,
                    fontSize = 28.sp,
                    fontWeight = FontWeight.Bold,
                    fontFamily = FontFamily.Monospace,
                    letterSpacing = 4.sp,
                    color = Color(0xFF0D47A1)
                )

                Spacer(modifier = Modifier.height(8.dp))
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = "Allow Local Network (LAN)",
                            fontSize = 14.sp,
                            fontWeight = FontWeight.Medium
                        )
                        Text(
                            text = if (isLanEnabled) {
                                val ips = if (lanAddresses.isEmpty()) "0.0.0.0" else lanAddresses.joinToString(", ")
                                "Advertising _pocketbridge._tcp. ($ips:${WorkerService.PORT})"
                            } else {
                                "USB AOA / 127.0.0.1:${WorkerService.PORT} only"
                            },
                            fontSize = 12.sp,
                            color = Color.DarkGray
                        )
                    }
                    Spacer(modifier = Modifier.width(8.dp))
                    Switch(
                        checked = isLanEnabled,
                        onCheckedChange = { onToggleLan() }
                    )
                }

                Spacer(modifier = Modifier.height(8.dp))
                Text(
                    text = pairUri,
                    fontSize = 11.sp,
                    fontFamily = FontFamily.Monospace,
                    color = Color(0xFF1E3A8A)
                )
                Spacer(modifier = Modifier.height(6.dp))
                OutlinedButton(
                    onClick = { onCopyPairUri(pairUri) },
                    modifier = Modifier.fillMaxWidth()
                ) {
                    Text(text = "Copy Pair URI", fontSize = 13.sp)
                }
            }
        }

        Spacer(modifier = Modifier.height(14.dp))

        // Live Device & Telemetry Card
        Card(
            modifier = Modifier.fillMaxWidth(),
            shape = RoundedCornerShape(12.dp),
            colors = CardDefaults.cardColors(containerColor = Color(0xFFF5F5F5))
        ) {
            Column(modifier = Modifier.padding(16.dp)) {
                Text(
                    text = "Live Telemetry & Hardware",
                    fontWeight = FontWeight.Bold,
                    fontSize = 16.sp
                )
                Spacer(modifier = Modifier.height(8.dp))

                ProfileRow("Device", profile.deviceModel)
                ProfileRow("SoC / CPU", profile.soc ?: profile.cpuModel)
                ProfileRow("Cores", "${profile.cpuCores} cores (${profile.architecture})")

                val totalRamGb = profile.ramTotalBytes / (1024.0 * 1024.0 * 1024.0)
                val availRamGb = profile.ramAvailableBytes / (1024.0 * 1024.0 * 1024.0)
                ProfileRow(
                    "RAM Headroom",
                    String.format(Locale.US, "%.2f / %.2f GB free", availRamGb, totalRamGb)
                )
                ProfileRow("OS", profile.osVersion)

                if (batteryPercent != null) {
                    val chargingStr = if (isCharging == true) "Charging" else "Discharging"
                    val tempStr = temperatureCelsius?.let {
                        String.format(Locale.US, " • %.1f°C", it)
                    } ?: ""
                    ProfileRow("Battery", "$batteryPercent% ($chargingStr$tempStr)")
                } else if (temperatureCelsius != null) {
                    ProfileRow("Battery Temp", String.format(Locale.US, "%.1f°C", temperatureCelsius))
                }
                ProfileRow("Thermal", thermalStatus)
            }
        }

        Spacer(modifier = Modifier.height(14.dp))

        // Recent Logs
        Text(
            text = "Activity Log",
            fontWeight = FontWeight.Bold,
            fontSize = 16.sp
        )
        Spacer(modifier = Modifier.height(8.dp))

        Column(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 120.dp, max = 260.dp)
                .background(Color(0xFF212121), RoundedCornerShape(8.dp))
                .padding(8.dp)
        ) {
            if (logs.isEmpty()) {
                Text(
                    text = "No events yet. Start the worker service to begin.",
                    color = Color.Gray,
                    fontSize = 12.sp
                )
            } else {
                for (logEntry in logs.asReversed().take(20)) {
                    Text(
                        text = logEntry,
                        color = Color(0xFF81C784),
                        fontSize = 12.sp,
                        fontFamily = FontFamily.Monospace,
                        modifier = Modifier.padding(vertical = 2.dp)
                    )
                }
            }
        }
    }
}

@Composable
fun ProfileRow(label: String, value: String) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = 2.dp),
        horizontalArrangement = Arrangement.SpaceBetween
    ) {
        Text(text = label, color = Color.Gray, fontSize = 13.sp)
        Text(text = value, fontWeight = FontWeight.Medium, fontSize = 13.sp)
    }
}
