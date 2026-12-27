package io.github.ruchitdonga.swift;

import java.io.IOException;
import java.io.InputStream;
import java.net.InetSocketAddress;
import java.net.Socket;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.HashSet;
import java.util.List;
import java.util.Locale;
import java.util.Set;
import java.util.concurrent.ArrayBlockingQueue;
import java.util.concurrent.BlockingQueue;
import java.util.concurrent.TimeUnit;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/** Sends files to one PC. The steps are those of `run_send` in src/nearby/mod.rs. */
final class Transfer extends Thread {
    /** A file (or something like one) to send. */
    interface Source {
        String name();

        /** Must be what `open` gives, to the byte. */
        long size();

        /** Seconds since 1970, or 0. */
        long time();

        InputStream open() throws IOException;
    }

    /** Who we are, and the PCs we remember. */
    interface Store {
        String id();

        String name();

        /** Null when we don't remember it. */
        byte[] secret(String id);

        void remember(String id, String name, byte[] secret);
    }

    enum Stage {
        CONNECTING,
        /** Both people compare the code. */
        CHECK,
        /** The PC asks its user. */
        ASKED,
        MOVING,
        DONE,
        FAILED,
    }

    private static final int HELLO = 1, PROOF = 2, OFFER = 3, OFFERED = 4, ACCEPT = 5, DECLINE = 6;
    private static final int FILE = 7, DATA = 8, END = 9, ALL = 10, DONE = 11, FAIL = 12;
    private static final long PEOPLE = 180_000, NET = 30_000;
    private static final int CHUNK = 256 * 1024;

    // Read by the screen at any time.
    volatile Stage stage = Stage.CONNECTING;
    volatile String peer, code = "", error = "";
    volatile boolean trusted;
    volatile long done, started, finished;
    volatile int skipped;
    final List<Source> files;
    final long bytes;

    private final InetSocketAddress addr;
    private final Store store;
    private final Runnable changed;
    private final BlockingQueue<Integer> answers = new ArrayBlockingQueue<>(4);
    private volatile boolean stop;
    private volatile Socket socket;
    private volatile long moved;

    Transfer(InetSocketAddress addr, String peer, List<Source> files, Store store, Runnable changed) {
        super("transfer");
        this.addr = addr;
        this.peer = peer;
        this.files = files;
        this.store = store;
        this.changed = changed;
        long n = 0;
        for (Source f : files) n += f.size();
        bytes = n;
    }

    boolean over() {
        return stage == Stage.DONE || stage == Stage.FAILED;
    }

    /** The user says the codes are the same. */
    void same(boolean remember) {
        answers.offer(remember ? 2 : 1);
    }

    void cancel() {
        stop = true;
        answers.offer(0);
        Socket s = socket;
        // Closing may wait for the network, which the screen's thread mustn't.
        if (s != null) new Thread(() -> Wire.close(s)).start();
    }

    private void set(Stage s) {
        stage = s;
        changed.run();
    }

    @Override
    public void run() {
        Stage last = Stage.DONE;
        try {
            work();
        } catch (Wire.Failure e) {
            error = stop ? "Cancelled" : e.getMessage();
            last = Stage.FAILED;
        } catch (JSONException | RuntimeException e) {
            error = stop ? "Cancelled" : "Something went wrong: " + e;
            last = Stage.FAILED;
        }
        Socket s = socket;
        if (s != null) Wire.close(s);
        finished = Wire.now();
        set(last);
    }

    private void work() throws Wire.Failure, JSONException {
        if (!Search.isLocal(addr.getAddress())) {
            throw new Wire.Failure("Only addresses in your own network work");
        }
        if (files.isEmpty()) throw new Wire.Failure("There is nothing to send");
        Socket s = new Socket();
        socket = s;
        try {
            if (stop) throw new Wire.Failure("Cancelled");
            s.connect(addr, 8000);
        } catch (IOException e) {
            throw new Wire.Failure(
                    "Can't reach that PC. Is Swift open there, with \"Receive files\" switched on?");
        }
        Wire w = new Wire(s);

        JSONObject me = new JSONObject();
        me.put("id", store.id()).put("name", store.name()).put("phone", true);
        w.send(HELLO, text(me.toString()));
        Wire.Message m = w.next(NET);
        String id = "", name = "";
        try {
            JSONObject they = new JSONObject(new String(m.body, StandardCharsets.UTF_8));
            id = they.optString("id");
            name = Search.cleanName(they.optString("name"));
        } catch (JSONException e) {
            // Refused below.
        }
        if (m.kind != HELLO || !Search.isId(id)) throw new Wire.Failure(Wire.NOT_SWIFT);
        peer = name.isEmpty() ? "PC" : name;
        byte[] secret = store.secret(id);
        // Without a secret: random bytes, which prove nothing.
        w.send(PROOF, secret == null ? Wire.random(32) : w.proof(secret));
        m = w.next(NET);
        trusted = m.kind == PROOF && secret != null && w.proves(secret, m.body);

        boolean remember = false;
        if (!trusted) {
            code = w.code;
            set(Stage.CHECK);
            remember = ask(w);
        }
        set(Stage.ASKED);
        offer(w);
        w.send(OFFERED, new byte[] {(byte) (remember ? 1 : 0)});
        m = w.next(PEOPLE + NET);
        if (m.kind == DECLINE) throw new Wire.Failure(said(m.body, "They said no"));
        if (m.kind == FAIL) throw new Wire.Failure(said(m.body, "The PC stopped"));
        if (m.kind != ACCEPT) throw new Wire.Failure(Wire.WRONG);
        if (remember && m.body.length > 0 && m.body[0] == 1) store.remember(id, peer, w.pair);

        started = moved = Wire.now();
        set(Stage.MOVING);
        move(w);
    }

