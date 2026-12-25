# An app for Android

It shows the first primes. The app is C with a view of the system, and Faro finds the primes: the library is the one of [`examples/ios_app`](../ios_app/).

- `app.c`: the app, a native activity.
- `AndroidManifest.xml`: what Android wants to know about the app.

With the Android SDK and NDK, `ANDROID_HOME` and `ANDROID_NDK_HOME` set, and a phone or emulator that `adb devices` shows:

```sh
bin=$(echo $ANDROID_NDK_HOME/toolchains/llvm/prebuilt/*/bin)
tools=$(ls -d $ANDROID_HOME/build-tools/* | tail -1)
mkdir -p build/apk/lib/arm64-v8a
faroc build --target=android --emit=lib --prefix primes --header build/primes_api.h -o build/libprimes.a examples/ios_app
$bin/clang --target=aarch64-linux-android28 -std=c11 -shared -fPIC -Ibuild examples/android_app/app.c build/libprimes.a -landroid -llog -Wl,-z,max-page-size=16384 -o build/apk/lib/arm64-v8a/libprimes.so
$tools/aapt2 link -I $ANDROID_HOME/platforms/android-35/android.jar --manifest examples/android_app/AndroidManifest.xml -o build/raw.apk
(cd build/apk && zip -0 -r ../raw.apk lib)
$tools/zipalign -f -p 4 build/raw.apk build/primes.apk
keytool -genkeypair -keystore build/debug.keystore -storepass android -alias debug -keyalg RSA -dname CN=debug
$tools/apksigner sign --ks build/debug.keystore --ks-pass pass:android build/primes.apk
adb install -r build/primes.apk
adb shell am start -n org.example.faro_primes/android.app.NativeActivity
```

Use `--target=android-x64`, `x86_64-linux-android28` and `lib/x86_64` for an emulator on a PC. In a project of Android Studio, build the library this way, name it and the header in `CMakeLists.txt`, and call it through JNI.
