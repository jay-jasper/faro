#!/usr/bin/env python3
"""std/tls against the OpenSSL of Python: good and bad certificates, both versions, cut connections.

    tools/tls_test.py build/tls_peer

The program can have several words, such as `xcrun simctl spawn <phone> <path>`.
"""
import http.client
import os
import pathlib
import shutil
import socket
import ssl
import subprocess
import sys
import tempfile
import threading
from concurrent.futures import ThreadPoolExecutor

PEER = sys.argv[1:]
# On a phone the files have another place, and the ports of this computer must be led there and back.
ADB = PEER[0] if os.path.basename(PEER[0]) == "adb" else None
DIR = pathlib.Path(tempfile.mkdtemp(prefix="faro_tls_"))
CA_CONFIG = """[ca]
default_ca = d
[d]
database = index.txt
new_certs_dir = .
serial = serial
default_md = sha256
policy = p
copy_extensions = copy
unique_subject = no
[p]
commonName = supplied
[req]
distinguished_name = p
"""
failed = []


def check(name, is_ok, got=""):
    print(f"  {'ok  ' if is_ok else 'FAIL'} {name}{'' if is_ok else f': {got!r}'}", flush=True)
    if not is_ok:
        failed.append(name)


def openssl(*args):
    p = subprocess.run(["openssl", *map(str, args)], cwd=DIR, capture_output=True, text=True, env={**os.environ, "MSYS2_ARG_CONV_EXCL": "*"})
    if p.returncode != 0:
        sys.exit(f"openssl {args}: {p.stderr}")


def make(name, issuer, san="IP:127.0.0.1,DNS:localhost", usage="serverAuth", dates=(), key=("-newkey", "rsa:2048")):
    """name.crt and name.key, from `issuer`. A CA if there is no `san`."""
    more = ["-addext", f"subjectAltName={san}", "-addext", f"extendedKeyUsage={usage}"] if san else ["-addext", "basicConstraints=critical,CA:TRUE", "-addext", "keyUsage=critical,keyCertSign"]
    base = ["req", "-config", "ca.conf", "-nodes", *key, "-keyout", f"{name}.key", "-subj", f"/CN={name}", *more]
    if issuer is None:
        openssl(*base, "-x509", "-days", "2", "-out", f"{name}.crt")
        return
    openssl(*base, "-new", "-out", f"{name}.csr")
    openssl("ca", "-batch", "-notext", "-config", "ca.conf", "-cert", f"{issuer}.crt", "-keyfile", f"{issuer}.key",
            "-in", f"{name}.csr", "-out", f"{name}.crt", *(dates or ("-days", "2")))


def make_all():
    if "LibreSSL" in subprocess.run(["openssl", "version"], capture_output=True, text=True).stdout:
        # The one of macOS drops the names from certificates.
        sys.exit("tls: needs OpenSSL, not LibreSSL" if "CI" in os.environ else print("tls: needs OpenSSL, not LibreSSL; not tested"))
    (DIR / "ca.conf").write_text(CA_CONFIG)
    (DIR / "index.txt").write_text("")
    (DIR / "serial").write_text("1000\n")
    make("root", None, san=None)
    make("middle", "root", san=None)
    make("good", "middle")
    make("curve", "middle", key=("-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1"))
    make("name", "middle", san="DNS:other.example")
    make("late", "middle", dates=("-startdate", "20200101000000Z", "-enddate", "20210101000000Z"))
    make("client", "middle", usage="clientAuth")
    make("alone", None)
    middle = (DIR / "middle.crt").read_text()
    for name in ["good", "curve", "name", "late", "client"]:
        (DIR / f"{name}.pem").write_text((DIR / f"{name}.crt").read_text() + middle)
    shutil.copy(DIR / "alone.crt", DIR / "alone.pem")
    # Before version 3 `openssl rsa` always wrote the old form and did not know the option.
    usage = subprocess.run(["openssl", "rsa", "-help"], capture_output=True, text=True)
    is_new = "-traditional" in usage.stdout + usage.stderr
    openssl("rsa", "-in", "good.key", *(["-traditional"] if is_new else []), "-out", "good.pkcs1")
    openssl("ec", "-in", "curve.key", "-out", "curve.sec1")
    assert "RSA PRIVATE" in (DIR / "good.pkcs1").read_text() and "EC PRIVATE" in (DIR / "curve.sec1").read_text()


def adb(*args):
    return subprocess.run([ADB, *map(str, args)], check=True, capture_output=True, text=True).stdout.strip()


