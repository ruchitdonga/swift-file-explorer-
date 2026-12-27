package io.github.ruchitdonga.swift;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.ClipData;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.graphics.drawable.Icon;
import android.net.wifi.WifiManager;
import android.os.Build;
import android.os.IBinder;
import android.os.PowerManager;
import java.util.List;

/**
 * Keeps a transfer going while the screen is off or another app is open, and
 * keeps our permission to read the files. The transfer itself is in `App`.
 */
public final class SendService extends Service {
    private static final String CHANNEL = "sending", CANCEL = "cancel";
    private PowerManager.WakeLock awake;
    private WifiManager.WifiLock wifi;
    private long shown;
    private final Runnable watch = this::show;

    /** Starts `t`. Only from the screen. */
    static void start(Context c, Transfer t) {
        App.transfer = t;
        Intent i = new Intent(c, SendService.class);
        // The right to read the files goes with them, and stays as long as
        // the service does.
        ClipData clip = null;
        List<Transfer.Source> files = t.files;
        for (Transfer.Source f : files) {
            if (!(f instanceof Files.Picked)) continue;
            ClipData.Item item = new ClipData.Item(((Files.Picked) f).uri);
            if (clip == null) clip = new ClipData("files", new String[] {"*/*"}, item);
            else clip.addItem(item);
        }
        if (clip != null) {
            i.setClipData(clip);
            i.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
        }
        try {
            c.startForegroundService(i);
        } catch (RuntimeException e) {
            // Thousands of files don't fit into one message to Android, and
            // some files can't be passed on. It works without the service as
            // long as the app is open.
        }
        t.start();
    }

    @Override
    public IBinder onBind(Intent i) {
        return null;
    }

    @Override
    public void onCreate() {
        NotificationChannel ch =
                new NotificationChannel(CHANNEL, "Sending files", NotificationManager.IMPORTANCE_LOW);
        getSystemService(NotificationManager.class).createNotificationChannel(ch);
        App.watchers.add(watch);
    }

    @Override
    public int onStartCommand(Intent i, int flags, int id) {
        Transfer t = App.transfer;
        if (i != null && CANCEL.equals(i.getAction())) {
            if (t != null) t.cancel();
        }
        try {
            if (Build.VERSION.SDK_INT >= 29) {
                startForeground(1, note(t), ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC);
            } else {
                startForeground(1, note(t));
            }
        } catch (RuntimeException e) {
            // Android refuses (its daily limit, for example): as above.
            stopSelf();
            return START_NOT_STICKY;
        }
        if (t == null || t.over()) {
            stopSelf();
        } else if (awake == null) {
            awake =
                    getSystemService(PowerManager.class)
                            .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "swift:sending");
            awake.acquire(6 * 3600_000L);
            wifi =
                    ((WifiManager) getApplicationContext().getSystemService(Context.WIFI_SERVICE))
                            .createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "swift:sending");
            wifi.acquire();
        }
        return START_NOT_STICKY;
    }

    /** Android's limit for this kind of work (six hours a day). */
    @Override
    public void onTimeout(int id, int type) {
        stopSelf();
    }

    private void show() {
        Transfer t = App.transfer;
        if (t == null || t.over()) {
            stopSelf();
            return;
        }
        // Android drops notifications that change too often.
        if (Wire.now() - shown > 700) {
            shown = Wire.now();
            getSystemService(NotificationManager.class).notify(1, note(t));
        }
    }

    private Notification note(Transfer t) {
        PendingIntent open =
                PendingIntent.getActivity(
                        this, 0,
                        new Intent(this, MainActivity.class).setFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
                        PendingIntent.FLAG_IMMUTABLE);
        PendingIntent cancel =
                PendingIntent.getService(
                        this, 1,
                        new Intent(this, SendService.class).setAction(CANCEL),
                        PendingIntent.FLAG_IMMUTABLE);
        Notification.Builder b =
                new Notification.Builder(this, CHANNEL)
                        .setSmallIcon(R.drawable.ic_note)
                        .setColor(0xFFF2700E)
                        .setOngoing(true)
                        .setOnlyAlertOnce(true)
                        .setContentIntent(open)
                        .addAction(
                                new Notification.Action.Builder(
                                                (Icon) null, "Cancel", cancel)
                                        .build());
        if (t == null) return b.setContentTitle("Swift").build();
        b.setContentTitle("Sending to " + t.peer);
        if (t.stage == Transfer.Stage.MOVING) {
            int p = t.bytes == 0 ? 0 : (int) (t.done * 100 / t.bytes);
            b.setProgress(100, p, false).setContentText(Files.size(t.done) + " of " + Files.size(t.bytes));
        } else {
            b.setProgress(0, 0, true).setContentText("Waiting for the PC");
        }
        return b.build();
    }

    @Override
    public void onDestroy() {
        App.watchers.remove(watch);
        if (awake != null && awake.isHeld()) awake.release();
        if (wifi != null && wifi.isHeld()) wifi.release();
    }
}
