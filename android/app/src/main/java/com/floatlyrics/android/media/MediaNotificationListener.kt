package com.floatlyrics.android.media

import android.service.notification.NotificationListenerService
import android.service.notification.StatusBarNotification

/**
 * Required by Android so MediaSessionManager.getActiveSessions() is authorized
 * for this app once the user grants Notification Access.
 */
class MediaNotificationListener : NotificationListenerService() {
    override fun onListenerConnected() {
        super.onListenerConnected()
    }

    override fun onNotificationPosted(sbn: StatusBarNotification?) {
        // Media metadata is observed via MediaSessionManager rather than notification text.
    }
}
