package io.github.ruchitdonga.swift;

import java.io.ByteArrayInputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.IOException;
import java.io.InputStream;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashMap;
import java.util.List;
import java.util.Map;

/**
 * Without a phone: `CoreTest` checks the parts, `CoreTest find` looks for
 * PCs, `CoreTest send <address> <times> <files...>` sends to a real Swift
 * and answers "same" by itself.
 */
public final class CoreTest {
    static int bad = 0;

    static void ok(String what, boolean good) {
        System.out.println((good ? "ok    " : "FAIL  ") + what);
        if (!good) bad++;
    }

    static String hex(byte[] b) {
        StringBuilder s = new StringBuilder();
        for (byte x : b) s.append(String.format("%02x", x));
        return s.toString();
    }

    static byte[] data(int n) {
        byte[] b = new byte[n];
        for (int i = 0; i < n; i++) b[i] = (byte) (i % 251);
        return b;
    }

    static Transfer.Source file(String name, byte[] b, long size) {
        return new Transfer.Source() {
            public String name() { return name; }
            public long size() { return size; }
            public long time() { return 1_700_000_000; }
            public InputStream open() { return new ByteArrayInputStream(b); }
        };
    }

    static Transfer.Source file(File f) {
        return new Transfer.Source() {
            public String name() { return f.getName(); }
            public long size() { return f.length(); }
            public long time() { return f.lastModified() / 1000; }
            public InputStream open() throws IOException { return new FileInputStream(f); }
        };
    }

    static String names(String... in) {
        List<Transfer.Source> v = new ArrayList<>();
        for (String n : in) v.add(file(n, new byte[0], 0));
        StringBuilder b = new StringBuilder();
        for (String[] n : Transfer.names(v)) b.append(n[0]).append('|');
        return b.toString();
    }

    static void parts() throws Exception {
        // From the official library.
        String[][] known = {
            {"0", "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"},
            {"1", "2d3adedff11b61f14c886e35afa036736dcd87a74d27b5c1510225d0f592e213"},
            {"64", "4eed7141ea4a5cd4b788606bd23f46e212af9cacebacdc7d1f4c6dc7f2511b98"},
            {"65", "de1e5fa0be70df6d2be8fffd0e99ceaa8eb6e8c93a63f2d8d1c30ecb6b263dee"},
            {"234", "a21f92b481ba244aebf6963420df0651832747ed512deb26f16bc949cf00f599"},
            {"1023", "10108970eeda3eb932baac1428c7a2163b0e924c9a9e25b35bba72b28f70bd11"},
            {"1024", "42214739f095a406f3fc83deb889744ac00df831c10daa55189b5d121c855af7"},
        };
        for (String[] k : known) {
            ok("blake3 of " + k[0], hex(Blake3.hash(data(Integer.parseInt(k[0])))).equals(k[1]));
        }
        ok("blake3 derive", hex(Blake3.derive("swift nearby 1 transcript", data(40), Arrays.copyOfRange(data(234), 40, 234)))
                .equals("60d7b9d6a09749db27c26b3a45f964b7e3e7b478483e39f16371f4da63b37894"));
        ok("blake3 keyed", hex(Blake3.keyed(data(32), data(53)))
                .equals("aa61f8afd609b9b7c089a2887170932baa58b2dc51deb18307de88fa50074932"));

        byte[] off = new byte[65];
        off[0] = 4;
        off[64] = 1;
        boolean refused = false;
        try {
            Wire.decode(off);
        } catch (java.security.GeneralSecurityException e) {
            refused = true;
        }
        ok("a key off the curve is refused", refused);

        ok("same names get numbers", names("a.jpg", "A.jpg", "a.jpg").equals("a.jpg|A (2).jpg|a (3).jpg|"));
        ok("no paths", names("../x/y.txt", "..", "", null).equals(".._x_y.txt|File|File (2)|File (3)|"));
        String s = names("é".repeat(300) + ".jpeg");
        ok("long names are cut", s.length() == 126 && s.endsWith(".jpeg|"));

        ok("address", Search.parse(" 192.168.1.20 ", 47821).equals(new InetSocketAddress("192.168.1.20", 47821)));
        ok("address and port", Search.parse("10.0.2.2:5000", 1).getPort() == 5000);
        for (String b : new String[] {"8.8.8.8", "192.168.1", "192.168.1.300", "swift.com", "192.168.1.2:0", "192.168.1.2:x", "::1", ""}) {
            ok("not an address: " + b, Search.parse(b, 47821) == null);
        }
        ok("names are cleaned", Search.cleanName("  My\n PC\u202ex ").equals("My PCx"));

        byte[] nonce = data(8);
        byte[] m = Blake3.join("SWIFTNB1!".getBytes(), nonce, new byte[] {(byte) 0xCD, (byte) 0xBA},
                "0123456789abcdef0123456789abcdef".getBytes(), "Büro".getBytes("UTF-8"));
        InetAddress from = InetAddress.getByName("192.168.1.7");
        Search.Peer p = Search.answer(m, m.length, nonce, from);
        ok("answer", p != null && p.name.equals("Büro") && p.addr.getPort() == 47821);
        ok("not our question", Search.answer(m, m.length, data(9), from) == null);
        ok("not local", Search.answer(m, m.length, nonce, InetAddress.getByName("8.8.8.8")) == null);
        for (int i = 0; i < m.length; i++) Search.answer(m, i, nonce, from);
    }

    static void send(String[] a) throws Exception {
        Map<String, byte[]> secrets = new HashMap<>();
        Transfer.Store store = new Transfer.Store() {
            public String id() { return "ab".repeat(16); }
            public String name() { return "Test phone"; }
            public byte[] secret(String id) { return secrets.get(id); }
            public void remember(String id, String name, byte[] s) {
                System.out.println("remember " + name);
                secrets.put(id, s);
            }
        };
        List<Transfer.Source> files = new ArrayList<>();
        for (int i = 3; i < a.length; i++) files.add(file(new File(a[i])));
        files.add(file("Übung 😀.txt", "hello".getBytes(), 5));
        files.add(file("empty.bin", new byte[0], 0));
        files.add(file("shrunk.bin", data(100), 200));
        files.add(file("grown.bin", data(300), 200));
        for (int n = 0; n < Integer.parseInt(a[2]); n++) {
            Transfer t = new Transfer(Search.parse(a[1], Search.PORT), "?", files, store, () -> {});
            t.start();
            Transfer.Stage last = null;
            while (t.isAlive()) {
                if (t.stage != last) {
                    last = t.stage;
                    System.out.println(last + (last == Transfer.Stage.CHECK ? " " + t.code : ""));
                    if (last == Transfer.Stage.CHECK) t.same(true);
                }
                Thread.sleep(20);
            }
            System.out.printf("%s to %s, trusted %s, %d of %d bytes, %d skipped, %d ms %s%n",
                    t.stage, t.peer, t.trusted, t.done, t.bytes, t.skipped, t.finished - t.started, t.error);
            if (t.stage != Transfer.Stage.DONE) bad++;
        }
    }

    public static void main(String[] a) throws Exception {
        if (a.length == 0) {
            parts();
        } else if (a[0].equals("find")) {
            Search s = new Search(Integer.getInteger("port", Search.PORT), () -> {});
            if (a.length > 1) s.also = InetAddress.getByName(a[1]);
            s.start();
            Thread.sleep(3000);
            for (Search.Peer p : s.peers()) System.out.println("found " + p.name + " " + p.addr);
            ok("found somebody", !s.peers().isEmpty());
        } else {
            send(a);
        }
        System.exit(bad == 0 ? 0 : 1);
    }
}
