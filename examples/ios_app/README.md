# An app for the iPhone

One button; each tap shows the next prime. The app is C, and Faro finds the primes.

- `src/primes.faro`: the library.
- `app.c`: the app, with UIKit through the Objective-C runtime.
- `Info.plist`: what iOS wants to know about the app.

With a simulator started (`xcrun simctl boot "iPhone 17"`, `open -a Simulator`):

```sh
mkdir -p build/Primes.app
faroc build --target=ios-sim --emit=lib --prefix primes --header build/primes_api.h -o build/libprimes.a examples/ios_app
xcrun --sdk iphonesimulator clang -target arm64-apple-ios15.0-simulator -std=c11 -Ibuild examples/ios_app/app.c build/libprimes.a -lobjc -framework UIKit -o build/Primes.app/primes
cp examples/ios_app/Info.plist build/Primes.app/
xcrun simctl install booted build/Primes.app
xcrun simctl launch --console booted org.example.faro-primes
```

In a project of Xcode, build the library with `--target=ios` for a phone and `--target=ios-sim` for the simulator, add it and the header to the project, and name the header in the bridging header. Swift then calls `primes_next_prime(7)`.
