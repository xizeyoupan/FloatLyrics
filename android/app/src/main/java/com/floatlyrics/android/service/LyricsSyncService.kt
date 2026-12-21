package com.floatlyrics.android.service

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import androidx.core.app.NotificationCompat
import com.floatlyrics.android.R
import com.floatlyrics.android.media.MediaSessionMonitor
import com.floatlyrics.android.protocol.ClearedMessage
import com.floatlyrics.android.protocol.PlaybackSnapshot
import com.floatlyrics.android.protocol.ServerAckEnvelope
import com.floatlyrics.android.transport.BluetoothTransportClient
import com.floatlyrics.android.transport.TransportClient
import com.floatlyrics.android.transport.TransportState
import com.floatlyrics.android.transport.WebSocketTransportClient
import com.floatlyrics.android.ui.MainActivity
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json

object SyncStateRepository {
    private val _isRunning = MutableStateFlow(false)
    val isRunning: StateFlow<Boolean> = _isRunning.asStateFlow()

    private val _activeMode = MutableStateFlow(LyricsSyncService.MODE_WS)
    val activeMode: StateFlow<String> = _activeMode.asStateFlow()

    private val _transportState = MutableStateFlow(TransportState.DISCONNECTED)
    val transportState: StateFlow<TransportState> = _transportState.asStateFlow()

    private val _currentSnapshot = MutableStateFlow<PlaybackSnapshot?>(null)
    val currentSnapshot: StateFlow<PlaybackSnapshot?> = _currentSnapshot.asStateFlow()

    private val _lastAck = MutableStateFlow<ServerAckEnvelope?>(null)
    val lastAck: StateFlow<ServerAckEnvelope?> = _lastAck.asStateFlow()

    private val _lastError = MutableStateFlow<String?>(null)
    val lastError: StateFlow<String?> = _lastError.asStateFlow()

    internal fun updateRunning(running: Boolean) {
        _isRunning.value = running
    }

    internal fun updateActiveMode(mode: String) {
        _activeMode.value = mode
    }

    internal fun updateTransportState(state: TransportState) {
        _transportState.value = state
    }

    internal fun updateSnapshot(snapshot: PlaybackSnapshot?) {
        _currentSnapshot.value = snapshot
    }

    internal fun updateAck(ack: ServerAckEnvelope?) {
        _lastAck.value = ack
    }

    internal fun updateError(err: String?) {
        _lastError.value = err
    }
}

class LyricsSyncService : Service() {

    companion object {
        const val ACTION_START = "com.floatlyrics.android.action.START"
        const val ACTION_STOP = "com.floatlyrics.android.action.STOP"
        const val EXTRA_MODE = "extra_mode"
        const val EXTRA_HOST = "extra_host"
        const val EXTRA_PORT = "extra_port"
        const val EXTRA_BT_MAC = "extra_bt_mac"

        const val MODE_WS = "ws"
        const val MODE_BT = "bt"

        private const val CHANNEL_ID = "float_lyrics_sync"
        private const val NOTIFICATION_ID = 1001

        fun start(context: Context, host: String, port: Int) {
            val intent = Intent(context, LyricsSyncService::class.java).apply {
                action = ACTION_START
                putExtra(EXTRA_MODE, MODE_WS)
                putExtra(EXTRA_HOST, host)
                putExtra(EXTRA_PORT, port)
            }
            startForegroundCompat(context, intent)
        }

        fun startBluetooth(context: Context, macAddress: String) {
            val intent = Intent(context, LyricsSyncService::class.java).apply {
                action = ACTION_START
                putExtra(EXTRA_MODE, MODE_BT)
                putExtra(EXTRA_BT_MAC, macAddress)
            }
            startForegroundCompat(context, intent)
        }

        private fun startForegroundCompat(context: Context, intent: Intent) {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                context.startForegroundService(intent)
            } else {
                context.startService(intent)
            }
        }

