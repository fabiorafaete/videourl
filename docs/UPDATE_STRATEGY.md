# Update Strategy (Design & Extension Point)

`videourl` intentionally does **not** self-overwrite its own binary (`.dll` / `.so` / `.dylib`) at runtime.

## Separation of Responsibilities
1. **Binary Version Inspection:** Host applications query `get_version()` (C-ABI) to read the compiled library semantic version (`CARGO_PKG_VERSION`) and decide out-of-band whether a newer release is available.
2. **Dynamic Rules Hot-Reload:** Platform endpoints, user agents, and client metadata live in `config/rules.json`. Host apps can inspect `get_rules_version()` and push updated JSON rules at runtime via `update_rules_json(json)` without recompiling the binary.
3. **Decoupled Host Updater:** Any release/binary update check belongs in the host application layer (e.g., checking GitHub Releases API against `get_version()`), keeping the core extraction library deterministic and sandbox-safe.
