package com.floatlyrics.android.media

import android.content.BroadcastReceiver
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.media.MediaMetadata
import android.media.VolumeProvider
import android.media.session.MediaController
import android.media.session.MediaSession
import android.media.session.MediaSessionManager
import android.media.session.PlaybackState
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import com.floatlyrics.android.protocol.PlaybackSnapshot
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlin.math.abs
import kotlin.math.roundToInt

class MediaSessionMonitor(private val context: Context) {

    companion object {
        private const val ACTION_VOLUME_CHANGED = "android.media.VOLUME_CHANGED_ACTION"
        private const val EXTRA_VOLUME_STREAM_TYPE = "android.media.EXTRA_VOLUME_STREAM_TYPE"

        private val SUPPORTED_PACKAGES = mapOf(
            "com.tencent.qqmusic" to "qqmusic",
            "com.netease.cloudmusic" to "netease",
        )

        fun hasNotificationAccess(context: Context): Boolean {
            return NotificationManagerCompat
                .getEnabledListenerPackages(context)
                .contains(context.packageName)
        }
    }

    private data class PendingPausedSeek(
        val trackSig: String,
        val targetPositionMs: Long,
        val originalPositionMs: Long,
        val updatedAtElapsedMs: Long,
        val reappliedOnPlay: Boolean = false,
    )

    private data class VolumeApplyResult(
        val target: Int,
        val immediateActual: Int,
        val isAsync: Boolean,
    )

    private val sessionManager =
        context.getSystemService(Context.MEDIA_SESSION_SERVICE) as MediaSessionManager
    private val audioManager =
        context.getSystemService(Context.AUDIO_SERVICE) as AudioManager
    private val listenerComponent =
        ComponentName(context, MediaNotificationListener::class.java)
    private val mainHandler = Handler(Looper.getMainLooper())

    private val _currentSnapshot = MutableStateFlow<PlaybackSnapshot?>(null)
    val currentSnapshot: StateFlow<PlaybackSnapshot?> = _currentSnapshot.asStateFlow()

    private val trackedControllers =
        mutableMapOf<MediaSession.Token, Pair<MediaController, MediaController.Callback>>()

    private var activeSessionsListener: MediaSessionManager.OnActiveSessionsChangedListener? = null
    private var volumeReceiver: BroadcastReceiver? = null
    private var audioDeviceCallback: AudioDeviceCallback? = null
    private var pendingPausedSeek: PendingPausedSeek? = null
    private var pendingSeekCheckRunnable: Runnable? = null
    private var pendingVolumeVerifyRunnable: Runnable? = null
    private var pendingVolumeFallbackRunnable: Runnable? = null
    private var started = false

    fun start() {
        if (started) return
        if (!hasNotificationAccess(context)) {
            _currentSnapshot.value = null
            return
        }
        started = true

        val listener = MediaSessionManager.OnActiveSessionsChangedListener { controllers ->
            syncControllers(controllers.orEmpty())
        }
        activeSessionsListener = listener

        try {
            sessionManager.addOnActiveSessionsChangedListener(listener, listenerComponent, mainHandler)
            val initial = sessionManager.getActiveSessions(listenerComponent)
            syncControllers(initial)
            registerVolumeReceiver()
            registerAudioDeviceCallback()
        } catch (_: SecurityException) {
            stop()
        }
    }

    fun stop() {
        started = false
        cancelPendingSeekCheck()
        cancelPendingVolumeVerify()
        cancelPendingVolumeFallback()
        pendingPausedSeek = null
        unregisterVolumeReceiver()
        unregisterAudioDeviceCallback()
        activeSessionsListener?.let { listener ->
            try {
                sessionManager.removeOnActiveSessionsChangedListener(listener)
            } catch (_: Exception) {
            }
        }
        activeSessionsListener = null

        trackedControllers.values.forEach { (controller, callback) ->
            try {
                controller.unregisterCallback(callback)
            } catch (_: Exception) {
            }
        }
        trackedControllers.clear()
        _currentSnapshot.value = null
    }

    fun buildFreshSnapshot(): PlaybackSnapshot? {
        val controller = selectPrimaryController() ?: return null
        val snap = extractSnapshot(controller)
        _currentSnapshot.value = snap
        return snap
    }

