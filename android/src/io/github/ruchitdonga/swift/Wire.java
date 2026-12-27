package io.github.ruchitdonga.swift;

import java.io.IOException;
import java.io.PushbackInputStream;
import java.math.BigInteger;
import java.net.Socket;
import java.net.SocketTimeoutException;
import java.nio.charset.StandardCharsets;
import java.security.AlgorithmParameters;
import java.security.GeneralSecurityException;
import java.security.KeyFactory;
import java.security.KeyPair;
import java.security.KeyPairGenerator;
import java.security.MessageDigest;
import java.security.SecureRandom;
import java.security.interfaces.ECPublicKey;
import java.security.spec.ECFieldFp;
import java.security.spec.ECGenParameterSpec;
import java.security.spec.ECParameterSpec;
import java.security.spec.ECPoint;
import java.security.spec.ECPublicKeySpec;
import java.util.Arrays;
import java.util.Locale;
import javax.crypto.Cipher;
import javax.crypto.KeyAgreement;
import javax.crypto.spec.GCMParameterSpec;
import javax.crypto.spec.SecretKeySpec;

/**
 * The encrypted connection to a PC: the sender's half of src/nearby/wire.rs,
 * which explains the steps. The cryptography itself (P-256, AES-256-GCM,
 * random numbers) is Android's.
 */
final class Wire {
    static final int MAX = 512 * 1024;
    private static final int TAG = 16;
    private static final SecureRandom RANDOM = new SecureRandom();

    /** Something to tell the user, in words. */
    static final class Failure extends Exception {
        Failure(String s) {
            super(s);
        }
    }

    static final String LOST = "The PC stopped, or the connection was lost";
    static final String WRONG = "The PC sent something unexpected";
    static final String NOT_SWIFT = "That isn't Swift, or it's a different version";

    static final class Message {
        final int kind;
        final byte[] body;

        Message(int kind, byte[] body) {
            this.kind = kind;
            this.body = body;
        }
    }

    private final Socket socket;
    private final PushbackInputStream in;
    private final SecretKeySpec outKey, inKey;
    private long sent, received;
    private byte[] plain = new byte[0], packet = new byte[0];
    private final Cipher seal, open;
    /** Six digits for both screens. */
    final String code;
    private final byte[] bind;
    /** Kept by both ends when they remember each other. */
    final byte[] pair;

    static byte[] random(int n) {
        byte[] b = new byte[n];
        RANDOM.nextBytes(b);
        return b;
    }

    Wire(Socket s) throws Failure {
        socket = s;
        try {
            s.setTcpNoDelay(true);
            in = new PushbackInputStream(s.getInputStream(), 1);
            long until = now() + 10_000;
            KeyPairGenerator g = KeyPairGenerator.getInstance("EC");
            g.initialize(new ECGenParameterSpec("secp256r1"));
            KeyPair own = g.generateKeyPair();
            byte[] hello = Blake3.join(encode(((ECPublicKey) own.getPublic()).getW()), random(32));
            byte[] first =
                    Blake3.join(
                            "SWIFTNB1".getBytes(StandardCharsets.US_ASCII),
                            Blake3.derive("swift nearby 1 commitment", hello));
            s.getOutputStream().write(first);
            byte[] theirs = new byte[97];
            read(theirs, until);
            s.getOutputStream().write(hello);

            KeyAgreement a = KeyAgreement.getInstance("ECDH");
            a.init(own.getPrivate());
            a.doPhase(decode(Arrays.copyOf(theirs, 65)), true);
            byte[] shared = a.generateSecret();
            if (shared.length != 32) throw new Failure(WRONG);
            byte[] said = Blake3.derive("swift nearby 1 transcript", first, theirs, hello);
            outKey = key(Blake3.derive("swift nearby 1 key sender to receiver", shared, said));
            inKey = key(Blake3.derive("swift nearby 1 key receiver to sender", shared, said));
            byte[] c = Blake3.derive("swift nearby 1 code", shared, said);
            int n =
                    new BigInteger(1, Arrays.copyOf(c, 8))
                            .mod(BigInteger.valueOf(1_000_000))
                            .intValue();
            code = String.format(Locale.ROOT, "%06d", n);
            bind = Blake3.derive("swift nearby 1 binding", shared, said);
            pair = Blake3.derive("swift nearby 1 pair", shared, said);
            seal = Cipher.getInstance("AES/GCM/NoPadding");
            open = Cipher.getInstance("AES/GCM/NoPadding");
        } catch (IOException e) {
            throw new Failure(LOST);
        } catch (GeneralSecurityException | RuntimeException e) {
            throw new Failure("A safe connection couldn't be made: stopped");
        }
    }

    private static SecretKeySpec key(byte[] k) {
        return new SecretKeySpec(k, "AES");
    }

    private static byte[] encode(ECPoint p) {
        byte[] b = new byte[65];
        b[0] = 4;
        put(p.getAffineX(), b, 1);
        put(p.getAffineY(), b, 33);
        return b;
    }

    private static void put(BigInteger n, byte[] to, int at) {
        byte[] b = n.toByteArray(); // may have a zero in front, or be short
        int len = Math.min(32, b.length);
        System.arraycopy(b, b.length - len, to, at + 32 - len, len);
    }

