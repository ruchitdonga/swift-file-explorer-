package io.github.ruchitdonga.swift;

import java.io.IOException;
import java.net.DatagramPacket;
import java.net.DatagramSocket;
import java.net.Inet4Address;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.InterfaceAddress;
import java.net.NetworkInterface;
import java.net.SocketTimeoutException;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;

/** Looks for PCs in the local network until it is stopped. See src/nearby/discover.rs. */
final class Search extends Thread {
    static final int PORT = 47821;

    static final class Peer {
        final String id, name;
        final InetSocketAddress addr;
        long seen;

        Peer(String id, String name, InetSocketAddress addr) {
            this.id = id;
            this.name = name;
            this.addr = addr;
        }
    }

    private final int port;
    private final Runnable changed;
    private final byte[] nonce = Wire.random(8);
    private final List<Peer> found = new ArrayList<>();
    private volatile boolean stop;
    /** Another place to ask. Tests: a PC on the same machine. */
    volatile InetAddress also;

    Search(int port, Runnable changed) {
        super("search");
        this.port = port;
        this.changed = changed;
        setDaemon(true);
    }

    void end() {
        stop = true;
    }

    List<Peer> peers() {
        synchronized (found) {
            return new ArrayList<>(found);
        }
    }

    static boolean isLocal(InetAddress a) {
        return a instanceof Inet4Address
                && (a.isSiteLocalAddress() || a.isLinkLocalAddress() || a.isLoopbackAddress());
    }

    /** "192.168.1.20" or "192.168.1.20:47821"; never asks a name server. */
    static InetSocketAddress parse(String s, int port) {
        String[] hp = s.trim().split(":", -1);
        String[] n = hp[0].split("\\.", -1);
        if (hp.length > 2 || n.length != 4) return null;
        try {
            byte[] ip = new byte[4];
            for (int i = 0; i < 4; i++) {
                int v = Integer.parseInt(n[i]);
                if (v < 0 || v > 255) return null;
                ip[i] = (byte) v;
            }
            if (hp.length == 2) port = Integer.parseInt(hp[1]);
            InetAddress a = InetAddress.getByAddress(ip);
            return port > 0 && port < 65536 && isLocal(a) ? new InetSocketAddress(a, port) : null;
        } catch (NumberFormatException | IOException e) {
            return null;
        }
    }

    /** Safe to show: short, one line, no marks that turn the writing around. */
    static String cleanName(String s) {
        StringBuilder b = new StringBuilder();
        s.codePoints()
                .filter(
                        c ->
                                !Character.isISOControl(c)
                                        && !(c >= 0x200B && c <= 0x200F)
                                        && !(c >= 0x2028 && c <= 0x202E)
                                        && !(c >= 0x2060 && c <= 0x206F)
                                        && c != 0xFEFF)
                .limit(40)
                .forEach(b::appendCodePoint);
        return b.toString().trim();
    }

    static boolean isId(String s) {
        return s.matches("[0-9a-fA-F]{32}");
    }

    static Peer answer(byte[] m, int len, byte[] nonce, InetAddress from) {
        byte[] head = Blake3.join("SWIFTNB1!".getBytes(StandardCharsets.US_ASCII), nonce);
        if (len < head.length + 34 || !Arrays.equals(head, Arrays.copyOf(m, head.length))) {
            return null;
        }
        int at = head.length;
        int port = (m[at] & 255) | (m[at + 1] & 255) << 8;
        String id = new String(m, at + 2, 32, StandardCharsets.US_ASCII);
        if (!isId(id) || port == 0 || !isLocal(from)) return null;
        String name = cleanName(new String(m, at + 34, len - at - 34, StandardCharsets.UTF_8));
        return new Peer(id, name.isEmpty() ? "PC" : name, new InetSocketAddress(from, port));
    }

    /** Where to ask: the broadcast address of each local network. */
    private static List<InetAddress> networks() {
        List<InetAddress> v = new ArrayList<>();
        try {
            for (NetworkInterface i : Collections.list(NetworkInterface.getNetworkInterfaces())) {
                if (!i.isUp() || i.isLoopback() || i.isPointToPoint()) continue;
                for (InterfaceAddress a : i.getInterfaceAddresses()) {
                    if (a.getBroadcast() != null && isLocal(a.getAddress())) {
                        v.add(a.getBroadcast());
                    }
                }
            }
        } catch (IOException | RuntimeException e) {
            // No network at the moment.
        }
        return v;
    }

    @Override
    public void run() {
        byte[] ask = Blake3.join("SWIFTNB1?".getBytes(StandardCharsets.US_ASCII), nonce);
        while (!stop) {
            // A new socket now and then: Wi-Fi may come and go.
            try (DatagramSocket s = new DatagramSocket()) {
                s.setBroadcast(true);
                s.setSoTimeout(150);
                long until = Wire.now() + 9000, asked = 0;
                while (!stop && Wire.now() < until) {
                    if (asked == 0 || Wire.now() - asked > 1500) {
                        asked = Wire.now();
                        List<InetAddress> to = networks();
                        to.add(InetAddress.getByAddress(new byte[] {-1, -1, -1, -1}));
                        if (also != null) to.add(also);
                        for (InetAddress a : to) {
                            try {
                                s.send(new DatagramPacket(ask, ask.length, a, port));
                            } catch (IOException | RuntimeException e) {
                                // This network doesn't want it; others may.
                            }
                        }
                    }
                    hear(s);
                }
            } catch (IOException | RuntimeException e) {
                pause();
            }
        }
    }

    private static void pause() {
        try {
            Thread.sleep(500);
        } catch (InterruptedException e) {
            // Goes on sooner.
        }
    }

    private void hear(DatagramSocket s) throws IOException {
        DatagramPacket p = new DatagramPacket(new byte[256], 256);
        Peer n = null;
        try {
            s.receive(p);
            n = answer(p.getData(), p.getLength(), nonce, p.getAddress());
        } catch (SocketTimeoutException e) {
            // Nobody just now.
        }
        boolean new_ = false;
        synchronized (found) {
            if (n != null) {
                n.seen = Wire.now();
                int at = -1;
                for (int i = 0; i < found.size(); i++) if (found.get(i).id.equals(n.id)) at = i;
                if (at < 0 && found.size() < 50) {
                    found.add(n);
                    new_ = true;
                } else if (at >= 0 && found.get(at).addr.equals(n.addr)) {
                    // Reachable in two ways: stay with the first.
                    new_ = !found.get(at).name.equals(n.name);
                    found.set(at, n);
                }
            }
            new_ |= found.removeIf(o -> Wire.now() - o.seen > 7000);
        }
        if (new_) changed.run();
    }
}
