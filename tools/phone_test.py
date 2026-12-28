#!/usr/bin/env python3
"""usage: phone_test.py ios|android [faroc]

Builds the example app for a phone. In a simulator of iOS that is started, or on the Android emulator or phone
that adb finds, it also runs the tests of std and the app. In CI it starts a simulator of iOS itself, and a
missing tool is an error. build/<system>/window.png shows the window of tools/ui/phone, to look at."""
import json
import os
import plistlib
import shutil
import subprocess
import sys
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SYSTEM = sys.argv[1]
FAROC = Path(sys.argv[2] if len(sys.argv) > 2 else ROOT / "build" / "faroc").resolve()
APP = ROOT / "examples" / f"{SYSTEM}_app"
OUT = ROOT / "build" / SYSTEM
IN_CI = "CI" in os.environ
C_FLAGS = ["-std=c11", "-Wall", "-Wextra", "-Werror"]
HELLO = "the first prime is 2"
WINDOW = "the window shows, and its tasks run"


def out(*cmd, **more):
    return subprocess.run([str(c) for c in cmd], cwd=ROOT, stdin=subprocess.DEVNULL, capture_output=True, text=True, **more)


def need(*cmd, **more):
    p = out(*cmd, **more)
    if p.returncode != 0:
        sys.exit(f"{SYSTEM}: {' '.join(map(str, cmd))}\n{p.stdout}{p.stderr}")
    return p.stdout


def skip(why):
    sys.exit(f"{SYSTEM}: {why}" if IN_CI else print(f"{SYSTEM}: {why}; not tested"))


def build_lib(target):
    """The library of the example and its header, in a new directory."""
    to = OUT / target
    shutil.rmtree(to, ignore_errors=True)
    to.mkdir(parents=True)
    need(FAROC, "build", f"--target={target}", "--emit=lib", "--rt", "runtime", "--prefix", "primes",
         "--header", to / "primes_api.h", "-o", to / "libprimes.a", ROOT / "examples" / "ios_app")
    return to


def test_all(target, more=()):
    def test(pkg):
        p = out(FAROC, "test", f"--target={target}", "--rt", "runtime", "-o", OUT / f"test_{pkg.name}", pkg, timeout=600)
        last = p.stdout.strip().split("\n")[-1]
        ok = p.returncode == 0 and last.startswith("test result: ok")
        print(f"{SYSTEM} {pkg}: {last}" if ok else f"{SYSTEM} {pkg}: FAILED ({p.returncode})\n{p.stdout}{p.stderr}", flush=True)
        return ok

    # The tests of std/tls start openssl, which phones do not have; tools/tls_test.py brings its own.
    packages = [p.parent.relative_to(ROOT) for p in sorted((ROOT / "std").glob("*/faro.toml")) if p.parent.name != "tls"]
    with ThreadPoolExecutor(3) as pool:
        if not all(list(pool.map(test, packages + [Path(p) for p in more]))):
            sys.exit(1)


def ios_app(target, sdk, cpu):
    to = build_lib(target)
    app = to / "Primes.app"
    app.mkdir()
    need("xcrun", "--sdk", sdk, "clang", "-target", cpu, *C_FLAGS, f"-I{to}", APP / "app.c", to / "libprimes.a",
         "-lobjc", "-framework", "UIKit", "-o", app / "primes")
    shutil.copy(APP / "Info.plist", app)
    return app


