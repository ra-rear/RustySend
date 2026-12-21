# RustySend

<img src=".github/rustysend_icon.svg" width="96" alt="RustySend icon">

A lightweight, LocalSend-compatible file sharing app for Android, built with a
**Rust core** and a small Java/WebView shell. No Gradle, no Flutter, no AndroidX.

![Android APK](https://github.com/ra-rear/RustySend/actions/workflows/android.yml/badge.svg)

- **Package:** `com.rustysend`
- **APK size:** under 1 MB
- **Min Android:** 8.0 (API 26), arm64-v8a
- **Protocol:** [LocalSend REST API v2.2](https://github.com/localsend/protocol)

## Screenshots

<p align="center">
  <img src="docs/screenshots/receive-light.webp" width="210" alt="Receive screen">
  <img src="docs/screenshots/send-dark.webp" width="210" alt="Send screen">
  <img src="docs/screenshots/incoming-dark.webp" width="210" alt="Incoming transfer dialog">
  <img src="docs/screenshots/settings-amoled.webp" width="210" alt="Settings with AMOLED theme">
</p>

## Features

- Two-way device discovery: UDP multicast (`224.0.0.167:53317`) plus subnet scan
- Send and receive files and text messages, multiple files at once, parallel uploads
- HTTPS with self-signed certificates (mutual TLS), or plain HTTP
- Share via link: browser download page + LocalSend Download API
- Receive via link: browser upload page with copy/QR/open links, auto-accept and PIN
- PIN protection, quick save to Downloads, received-file list, transfer history
- Foreground service so transfers and links keep working in the background
- AMOLED black theme, light/dark/system themes
- Share-sheet target for files from other apps

## Install

Download the latest `RustySend.apk` from the
[Releases](https://github.com/ra-rear/RustySend/releases) page and install it.

## Build

Requirements: Rust with the `aarch64-linux-android` target, JDK 17+,
Android SDK platform 35 and build-tools, `aapt2`.

```bash
./android/build.sh
# -> android/RustySend.apk
```

On Termux/Android everything runs natively. On a desktop host, set
`ANDROID_NDK_HOME` and the script cross-compiles with the NDK toolchain.
CI builds every push and pull request; tagged pushes (`v*`) publish a release APK.

The APK is signed with `android/debug.keystore` so successive builds install
over each other. It is a shared development key - do not use it for production.

## Architecture

```
core/                 Rust protocol engine
  src/http.rs           HTTP/1.1 server + client primitives
  src/api.rs            LocalSend REST routes, sessions, uploads, link pages
  src/discovery.rs      multicast discovery + subnet scan
  src/client.rs         sending, link receiving
  src/tls.rs            rustls configs, self-signed certificate, mutual TLS
  src/state.rs          shared state, devices, sessions, events
  src/lib.rs            lifecycle + JNI bridge
android/              Java shell + WebView UI + APK build script
  assets/www/           the interface (HTML/CSS/JS)
```

The Rust core emits JSON events to Java (`Core.onEvent`), which forwards them to
the WebView. The UI calls back through the `Android` JavaScript interface.

## Credits

RustySend is an independent implementation, not affiliated with the LocalSend
project. Huge thanks to:

- [LocalSend](https://localsend.org) and its [source code](https://github.com/localsend/localsend)
- The [LocalSend protocol specification](https://github.com/localsend/protocol)
- [Rust](https://www.rust-lang.org/), [rustls](https://github.com/rustls/rustls), [ring](https://github.com/briansmith/ring), [qrcodegen](https://github.com/nayuki/QR-Code-generator)

## License

[MIT](LICENSE) © 2026 ra-rear