        fun stop(context: Context) {
            val intent = Intent(context, LyricsSyncService::class.java).apply {
                action = ACTION_STOP
            }
            context.startService(intent)
        }
    }

    private val json = Json {
        ignoreUnknownKeys = true
        encodeDefaults = true
    }

    private val serviceScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private lateinit var monitor: MediaSessionMonitor
    private lateinit var wsTransport: WebSocketTransportClient
    private lateinit var btTransport: BluetoothTransportClient
    private var activeTransport: TransportClient? = null
    private val transportJobs = mutableListOf<Job>()

    private var calibrationJob: Job? = null
    private var delayedControlRefreshJob: Job? = null
    private var lastNotificationSig: String? = null
    private var lastSentHadTrack = false
    private var currentMode = MODE_WS

    override fun onCreate() {
        super.onCreate()
        createNotificationChannel()
        monitor = MediaSessionMonitor(this)
        wsTransport = WebSocketTransportClient()
        btTransport = BluetoothTransportClient(this)

        serviceScope.launch {
            monitor.currentSnapshot.collectLatest { snapshot ->
                SyncStateRepository.updateSnapshot(snapshot)
                sendSnapshot(snapshot)
                updateNotification(
                    activeTransport?.connectionState?.value ?: TransportState.DISCONNECTED,
                    snapshot,
                )
            }
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            stopSync()
            stopSelf()
            return START_NOT_STICKY
        }

        val mode = intent?.getStringExtra(EXTRA_MODE) ?: MODE_WS
        currentMode = mode
        SyncStateRepository.updateActiveMode(mode)

        val notification = buildNotification(TransportState.CONNECTING, null)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(
                NOTIFICATION_ID,
                notification,
                ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC,
            )
        } else {
            startForeground(NOTIFICATION_ID, notification)
        }

        SyncStateRepository.updateRunning(true)
        monitor.start()

        if (mode == MODE_BT) {
            val mac = intent?.getStringExtra(EXTRA_BT_MAC).orEmpty()
            if (mac.isNotBlank()) {
                attachAndConnect(btTransport, mac, 0)
            }
        } else {
            val host = intent?.getStringExtra(EXTRA_HOST).orEmpty()
            val port = intent?.getIntExtra(EXTRA_PORT, 27149) ?: 27149
            if (host.isNotBlank()) {
                attachAndConnect(wsTransport, host, port)
            }
        }

        startCalibrationLoop()
        return START_STICKY
    }

    private fun attachAndConnect(transport: TransportClient, target: String, port: Int) {
        transportJobs.forEach { it.cancel() }
        transportJobs.clear()
        if (activeTransport !== transport) {
            activeTransport?.disconnect()
        }
        activeTransport = transport
        SyncStateRepository.updateError(null)
        SyncStateRepository.updateAck(null)

        transportJobs += serviceScope.launch {
            transport.connectionState.collectLatest { state ->
                SyncStateRepository.updateTransportState(state)
                if (state == TransportState.CONNECTED) {
                    val snap = monitor.buildFreshSnapshot()
                    sendSnapshot(snap)
                }
                updateNotification(state, SyncStateRepository.currentSnapshot.value)
            }
        }

        transportJobs += serviceScope.launch {
            transport.lastAck.collectLatest { ack ->
                SyncStateRepository.updateAck(ack)
            }
        }

        transportJobs += serviceScope.launch {
            transport.lastError.collectLatest { err ->
                SyncStateRepository.updateError(err)
            }
        }

        transportJobs += serviceScope.launch {
            transport.incomingControls.collect { cmd ->
                val handled = monitor.dispatchControl(cmd.action, cmd.positionMs, cmd.volume)
                if (handled && !cmd.action.equals("set_volume", ignoreCase = true)) {
                    delayedControlRefreshJob?.cancel()
                    delayedControlRefreshJob = serviceScope.launch {
                        delay(260L)
                        monitor.buildFreshSnapshot()
                    }
                }
            }
        }

        transport.connect(target, port)
    }

    private fun startCalibrationLoop() {
        calibrationJob?.cancel()
        calibrationJob = serviceScope.launch {
            while (isActive) {
                delay(3_000L)
                val transport = activeTransport ?: continue
                if (transport.connectionState.value == TransportState.CONNECTED) {
                    val fresh = monitor.buildFreshSnapshot()
                    if (fresh != null && fresh.isPlaying) {
                        transport.sendText(json.encodeToString(fresh))
                    }
                }
            }
        }
    }

    private fun sendSnapshot(snapshot: PlaybackSnapshot?) {
        val transport = activeTransport ?: return
        if (transport.connectionState.value != TransportState.CONNECTED) return
        if (snapshot != null) {
            lastSentHadTrack = true
            transport.sendText(json.encodeToString(snapshot))
        } else if (lastSentHadTrack) {
            lastSentHadTrack = false
            transport.sendText(json.encodeToString(ClearedMessage()))
        }
    }

    private fun stopSync() {
        calibrationJob?.cancel()
        delayedControlRefreshJob?.cancel()
        delayedControlRefreshJob = null
        lastNotificationSig = null
        transportJobs.forEach { it.cancel() }
        transportJobs.clear()
        monitor.stop()
        wsTransport.disconnect()
        btTransport.disconnect()
        activeTransport = null
        SyncStateRepository.updateRunning(false)
        SyncStateRepository.updateTransportState(TransportState.DISCONNECTED)
        SyncStateRepository.updateSnapshot(null)
        SyncStateRepository.updateAck(null)
    }

    override fun onDestroy() {
        stopSync()
        serviceScope.cancel()
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    private fun createNotificationChannel() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val channel = NotificationChannel(
                CHANNEL_ID,
                "歌词同步服务",
                NotificationManager.IMPORTANCE_LOW,
            ).apply {
                description = "保持媒体会话监听与桌面端连接"
            }
            val manager = getSystemService(NotificationManager::class.java)
            manager.createNotificationChannel(channel)
        }
    }

    private fun buildNotification(
        state: TransportState,
        snapshot: PlaybackSnapshot?,
    ): Notification {
        val modeLabel = if (currentMode == MODE_BT) "蓝牙" else "Wi-Fi"
        val statusText = when (state) {
            TransportState.CONNECTED -> "已连接 ($modeLabel)"
            TransportState.CONNECTING -> "正在连接 ($modeLabel)..."
            TransportState.DISCONNECTED -> "未连接 ($modeLabel)"
        }
        val trackText = if (snapshot != null) {
            "${snapshot.title} - ${snapshot.artist}".trimEnd(' ', '-')
        } else {
            "等待 QQ 音乐 / 网易云音乐播放"
        }

        val launchIntent = Intent(this, MainActivity::class.java)
        val pendingIntent = PendingIntent.getActivity(
            this,
            0,
            launchIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        return NotificationCompat.Builder(this, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_music_note)
            .setContentTitle("FloatLyrics · $statusText")
            .setContentText(trackText)
            .setOngoing(true)
            .setContentIntent(pendingIntent)
            .build()
    }

    private fun updateNotification(state: TransportState, snapshot: PlaybackSnapshot?) {
        val sig = "$currentMode|${state.name}|${snapshot?.title.orEmpty()}|${snapshot?.artist.orEmpty()}"
        if (sig == lastNotificationSig) return
        lastNotificationSig = sig
        val manager = getSystemService(NotificationManager::class.java)
        manager.notify(NOTIFICATION_ID, buildNotification(state, snapshot))
    }
}