    fun dispatchControl(action: String, positionMs: Long?, volume: Int? = null): Boolean {
        val normalized = action.lowercase()
        if (normalized == "set_volume") {
            val targetVol = volume ?: return false
            return try {
                val result = applyVolume(selectPrimaryController(), targetVol)
                if (!result.isAsync) {
                    refreshSnapshot()
                }
                scheduleVolumeVerifyRefresh(220L)
                true
            } catch (_: Exception) {
                false
            }
        }

        val controller = selectPrimaryController() ?: return false
        return try {
            val controls = controller.transportControls
            val isPlaying = isControllerPlaying(controller)
            val trackSig = buildTrackSig(controller)

            when (normalized) {
                "play_pause" -> {
                    if (isPlaying) {
                        cancelPendingSeekCheck()
                        pendingPausedSeek = null
                        controls.pause()
                    } else {
                        controls.play()
                        if (trackSig != null && pendingPausedSeek?.trackSig == trackSig) {
                            schedulePendingSeekCheck(trackSig)
                        }
                    }
                    true
                }
                "play" -> {
                    controls.play()
                    if (!isPlaying && trackSig != null && pendingPausedSeek?.trackSig == trackSig) {
                        schedulePendingSeekCheck(trackSig)
                    }
                    true
                }
                "pause" -> {
                    cancelPendingSeekCheck()
                    pendingPausedSeek = null
                    controls.pause()
                    true
                }
                "next" -> {
                    cancelPendingSeekCheck()
                    pendingPausedSeek = null
                    controls.skipToNext()
                    true
                }
                "previous" -> {
                    cancelPendingSeekCheck()
                    pendingPausedSeek = null
                    controls.skipToPrevious()
                    true
                }
                "seek" -> {
                    val target = positionMs ?: return false
                    val clamped = clampPosition(controller, target)
                    cancelPendingSeekCheck()
                    if (!isPlaying && trackSig != null) {
                        val rawPos = controller.playbackState?.position?.coerceAtLeast(0L) ?: 0L
                        val existing = pendingPausedSeek
                        val origPos = if (existing != null && existing.trackSig == trackSig) {
                            existing.originalPositionMs
                        } else {
                            rawPos
                        }
                        pendingPausedSeek = PendingPausedSeek(
                            trackSig = trackSig,
                            targetPositionMs = clamped,
                            originalPositionMs = origPos,
                            updatedAtElapsedMs = SystemClock.elapsedRealtime(),
                        )
                    } else {
                        pendingPausedSeek = null
                    }
                    controls.seekTo(clamped)
                    refreshSnapshot()
                    true
                }
                "seek_and_play" -> {
                    val target = positionMs ?: return false
                    val clamped = clampPosition(controller, target)
                    cancelPendingSeekCheck()
                    if (isPlaying) {
                        pendingPausedSeek = null
                        controls.seekTo(clamped)
                    } else {
                        if (trackSig != null) {
                            val rawPos = controller.playbackState?.position?.coerceAtLeast(0L) ?: 0L
                            val existing = pendingPausedSeek
                            val origPos = if (existing != null && existing.trackSig == trackSig) {
                                existing.originalPositionMs
                            } else {
                                rawPos
                            }
                            pendingPausedSeek = PendingPausedSeek(
                                trackSig = trackSig,
                                targetPositionMs = clamped,
                                originalPositionMs = origPos,
                                updatedAtElapsedMs = SystemClock.elapsedRealtime(),
                            )
                        }
                        controls.seekTo(clamped)
                        controls.play()
                        if (trackSig != null) {
                            schedulePendingSeekCheck(trackSig)
                        }
                    }
                    refreshSnapshot()
                    true
                }
                else -> false
            }
        } catch (_: Exception) {
            false
        }
    }

