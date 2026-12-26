package fr.openmindlab.tutti;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.net.wifi.WifiManager;
import android.os.Build;
import android.os.IBinder;
import android.os.PowerManager;

/**
 * Runs while a rehearsal is on. Without it Android freezes the app a few
 * seconds after it leaves the screen (another app, the lock screen) and the
 * musician drops out of the room; it also puts the Wi-Fi radio to sleep
 * between packets, which is heard as stutter. This service keeps the process
 * alive, the processor awake and the Wi-Fi in its low-latency mode.
 */
public class SessionService extends Service {
    private static final String CHANNEL = "session";
    private PowerManager.WakeLock awake;
    private WifiManager.WifiLock wifi;

    static void set(Context context, boolean on) {
        Intent intent = new Intent(context, SessionService.class);
        try {
            if (on) {
                context.startForegroundService(intent);
            } else {
                context.stopService(intent);
            }
        } catch (RuntimeException e) {
            // Android refused (app not on screen): the rehearsal goes on without the protection.
        }
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        NotificationManager manager = (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
        manager.createNotificationChannel(new NotificationChannel(CHANNEL, "Tutti", NotificationManager.IMPORTANCE_LOW));
        PendingIntent back = PendingIntent.getActivity(this, 0,
                new Intent(this, MainActivity.class).setFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP), PendingIntent.FLAG_IMMUTABLE);
        Notification note = new Notification.Builder(this, CHANNEL)
                .setSmallIcon(R.drawable.ic_note)
                .setContentTitle("Tutti")
                .setContentText("Rehearsal in progress")
                .setContentIntent(back)
                .setOngoing(true)
                .build();
        try {
            if (Build.VERSION.SDK_INT >= 30) {
                startForeground(1, note, ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE | ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK);
            } else {
                startForeground(1, note);
            }
        } catch (RuntimeException e) {
            // Microphone not granted yet: playback alone still keeps the app alive.
            try {
                if (Build.VERSION.SDK_INT >= 29) {
                    startForeground(1, note, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK);
                } else {
                    startForeground(1, note);
                }
            } catch (RuntimeException again) {
                stopSelf();
                return START_NOT_STICKY;
            }
        }
        if (awake == null) {
            awake = ((PowerManager) getSystemService(POWER_SERVICE)).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "tutti:session");
            awake.setReferenceCounted(false);
            wifi = ((WifiManager) getApplicationContext().getSystemService(WIFI_SERVICE)).createWifiLock(
                    Build.VERSION.SDK_INT >= 29 ? WifiManager.WIFI_MODE_FULL_LOW_LATENCY : WifiManager.WIFI_MODE_FULL_HIGH_PERF, "tutti:session");
            wifi.setReferenceCounted(false);
        }
        try {
            awake.acquire();
            wifi.acquire();
        } catch (RuntimeException e) {
            // Without the locks the service still protects the process.
        }
        return START_NOT_STICKY;
    }

    @Override
    public void onDestroy() {
        try {
            if (wifi != null && wifi.isHeld()) {
                wifi.release();
            }
            if (awake != null && awake.isHeld()) {
                awake.release();
            }
        } catch (RuntimeException e) {
            // Nothing to do.
        }
        super.onDestroy();
    }

    /** Swiping the app away ends the rehearsal with it. */
    @Override
    public void onTaskRemoved(Intent rootIntent) {
        stopSelf();
        super.onTaskRemoved(rootIntent);
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }
}