def at(name):
    """Where the program finds a file."""
    return f"/data/local/tmp/tls/{name}" if ADB else DIR / name


def print_stacks():
    """Where the program hangs."""
    if sys.platform == "darwin":
        pid = subprocess.run(["pgrep", "-n", "tls_peer"], capture_output=True, text=True).stdout.strip()
        print(f"process {pid or 'not there'}", subprocess.run(["sample", pid, "1"], capture_output=True, text=True).stdout[:12000], flush=True)


def peer(*args, timeout=120):
    p = subprocess.Popen([*PEER, *map(str, args)], stdout=subprocess.PIPE, stderr=subprocess.PIPE, encoding="utf-8")
    try:
        out, err = p.communicate(timeout=timeout)
    except subprocess.TimeoutExpired:
        print_stacks()
        p.kill()
        raise
    return out.strip() + err


def context(version, server=False):
    c = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER if server else ssl.PROTOCOL_TLS_CLIENT)
    if version:
        c.minimum_version = c.maximum_version = version
    return c


def ask(cert, roots="root.crt", host="127.0.0.1", version=None, end=True, key=None, text="hello"):
    """What the program says about a server of Python with this certificate."""
    c = context(version, server=True)
    c.load_cert_chain(DIR / cert, DIR / (key or cert.split(".")[0] + ".key"))
    listener = socket.create_server(("127.0.0.1", 0))
    listener.settimeout(20)

    def serve():
        try:
            raw, _ = listener.accept()
            raw.settimeout(20)
            s = c.wrap_socket(raw, server_side=True)
            got = s.recv(100)
            s.sendall(b"got " + got)
            if end:
                s.unwrap()
            else:
                s.shutdown(socket.SHUT_WR)
                try:
                    s.recv(100)
                except OSError:
                    pass
            s.close()
        except OSError:
            pass

    t = threading.Thread(target=serve)
    t.start()
    port = listener.getsockname()[1]
    if ADB:
        adb("reverse", f"tcp:{port}", f"tcp:{port}")
    said = peer("talk", host, port, at(roots) if roots else "none", text)
    t.join()
    listener.close()
    return said


def warm_up():
    """The first TLS after a simulator starts can take longer than a program waits."""
    for _ in range(5):
        if ask(cert="good.pem") == "ok got hello end":
            return


def client_tests():
    print("the program as the client:")
    v2, v3 = ssl.TLSVersion.TLSv1_2, ssl.TLSVersion.TLSv1_3
    for name, want, got in [
        ("TLS 1.2", "ok got hello end", dict(cert="good.pem", version=v2)),
        ("TLS 1.3 or what the system has", "ok got hello end", dict(cert="good.pem", version=v3 if sys.platform != "win32" else None)),
        ("an elliptic curve", "ok got hello end", dict(cert="curve.pem")),
        ("a name", "ok got hello end", dict(cert="good.pem", host="localhost")),
        ("a server that signs its own", "ok got hello end", dict(cert="alone.pem", roots="alone.crt")),
        ("a connection that is cut", "ok got hello cut", dict(cert="good.pem", end=False)),
    ]:
        said = ask(**got)
        if sys.platform == "darwin" and "end" in got:
            # The system tells nobody that it was cut.
            said = said.replace(" end", " cut")
        check(name, said == want, said)
    for name, got in [
        ("no certificate between", dict(cert="good.crt")),
        ("an unknown authority", dict(cert="good.pem", roots=None)),
        ("another authority", dict(cert="good.pem", roots="alone.crt")),
        ("another name", dict(cert="name.pem")),
        ("another name, asked by name", dict(cert="name.pem", host="localhost")),
        ("too old", dict(cert="late.pem")),
        ("not for servers", dict(cert="client.pem")),
    ]:
        said = ask(**got)
        check(name, said.startswith("no the certificate is not good: ") and len(said) > 35, said)


class Server:
    def __init__(self, *args):
        self.p = subprocess.Popen([*PEER, *map(str, args)], stdout=subprocess.PIPE, encoding="utf-8")
        timer = threading.Timer(60, self.hangs)
        timer.start()
        line = self.p.stdout.readline().strip()
        timer.cancel()
        self.port = int(line) if line.isdigit() else 0
        if ADB and self.port:
            self.port = int(adb("forward", "tcp:0", f"tcp:{self.port}"))
        self.said = line

    def hangs(self):
        print_stacks()
        self.p.kill()

    def end(self):
        try:
            out, _ = self.p.communicate(timeout=20)
        except subprocess.TimeoutExpired:
            self.p.kill()
            out, _ = self.p.communicate()
            out += "HANGS"
        return out.split("\n")[:-1] if out.endswith("\n") else out.split("\n")


