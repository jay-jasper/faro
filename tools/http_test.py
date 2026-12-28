"""Tests the server of std/http with raw bytes: what clients send when they are slow, broken or hostile.

Usage: python3 tools/http_test.py path/to/http_server (built from tools/http_server)
"""

import concurrent.futures
import socket
import struct
import subprocess
import sys
import time

DATA, HEADERS, PRIORITY, RST, SETTINGS, PUSH, PING, GOAWAY, WINDOW, CONTINUATION = range(10)
END_STREAM, END_HEADERS, PADDED = 1, 4, 8


class Client:
    def __init__(self, port):
        self.sock = socket.create_connection(("127.0.0.1", port), timeout=10)
        self.data = b""

    def send(self, data):
        self.sock.sendall(data)

    def fill(self):
        try:
            more = self.sock.recv(65536)
        except ConnectionError:
            more = b""
        self.data += more
        return more

    def take(self, n):
        while len(self.data) < n:
            if not self.fill():
                raise EOFError(self.data)
        out, self.data = self.data[:n], self.data[n:]
        return out

    def rest(self):
        while self.fill():
            pass
        out, self.data = self.data, b""
        return out

    def answer(self, has_body=True):
        """One answer of HTTP/1.1: status, headers, body."""
        while b"\r\n\r\n" not in self.data:
            if not self.fill():
                raise EOFError(self.data)
        head, self.data = self.data.split(b"\r\n\r\n", 1)
        lines = head.decode().split("\r\n")
        headers = {k.lower(): v.strip() for k, v in (line.split(":", 1) for line in lines[1:])}
        body = b""
        if has_body and "content-length" in headers:
            body = self.take(int(headers["content-length"]))
        elif has_body and headers.get("transfer-encoding") == "chunked":
            while True:
                while b"\r\n" not in self.data:
                    self.fill()
                size, self.data = self.data.split(b"\r\n", 1)
                part = self.take(int(size, 16) + 2)[:-2]
                if not part:
                    break
                body += part
        return int(lines[0].split()[1]), headers, body


def field(name, value):
    name, value = name.encode(), value.encode()
    assert len(name) < 127
    size = bytes([len(value)]) if len(value) < 127 else b"\x7f" + varint(len(value) - 127)
    return b"\0" + bytes([len(name)]) + name + size + value


def varint(n):
    out = b""
    while n >= 128:
        out += bytes([n % 128 + 128])
        n //= 128
    return out + bytes([n])


def request(path="/hello", method="GET", *more, scheme="http"):
    fields = [(":method", method), (":scheme", scheme), (":path", path), (":authority", "x"), *more]
    return b"".join(field(k, v) for k, v in fields)


def frame(kind, flags=0, stream=0, data=b""):
    return struct.pack(">I", len(data))[1:] + bytes([kind, flags]) + struct.pack(">I", stream) + data


