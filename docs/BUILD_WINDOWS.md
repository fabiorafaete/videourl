# Building for Windows (`videourl.dll`)

## Prerequisites
- Rust toolchain (`x86_64-pc-windows-gnu` or `x86_64-pc-windows-msvc`)
- C compiler (`gcc` via MinGW-w64 for `-gnu`, or MSVC Build Tools)

## Build Release DLL
```powershell
cargo build --release
```
Output binary: `target/release/videourl.dll`

## Run Tests
```powershell
cargo test
```

## Notes
- `exports.def` is linked automatically on Windows (`build.rs`) so the exported `shutdown` symbol does not collide with Winsock's `shutdown`.
- Size optimizations (`opt-level = "z"`, `lto = "fat"`, `strip = "symbols"`) are configured in `Cargo.toml` and `.cargo/config.toml`.