    private fun registerVolumeReceiver() {
        if (volumeReceiver != null) return
        val receiver = object : BroadcastReceiver() {
            override fun onReceive(ctx: Context?, intent: Intent?) {
                if (intent?.action != ACTION_VOLUME_CHANGED) return
                val streamType = intent.getIntExtra(EXTRA_VOLUME_STREAM_TYPE, AudioManager.STREAM_MUSIC)
                if (streamType == AudioManager.STREAM_MUSIC) {
                    refreshSnapshot()
                }
            }
        }
        try {
            ContextCompat.registerReceiver(
                context,
                receiver,
                IntentFilter(ACTION_VOLUME_CHANGED),
                ContextCompat.RECEIVER_EXPORTED,
            )
            volumeReceiver = receiver
        } catch (_: Exception) {
        }
    }

    private fun unregisterVolumeReceiver() {
        volumeReceiver?.let { receiver ->
            try {
                context.unregisterReceiver(receiver)
            } catch (_: Exception) {
            }
        }
        volumeReceiver = null
    }

    private fun registerAudioDeviceCallback() {
        if (audioDeviceCallback != null) return
        val callback = object : AudioDeviceCallback() {
            override fun onAudioDevicesAdded(addedDevices: Array<out AudioDeviceInfo>?) {
                scheduleVolumeVerifyRefresh(180L)
            }

            override fun onAudioDevicesRemoved(removedDevices: Array<out AudioDeviceInfo>?) {
                scheduleVolumeVerifyRefresh(180L)
            }
        }
        try {
            audioManager.registerAudioDeviceCallback(callback, mainHandler)
            audioDeviceCallback = callback
        } catch (_: Exception) {
        }
    }

    private fun unregisterAudioDeviceCallback() {
        audioDeviceCallback?.let { callback ->
            try {
                audioManager.unregisterAudioDeviceCallback(callback)
            } catch (_: Exception) {
            }
        }
        audioDeviceCallback = null
    }

    private fun cancelPendingVolumeVerify() {
        pendingVolumeVerifyRunnable?.let { mainHandler.removeCallbacks(it) }
        pendingVolumeVerifyRunnable = null
    }

    private fun cancelPendingVolumeFallback() {
        pendingVolumeFallbackRunnable?.let { mainHandler.removeCallbacks(it) }
        pendingVolumeFallbackRunnable = null
    }

    private fun scheduleVolumeVerifyRefresh(delayMs: Long) {
        cancelPendingVolumeVerify()
        val runnable = Runnable {
            pendingVolumeVerifyRunnable = null
            if (started) {
                refreshSnapshot()
            }
        }
        pendingVolumeVerifyRunnable = runnable
        mainHandler.postDelayed(runnable, delayMs)
    }

