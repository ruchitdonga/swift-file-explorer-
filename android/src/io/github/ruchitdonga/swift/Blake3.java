package io.github.ruchitdonga.swift;

import java.nio.charset.StandardCharsets;
import java.util.Arrays;

/**
 * BLAKE3 for inputs of up to 1024 bytes (one chunk), which is all the
 * protocol needs. Written from the specification; checked against the Rust
 * crate in test/CoreTest.java.
 */
final class Blake3 {
    private static final int[] IV = {
        0x6A09E667, 0xBB67AE85, 0x3C6EF372, 0xA54FF53A,
        0x510E527F, 0x9B05688C, 0x1F83D9AB, 0x5BE0CD19,
    };
    private static final int[] ORDER = {2, 6, 3, 10, 7, 0, 4, 13, 1, 11, 12, 5, 9, 14, 15, 8};
    private static final int START = 1, END = 2, ROOT = 8, KEYED = 16, CONTEXT = 32, MATERIAL = 64;

    private Blake3() {}

    static byte[] hash(byte[] data) {
        return run(IV, 0, data);
    }

    static byte[] keyed(byte[] key, byte[]... parts) {
        return run(words(key, 0, 8), KEYED, join(parts));
    }

    static byte[] derive(String context, byte[]... parts) {
        byte[] k = run(IV, CONTEXT, context.getBytes(StandardCharsets.UTF_8));
        return run(words(k, 0, 8), MATERIAL, join(parts));
    }

    static byte[] join(byte[]... parts) {
        int n = 0;
        for (byte[] p : parts) n += p.length;
        byte[] all = new byte[n];
        n = 0;
        for (byte[] p : parts) {
            System.arraycopy(p, 0, all, n, p.length);
            n += p.length;
        }
        return all;
    }

    private static int[] words(byte[] b, int at, int n) {
        int[] w = new int[n];
        for (int i = 0; i < n; i++) {
            int p = at + i * 4;
            w[i] = (b[p] & 255) | (b[p + 1] & 255) << 8 | (b[p + 2] & 255) << 16 | b[p + 3] << 24;
        }
        return w;
    }

    private static byte[] run(int[] key, int mode, byte[] data) {
        if (data.length > 1024) throw new IllegalArgumentException("more than one chunk");
        int blocks = Math.max(1, (data.length + 63) / 64);
        byte[] padded = Arrays.copyOf(data, blocks * 64);
        int[] cv = key;
        for (int i = 0; i < blocks; i++) {
            boolean last = i == blocks - 1;
            int flags = mode | (i == 0 ? START : 0) | (last ? END | ROOT : 0);
            int len = last ? data.length - i * 64 : 64;
            cv = compress(cv, words(padded, i * 64, 16), len, flags);
        }
        byte[] out = new byte[32];
        for (int i = 0; i < 32; i++) out[i] = (byte) (cv[i / 4] >>> (i % 4 * 8));
        return out;
    }

    private static int[] compress(int[] cv, int[] m, int len, int flags) {
        int[] v = Arrays.copyOf(cv, 16);
        System.arraycopy(IV, 0, v, 8, 4);
        // 12 and 13: the chunk's number, always 0 here.
        v[14] = len;
        v[15] = flags;
        for (int r = 0; r < 7; r++) {
            g(v, 0, 4, 8, 12, m[0], m[1]);
            g(v, 1, 5, 9, 13, m[2], m[3]);
            g(v, 2, 6, 10, 14, m[4], m[5]);
            g(v, 3, 7, 11, 15, m[6], m[7]);
            g(v, 0, 5, 10, 15, m[8], m[9]);
            g(v, 1, 6, 11, 12, m[10], m[11]);
            g(v, 2, 7, 8, 13, m[12], m[13]);
            g(v, 3, 4, 9, 14, m[14], m[15]);
            int[] next = new int[16];
            for (int i = 0; i < 16; i++) next[i] = m[ORDER[i]];
            m = next;
        }
        int[] out = new int[8];
        for (int i = 0; i < 8; i++) out[i] = v[i] ^ v[i + 8];
        return out;
    }

    private static void g(int[] v, int a, int b, int c, int d, int x, int y) {
        v[a] += v[b] + x;
        v[d] = Integer.rotateRight(v[d] ^ v[a], 16);
        v[c] += v[d];
        v[b] = Integer.rotateRight(v[b] ^ v[c], 12);
        v[a] += v[b] + y;
        v[d] = Integer.rotateRight(v[d] ^ v[a], 8);
        v[c] += v[d];
        v[b] = Integer.rotateRight(v[b] ^ v[c], 7);
    }
}
