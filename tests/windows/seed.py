"""A tiny torrent sharer for tests: python seed.py <out.torrent> [KB/s]
Makes three files in memory, writes the .torrent (and prints a magnet link),
then acts as its tracker and its only peer on 127.0.0.1."""
import hashlib, os, socket, struct, sys, threading, time

out, rate = sys.argv[1], int(sys.argv[2]) * 1024 if len(sys.argv) > 2 else 0
PIECE = 65536
names = [("readme.txt", 3000), ("sub/film.bin", 6_000_000), ("extra.bin", 2_000_000)]
data = b"".join(hashlib.shake_128(n.encode()).digest(s) for n, s in names)


def benc(v):
    if isinstance(v, int):
        return b"i%de" % v
    if isinstance(v, str):
        v = v.encode()
    if isinstance(v, bytes):
        return b"%d:%s" % (len(v), v)
    if isinstance(v, list):
        return b"l" + b"".join(map(benc, v)) + b"e"
    return b"d" + b"".join(benc(k) + benc(v[k]) for k in sorted(v)) + b"e"


def server(f):
    s = socket.create_server(("127.0.0.1", 0))

    def loop():
        while True:
            c = s.accept()[0]
            threading.Thread(target=guard, args=(f, c), daemon=True).start()

    threading.Thread(target=loop, daemon=True).start()
    return s.getsockname()[1]


def guard(f, c):
    try:
        f(c)
    except OSError:
        pass
    finally:
        c.close()


def track(c):
    c.recv(4096)
    b = benc({"interval": 60, "peers": socket.inet_aton("127.0.0.1") + struct.pack(">H", peer)})
    c.sendall(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: %d\r\n\r\n" % len(b) + b)


def need(c, n):
    b = b""
    while len(b) < n:
        d = c.recv(n - len(b))
        if not d:
            raise OSError
        b += d
    return b


def serve(c):
    need(c, 68)
    c.sendall(b"\x13BitTorrent protocol" + b"\0\0\0\0\0\x10\0\0" + ih + b"-TS0001-" + os.urandom(12))
    count = (len(data) + PIECE - 1) // PIECE
    bits = bytearray((count + 7) // 8)
    for i in range(count):
        bits[i // 8] |= 128 >> i % 8

    def send(kind, body=b""):
        c.sendall(struct.pack(">IB", len(body) + 1, kind) + body)

    send(20, b"\0" + benc({"m": {"ut_metadata": 3}, "metadata_size": len(info)}))
    send(5, bytes(bits))
    send(1)
    theirs = 1
    while True:
        n = struct.unpack(">I", need(c, 4))[0]
        if not n:
            continue
        m = need(c, n)
        if m[0] == 6:
            i, at, size = struct.unpack(">III", m[1:13])
            if rate:
                time.sleep(size / rate)
            send(7, struct.pack(">II", i, at) + data[i * PIECE + at : i * PIECE + at + size])
        elif m[0] == 20 and m[1] == 0:
            k = m.find(b"11:ut_metadatai")
            theirs = int(m[k + 15 : m.index(b"e", k + 15)]) if k > 0 else 1
        elif m[0] == 20 and m[1] == 3:
            k = m.index(b"5:piecei") + 8
            p = int(m[k : m.index(b"e", k)])
            h = benc({"msg_type": 1, "piece": p, "total_size": len(info)})
            send(20, bytes([theirs]) + h + info[p * 16384 :][:16384])


info = benc({
    "name": "Test: pack",
    "piece length": PIECE,
    "pieces": b"".join(hashlib.sha1(data[i : i + PIECE]).digest() for i in range(0, len(data), PIECE)),
    "files": [{"length": s, "path": n.split("/")} for n, s in names],
})
ih = hashlib.sha1(info).digest()
peer = server(serve)
url = f"http://127.0.0.1:{server(track)}/announce"
with open(out, "wb") as f:
    f.write(b"d8:announce" + benc(url) + b"4:info" + info + b"e")
magnet = f"magnet:?xt=urn:btih:{ih.hex()}&dn=Test%20pack&tr={url.replace(':', '%3A').replace('/', '%2F')}"
with open(out + ".magnet", "w") as f:
    f.write(magnet)
print(magnet, hashlib.sha256(data[3000:6003000]).hexdigest(), flush=True)
while True:
    time.sleep(60)