    /** Refuses a key that isn't a point on the curve. */
    static ECPublicKey decode(byte[] b) throws GeneralSecurityException {
        AlgorithmParameters ap = AlgorithmParameters.getInstance("EC");
        ap.init(new ECGenParameterSpec("secp256r1"));
        ECParameterSpec spec = ap.getParameterSpec(ECParameterSpec.class);
        BigInteger p = ((ECFieldFp) spec.getCurve().getField()).getP();
        BigInteger x = new BigInteger(1, Arrays.copyOfRange(b, 1, 33));
        BigInteger y = new BigInteger(1, Arrays.copyOfRange(b, 33, 65));
        BigInteger right =
                x.pow(3)
                        .add(spec.getCurve().getA().multiply(x))
                        .add(spec.getCurve().getB())
                        .mod(p);
        if (b[0] != 4 || x.compareTo(p) >= 0 || y.compareTo(p) >= 0
                || !y.multiply(y).mod(p).equals(right)) {
            throw new GeneralSecurityException("not on the curve");
        }
        return (ECPublicKey)
                KeyFactory.getInstance("EC")
                        .generatePublic(new ECPublicKeySpec(new ECPoint(x, y), spec));
    }

    /** Shows that we know the secret, for this connection only. */
    byte[] proof(byte[] secret) {
        return proof(secret, 1);
    }

    boolean proves(byte[] secret, byte[] theirs) {
        return MessageDigest.isEqual(proof(secret, 0), theirs);
    }

    private byte[] proof(byte[] secret, int sender) {
        byte[] what = "swift nearby 1 proof".getBytes(StandardCharsets.US_ASCII);
        return Blake3.keyed(secret, what, new byte[] {(byte) sender}, bind);
    }

    /** Messages are numbered, and each direction has its own key. */
    private static GCMParameterSpec nonce(long n) {
        byte[] b = new byte[12];
        for (int i = 0; i < 8; i++) b[11 - i] = (byte) (n >>> (i * 8));
        return new GCMParameterSpec(TAG * 8, b);
    }

    void send(int kind, byte[] body, int len) throws Failure {
        if (len >= MAX) throw new Failure("Too much for one message");
        if (plain.length < len + 1) plain = new byte[len + 1];
        plain[0] = (byte) kind;
        System.arraycopy(body, 0, plain, 1, len);
        int n = len + 1 + TAG;
        // Some systems want more room than they use.
        if (packet.length < n + 4 + 64) packet = new byte[n + 4 + 64];
        for (int i = 0; i < 4; i++) packet[i] = (byte) (n >>> (i * 8));
        try {
            seal.init(Cipher.ENCRYPT_MODE, outKey, nonce(sent++));
            if (seal.doFinal(plain, 0, len + 1, packet, 4) != n) throw new Failure(WRONG);
            socket.getOutputStream().write(packet, 0, n + 4);
        } catch (IOException e) {
            throw new Failure(LOST);
        } catch (GeneralSecurityException e) {
            throw new Failure("Encryption failed");
        }
    }

    void send(int kind, byte[] body) throws Failure {
        send(kind, body, body.length);
    }

    Message next(long wait) throws Failure {
        long until = now() + wait;
        try {
            byte[] l = new byte[4];
            read(l, until);
            int len = (l[0] & 255) | (l[1] & 255) << 8 | (l[2] & 255) << 16 | l[3] << 24;
            if (len < TAG + 1 || len > MAX + TAG) throw new Failure(WRONG);
            byte[] m = new byte[len];
            read(m, until);
            open.init(Cipher.DECRYPT_MODE, inKey, nonce(received++));
            byte[] p = open.doFinal(m);
            return new Message(p[0] & 255, Arrays.copyOfRange(p, 1, p.length));
        } catch (IOException e) {
            throw new Failure(LOST);
        } catch (GeneralSecurityException e) {
            throw new Failure("The data was changed on the way: stopped");
        }
    }

    /** Is there something to read (or has the PC hung up) within `ms`? */
    boolean waiting(int ms) {
        try {
            socket.setSoTimeout(Math.max(1, ms));
            int b = in.read();
            if (b >= 0) in.unread(b);
            return true;
        } catch (SocketTimeoutException e) {
            return false;
        } catch (IOException e) {
            return true;
        }
    }

    private void read(byte[] b, long until) throws IOException, Failure {
        int at = 0;
        while (at < b.length) {
            long left = until - now();
            if (left <= 0) throw new Failure("The PC doesn't answer");
            socket.setSoTimeout((int) Math.min(left, Integer.MAX_VALUE));
            try {
                int n = in.read(b, at, b.length - at);
                if (n < 0) throw new Failure(LOST);
                at += n;
            } catch (SocketTimeoutException e) {
                // The loop looks at the time.
            }
        }
    }

    static long now() {
        return System.nanoTime() / 1_000_000;
    }

    void close() {
        close(socket);
    }

    static void close(Socket s) {
        try {
            s.close();
        } catch (IOException e) {
            // Closed is closed.
        }
    }
}
