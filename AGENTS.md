# Project Agent Rules

## Rust Build Artifacts Cleanup
- After finishing any Rust build, check, test, or Tauri packaging command (`cargo build`, `cargo check`, `cargo test`, `npm run build:exe`, `tauri build`, etc.), always clean the intermediate Rust build artifacts before completing the task:
  ```powershell
  cargo clean --manifest-path desktop/src-tauri/Cargo.toml
  ```
- If a release executable was built and needs to be kept, copy the final `.exe` out of `desktop/src-tauri/target/...` (for example to `dist-release/`) **before** running `cargo clean`.
