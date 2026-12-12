package com.floatlyrics.android.media

import android.content.ComponentName
import android.content.Context
import android.media.MediaMetadata
import android.media.session.MediaController
import android.media.session.MediaSession
import android.media.session.MediaSessionManager
import android.media.session.PlaybackState
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import androidx.core.app.NotificationManagerCompat
import com.floatlyrics.android.protocol.PlaybackSnapshot
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

class MediaSessionMonitor(private val context: Context) {

    companion object {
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

    private val sessionManager =
        context.getSystemService(Context.MEDIA_SESSION_SERVICE) as MediaSessionManager
    private val listenerComponent =
        ComponentName(context, MediaNotificationListener::class.java)
    private val mainHandler = Handler(Looper.getMainLooper())

    private val _currentSnapshot = MutableStateFlow<PlaybackSnapshot?>(null)
    val currentSnapshot: StateFlow<PlaybackSnapshot?> = _currentSnapshot.asStateFlow()

    private val trackedControllers =
        mutableMapOf<MediaSession.Token, Pair<MediaController, MediaController.Callback>>()

    private var activeSessionsListener: MediaSessionManager.OnActiveSessionsChangedListener? = null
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
        } catch (_: SecurityException) {
            stop()
        }
    }

    fun stop() {
        started = false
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

    fun dispatchControl(action: String, positionMs: Long?): Boolean {
        val controller = selectPrimaryController() ?: return false
        return try {
            val controls = controller.transportControls
            when (action.lowercase()) {
                "play_pause" -> {
                    val state = controller.playbackState?.state
                    val isPlaying =
                        state == PlaybackState.STATE_PLAYING || state == PlaybackState.STATE_BUFFERING
                    if (isPlaying) controls.pause() else controls.play()
                    true
                }
                "play" -> {
                    controls.play()
                    true
                }
                "pause" -> {
                    controls.pause()
                    true
                }
                "next" -> {
                    controls.skipToNext()
                    true
                }
                "previous" -> {
                    controls.skipToPrevious()
                    true
                }
                "seek" -> {
                    val target = positionMs ?: return false
                    val duration = controller.metadata
                        ?.getLong(MediaMetadata.METADATA_KEY_DURATION)
                        ?.coerceAtLeast(0L)
                        ?: 0L
                    val clamped = if (duration > 0L) {
                        target.coerceIn(0L, duration)
                    } else {
                        target.coerceAtLeast(0L)
                    }
                    controls.seekTo(clamped)
                    true
                }
                else -> false
            }
        } catch (_: Exception) {
            false
        }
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
        val computedPosition = if (isPlaying && lastUpdate > 0L) {
            val elapsed = (SystemClock.elapsedRealtime() - lastUpdate).coerceAtLeast(0L)
            rawPosition + (elapsed * speed).toLong()
        } else {
            rawPosition
        }

        val clampedPosition = if (durationMs > 0L) {
            computedPosition.coerceIn(0L, durationMs)
        } else {
            computedPosition.coerceAtLeast(0L)
        }

        val packageName = controller.packageName
        val source = SUPPORTED_PACKAGES[packageName] ?: "other"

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
            sentAtMs = System.currentTimeMillis(),
        )
    }
}
