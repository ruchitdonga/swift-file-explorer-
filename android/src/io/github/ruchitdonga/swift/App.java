package io.github.ruchitdonga.swift;

import android.app.Application;
import android.content.Context;
import android.content.SharedPreferences;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.net.NetworkRequest;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.provider.Settings;
import android.util.Base64;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;

/** What outlives the screen: the transfer, who we are, and the PCs we remember. */
public final class App extends Application implements Transfer.Store {
    /** The one that runs, or ran last. */
    static volatile Transfer transfer;
    /** The screen and the notification; called on the main thread. */
    static final List<Runnable> watchers = new ArrayList<>();

    private static final Handler MAIN = new Handler(Looper.getMainLooper());
    private static final Runnable TELL =
            () -> {
                for (Runnable w : new ArrayList<>(watchers)) w.run();
            };

    /** From any thread. */
    static void changed() {
        MAIN.removeCallbacks(TELL);
        MAIN.post(TELL);
    }

    static boolean busy() {
        Transfer t = transfer;
        return t != null && !t.over();
    }

    @Override
    public void onCreate() {
        super.onCreate();
        // Wi-Fi without internet: Android would send everything over the
        // mobile network, where the PC isn't.
        ConnectivityManager cm = getSystemService(ConnectivityManager.class);
        try {
            cm.registerNetworkCallback(
                    new NetworkRequest.Builder()
                            .addTransportType(NetworkCapabilities.TRANSPORT_WIFI)
                            .build(),
                    new ConnectivityManager.NetworkCallback() {
                        @Override
                        public void onAvailable(Network n) {
                            cm.bindProcessToNetwork(n);
                        }

                        @Override
                        public void onLost(Network n) {
                            if (n.equals(cm.getBoundNetworkForProcess())) {
                                cm.bindProcessToNetwork(null);
                            }
                        }
                    });
        } catch (RuntimeException e) {
            // Then the way Android chooses.
        }
    }

    /** Private to this app, and left out of backups (see the manifest). */
    private SharedPreferences prefs() {
        return getSharedPreferences("swift", Context.MODE_PRIVATE);
    }

    @Override
    public synchronized String id() {
        String id = prefs().getString("id", "");
        if (!Search.isId(id)) {
            StringBuilder b = new StringBuilder();
            for (byte x : Wire.random(16)) b.append(String.format("%02x", x));
            id = b.toString();
            prefs().edit().putString("id", id).apply();
        }
        return id;
    }

    @Override
    public String name() {
        String n = null;
        try {
            n = Settings.Global.getString(getContentResolver(), Settings.Global.DEVICE_NAME);
        } catch (RuntimeException e) {
            // Not every phone tells.
        }
        n = Search.cleanName(n == null || n.isEmpty() ? "" + Build.MODEL : n);
        return n.isEmpty() ? "Phone" : n;
    }

    @Override
    public byte[] secret(String id) {
        String s = prefs().getString("pc " + id, null);
        if (s == null) return null;
        try {
            byte[] b = Base64.decode(s.substring(0, s.indexOf(' ')), Base64.NO_WRAP);
            return b.length == 32 ? b : null;
        } catch (RuntimeException e) {
            return null;
        }
    }

    @Override
    public void remember(String id, String name, byte[] secret) {
        String s = Base64.encodeToString(secret, Base64.NO_WRAP) + " " + name;
        prefs().edit().putString("pc " + id, s).apply();
    }

    void forget(String id) {
        prefs().edit().remove("pc " + id).apply();
    }

    /** Id and name of each. */
    List<String[]> known() {
        List<String[]> v = new ArrayList<>();
        for (Map.Entry<String, ?> e : prefs().getAll().entrySet()) {
            String s = String.valueOf(e.getValue());
            if (e.getKey().startsWith("pc ")) {
                v.add(new String[] {e.getKey().substring(3), s.substring(s.indexOf(' ') + 1)});
            }
        }
        v.sort((a, b) -> a[1].compareToIgnoreCase(b[1]));
        return v;
    }
}
