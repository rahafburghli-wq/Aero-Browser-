# Aero Browser

Aero is an experimental Android browser built with Rust application code and the Servo browser engine.

## Rust-only application architecture

- **Browser engine:** Servo v0.9.0, linked as a Rust dependency.
- **Application and UI:** Rust, using Winit and egui.
- **Android entry point:** Winit's Android NativeActivity backend.
- **Storage:** Rust + JSON for local bookmarks and browsing history.
- **Platform manifest:** AndroidManifest.xml (required Android package metadata; it is not application logic).

There are no Kotlin or Java application source files. The Android manifest declares the platform-provided `android.app.NativeActivity`; Winit supplies the Rust entry point. Servo is a Rust browser engine, but it has platform and native-library dependencies as part of its own build.

## Current starter features

- Servo-powered page rendering
- Address bar with HTTPS URL handling and DuckDuckGo search
- Back, forward and reload controls
- Multiple WebView tabs
- Local bookmarks
- Persistent browsing history
- Dark Aero toolbar and menus
- Touch, pointer and scroll input forwarding
- A desktop runner for early UI development

## Repository layout

```text
Cargo.toml
src/
  lib.rs          # Rust application, UI, Servo and Android entry point
  storage.rs      # Rust bookmark/history persistence
  url_input.rs    # Address and search resolution
android/
  AndroidManifest.xml
examples/
  desktop.rs
.github/
  workflows/
    rust-checks.yml
```

## Status: experimental foundation

This repository is the first Rust architecture pass. It has **not yet been compiled for Android or tested as an APK**. Servo's embedding API is actively evolving and its own embedding documentation describes the embeddable WebView surface as work in progress. The next engineering milestone is to build Servo for Android ARM64, resolve any API/toolchain differences, and then test the browser on a physical Android device.

## Build prerequisites

- Rust stable (Servo v0.9.0 requires Rust 1.88 or newer)
- Android SDK and NDK
- Android ARM64 Rust target: `aarch64-linux-android`
- `cargo-ndk` for packaging the native Rust library for Android

Add the target and cargo-ndk:

```sh
rustup target add aarch64-linux-android
cargo install cargo-ndk
```

The native library build command is:

```sh
cargo ndk -t arm64-v8a build --release
```

This builds the Rust native library; an installable APK still needs Android packaging/signing metadata and device testing. Do not treat a successful Rust library build as a verified browser release.

## Local checks

```sh
cargo fmt --all -- --check
cargo metadata --no-deps --format-version 1
```

## License

Aero's own source is intended to be published under the MIT license. Servo is a separate dependency distributed under the Mozilla Public License 2.0; its license and notices remain applicable to Servo itself.
