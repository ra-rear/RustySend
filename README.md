# RustySend

<img src=".github/rustysend_icon.svg" width="96" alt="RustySend icon">

A lightweight, LocalSend-compatible file sharing app for Android and Windows,
built with a shared **Rust core** and thin platform shells (Java/WebView on
Android, WebView2 on Windows). No Gradle, no Flutter, no AndroidX.

![Android APK](https://github.com/ra-rear/RustySend/actions/workflows/android.yml/badge.svg)
![Windows Setup](https://github.com/ra-rear/RustySend/actions/workflows/windows.yml/badge.svg)

- **Package:** `com.rustysend`
- **APK size:** under 1 MB
- **Windows:** standalone x64 setup, native WebView2 window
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
- Foreground service so transfers and links keep working in the background (Android)
- Native WebView2 window, single instance, desktop and Start Menu shortcuts,
  optional firewall rules (Windows)
- AMOLED black theme, light/dark/system themes
- Share-sheet target for files from other apps (Android)

## Install

Android: download the latest `RustySend.apk` from the
[Releases](https://github.com/ra-rear/RustySend/releases) page and install it.

Windows: download the latest `RustySend-Setup-*.exe` from the same Releases
page and run it. The setup installs RustySend for all users, creates desktop
and Start Menu shortcuts, registers it in Windows "Installed apps", and can add
the firewall rules needed for LAN transfers.

## Build

### Android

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

### Windows

Requirements: Rust (MSVC or GNU toolchain; GNU needs a MinGW `windres`/`gcc`
on `PATH`) and [Inno Setup 6](https://jrsoftware.org/isinfo.php).
WebView2 runtime ships with Windows 10/11.

```powershell
cd windows
.\build.ps1              # release exe + installer
.\build.ps1 -NoInstaller  # exe only
# -> windows\dist\RustySend-Setup-1.0.0.exe
```

## Architecture

```
core/                 Rust protocol engine (shared by Android and Windows)
  src/http.rs           HTTP/1.1 server + client primitives
  src/api.rs            LocalSend REST routes, sessions, uploads, link pages
  src/discovery.rs      multicast discovery + subnet scan
  src/client.rs         sending, link receiving
  src/tls.rs            rustls configs, self-signed certificate, mutual TLS
  src/state.rs          shared state, devices, sessions, events
  src/lib.rs            lifecycle + JNI bridge (Android)
android/              Java shell + WebView UI + APK build script
  assets/www/           the interface (HTML/CSS/JS)
windows/              Windows shell + installer
  app/src/main.rs       winit window, WebView2 host, event pump
  app/src/bridge.rs     window.Android bridge, settings, file dialogs
  app/ui/               the Windows interface (HTML/CSS/JS)
  installer/            Inno Setup script -> RustySend-Setup.exe
  assets/               icon + WebView2Loader.dll
```

The Rust core emits JSON events to the platform shell (Java on Android, the
WebView2 host on Windows), which forwards them to the WebView. The UI calls
back through the `Android` JavaScript interface, provided by Java on Android
and by a bridge shim on Windows.

## Credits

RustySend is an independent implementation, not affiliated with the LocalSend
project. Huge thanks to:

- [LocalSend](https://localsend.org) and its [source code](https://github.com/localsend/localsend)
- The [LocalSend protocol specification](https://github.com/localsend/protocol)
- [Rust](https://www.rust-lang.org/), [rustls](https://github.com/rustls/rustls), [ring](https://github.com/briansmith/ring), [qrcodegen](https://github.com/nayuki/QR-Code-generator)

## License

[MIT](LICENSE) © 2026 ra-rear
