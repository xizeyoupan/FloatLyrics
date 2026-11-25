package com.lyricshover.android.ui

import android.Manifest
import android.annotation.SuppressLint
import android.app.Activity
import android.bluetooth.BluetoothManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import androidx.core.view.WindowCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.lyricshover.android.discovery.MdnsDiscoveryManager
import com.lyricshover.android.media.MediaSessionMonitor
import com.lyricshover.android.service.LyricsSyncService
import com.lyricshover.android.service.SyncStateRepository
import com.lyricshover.android.transport.TransportState

data class PairedBtDevice(
    val name: String,
    val address: String,
)

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContent {
            val prefs = remember {
                getSharedPreferences("lyrics_hover_prefs", Context.MODE_PRIVATE)
            }
            var themeMode by remember {
                mutableStateOf(prefs.getString("theme_mode", "system") ?: "system")
            }
            val systemDark = isSystemInDarkTheme()
            val useDarkTheme = when (themeMode) {
                "dark" -> true
                "light" -> false
                else -> systemDark
            }
            val view = LocalView.current
            if (!view.isInEditMode) {
                SideEffect {
                    val window = (view.context as? Activity)?.window
                    if (window != null) {
                        WindowCompat.getInsetsController(window, view).isAppearanceLightStatusBars =
                            !useDarkTheme
                    }
                }
            }

            MaterialTheme(
                colorScheme = if (useDarkTheme) darkColorScheme() else lightColorScheme(),
            ) {
                Surface(modifier = Modifier.fillMaxSize()) {
                    LyricsHoverScreen(
                        themeMode = themeMode,
                        onThemeModeChange = { nextMode ->
                            themeMode = nextMode
                            prefs.edit().putString("theme_mode", nextMode).apply()
                        },
                    )
                }
            }
        }
    }
}

internal fun parseConnectTarget(raw: String): Pair<String, Int>? {
    val trimmed = raw.trim()
    if (trimmed.isEmpty()) return null

    if (trimmed.startsWith("lyricshover://", ignoreCase = true)) {
        val uri = Uri.parse(trimmed)
        val host = uri.getQueryParameter("host")?.trim().orEmpty()
        val port = uri.getQueryParameter("port")?.toIntOrNull()?.coerceIn(1, 65535) ?: 27149
        return if (host.isNotEmpty()) host to port else null
    }

    if (trimmed.startsWith("ws://", ignoreCase = true) ||
        trimmed.startsWith("wss://", ignoreCase = true)
    ) {
        val uri = Uri.parse(trimmed)
        val host = uri.host?.trim().orEmpty()
        val port = uri.port.takeIf { it in 1..65535 } ?: 27149
        return if (host.isNotEmpty()) host to port else null
    }

    val parts = trimmed.split(":")
    if (parts.size == 2) {
        val host = parts[0].trim()
        val port = parts[1].trim().toIntOrNull()?.coerceIn(1, 65535) ?: return null
        return if (host.isNotEmpty()) host to port else null
    }

    return null
}

private fun hasBtConnectPermission(context: Context): Boolean {
    return Build.VERSION.SDK_INT < Build.VERSION_CODES.S ||
        ContextCompat.checkSelfPermission(
            context,
            Manifest.permission.BLUETOOTH_CONNECT,
        ) == PackageManager.PERMISSION_GRANTED
}

