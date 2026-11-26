package com.floatlyrics.android.transport

import com.floatlyrics.android.protocol.ServerAckEnvelope
import kotlinx.coroutines.flow.StateFlow

enum class TransportState {
    DISCONNECTED,
    CONNECTING,
    CONNECTED,
}

interface TransportClient {
    val connectionState: StateFlow<TransportState>
    val lastAck: StateFlow<ServerAckEnvelope?>
    val lastError: StateFlow<String?>

    fun connect(host: String, port: Int)
    fun disconnect()
    fun sendText(jsonPayload: String): Boolean
}