class H2(Client):
    def __init__(self, port, settings=()):
        super().__init__(port)
        data = b"".join(struct.pack(">HI", k, v) for k, v in settings)
        self.send(b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n" + frame(SETTINGS, 0, 0, data))

    def next(self):
        head = self.take(9)
        size = struct.unpack(">I", b"\0" + head[:3])[0]
        return head[3], head[4], struct.unpack(">I", head[5:])[0], self.take(size)

    def until(self, kind, stream=None):
        while True:
            f = self.next()
            if f[0] == kind and stream in (None, f[2]):
                return f

    def code(self):
        """Why the server ends the connection."""
        code = struct.unpack(">I", self.until(GOAWAY)[3][4:8])[0]
        assert self.rest() == b""
        return code

    def reset(self, stream):
        return struct.unpack(">I", self.until(RST, stream)[3])[0]

    def body(self, stream):
        parts = []
        while True:
            kind, flags, sid, data = self.next()
            if sid == stream and kind == RST:
                raise ConnectionResetError(data)
            if sid == stream and kind == DATA:
                parts.append(data)
            if sid == stream and flags & END_STREAM and kind in (DATA, HEADERS):
                return b"".join(parts)


def status(block):
    return {0x88: 200, 0x89: 204, 0x8D: 404, 0x8E: 500}.get(block[0]) or huffman_number(block[2:2 + block[1] % 128])


def huffman_number(code):
    """Digits in the Huffman code of RFC 7541: 0 to 2 have five bits, the others six."""
    bits, text = "".join(f"{b:08b}" for b in code), ""
    while len(bits) > 4 and bits[:5] != "11111":
        n = 5 if int(bits[:5], 2) < 3 else 6
        text += str(int(bits[:n], 2) - (0 if n == 5 else 22))
        bits = bits[n:]
    return int(text)


def http1(port):
    get = b"GET /hello HTTP/1.1\r\nHost: x\r\n\r\n"

    c = Client(port)
    c.send(b"\r\n" + get * 3)
    for _ in range(3):
        code, headers, body = c.answer()
        assert (code, body, headers["x-kind"]) == (200, b"hello\n", "greeting")
    # The body in small pieces, with an extension and trailers, then the next request.
    for byte in b"POST /echo HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n5;a=b\r\nhello\r\n1\r\n \r\nA\r\n0123456789\r\n0\r\nX: y\r\n\r\n":
        c.send(bytes([byte]))
    c.send(get)
    assert c.answer()[2] == b"hello 0123456789"
    assert c.answer()[2] == b"hello\n"
    # A body nobody reads does not become the next request.
    c.send(b"POST /hello HTTP/1.1\r\nHost: x\r\nContent-Length: 34\r\n\r\n" + b"GET /evil HTTP/1.1\r\nHost: evil\r\n\r\n" + get)
    assert c.answer()[2] == b"hello\n" and c.answer()[2] == b"hello\n"
    c.send(b"HEAD /hello HTTP/1.1\r\nHost: x\r\n\r\n" + get)
    assert c.answer(has_body=False)[1]["content-length"] == "6" and c.answer()[2] == b"hello\n"
    c.send(b"GET /none HTTP/1.1\r\nHost: x\r\n\r\n" + get)
    code, headers, _ = c.answer(has_body=False)
    assert code == 204 and "content-length" not in headers and c.answer()[0] == 200
    # Any bytes, also such that are no text.
    raw = bytes(range(256)) * 300
    c.send(b"POST /echo HTTP/1.1\r\nHost: x\r\nContent-Length: %d\r\n\r\n" % len(raw) + raw)
    assert c.answer()[2] == raw
    c.send(b"GET /hello HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
    assert c.answer()[1]["connection"] == "close" and c.rest() == b""

    c = Client(port)
    c.send(b"POST /echo HTTP/1.1\r\nHost: x\r\nContent-Length: 2\r\nExpect: 100-continue\r\n\r\n")
    assert c.answer(has_body=False)[0] == 100
    c.send(b"ok")
    assert c.answer()[2] == b"ok"
    # Without a wish for the body, the client need not send it.
    c.send(b"POST /hello HTTP/1.1\r\nHost: x\r\nContent-Length: 2\r\nExpect: 100-continue\r\n\r\n")
    assert c.answer()[0] == 200 and c.rest() == b""

    refused = {
        b"nonsense\r\n\r\n": 400,
        b"GET /hello HTTP/1.1\r\n\r\n": 400,
        b"GET /hello HTTP/1.1\r\nHost: x\r\nHost: y\r\n\r\n": 400,
        b"GET /hello HTTP/1.1\r\nHost: x\r\nA : b\r\n\r\n": 400,
        b"GET /hello HTTP/1.1\r\nHost: x\r\nA: b\nC: d\r\n\r\n": 400,
        b"GET /hello HTTP/3.0\r\nHost: x\r\n\r\n": 505,
        b"POST /echo HTTP/1.1\r\nHost: x\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\nab": 400,
        b"POST /echo HTTP/1.1\r\nHost: x\r\nContent-Length: +1\r\n\r\na": 400,
        b"POST /echo HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n": 400,
        b"POST /echo HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: gzip, chunked\r\n\r\n0\r\n\r\n": 501,
        b"POST /echo HTTP/1.0\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n": 400,
        b"GET /hello HTTP/1.1\r\nHost: x\r\nA: " + b"a" * 9000 + b"\r\n\r\n": 431,
        b"GET /hello HTTP/1.1\r\nHost: x\r\nA: " + b"a" * 20000: 431,
    }
    for text, want in refused.items():
        c = Client(port)
        c.send(text)
        assert c.answer()[0] == want, (text[:80], want)
        assert c.rest() == b"", text[:80]
    # Broken inside the body: whatever the handler says, the connection ends.
    for body in (b"zz\r\nab\r\n", b"2\r\nabc\r\n0\r\n\r\n", b"-1\r\n", b"fffffffffffffffff\r\n"):
        c = Client(port)
        c.send(b"POST /echo HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n" + body + get)
        begin = time.time()
        assert c.rest().count(b"HTTP/1.1") == 1, body
        assert time.time() - begin < 1, body


def slow(port):
    """Clients that keep the server waiting, side by side with others."""
    begin = time.time()
    drip = Client(port)
    idle = Client(port)
    half = Client(port)
    half.send(b"GET /hello HTTP/1.1\r\nHost")
    stuck = Client(port)
    stuck.send(b"GET /endless HTTP/1.1\r\nHost: x\r\n\r\n")
    with concurrent.futures.ThreadPoolExecutor(100) as pool:

        def one(_):
            c = Client(port)
            c.send(b"GET /slow HTTP/1.1\r\nHost: x\r\n\r\n")
            return c.answer()[2]

        assert set(pool.map(one, range(100))) == {b"part 0\npart 1\npart 2\npart 3\npart 4\n"}
    assert time.time() - begin < 1.4, "100 answers of 250 ms ran one after the other"
    try:
        for byte in b"GET /hello HTTP/1.1\r\nX: " + b"a" * 1000:
            drip.send(bytes([byte]))
            time.sleep(0.02)
        raise AssertionError("a head that comes byte by byte was not cut off")
    except ConnectionError:
        pass
    assert idle.rest() == b""
    assert half.answer()[0] == 408
    assert time.time() - begin < 8


def http2(port):
    hello = request()

    c = H2(port)
    c.send(frame(HEADERS, END_STREAM | END_HEADERS, 1, hello))
    assert status(c.until(HEADERS, 1)[3]) == 200 and c.body(1) == b"hello\n"
    c.send(frame(PING, 0, 0, b"12345678"))
    assert c.until(PING)[1:] == (1, 0, b"12345678")
    # The second answer names the fields of the first. A client that wants no table gets none.
    c.send(frame(HEADERS, END_STREAM | END_HEADERS, 101, hello))
    again = c.until(HEADERS, 101)[3]
    d = H2(port, [(1, 4096), (1, 0)])
    d.send(frame(HEADERS, END_STREAM | END_HEADERS, 1, hello) + frame(HEADERS, END_STREAM | END_HEADERS, 3, hello))
    one, two = d.until(HEADERS, 1)[3], d.until(HEADERS, 3)[3]
    assert one == b"\x20" + two and len(again) < len(two), (again, one, two)
    c = H2(port)
    # Frames of a kind nobody knows, a priority, padding, and a block in three parts.
    c.send(frame(77, 255, 0, b"abc") + frame(PRIORITY, 0, 3, bytes(5)))
    c.send(frame(HEADERS, END_STREAM | PADDED, 3, b"\3" + hello[:5] + bytes(3)))
    c.send(frame(CONTINUATION, 0, 3, hello[5:9]) + frame(CONTINUATION, END_HEADERS, 3, hello[9:]))
    assert c.body(3) == b"hello\n"
    post = request("/echo", "POST", ("content-length", "5"))
    c.send(frame(HEADERS, END_HEADERS, 5, post) + frame(DATA, PADDED, 5, b"\2hel\0\0"))
    c.send(frame(DATA, 0, 5, b"lo") + frame(HEADERS, END_STREAM | END_HEADERS, 5, field("x", "y")))
    assert c.body(5) == b"hello"
    c.send(frame(HEADERS, END_STREAM | END_HEADERS, 7, request("/hello", "HEAD")))
    assert c.until(HEADERS, 7)[1] & END_STREAM
    c.send(frame(HEADERS, END_STREAM | END_HEADERS, 9, request("/silent")))
    assert status(c.until(HEADERS, 9)[3]) == 500

    # 100 requests at one time on one connection; what is beyond that is refused.
    begin = time.time()
    c = H2(port)
    c.send(b"".join(frame(HEADERS, END_STREAM | END_HEADERS, n, request("/slow")) for n in range(1, 203, 2)))
    assert c.reset(201) == 7
    left = set(range(1, 201, 2))
    while left:
        kind, flags, stream, _ = c.next()
        if kind == DATA and flags & END_STREAM:
            left.remove(stream)
    assert time.time() - begin < 1.4

    # The server sends no more than the client allows.
    c = H2(port, [(4, 10)])
    c.send(frame(HEADERS, END_STREAM | END_HEADERS, 1, request("/endless")))
    assert len(c.until(DATA, 1)[3]) == 10
    c.send(frame(PING, 0, 0, bytes(8)))
    assert c.until(PING)[0] == PING
    c.send(frame(WINDOW, 0, 1, struct.pack(">I", 7)))
    assert len(c.until(DATA, 1)[3]) == 7
    c.send(frame(SETTINGS, 0, 0, struct.pack(">HI", 4, 12)))
    assert len(c.until(DATA, 1)[3]) == 2
    c.send(frame(RST, 0, 1, struct.pack(">I", 8)) + frame(HEADERS, END_STREAM | END_HEADERS, 3, hello))
    assert c.body(3) == b"hello\n"
    # The window of the connection holds for all streams together.
    c = H2(port, [(4, 2**31 - 1)])
    c.send(frame(HEADERS, END_STREAM | END_HEADERS, 1, request("/endless")))
    got = 0
    while got < 65535:
        got += len(c.until(DATA, 1)[3])
    c.send(frame(PING, 0, 0, bytes(8)))
    assert got == 65535 and c.next()[0] == PING
    c.send(frame(WINDOW, 0, 0, struct.pack(">I", 2**30)))
    # A client that says nothing for longer than the server waits, but takes what comes.
    begin = time.time()
    while got < 100000000:
        got += len(c.until(DATA, 1)[3])
        time.sleep(max(0, begin + 3 * got / 100000000 - time.time()))
    assert c.until(DATA, 1)[1] == END_STREAM

    # Neither does the client: the server gives new room only for what the handler took.
    c = H2(port)
    c.send(frame(HEADERS, END_HEADERS, 1, request("/slow", "POST")))
    c.until(HEADERS, 1)
    c.send(b"".join(frame(DATA, 0, 1, bytes(16384)) for _ in range(4)))
    assert c.code() == 3

    big = field("a", "b" * 7000)
    bad_streams = {
        request("/hello", "GET", ("Upper", "x")): 1,
        request("/hello", "GET", ("connection", "close")): 1,
        request("/hello", "GET", ("te", "gzip")): 1,
        request("/hello", "GET", ("a", "b\nc")): 1,
        request("/hello", "GET", (":path", "/x")): 1,
        request("/hello", "GET", ("a", "b"), (":new", "x")): 1,
        request("/hello x"): 1,
        request(""): 1,
        field(":method", "GET"): 1,
        request("/hello", "GET", ("content-length", "3")): 1,
    }
    c = H2(port)
    stream = 1
    for block, code in bad_streams.items():
        c.send(frame(HEADERS, END_STREAM | END_HEADERS, stream, block))
        assert c.reset(stream) == code, block
        stream += 2
    c.send(frame(HEADERS, END_HEADERS, stream, post) + frame(DATA, END_STREAM, stream, b"four"))
    assert c.reset(stream) == 1
    stream += 2
    c.send(frame(HEADERS, END_STREAM, stream, hello + big) + frame(CONTINUATION, END_HEADERS, stream, big))
    assert status(c.until(HEADERS, stream)[3]) == 431
    stream += 2
    c.send(frame(HEADERS, END_STREAM | END_HEADERS, stream, hello))
    assert c.body(stream) == b"hello\n"

    one = frame(HEADERS, END_STREAM | END_HEADERS, 1, hello)
    bad_connections = [
        (frame(DATA, 0, 1, b"x"), 1),
        (frame(HEADERS, END_HEADERS, 2, hello), 1),
        (frame(HEADERS, END_HEADERS, 0, hello), 1),
        (frame(HEADERS, END_HEADERS | PADDED, 1, b"\xff" + hello), 1),
        (frame(HEADERS, 0, 1, hello) + frame(PING, 0, 0, bytes(8)), 1),
        (frame(HEADERS, 0, 1, hello) + frame(CONTINUATION, 0, 1) * 100, 11),
        (frame(HEADERS, END_HEADERS, 1, b"\x80"), 9),
        (frame(CONTINUATION, 0, 1), 1),
        (frame(PUSH, 0, 1, bytes(4)), 1),
        (frame(RST, 0, 9, bytes(4)), 1),
        (frame(RST, 0, 0, bytes(4)), 1),
        (frame(SETTINGS, 0, 0, b"abc"), 6),
        (frame(SETTINGS, 1, 0, bytes(6)), 6),
        (frame(SETTINGS, 0, 0, struct.pack(">HI", 4, 2**31)), 3),
        (frame(SETTINGS, 0, 0, struct.pack(">HI", 5, 100)), 1),
        (frame(PING, 0, 0, b"1"), 6),
        (frame(PING, 0, 1, bytes(8)), 1),
        (frame(WINDOW, 0, 0, bytes(4)), 1),
        (frame(WINDOW, 0, 0, struct.pack(">I", 2**31 - 1)), 3),
        (frame(WINDOW, 0, 0, b"1"), 6),
        (frame(GOAWAY, 0, 1, bytes(8)), 1),
        (frame(DATA, 0, 1, bytes(16385)), 6),
    ]
    for data, code in bad_connections:
        c = H2(port)
        c.send(data)
        assert c.code() == code, (data[:40], code)

    # Many requests one after the other, whose bodies never end.
    begin = time.time()
    c = H2(port)
    endless = request("/hello", "POST")
    for n in range(1, 20001, 2):
        c.send(frame(HEADERS, END_HEADERS, n, endless))
        if n % 100 == 99:
            assert c.reset(n) == 0
    c.send(frame(HEADERS, END_STREAM | END_HEADERS, 1, hello))
    assert c.reset(1) == 5
    c.send(frame(HEADERS, END_STREAM | END_HEADERS, 20001, hello))
    assert c.body(20001) == b"hello\n"

    # Clients that start requests only to give them up, or ask but never read. They may be cut off with
    # ENHANCE_YOUR_CALM; nobody else notices.
    flood = b"".join(
        frame(HEADERS, END_STREAM | END_HEADERS, n, request("/slow")) + frame(RST, 0, n, struct.pack(">I", 8))
        for n in range(1, 40001, 2)
    )
    for data in (flood, frame(PING, 0, 0, bytes(8)) * 4000000):
        c = H2(port)
        try:
            c.send(data)
            kind, _, _, data = c.next()
            while kind != GOAWAY:
                kind, _, _, data = c.next()
            assert data[4:8] == struct.pack(">I", 11)
        except (ConnectionError, EOFError, TimeoutError):
            pass
        c = H2(port)
        c.send(one)
        assert c.body(1) == b"hello\n"


def many(port):
    """Open connections that say nothing must not cost the others anything."""

    def ask(c, n):
        begin = time.time()
        for _ in range(n):
            c.send(b"GET /hello HTTP/1.1\r\nHost: x\r\n\r\n")
            assert c.answer()[2] == b"hello\n"
        return time.time() - begin

    alone = ask(Client(port), 300)
    others = []
    for _ in range(2000):
        others.append(Client(port))
        ask(others[-1], 1)
    beside = ask(Client(port), 300)
    assert beside < 2 * alone + 0.3, f"300 answers took {alone:.2f} s alone and {beside:.2f} s beside 2000 connections"
    for c in others:
        c.sock.close()
    assert ask(Client(port), 1) < 1


def main():
    try:
        import resource

        most = resource.getrlimit(resource.RLIMIT_NOFILE)[1]
        resource.setrlimit(resource.RLIMIT_NOFILE, (5000 if most == resource.RLIM_INFINITY else min(5000, most), most))
    except ImportError:
        pass  # Windows has no such limit.
    server = subprocess.Popen([sys.argv[1]], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
    port = int(server.stdout.readline())
    try:
        for part in (http1, slow, http2, many):
            begin = time.time()
            part(port)
            print(f"{part.__name__}: ok ({time.time() - begin:.1f} s)", flush=True)
        # An open request comes to its end, an idle connection closes, and then the server does.
        c, idle, h2 = Client(port), H2(port), H2(port)
        c.send(b"GET /slow HTTP/1.1\r\nHost: x\r\n\r\n")
        h2.send(frame(HEADERS, END_STREAM | END_HEADERS, 1, request("/slow")))
        assert idle.until(SETTINGS) and h2.until(HEADERS, 1)
        begin = time.time()
        server.stdin.close()
        assert c.answer()[2].endswith(b"part 4\n") and h2.body(1).endswith(b"part 4\n")
        answered = time.time() - begin
        assert idle.code() == 0
        closed = time.time() - begin
        assert server.wait(10) == 0 and server.stdout.read() == "stopped\n"
        took = [round(t, 2) for t in (answered, closed, time.time() - begin)]
        assert took[2] < 1.2, f"slow to stop: answers, idle connection and process ended after {took} s"
        print("stop: ok")
    finally:
        server.kill()


if __name__ == "__main__":
    main()