@SuppressLint("MissingPermission")
private fun loadBondedBtDevices(context: Context): List<PairedBtDevice> {
    if (!hasBtConnectPermission(context)) return emptyList()
    val manager = context.getSystemService(Context.BLUETOOTH_SERVICE) as? BluetoothManager
    val adapter = manager?.adapter ?: return emptyList()
    return try {
        adapter.bondedDevices
            .orEmpty()
            .map { dev ->
                PairedBtDevice(
                    name = dev.name?.takeIf { it.isNotBlank() } ?: dev.address,
                    address = dev.address,
                )
            }
            .sortedBy { it.name.lowercase() }
    } catch (_: SecurityException) {
        emptyList()
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun LyricsHoverScreen(
    themeMode: String,
    onThemeModeChange: (String) -> Unit,
) {
    val context = LocalContext.current
    val lifecycleOwner = LocalLifecycleOwner.current
    val prefs = remember {
        context.getSharedPreferences("lyrics_hover_prefs", Context.MODE_PRIVATE)
    }
    val mdnsManager = remember(context) { MdnsDiscoveryManager(context) }

    var selectedMode by remember {
        mutableStateOf(prefs.getString("mode", LyricsSyncService.MODE_WS) ?: LyricsSyncService.MODE_WS)
    }
    var host by remember { mutableStateOf(prefs.getString("host", "192.168.1.100") ?: "") }
    var portText by remember { mutableStateOf(prefs.getInt("port", 27149).toString()) }
    var selectedBtMac by remember { mutableStateOf(prefs.getString("bt_mac", "") ?: "") }
    var selectedBtName by remember { mutableStateOf(prefs.getString("bt_name", "") ?: "") }

    var hasListenerAccess by remember {
        mutableStateOf(MediaSessionMonitor.hasNotificationAccess(context))
    }
    var hasPostNotifications by remember {
        mutableStateOf(
            Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU ||
                ContextCompat.checkSelfPermission(
                    context,
                    Manifest.permission.POST_NOTIFICATIONS,
                ) == PackageManager.PERMISSION_GRANTED
        )
    }
    var hasBtPermission by remember { mutableStateOf(hasBtConnectPermission(context)) }
    var bondedDevices by remember { mutableStateOf(loadBondedBtDevices(context)) }

    fun applyWsTargetAndConnect(targetHost: String, targetPort: Int) {
        selectedMode = LyricsSyncService.MODE_WS
        host = targetHost
        portText = targetPort.toString()
        prefs.edit()
            .putString("mode", LyricsSyncService.MODE_WS)
            .putString("host", targetHost)
            .putInt("port", targetPort)
            .apply()
        if (hasListenerAccess) {
            LyricsSyncService.start(context, targetHost, targetPort)
            Toast.makeText(
                context,
                "正在连接 $targetHost:$targetPort",
                Toast.LENGTH_SHORT,
            ).show()
        } else {
            Toast.makeText(
                context,
                "已填入 $targetHost:$targetPort，请先授予通知使用权",
                Toast.LENGTH_SHORT,
            ).show()
        }
    }

    fun applyBtTargetAndConnect(device: PairedBtDevice) {
        selectedMode = LyricsSyncService.MODE_BT
        selectedBtMac = device.address
        selectedBtName = device.name
        prefs.edit()
            .putString("mode", LyricsSyncService.MODE_BT)
            .putString("bt_mac", device.address)
            .putString("bt_name", device.name)
            .apply()
        if (hasListenerAccess) {
            LyricsSyncService.startBluetooth(context, device.address)
            Toast.makeText(
                context,
                "正在通过蓝牙连接 ${device.name}",
                Toast.LENGTH_SHORT,
            ).show()
        } else {
            Toast.makeText(
                context,
                "已选择 ${device.name}，请先授予通知使用权",
                Toast.LENGTH_SHORT,
            ).show()
        }
    }

    val notificationLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestPermission(),
    ) { granted ->
        hasPostNotifications = granted
    }

    val btPermissionLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestPermission(),
    ) { granted ->
        hasBtPermission = granted
        if (granted) {
            bondedDevices = loadBondedBtDevices(context)
        }
    }

    val qrScanLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.StartActivityForResult(),
    ) { result ->
        if (result.resultCode != Activity.RESULT_OK) return@rememberLauncherForActivityResult
        val contents = result.data?.getStringExtra(QrScanActivity.EXTRA_QR_RESULT) ?: return@rememberLauncherForActivityResult
        val parsed = parseConnectTarget(contents)
        if (parsed != null) {
            applyWsTargetAndConnect(parsed.first, parsed.second)
        } else {
            Toast.makeText(context, "无效的配对二维码：$contents", Toast.LENGTH_SHORT).show()
        }
    }

    DisposableEffect(lifecycleOwner, mdnsManager) {
        val observer = LifecycleEventObserver { _, event ->
            when (event) {
                Lifecycle.Event.ON_RESUME -> {
                    hasListenerAccess = MediaSessionMonitor.hasNotificationAccess(context)
                    hasBtPermission = hasBtConnectPermission(context)
                    bondedDevices = loadBondedBtDevices(context)
                    mdnsManager.start()
                }
                Lifecycle.Event.ON_PAUSE -> {
                    mdnsManager.stop()
                }
                else -> {}
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose {
            lifecycleOwner.lifecycle.removeObserver(observer)
            mdnsManager.stop()
        }
    }

    val isRunning by SyncStateRepository.isRunning.collectAsState()
    val transportState by SyncStateRepository.transportState.collectAsState()
    val snapshot by SyncStateRepository.currentSnapshot.collectAsState()
    val lastAck by SyncStateRepository.lastAck.collectAsState()
    val lastError by SyncStateRepository.lastError.collectAsState()
    val discoveredServers by mdnsManager.servers.collectAsState()
    val isDiscovering by mdnsManager.isDiscovering.collectAsState()

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Lyrics Hover") },
            )
        },
    ) { padding ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(padding)
                .padding(16.dp)
                .verticalScroll(rememberScrollState()),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            // 1. Permissions Card
            Card(
                modifier = Modifier.fillMaxWidth(),
                colors = CardDefaults.cardColors(
                    containerColor = MaterialTheme.colorScheme.surfaceVariant,
                ),
            ) {
                Column(
                    modifier = Modifier.padding(16.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Text(
                        text = "权限检查",
                        style = MaterialTheme.typography.titleMedium,
                        fontWeight = FontWeight.SemiBold,
                    )
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text("通知使用权（读取媒体会话）")
                            Text(
                                text = if (hasListenerAccess) "已授权" else "未授权，需在系统设置中开启",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                        OutlinedButton(
                            onClick = {
                                context.startActivity(
                                    Intent(Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS),
                                )
                            },
                        ) {
                            Text(if (hasListenerAccess) "去查看" else "去授权")
                        }
                    }

                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU && !hasPostNotifications) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Text(
                                text = "通知权限（前台保活通知）",
                                modifier = Modifier.weight(1f),
                            )
                            OutlinedButton(
                                onClick = {
                                    notificationLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
                                },
                            ) {
                                Text("允许")
                            }
                        }
                    }
                }
            }

            // 2. Server Connection Card (Wi-Fi WS + Bluetooth RFCOMM)
            Card(modifier = Modifier.fillMaxWidth()) {
                Column(
                    modifier = Modifier.padding(16.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            text = "Windows 服务端连接",
                            style = MaterialTheme.typography.titleMedium,
                            fontWeight = FontWeight.SemiBold,
                        )
                        val stateLabel = when (transportState) {
                            TransportState.CONNECTED -> "已连接"
                            TransportState.CONNECTING -> "连接中..."
                            TransportState.DISCONNECTED -> "未连接"
                        }
                        Text(
                            text = stateLabel,
                            style = MaterialTheme.typography.labelLarge,
                            color = when (transportState) {
                                TransportState.CONNECTED -> MaterialTheme.colorScheme.primary
                                TransportState.CONNECTING -> MaterialTheme.colorScheme.tertiary
                                TransportState.DISCONNECTED -> MaterialTheme.colorScheme.onSurfaceVariant
                            },
                        )
                    }

                    // Mode Switcher
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        FilterChip(
                            selected = selectedMode == LyricsSyncService.MODE_WS,
                            onClick = {
                                selectedMode = LyricsSyncService.MODE_WS
                                prefs.edit().putString("mode", LyricsSyncService.MODE_WS).apply()
                            },
                            label = { Text("Wi-Fi / WebSocket") },
                        )
                        FilterChip(
                            selected = selectedMode == LyricsSyncService.MODE_BT,
                            onClick = {
                                selectedMode = LyricsSyncService.MODE_BT
                                prefs.edit().putString("mode", LyricsSyncService.MODE_BT).apply()
                                bondedDevices = loadBondedBtDevices(context)
                            },
                            label = { Text("蓝牙 (RFCOMM)") },
                        )
                    }

                    if (selectedMode == LyricsSyncService.MODE_WS) {
                        // mDNS Discovered Devices
                        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.SpaceBetween,
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Text(
                                    text = if (isDiscovering) {
                                        "局域网自动发现 (mDNS 搜索中...)"
                                    } else {
                                        "局域网自动发现 (mDNS)"
                                    },
                                    style = MaterialTheme.typography.labelLarge,
                                    color = MaterialTheme.colorScheme.primary,
                                )
                                TextButton(onClick = { mdnsManager.restart() }) {
                                    Text("刷新")
                                }
                            }
                            if (discoveredServers.isEmpty()) {
                                Text(
                                    text = "暂未发现桌面端，请确认手机与电脑在同一 Wi-Fi，或使用下方扫码连接",
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            } else {
                                discoveredServers.forEach { server ->
                                    Row(
                                        modifier = Modifier.fillMaxWidth(),
                                        horizontalArrangement = Arrangement.SpaceBetween,
                                        verticalAlignment = Alignment.CenterVertically,
                                    ) {
                                        Column(modifier = Modifier.weight(1f)) {
                                            Text(
                                                text = server.displayName,
                                                style = MaterialTheme.typography.bodyMedium,
                                                fontWeight = FontWeight.Medium,
                                            )
                                            Text(
                                                text = "${server.host}:${server.port}",
                                                style = MaterialTheme.typography.bodySmall,
                                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                            )
                                        }
                                        OutlinedButton(
                                            onClick = {
                                                applyWsTargetAndConnect(server.host, server.port)
                                            },
                                        ) {
                                            Text("连接")
                                        }
                                    }
                                }
                            }
                        }

                        HorizontalDivider()

                        OutlinedTextField(
                            value = host,
                            onValueChange = { host = it },
                            label = { Text("电脑 IP 地址（USB 直连填 127.0.0.1）") },
                            singleLine = true,
                            modifier = Modifier.fillMaxWidth(),
                        )

                        OutlinedTextField(
                            value = portText,
                            onValueChange = { portText = it.filter { ch -> ch.isDigit() } },
                            label = { Text("WebSocket 端口（默认 27149）") },
                            singleLine = true,
                            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                            modifier = Modifier.fillMaxWidth(),
                        )

                        if (!lastError.isNullOrBlank()) {
                            Text(
                                text = "连接提示：$lastError",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.error,
                            )
                        }

                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            OutlinedButton(
                                modifier = Modifier.weight(1f),
                                onClick = {
                                    qrScanLauncher.launch(Intent(context, QrScanActivity::class.java))
                                },
                            ) {
                                Text("扫码连接")
                            }

                            Button(
                                enabled = hasListenerAccess && host.isNotBlank(),
                                modifier = Modifier.weight(1f),
                                onClick = {
                                    val port = portText.toIntOrNull()?.coerceIn(1, 65535) ?: 27149
                                    portText = port.toString()
                                    prefs.edit()
                                        .putString("mode", LyricsSyncService.MODE_WS)
                                        .putString("host", host.trim())
                                        .putInt("port", port)
                                        .apply()
                                    if (isRunning) {
                                        LyricsSyncService.stop(context)
                                    } else {
                                        LyricsSyncService.start(context, host.trim(), port)
                                    }
                                },
                            ) {
                                Text(if (isRunning) "停止同步" else "开始同步")
                            }
                        }

                        Text(
                            text = "提示：若使用 USB 数据线，请在电脑运行 adb reverse tcp:27149 tcp:27149，并将上方 IP 设为 127.0.0.1。",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    } else {
                        // Bluetooth RFCOMM Mode
                        if (!hasBtPermission && Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.SpaceBetween,
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Text(
                                    text = "需要“附近设备 / 蓝牙连接”权限以读取已配对电脑",
                                    style = MaterialTheme.typography.bodySmall,
                                    modifier = Modifier.weight(1f),
                                )
                                OutlinedButton(
                                    onClick = {
                                        btPermissionLauncher.launch(Manifest.permission.BLUETOOTH_CONNECT)
                                    },
                                ) {
                                    Text("去授权")
                                }
                            }
                        } else {
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.SpaceBetween,
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Text(
                                    text = "已配对设备（请先在系统蓝牙配对 PC）",
                                    style = MaterialTheme.typography.labelLarge,
                                    color = MaterialTheme.colorScheme.primary,
                                )
                                Row {
                                    TextButton(onClick = { bondedDevices = loadBondedBtDevices(context) }) {
                                        Text("刷新")
                                    }
                                    TextButton(
                                        onClick = {
                                            context.startActivity(Intent(Settings.ACTION_BLUETOOTH_SETTINGS))
                                        },
                                    ) {
                                        Text("系统蓝牙")
                                    }
                                }
                            }

                            if (bondedDevices.isEmpty()) {
                                Text(
                                    text = "未找到已配对的蓝牙设备，请先在系统设置中开启蓝牙并与 Windows 电脑完成配对。",
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            } else {
                                bondedDevices.forEach { dev ->
                                    Row(
                                        modifier = Modifier.fillMaxWidth(),
                                        horizontalArrangement = Arrangement.SpaceBetween,
                                        verticalAlignment = Alignment.CenterVertically,
                                    ) {
                                        Column(modifier = Modifier.weight(1f)) {
                                            Text(
                                                text = dev.name,
                                                style = MaterialTheme.typography.bodyMedium,
                                                fontWeight = FontWeight.Medium,
                                            )
                                            Text(
                                                text = dev.address,
                                                style = MaterialTheme.typography.bodySmall,
                                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                            )
                                        }
                                        OutlinedButton(
                                            enabled = hasListenerAccess,
                                            onClick = { applyBtTargetAndConnect(dev) },
                                        ) {
                                            Text(
                                                if (selectedBtMac == dev.address && isRunning) "重连" else "连接",
                                            )
                                        }
                                    }
                                }
                            }

                            if (!lastError.isNullOrBlank()) {
                                Text(
                                    text = "连接提示：$lastError",
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.error,
                                )
                            }

                            if (selectedBtMac.isNotBlank()) {
                                Button(
                                    enabled = hasListenerAccess,
                                    modifier = Modifier.fillMaxWidth(),
                                    onClick = {
                                        if (isRunning) {
                                            LyricsSyncService.stop(context)
                                        } else {
                                            LyricsSyncService.startBluetooth(context, selectedBtMac)
                                        }
                                    },
                                ) {
                                    Text(
                                        if (isRunning) {
                                            "停止蓝牙同步 (${selectedBtName.ifBlank { selectedBtMac }})"
                                        } else {
                                            "重新连接 ${selectedBtName.ifBlank { selectedBtMac }}"
                                        },
                                    )
                                }
                            }
                        }
                    }
                }
            }

            // 3. Live Metadata Card
            Card(modifier = Modifier.fillMaxWidth()) {
                Column(
                    modifier = Modifier.padding(16.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Text(
                        text = "当前采集状态",
                        style = MaterialTheme.typography.titleMedium,
                        fontWeight = FontWeight.SemiBold,
                    )
                    Spacer(modifier = Modifier.height(2.dp))
                    if (snapshot == null) {
                        Text(
                            text = "尚未检测到 QQ 音乐或网易云音乐的活跃播放会话",
                            style = MaterialTheme.typography.bodyMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    } else {
                        val s = snapshot!!
                        val sourceName = when (s.source) {
                            "qqmusic" -> "QQ 音乐"
                            "netease" -> "网易云音乐"
                            else -> s.packageName
                        }
                        Text(
                            text = s.title,
                            style = MaterialTheme.typography.titleSmall,
                            fontWeight = FontWeight.Bold,
                        )
                        Text("歌手：${s.artist.ifBlank { "未知" }}")
                        if (s.album.isNotBlank()) {
                            Text("专辑：${s.album}")
                        }
                        Text(
                            text = "来源：$sourceName · ${if (s.isPlaying) "播放中" else "已暂停"} · ${formatMs(s.positionMs)} / ${formatMs(s.durationMs)}",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        if (lastAck != null) {
                            val ack = lastAck!!
                            Text(
                                text = "桌面端回执：${if (ack.hasLyrics == true) "已匹配歌词" else "未匹配"}${if (ack.hasTranslation == true) "（含翻译）" else ""}",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.primary,
                            )
                        }
                    }
                }
            }
            // 4. Theme Appearance Card
            Card(modifier = Modifier.fillMaxWidth()) {
                Column(
                    modifier = Modifier.padding(16.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text(
                        text = "外观主题",
                        style = MaterialTheme.typography.titleMedium,
                        fontWeight = FontWeight.SemiBold,
                    )
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        FilterChip(
                            selected = themeMode == "system",
                            onClick = { onThemeModeChange("system") },
                            label = { Text("跟随系统") },
                        )
                        FilterChip(
                            selected = themeMode == "light",
                            onClick = { onThemeModeChange("light") },
                            label = { Text("浅色") },
                        )
                        FilterChip(
                            selected = themeMode == "dark",
                            onClick = { onThemeModeChange("dark") },
                            label = { Text("深色") },
                        )
                    }
                }
            }
        }
    }
}

private fun formatMs(ms: Long): String {
    val totalSec = (ms / 1000L).coerceAtLeast(0L)
    val min = totalSec / 60L
    val sec = totalSec % 60L
    return "%d:%02d".format(min, sec)
}
