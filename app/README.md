# Verse app (Flutter)

Interface for Android and iOS. All logic (encryption, storage, delivery) is
in the Rust core in `../crates`; it is compiled automatically during the
Flutter build by `hook/build.dart`.

Bluetooth is native code:
- Android: `android/app/src/main/kotlin/app/verse/verse_app/BleTransport.kt`
- iOS: `ios/Runner/BleTransport.swift`

## Build

Needs Flutter 3.50+ and [rustup](https://rustup.rs) (it installs the right
Rust version and phone targets by itself on first build).

```
flutter run            # to a connected phone
flutter build apk      # Android package
```

iOS builds need a Mac with Xcode and an Apple developer account for signing.