    private fun getMusicMinVolume(): Int {
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            try {
                audioManager.getStreamMinVolume(AudioManager.STREAM_MUSIC).coerceAtLeast(0)
            } catch (_: Exception) {
                0
            }
        } else {
            0
        }
    }

    private fun readEffectiveMusicVolume(minVol: Int, maxVol: Int): Int {
        if (minVol == 0 && audioManager.isStreamMute(AudioManager.STREAM_MUSIC)) {
            return 0
        }
        return audioManager.getStreamVolume(AudioManager.STREAM_MUSIC).coerceIn(minVol, maxVol)
    }

    private fun isControllableRemote(playbackInfo: MediaController.PlaybackInfo?): Boolean {
        return playbackInfo != null &&
            playbackInfo.playbackType == MediaController.PlaybackInfo.PLAYBACK_TYPE_REMOTE &&
            playbackInfo.maxVolume > 0 &&
            playbackInfo.volumeControl != VolumeProvider.VOLUME_CONTROL_FIXED
    }

    private fun readVolume(controller: MediaController?): Pair<Int, Int> {
        val playbackInfo = controller?.playbackInfo
        if (isControllableRemote(playbackInfo) && playbackInfo != null) {
            return playbackInfo.currentVolume.coerceIn(0, playbackInfo.maxVolume) to playbackInfo.maxVolume
        }
        val minVol = getMusicMinVolume()
        val maxVol = audioManager.getStreamMaxVolume(AudioManager.STREAM_MUSIC).coerceAtLeast(1)
        val curVol = readEffectiveMusicVolume(minVol, maxVol)
        return curVol to maxVol
    }

    private fun applyVolumeViaAdjustFallback(
        target: Int,
        minVol: Int,
        maxVol: Int,
    ): Int {
        var current = readEffectiveMusicVolume(minVol, maxVol)
        if (current == target) return current

        if (target <= minVol && minVol == 0) {
            try {
                audioManager.adjustStreamVolume(AudioManager.STREAM_MUSIC, AudioManager.ADJUST_MUTE, 0)
            } catch (_: Exception) {
            }
            val mutedVol = readEffectiveMusicVolume(minVol, maxVol)
            if (mutedVol == 0) {
                return 0
            }
            current = mutedVol
        } else if (audioManager.isStreamMute(AudioManager.STREAM_MUSIC)) {
            try {
                audioManager.adjustStreamVolume(AudioManager.STREAM_MUSIC, AudioManager.ADJUST_UNMUTE, 0)
            } catch (_: Exception) {
            }
            current = readEffectiveMusicVolume(minVol, maxVol)
            if (current == target) return current
        }

        val dir = if (target > current) AudioManager.ADJUST_RAISE else AudioManager.ADJUST_LOWER
        var measuredStep = 0
        for (i in 0 until 24) {
            val prev = current
            try {
                audioManager.adjustStreamVolume(AudioManager.STREAM_MUSIC, dir, 0)
            } catch (_: Exception) {
                break
            }
            current = readEffectiveMusicVolume(minVol, maxVol)
            val deltaMoved = abs(current - prev)
            if (deltaMoved == 0) break
            if (measuredStep == 0) {
                measuredStep = deltaMoved
            }
            val remaining = if (dir > 0) target - current else current - target
            if (remaining <= 0) break
            if (measuredStep > 1 && remaining <= measuredStep / 2) break
        }
        return current
    }

    private fun applyVolume(controller: MediaController?, targetVolume: Int): VolumeApplyResult {
        cancelPendingVolumeFallback()

        val playbackInfo = controller?.playbackInfo
        if (controller != null && isControllableRemote(playbackInfo) && playbackInfo != null) {
            val clamped = targetVolume.coerceIn(0, playbackInfo.maxVolume)
            if (playbackInfo.volumeControl == VolumeProvider.VOLUME_CONTROL_RELATIVE) {
                val cur = playbackInfo.currentVolume.coerceIn(0, playbackInfo.maxVolume)
                val delta = (clamped - cur).coerceIn(-20, 20)
                val dir = if (delta > 0) AudioManager.ADJUST_RAISE else AudioManager.ADJUST_LOWER
                repeat(abs(delta)) {
                    controller.adjustVolume(dir, 0)
                }
            } else {
                controller.setVolumeTo(clamped, 0)
            }
            val after = controller.playbackInfo?.currentVolume?.coerceIn(0, playbackInfo.maxVolume) ?: clamped
            return VolumeApplyResult(target = clamped, immediateActual = after, isAsync = true)
        }

        val minVol = getMusicMinVolume()
        val maxVol = audioManager.getStreamMaxVolume(AudioManager.STREAM_MUSIC).coerceAtLeast(1)
        val clamped = targetVolume.coerceIn(minVol, maxVol)
        val wasMuted = audioManager.isStreamMute(AudioManager.STREAM_MUSIC)
        val before = readEffectiveMusicVolume(minVol, maxVol)

        if (clamped == before) {
            return VolumeApplyResult(target = clamped, immediateActual = before, isAsync = false)
        }

        if (clamped > minVol && wasMuted) {
            try {
                audioManager.adjustStreamVolume(AudioManager.STREAM_MUSIC, AudioManager.ADJUST_UNMUTE, 0)
            } catch (_: Exception) {
            }
        }

        val beforeSet = readEffectiveMusicVolume(minVol, maxVol)
        if (clamped == beforeSet) {
            return VolumeApplyResult(target = clamped, immediateActual = beforeSet, isAsync = false)
        }

        // Tier 1: Synchronous AudioManager.setStreamVolume() for exact 1-step precision
        // (works immediately on stock Android, Xiaomi, Samsung, Huawei, and foreground ColorOS).
        try {
            audioManager.setStreamVolume(AudioManager.STREAM_MUSIC, clamped, 0)
        } catch (_: SecurityException) {
            try {
                audioManager.setStreamVolume(AudioManager.STREAM_MUSIC, clamped, AudioManager.FLAG_SHOW_UI)
            } catch (_: Exception) {
            }
        }

        var actual = readEffectiveMusicVolume(minVol, maxVol)

        // If raising volume moved partway and hit Safe Media Volume warning, retry once with FLAG_SHOW_UI.
        if (clamped > beforeSet && actual > beforeSet && actual < clamped) {
            try {
                audioManager.setStreamVolume(AudioManager.STREAM_MUSIC, clamped, AudioManager.FLAG_SHOW_UI)
                actual = readEffectiveMusicVolume(minVol, maxVol)
            } catch (_: Exception) {
            }
        }

        if (actual != beforeSet) {
            return VolumeApplyResult(
                target = clamped,
                immediateActual = actual,
                isAsync = false,
            )
        }

        // Tier 2: OEM ROMs like ColorOS / OxygenOS (OplusAtlasService / AudioManagerExtImpl) silently
        // reject background AudioManager.setStreamVolume(). Try MediaController.setVolumeTo() first
        // (routes via MediaSessionService in system_server, async), and if still unchanged after 90ms,
        // fall back to Tier 3 (adjustStreamVolume, which ColorOS permits from background).
        if (controller != null &&
            playbackInfo != null &&
            playbackInfo.playbackType == MediaController.PlaybackInfo.PLAYBACK_TYPE_LOCAL &&
            playbackInfo.volumeControl == VolumeProvider.VOLUME_CONTROL_ABSOLUTE &&
            playbackInfo.maxVolume > 0
        ) {
            val sessionTarget = if (playbackInfo.maxVolume == maxVol) {
                clamped
            } else {
                ((clamped.toDouble() / maxVol.toDouble()) * playbackInfo.maxVolume.toDouble())
                    .roundToInt()
                    .coerceIn(0, playbackInfo.maxVolume)
            }
            try {
                controller.setVolumeTo(sessionTarget, 0)
            } catch (_: Exception) {
            }

            val afterImmediate = readEffectiveMusicVolume(minVol, maxVol)
            if (afterImmediate != beforeSet) {
                return VolumeApplyResult(
                    target = clamped,
                    immediateActual = afterImmediate,
                    isAsync = false,
                )
            }

            val fallbackRunnable = Runnable {
                pendingVolumeFallbackRunnable = null
                if (!started) return@Runnable
                val afterSession = readEffectiveMusicVolume(minVol, maxVol)
                if (afterSession == beforeSet) {
                    applyVolumeViaAdjustFallback(clamped, minVol, maxVol)
                }
                refreshSnapshot()
            }
            pendingVolumeFallbackRunnable = fallbackRunnable
            mainHandler.postDelayed(fallbackRunnable, 90L)

            return VolumeApplyResult(
                target = clamped,
                immediateActual = beforeSet,
                isAsync = true,
            )
        }

        // Tier 3 (immediate when no controllable local MediaController is available)
        actual = applyVolumeViaAdjustFallback(clamped, minVol, maxVol)
        return VolumeApplyResult(
            target = clamped,
            immediateActual = actual,
            isAsync = false,
        )
    }

    private fun isControllerPlaying(controller: MediaController): Boolean {
        val state = controller.playbackState?.state ?: PlaybackState.STATE_NONE
        return state == PlaybackState.STATE_PLAYING || state == PlaybackState.STATE_BUFFERING
    }

    private fun clampPosition(controller: MediaController, targetMs: Long): Long {
        val duration = controller.metadata
            ?.getLong(MediaMetadata.METADATA_KEY_DURATION)
            ?.coerceAtLeast(0L)
            ?: 0L
        return if (duration > 0L) {
            targetMs.coerceIn(0L, duration)
        } else {
            targetMs.coerceAtLeast(0L)
        }
    }

    private fun buildTrackSig(controller: MediaController): String? {
        val metadata = controller.metadata ?: return null
        val title = metadata.getString(MediaMetadata.METADATA_KEY_TITLE)?.trim().orEmpty()
        if (title.isEmpty()) return null
        val artist = (
            metadata.getString(MediaMetadata.METADATA_KEY_ARTIST)
                ?: metadata.getString(MediaMetadata.METADATA_KEY_ALBUM_ARTIST)
                ?: metadata.getString(MediaMetadata.METADATA_KEY_DISPLAY_SUBTITLE)
                ?: ""
            ).trim()
        val durationMs = metadata.getLong(MediaMetadata.METADATA_KEY_DURATION).coerceAtLeast(0L)
        return "${controller.packageName}|$title|$artist|$durationMs"
    }

    private fun cancelPendingSeekCheck() {
        pendingSeekCheckRunnable?.let { mainHandler.removeCallbacks(it) }
        pendingSeekCheckRunnable = null
    }

    private fun schedulePendingSeekCheck(expectedTrackSig: String) {
        cancelPendingSeekCheck()
        val runnable = Runnable {
            pendingSeekCheckRunnable = null
            val pending = pendingPausedSeek ?: return@Runnable
            if (pending.trackSig != expectedTrackSig) return@Runnable
            val controller = selectPrimaryController() ?: return@Runnable
            if (buildTrackSig(controller) != expectedTrackSig) return@Runnable
            if (!isControllerPlaying(controller)) return@Runnable

            val pbState = controller.playbackState
            val rawPos = pbState?.position ?: 0L
            val lastUpdate = pbState?.lastPositionUpdateTime ?: 0L
            val speed = pbState?.playbackSpeed?.takeIf { it > 0f } ?: 1.0f
            val curPos = if (lastUpdate > 0L) {
                val elapsed = (SystemClock.elapsedRealtime() - lastUpdate).coerceAtLeast(0L)
                rawPos + (elapsed * speed).toLong()
            } else {
                rawPos
            }

            if (abs(curPos - pending.targetPositionMs) > 1500L && !pending.reappliedOnPlay) {
                pendingPausedSeek = pending.copy(
                    reappliedOnPlay = true,
                    updatedAtElapsedMs = SystemClock.elapsedRealtime(),
                )
                try {
                    controller.transportControls.seekTo(pending.targetPositionMs)
                } catch (_: Exception) {
                }
            }
            refreshSnapshot()
        }
        pendingSeekCheckRunnable = runnable
        mainHandler.postDelayed(runnable, 240L)
    }

    private fun syncControllers(controllers: List<MediaController>) {
        val supported = controllers.filter { it.packageName in SUPPORTED_PACKAGES }
        val activeTokens = supported.map { it.sessionToken }.toSet()

        val iterator = trackedControllers.entries.iterator()
        while (iterator.hasNext()) {
            val entry = iterator.next()
            if (entry.key !in activeTokens) {
                try {
                    entry.value.first.unregisterCallback(entry.value.second)
                } catch (_: Exception) {
                }
                iterator.remove()
            }
        }

        for (controller in supported) {
            if (controller.sessionToken !in trackedControllers) {
                val callback = object : MediaController.Callback() {
                    override fun onMetadataChanged(metadata: MediaMetadata?) {
                        refreshSnapshot()
                    }

                    override fun onPlaybackStateChanged(state: PlaybackState?) {
                        refreshSnapshot()
                    }

                    override fun onAudioInfoChanged(info: MediaController.PlaybackInfo) {
                        refreshSnapshot()
                    }

                    override fun onSessionDestroyed() {
                        trackedControllers.remove(controller.sessionToken)
                        refreshSnapshot()
                    }
                }
                controller.registerCallback(callback, mainHandler)
                trackedControllers[controller.sessionToken] = controller to callback
            }
        }

        refreshSnapshot()
    }

    private fun refreshSnapshot() {
        val primary = selectPrimaryController()
        _currentSnapshot.value = primary?.let { extractSnapshot(it) }
    }

    private fun selectPrimaryController(): MediaController? {
        val controllers = trackedControllers.values.map { it.first }
        if (controllers.isEmpty()) return null

        val playing = controllers.firstOrNull { controller ->
            val state = controller.playbackState?.state
            state == PlaybackState.STATE_PLAYING || state == PlaybackState.STATE_BUFFERING
        }
        if (playing != null) return playing

        return controllers.firstOrNull { controller ->
            !controller.metadata?.getString(MediaMetadata.METADATA_KEY_TITLE).isNullOrBlank()
        } ?: controllers.firstOrNull()
    }

    private fun extractSnapshot(controller: MediaController): PlaybackSnapshot? {
        val metadata = controller.metadata ?: return null
        val title = metadata.getString(MediaMetadata.METADATA_KEY_TITLE)?.trim().orEmpty()
        if (title.isEmpty()) return null

        val artist = (
            metadata.getString(MediaMetadata.METADATA_KEY_ARTIST)
                ?: metadata.getString(MediaMetadata.METADATA_KEY_ALBUM_ARTIST)
                ?: metadata.getString(MediaMetadata.METADATA_KEY_DISPLAY_SUBTITLE)
                ?: ""
            ).trim()
        val album = metadata.getString(MediaMetadata.METADATA_KEY_ALBUM)?.trim().orEmpty()
        val durationMs = metadata.getLong(MediaMetadata.METADATA_KEY_DURATION).coerceAtLeast(0L)

        val pbState = controller.playbackState
        val stateCode = pbState?.state ?: PlaybackState.STATE_NONE
        val isPlaying =
            stateCode == PlaybackState.STATE_PLAYING || stateCode == PlaybackState.STATE_BUFFERING
        val speed = pbState?.playbackSpeed?.takeIf { it > 0f } ?: 1.0f

        val rawPosition = pbState?.position ?: 0L
        val lastUpdate = pbState?.lastPositionUpdateTime ?: 0L
        var computedPosition = if (isPlaying && lastUpdate > 0L) {
            val elapsed = (SystemClock.elapsedRealtime() - lastUpdate).coerceAtLeast(0L)
            rawPosition + (elapsed * speed).toLong()
        } else {
            rawPosition
        }

        val trackSig = "${controller.packageName}|$title|$artist|$durationMs"
        val pending = pendingPausedSeek
        if (pending != null) {
            val nowElapsed = SystemClock.elapsedRealtime()
            if (pending.trackSig != trackSig) {
                pendingPausedSeek = null
            } else if (!isPlaying) {
                if (abs(rawPosition - pending.targetPositionMs) <= 1500L) {
                    pendingPausedSeek = null
                } else if (
                    abs(rawPosition - pending.originalPositionMs) <= 1500L ||
                    nowElapsed - pending.updatedAtElapsedMs < 1500L
                ) {
                    computedPosition = pending.targetPositionMs
                } else {
                    pendingPausedSeek = null
                }
            } else {
                if (abs(computedPosition - pending.targetPositionMs) <= 2000L) {
                    pendingPausedSeek = null
                } else if (!pending.reappliedOnPlay && nowElapsed - pending.updatedAtElapsedMs < 120_000L) {
                    pendingPausedSeek = pending.copy(
                        reappliedOnPlay = true,
                        updatedAtElapsedMs = nowElapsed,
                    )
                    mainHandler.post {
                        try {
                            controller.transportControls.seekTo(pending.targetPositionMs)
                        } catch (_: Exception) {
                        }
                    }
                    computedPosition = pending.targetPositionMs
                } else if (pending.reappliedOnPlay && nowElapsed - pending.updatedAtElapsedMs < 1500L) {
                    computedPosition = pending.targetPositionMs
                } else {
                    pendingPausedSeek = null
                }
            }
        }

        val clampedPosition = if (durationMs > 0L) {
            computedPosition.coerceIn(0L, durationMs)
        } else {
            computedPosition.coerceAtLeast(0L)
        }

        val packageName = controller.packageName
        val source = SUPPORTED_PACKAGES[packageName] ?: "other"
        val (vol, maxVol) = readVolume(controller)

        return PlaybackSnapshot(
            source = source,
            packageName = packageName,
            title = title,
            artist = artist,
            album = album,
            durationMs = durationMs,
            positionMs = clampedPosition,
            playbackSpeed = speed,
            isPlaying = isPlaying,
            volume = vol,
            maxVolume = maxVol,
            sentAtMs = System.currentTimeMillis(),
        )
    }
}
