# Building for Android (`libvideourl.so`)

## Prerequisites
- Rust Android targets:
  ```bash
  rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
  ```
- Android NDK (r27+) with `ANDROID_NDK_HOME` set
- `cargo-ndk`:
  ```bash
  cargo install cargo-ndk --locked
  ```

## Build Shared Libraries
```bash
cargo ndk -t arm64-v8a -t armeabi-v7a -t x86_64 -P 30 -o ./out/jniLibs build --release
```

## Kotlin / JNI Integration
- The Android JNI bridge is compiled only under `#[cfg(target_os = "android")]` in `src/jni_android.rs`.
- Default JNI class path: `com.youtubelite.app.nativebridge.NativeBridge` (customize in `src/jni_android.rs` if embedding in another package).
- Call `init(configDir, localeTag)` on startup using `context.filesDir.absolutePath`.