def ios_start(phone, app, name, want):
    """Starts an app and waits until it writes `want`."""
    need("xcrun", "simctl", "install", phone, app)
    run = subprocess.Popen(["xcrun", "simctl", "launch", "--console", "--terminate-running-process", phone, name],
                           stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    timer = threading.Timer(120, run.kill)
    timer.start()
    seen = []
    for line in run.stdout:
        seen.append(line)
        if want in line:
            break
    timer.cancel()
    if not seen or want not in seen[-1]:
        run.kill()
        sys.exit(f"ios: {app.name} did not write '{want}'\n" + "".join(seen))
    return run


def started_iphone():
    phones = [d for ds in json.loads(need("xcrun", "simctl", "list", "devices", "available", "-j"))["devices"].values()
              for d in ds if d["name"].startswith("iPhone")]
    for d in phones:
        if d["state"] == "Booted":
            return d["udid"]
    if not IN_CI or not phones:
        return None
    need("xcrun", "simctl", "bootstatus", phones[-1]["udid"], "-b", timeout=900)
    return phones[-1]["udid"]


def ios():
    if sys.platform != "darwin":
        sys.exit(print("ios: not a Mac; not tested"))
    if out("xcrun", "--sdk", "iphonesimulator", "--show-sdk-path").returncode != 0:
        skip("Xcode has no SDK for iOS")
    ios_app("ios", "iphoneos", "arm64-apple-ios15.0")
    app = ios_app("ios-sim", "iphonesimulator", "arm64-apple-ios15.0-simulator")
    starts = OUT / "starts.faro"
    starts.write_text('pub fn main() uses [Alloc, Process] {\n    let _ = Process.exec("ls", [])\n}\n')
    p = out(FAROC, "build", "--target=ios", "--rt", "runtime", "-o", OUT / "starts", starts)
    if p.returncode == 0 or "starts.faro:" not in p.stderr or "does not work on iOS" not in p.stderr:
        sys.exit(f"ios: a program that starts others was not refused\n{p.stderr}")
    window = OUT / "Phone.app"
    shutil.rmtree(window, ignore_errors=True)
    window.mkdir()
    need(FAROC, "build", "--target=ios-sim", "--rt", "runtime", "-o", window / "phone", "tools/ui/phone")
    info = plistlib.loads((APP / "Info.plist").read_bytes())
    info |= {"CFBundleIdentifier": "org.example.faro-phone", "CFBundleName": "Phone", "CFBundleExecutable": "phone",
             "UIApplicationSceneManifest": {"UIApplicationSupportsMultipleScenes": False}}
    (window / "Info.plist").write_bytes(plistlib.dumps(info))
    need(FAROC, "build", "--target=ios", "--rt", "runtime", "-o", OUT / "tls_phone", "tools/tls")
    need(FAROC, "build", "--target=ios-sim", "--rt", "runtime", "-o", OUT / "tls_peer", "tools/tls")
    print("ios: the apps are built", flush=True)
    phone = started_iphone()
    if phone is None:
        skip("no simulator of an iPhone is started")
    test_all("ios-sim", ["examples/todo", "tools/ui/controls"])
    print(need(sys.executable, "tools/tls_test.py", "xcrun", "simctl", "spawn", phone, OUT / "tls_peer", timeout=300))
    ios_start(phone, app, "org.example.faro-primes", HELLO).kill()
    run = ios_start(phone, window, "org.example.faro-phone", WINDOW)
    need("xcrun", "simctl", "io", phone, "screenshot", OUT / "window.png")
    run.kill()


def android_app(target, abi):
    sdk = Path(os.environ["ANDROID_HOME"])
    tools = max((sdk / "build-tools").iterdir(), key=lambda d: [int(n) for n in d.name.split("-")[0].split(".")])
    jar = max((sdk / "platforms").glob("android-3[0-9]/android.jar"))
    clang = next(Path(os.environ["ANDROID_NDK_HOME"]).glob("toolchains/llvm/prebuilt/*/bin/clang"))
    to = build_lib(target)
    cpu = "aarch64" if target == "android" else "x86_64"
    lib = to / "apk" / "lib" / abi / "libprimes.so"
    lib.parent.mkdir(parents=True)
    need(clang, f"--target={cpu}-linux-android28", *C_FLAGS, "-shared", "-fPIC", f"-I{to}", APP / "app.c", to / "libprimes.a",
         "-landroid", "-llog", "-Wl,-z,max-page-size=16384", "-o", lib)
    raw, apk, key = to / "raw.apk", to / "primes.apk", OUT / "debug.keystore"
    need(tools / "aapt2", "link", "-I", jar, "--manifest", APP / "AndroidManifest.xml", "-o", raw)
    subprocess.run(["zip", "-q", "-0", "-r", raw, "lib"], cwd=to / "apk", check=True)
    need(tools / "zipalign", "-f", "-p", "4", raw, apk)
    if not key.exists():
        need("keytool", "-genkeypair", "-keystore", key, "-storepass", "android", "-alias", "debug", "-keyalg", "RSA",
             "-dname", "CN=debug")
    need(tools / "apksigner", "sign", "--ks", key, "--ks-pass", "pass:android", apk)
    return apk


def android():
    for name in ("ANDROID_HOME", "ANDROID_NDK_HOME"):
        if name not in os.environ:
            skip(f"{name} is not set")
    android_app("android", "arm64-v8a")
    apk = android_app("android-x64", "x86_64")
    print("android: the app is built", flush=True)
    adb = Path(os.environ["ANDROID_HOME"]) / "platform-tools" / "adb"
    if out(adb, "get-state").stdout.strip() != "device":
        skip("adb finds no phone or emulator")
    if need(adb, "shell", "getprop", "ro.product.cpu.abi").strip() != "x86_64":
        skip("the phone is no emulator on x86-64")
    test_all("android-x64")
    need(adb, "install", "-r", apk)
    need(adb, "logcat", "-c")
    need(adb, "shell", "am", "start", "-W", "-n", "org.example.faro_primes/android.app.NativeActivity")
    screen = log = ""
    for _ in range(30):
        time.sleep(2)
        log = need(adb, "logcat", "-d", "-s", "primes")
        out(adb, "shell", "uiautomator", "dump", "/data/local/tmp/ui.xml")
        screen = out(adb, "shell", "cat", "/data/local/tmp/ui.xml").stdout
        if HELLO in log and "2, 3, 5, 7, 11" in screen:
            return
    sys.exit(f"android: the app did not start\n{log}\n{screen}\n{out(adb, 'logcat', '-d', '-t', '200').stdout}")


OUT.mkdir(parents=True, exist_ok=True)
{"ios": ios, "android": android}[SYSTEM]()
print(f"{SYSTEM}: the tests of std pass, and the app runs")