    /** Waits for the user, and notices when the PC leaves meanwhile. */
    private boolean ask(Wire w) throws Wire.Failure {
        long until = Wire.now() + PEOPLE;
        while (Wire.now() < until) {
            Integer a = null;
            try {
                a = answers.poll(300, TimeUnit.MILLISECONDS);
            } catch (InterruptedException e) {
                // Asks again.
            }
            if (stop || a != null && a == 0) throw new Wire.Failure("Cancelled");
            if (a != null) return a == 2;
            if (w.waiting(1)) {
                Wire.Message m = w.next(2000);
                throw new Wire.Failure(m.kind == FAIL || m.kind == DECLINE
                        ? said(m.body, "The PC stopped") : Wire.WRONG);
            }
        }
        throw new Wire.Failure("Nobody answered");
    }

    /** The names go out only now: to a PC that was checked. */
    private void offer(Wire w) throws Wire.Failure {
        JSONArray part = new JSONArray();
        int size = 0;
        for (String[] f : names(files)) {
            int n = f[0].length() * 6 + 64;
            if (size + n > Wire.MAX - 64) {
                w.send(OFFER, text(part.toString()));
                part = new JSONArray();
                size = 0;
            }
            size += n;
            part.put(new JSONArray().put(f[0]).put(Long.parseLong(f[1])).put(Long.parseLong(f[2])));
        }
        w.send(OFFER, text(part.toString()));
    }

    /** Names the PC accepts, each one once; with size and time. */
    static List<String[]> names(List<Source> files) {
        List<String[]> v = new ArrayList<>();
        Set<String> used = new HashSet<>();
        for (Source f : files) {
            String n = f.name() == null ? "" : f.name().replaceAll("[/\\\\\\p{Cntrl}]", "_").trim();
            if (n.isEmpty() || n.equals(".") || n.equals("..")) n = "File";
            int dot = n.lastIndexOf('.');
            String ext = dot > 0 && n.length() - dot <= 12 ? n.substring(dot) : "";
            String stem = n.substring(0, n.length() - ext.length());
            if (stem.length() > 120) {
                int cut = Character.isHighSurrogate(stem.charAt(119)) ? 119 : 120;
                stem = stem.substring(0, cut);
            }
            String name = stem + ext;
            for (int i = 2; !used.add(name.toLowerCase(Locale.ROOT)); i++) {
                name = stem + " (" + i + ")" + ext;
            }
            v.add(new String[] {name, "" + f.size(), "" + Math.max(0, f.time())});
        }
        return v;
    }

    private void move(Wire w) throws Wire.Failure {
        // The PC may say why it stops while we are still sending.
        String[] verdict = {null};
        Thread listener =
                new Thread(
                        () -> {
                            String v = hear(w);
                            synchronized (verdict) {
                                verdict[0] = v;
                            }
                            // We may be stuck sending to a PC that no longer reads.
                            if (!v.isEmpty()) w.close();
                        },
                        "listen");
        listener.setDaemon(true);
        listener.start();
        Wire.Failure ours = null;
        try {
            sendFiles(w);
        } catch (Wire.Failure e) {
            ours = e;
        }
        // Lots of small files can take the PC a moment to put in their place.
        try {
            listener.join(ours == null ? 120_000 : 1000);
        } catch (InterruptedException e) {
            // Then without its last word.
        }
        synchronized (verdict) {
            if (verdict[0] == null) throw ours != null ? ours : new Wire.Failure("The PC doesn't answer");
            if (!verdict[0].isEmpty()) throw new Wire.Failure(verdict[0]);
        }
        if (ours != null) throw ours;
    }

    /** Empty when all is well. */
    private String hear(Wire w) {
        while (!w.waiting(1000)) {
            if (stop) return "Cancelled";
            if (Wire.now() - moved > 120_000) return "The PC doesn't answer";
        }
        try {
            Wire.Message m = w.next(NET);
            if (m.kind == DONE) return "";
            return m.kind == FAIL ? said(m.body, "The PC stopped") : Wire.WRONG;
        } catch (Wire.Failure e) {
            return e.getMessage();
        }
    }

    private void sendFiles(Wire w) throws Wire.Failure {
        byte[] buf = new byte[CHUNK];
        long shown = 0;
        for (int i = 0; i < files.size(); i++) {
            Source f = files.get(i);
            w.send(FILE, new byte[] {(byte) i, (byte) (i >> 8), (byte) (i >> 16), (byte) (i >> 24)});
            long left = f.size();
            boolean good = false;
            try (InputStream in = f.open()) {
                while (left > 0) {
                    if (stop) throw new Wire.Failure("Cancelled");
                    int n = in.read(buf, 0, (int) Math.min(left, CHUNK));
                    if (n <= 0) break;
                    w.send(DATA, buf, n);
                    left -= n;
                    done += n;
                    moved = Wire.now();
                    if (moved - shown > 80) {
                        shown = moved;
                        changed.run();
                    }
                }
                // More than was offered: it changed, half of it is no use.
                good = left == 0 && in.read() < 0;
            } catch (IOException | RuntimeException e) {
                // The PC throws away what it has of this one.
            }
            if (!good) skipped++;
            w.send(END, new byte[] {(byte) (good ? 1 : 0)});
        }
        w.send(ALL, new byte[0]);
        changed.run();
    }

    /** A short text from the PC. */
    private static String said(byte[] b, String otherwise) {
        String s = new String(b, StandardCharsets.UTF_8).replaceAll("\\p{Cntrl}", "");
        if (s.length() > 200) s = s.substring(0, 200);
        return s.isEmpty() ? otherwise : s;
    }

    private static byte[] text(String s) {
        return s.getBytes(StandardCharsets.UTF_8);
    }
}
