#!/usr/bin/env python3
"""usage: ios_test.py [faroc]. Builds for iOS and, in a started simulator, runs the tests of std and examples/ios_app.

In CI it starts a simulator itself; elsewhere that is up to you."""
import json
import os
import shutil
import subprocess
import sys
import threading
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
FAROC = Path(sys.argv[1] if len(sys.argv) > 1 else ROOT / "build" / "faroc").resolve()
APP = ROOT / "examples" / "ios_app"
OUT = ROOT / "build" / "ios"
IN_CI = "CI" in os.environ
# They start other programs, or open windows.
NOT_ON_IOS = {"tls", "ui"}


def out(*cmd, **more):
    return subprocess.run([str(c) for c in cmd], cwd=ROOT, stdin=subprocess.DEVNULL, capture_output=True, text=True, **more)


def need(*cmd, **more):
    p = out(*cmd, **more)
    if p.returncode != 0:
        sys.exit(f"ios: {' '.join(map(str, cmd))}\n{p.stdout}{p.stderr}")
    return p.stdout


def skip(why):
    sys.exit(f"ios: {why}" if IN_CI else print(f"ios: {why}; not tested"))


def build_app(target, sdk, triple):
    """The example as a bundle; also shows that the library links for this target."""
    app = OUT / target / "Primes.app"
    shutil.rmtree(app, ignore_errors=True)
    app.mkdir(parents=True)
    lib = OUT / target / "libprimes.a"
    need(FAROC, "build", f"--target={target}", "--emit=lib", "--rt", "runtime", "--prefix", "primes",
         "--header", OUT / target / "primes_api.h", "-o", lib, APP)
    need("xcrun", "--sdk", sdk, "clang", "-target", triple, "-std=c11", "-Wall", "-Wextra", "-Werror",
         f"-I{OUT / target}", APP / "app.c", lib, "-lobjc", "-framework", "UIKit", "-o", app / "primes")
    shutil.copy(APP / "Info.plist", app)
    return app


def started_phone():
    phones = [d for ds in json.loads(need("xcrun", "simctl", "list", "devices", "available", "-j"))["devices"].values()
              for d in ds if d["name"].startswith("iPhone")]
    for d in phones:
        if d["state"] == "Booted":
            return d["udid"]
    if not IN_CI or not phones:
        return None
    need("xcrun", "simctl", "bootstatus", phones[-1]["udid"], "-b", timeout=600)
    return phones[-1]["udid"]


def test_package(pkg):
    name = str(pkg.relative_to(ROOT))
    p = out(FAROC, "test", "--target=ios-sim", "--rt", "runtime", "-o", OUT / f"test_{pkg.name}", pkg, timeout=600)
    last = p.stdout.strip().split("\n")[-1]
    ok = p.returncode == 0 and last.startswith("test result: ok")
    return ok, f"ios {name}: {last}" if ok else f"ios {name}: FAILED ({p.returncode})\n{p.stdout}{p.stderr}"


if sys.platform != "darwin":
    sys.exit(print("ios: not a Mac; not tested"))
if out("xcrun", "--sdk", "iphonesimulator", "--show-sdk-path").returncode != 0:
    skip("Xcode has no SDK for iOS")
build_app("ios", "iphoneos", "arm64-apple-ios15.0")
app = build_app("ios-sim", "iphonesimulator", "arm64-apple-ios15.0-simulator")
p = out(FAROC, "build", "--target=ios", "-o", OUT / "tls", ROOT / "std" / "tls")
if p.returncode == 0 or "tls.faro:" not in p.stderr or "does not work on iOS" not in p.stderr:
    sys.exit(f"ios: a program that starts others was not refused\n{p.stderr}")
print("ios: programs, libraries and the app are built")

phone = started_phone()
if phone is None:
    skip("no simulator of an iPhone is started")
packages = [p.parent for p in sorted((ROOT / "std").glob("*/faro.toml")) if p.parent.name not in NOT_ON_IOS]
with ThreadPoolExecutor(3) as pool:
    results = list(pool.map(test_package, packages))
for _, text in results:
    print(text)
if not all(ok for ok, _ in results):
    sys.exit(1)

need("xcrun", "simctl", "install", phone, app)
run = subprocess.Popen(["xcrun", "simctl", "launch", "--console", "--terminate-running-process", phone, "org.example.faro-primes"],
                       stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
timer = threading.Timer(120, run.kill)
timer.start()
seen = []
for line in run.stdout:
    seen.append(line)
    if "the first prime is 2" in line:
        break
timer.cancel()
run.kill()
if not seen or "the first prime is 2" not in seen[-1]:
    sys.exit("ios: the app did not start\n" + "".join(seen))
print("ios: the app runs")
