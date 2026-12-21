package com.floatlyrics.android.transport

import android.annotation.SuppressLint
import android.bluetooth.BluetoothManager
import android.bluetooth.BluetoothSocket
import android.content.Context
import android.os.Build
import com.floatlyrics.android.protocol.HelloMessage
import com.floatlyrics.android.protocol.PingMessage
import com.floatlyrics.android.protocol.ServerAckEnvelope
import com.floatlyrics.android.protocol.ServerControlCommand
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import java.io.BufferedReader
import java.io.InputStreamReader
import java.io.OutputStream
import java.util.UUID

class BluetoothTransportClient(context: Context) : TransportClient {

    companion object {
        val FLOAT_LYRICS_BT_UUID: UUID =
            UUID.fromString("8f3c7a10-4b2e-4f91-9a6d-2e5c1b8a7d01")
    }

    private val appContext = context.applicationContext
    private val json = Json {
        ignoreUnknownKeys = true
        encodeDefaults = true
    }

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    private val _connectionState = MutableStateFlow(TransportState.DISCONNECTED)
    override val connectionState: StateFlow<TransportState> = _connectionState.asStateFlow()

    private val _lastAck = MutableStateFlow<ServerAckEnvelope?>(null)
    override val lastAck: StateFlow<ServerAckEnvelope?> = _lastAck.asStateFlow()

    private val _lastError = MutableStateFlow<String?>(null)
    override val lastError: StateFlow<String?> = _lastError.asStateFlow()

    private val _incomingControls = MutableSharedFlow<ServerControlCommand>(
        extraBufferCapacity = 64,
        onBufferOverflow = BufferOverflow.DROP_OLDEST,
    )
    override val incomingControls: SharedFlow<ServerControlCommand> = _incomingControls.asSharedFlow()

    @Volatile
    private var shouldRun = false

    @Volatile
    private var targetMac = ""

    @Volatile
    private var activeSocket: BluetoothSocket? = null

    @Volatile
    private var outputStream: OutputStream? = null

    private val writeLock = Any()
    private var sessionJob: Job? = null
    private var heartbeatJob: Job? = null

    override fun connect(host: String, port: Int) {
        targetMac = host.trim()
        shouldRun = true
        sessionJob?.cancel()
        sessionJob = scope.launch {
            runConnectLoop()
        }
    }

    override fun disconnect() {
        shouldRun = false
        heartbeatJob?.cancel()
        sessionJob?.cancel()
        closeActiveSocket()
        _connectionState.value = TransportState.DISCONNECTED
    }

    override fun sendText(jsonPayload: String): Boolean {
        val stream = outputStream ?: return false
        val bytes = "$jsonPayload\n".toByteArray(Charsets.UTF_8)
        return synchronized(writeLock) {
            try {
                stream.write(bytes)
                stream.flush()
                true
            } catch (_: Exception) {
                false
            }
        }
    }

    @SuppressLint("MissingPermission")
    private suspend fun runConnectLoop() {
        val delays = longArrayOf(2000L, 4000L, 8000L, 15_000L)
        var attempt = 0

        while (shouldRun && scope.isActive) {
            _connectionState.value = TransportState.CONNECTING
            try {
                val manager =
                    appContext.getSystemService(Context.BLUETOOTH_SERVICE) as? BluetoothManager
                val adapter = manager?.adapter
                    ?: throw IllegalStateException("设备不支持蓝牙或蓝牙未启用")
                if (!adapter.isEnabled) {
                    throw IllegalStateException("请先开启手机蓝牙")
                }

                val device = adapter.getRemoteDevice(targetMac)
                val socket = device.createRfcommSocketToServiceRecord(FLOAT_LYRICS_BT_UUID)
                try {
                    adapter.cancelDiscovery()
                } catch (_: SecurityException) {
                }

                socket.connect()
                activeSocket = socket
                outputStream = socket.outputStream
                attempt = 0
                _lastError.value = null
                _connectionState.value = TransportState.CONNECTED

                val deviceName = "${Build.MANUFACTURER} ${Build.MODEL}".trim()
                sendText(json.encodeToString(HelloMessage(deviceName = deviceName)))

                startHeartbeat()

                val reader = BufferedReader(InputStreamReader(socket.inputStream, Charsets.UTF_8))
                while (shouldRun && scope.isActive) {
                    val line = reader.readLine() ?: break
                    if (line.isBlank()) continue
                    try {
                        val envelope = json.decodeFromString<ServerAckEnvelope>(line)
                        when (envelope.type) {
                            "ack" -> _lastAck.value = envelope
                            "control" -> {
                                val action = envelope.action?.trim()
                                if (!action.isNullOrEmpty()) {
                                    _incomingControls.tryEmit(
                                        ServerControlCommand(
                                            action = action,
                                            positionMs = envelope.positionMs,
                                            volume = envelope.volume,
                                        ),
                                    )
                                }
                            }
                        }
                    } catch (_: Exception) {
                    }
                }
            } catch (t: Throwable) {
                if (shouldRun) {
                    _lastError.value = t.message ?: "蓝牙连接失败"
                }
            } finally {
                heartbeatJob?.cancel()
                closeActiveSocket()
                _connectionState.value = TransportState.DISCONNECTED
            }

            if (!shouldRun) break
            val waitMs = delays[attempt.coerceAtMost(delays.lastIndex)]
            attempt++
            delay(waitMs)
        }
    }

    private fun startHeartbeat() {
        heartbeatJob?.cancel()
        heartbeatJob = scope.launch {
            while (isActive && shouldRun && _connectionState.value == TransportState.CONNECTED) {
                delay(15_000L)
                val ping = PingMessage(ts = System.currentTimeMillis())
                if (!sendText(json.encodeToString(ping))) {
                    break
                }
            }
        }
    }

    private fun closeActiveSocket() {
        outputStream = null
        try {
            activeSocket?.close()
        } catch (_: Exception) {
        }
        activeSocket = null
    }
}
