package com.floatlyrics.android.transport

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
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import java.util.concurrent.TimeUnit

class WebSocketTransportClient : TransportClient {

    private val json = Json {
        ignoreUnknownKeys = true
        encodeDefaults = true
    }

    private val client = OkHttpClient.Builder()
        .connectTimeout(6, TimeUnit.SECONDS)
        .readTimeout(0, TimeUnit.MILLISECONDS)
        .pingInterval(20, TimeUnit.SECONDS)
        .build()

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
    private var activeSocket: WebSocket? = null

    @Volatile
    private var shouldRun = false

    @Volatile
    private var targetHost = ""

    @Volatile
    private var targetPort = 27149

    private var reconnectAttempt = 0
    private var reconnectJob: Job? = null
    private var heartbeatJob: Job? = null

    override fun connect(host: String, port: Int) {
        targetHost = host.trim()
        targetPort = port
        shouldRun = true
        reconnectAttempt = 0
        reconnectJob?.cancel()
        openSocket()
    }

    override fun disconnect() {
        shouldRun = false
        reconnectJob?.cancel()
        heartbeatJob?.cancel()
        activeSocket?.close(1000, "User stopped sync")
        activeSocket = null
        _connectionState.value = TransportState.DISCONNECTED
    }

    override fun sendText(jsonPayload: String): Boolean {
        return activeSocket?.send(jsonPayload) == true
    }

    private fun openSocket() {
        if (!shouldRun || targetHost.isEmpty()) return

        activeSocket?.cancel()
        activeSocket = null
        _connectionState.value = TransportState.CONNECTING

        val url = "ws://$targetHost:$targetPort/ws"
        val request = Request.Builder().url(url).build()

        activeSocket = client.newWebSocket(request, object : WebSocketListener() {
            override fun onOpen(webSocket: WebSocket, response: Response) {
                reconnectAttempt = 0
                _lastError.value = null
                _connectionState.value = TransportState.CONNECTED

                val deviceName = "${Build.MANUFACTURER} ${Build.MODEL}".trim()
                val hello = HelloMessage(deviceName = deviceName)
                webSocket.send(json.encodeToString(hello))
                startHeartbeat(webSocket)
            }

            override fun onMessage(webSocket: WebSocket, text: String) {
                try {
                    val envelope = json.decodeFromString<ServerAckEnvelope>(text)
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

            override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
                webSocket.close(code, reason)
            }

            override fun onClosed(webSocket: WebSocket, code: Int, reason: String) {
                handleDisconnect(null)
            }

            override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                handleDisconnect(t.message ?: "连接失败")
            }
        })
    }

    private fun startHeartbeat(webSocket: WebSocket) {
        heartbeatJob?.cancel()
        heartbeatJob = scope.launch {
            while (isActive && shouldRun && activeSocket === webSocket) {
                delay(15_000L)
                val ping = PingMessage(ts = System.currentTimeMillis())
                if (!webSocket.send(json.encodeToString(ping))) {
                    break
                }
            }
        }
    }

    private fun handleDisconnect(errorMessage: String?) {
        heartbeatJob?.cancel()
        activeSocket = null
        _connectionState.value = TransportState.DISCONNECTED
        if (errorMessage != null) {
            _lastError.value = errorMessage
        }
        if (!shouldRun) return

        reconnectJob?.cancel()
        reconnectJob = scope.launch {
            val delays = longArrayOf(1000L, 2000L, 5000L, 10_000L)
            val delayMs = delays[reconnectAttempt.coerceAtMost(delays.lastIndex)]
            reconnectAttempt++
            delay(delayMs)
            if (shouldRun) {
                openSocket()
            }
        }
    }
}