def talk(port, version=None, end=True, alpn=None):
    c = context(version)
    c.load_verify_locations(DIR / "root.crt")
    if alpn:
        c.set_alpn_protocols(alpn)
    with socket.create_connection(("127.0.0.1", port), timeout=20) as raw:
        s = c.wrap_socket(raw, server_hostname="127.0.0.1")
        version = s.version()
        s.sendall(b"hello")
        got = b""
        while b"!" not in got:
            more = s.recv(100)
            if not more:
                break
            got += more
        if end:
            try:
                s.unwrap()
            except ConnectionError:
                pass  # The server has closed, and on Windows its reset can overtake its goodbye.
        return got.decode(), version


def server_tests():
    print("the program as the server:")
    v2, v3 = ssl.TLSVersion.TLSv1_2, ssl.TLSVersion.TLSv1_3
    for cert, key in [("good.pem", "good.key"), ("good.pem", "good.pkcs1"), ("curve.pem", "curve.key"), ("curve.pem", "curve.sec1")]:
        s = Server("server", at(cert), at(key), 2)
        try:
            a, b = talk(s.port, v2), talk(s.port)
        except OSError as e:
            a = b = (repr(e), "")
        check(f"{cert} with {key}", a == ("you said hello!", "TLSv1.2") and b[0] == "you said hello!", (a, b, s.said, s.end()))
        s.end()
    s = Server("server", at("good.pem"), at("good.key"), 4)
    with socket.create_connection(("127.0.0.1", s.port), timeout=20) as raw:
        raw.sendall(b"GET / HTTP/1.1\r\n\r\n")
        while True:
            try:
                if not raw.recv(100):
                    break
            except OSError:
                break
    socket.create_connection(("127.0.0.1", s.port)).close()
    stranger = context(None)
    try:
        stranger.wrap_socket(socket.create_connection(("127.0.0.1", s.port), timeout=20), server_hostname="127.0.0.1")
        check("a client that does not trust it", False, "connected")
    except ssl.SSLError:
        pass
    last = talk(s.port)
    said = s.end()
    check("clients that say something else", last[0] == "you said hello!" and said == ["cut", "cut", "cut", "hello"], (last, said))
    s = Server("server", at("good.pem"), at("curve.key"), 1)
    check("the key of another certificate", s.said.startswith("no "), s.said)
    s.end()


def https_tests():
    print("HTTPS:")
    s = Server("serve", at("good.pem"), at("good.key"))
    c = context(None)
    c.load_verify_locations(DIR / "root.crt")

    def post(size):
        h = http.client.HTTPSConnection("127.0.0.1", s.port, timeout=30, context=c)
        body = os.urandom(size)
        for _ in range(3):
            h.request("POST", "/", body)
            r = h.getresponse()
            if r.status != 200 or r.read() != body:
                return False
        h.close()
        return True

    with ThreadPoolExecutor(20) as pool:
        got = list(pool.map(post, [5000000, 1, 16384, 16385, 100000] + [1000] * 35))
    check("40 clients", all(got), got)
    for offer, want in [(["h2", "http/1.1"], "h2"), (["http/1.1"], "http/1.1")]:
        o = context(None)
        o.load_verify_locations(DIR / "root.crt")
        o.set_alpn_protocols(offer)
        with o.wrap_socket(socket.create_connection(("127.0.0.1", s.port), timeout=20), server_hostname="127.0.0.1") as w:
            check(f"ALPN {offer}", w.selected_alpn_protocol() == want, w.selected_alpn_protocol())
    h = http.client.HTTPSConnection("127.0.0.1", s.port, timeout=30, context=c)
    h.request("GET", "/stop")
    check("the answer before the end", h.getresponse().read() == b"/stop")
    h.close()
    check("the end", s.end() in ([], [""]))


try:
    make_all()
    if ADB:
        adb("push", DIR, "/data/local/tmp/tls")
    if "simctl" in PEER:
        warm_up()
    client_tests()
    server_tests()
    https_tests()
finally:
    shutil.rmtree(DIR, ignore_errors=True)
    if ADB:
        adb("shell", "rm", "-rf", "/data/local/tmp/tls")
print(f"{len(failed)} failed")
sys.exit(1 if failed else 0)
