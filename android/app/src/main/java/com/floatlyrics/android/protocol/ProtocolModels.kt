package com.floatlyrics.android.protocol

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

@Serializable
data class HelloMessage(
    val type: String = "hello",
    @SerialName("protocol_version") val protocolVersion: Int = 1,
    @SerialName("device_name") val deviceName: String,
    @SerialName("app_version") val appVersion: String = "0.2.4",
)

@Serializable
data class PlaybackSnapshot(
    val type: String = "playback",
    val source: String,
    @SerialName("package_name") val packageName: String,
    val title: String,
    val artist: String,
    val album: String,
    @SerialName("duration_ms") val durationMs: Long,
    @SerialName("position_ms") val positionMs: Long,
    @SerialName("playback_speed") val playbackSpeed: Float,
    @SerialName("is_playing") val isPlaying: Boolean,
    val volume: Int? = null,
    @SerialName("max_volume") val maxVolume: Int? = null,
    @SerialName("sent_at_ms") val sentAtMs: Long,
)

@Serializable
data class ClearedMessage(
    val type: String = "cleared",
)

@Serializable
data class PingMessage(
    val type: String = "ping",
    val ts: Long,
)

@Serializable
data class ServerAckEnvelope(
    val type: String,
    val ts: Long? = null,
    @SerialName("matched_source") val matchedSource: String? = null,
    @SerialName("has_lyrics") val hasLyrics: Boolean? = null,
    @SerialName("has_translation") val hasTranslation: Boolean? = null,
    @SerialName("action") val action: String? = null,
    @SerialName("position_ms") val positionMs: Long? = null,
    @SerialName("volume") val volume: Int? = null,
)

data class ServerControlCommand(
    val action: String,
    val positionMs: Long? = null,
    val volume: Int? = null,
)
