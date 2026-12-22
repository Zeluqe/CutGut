# Building from source

Rust stable with the MSVC toolchain and the Windows SDK is enough. On Windows, `cutgut-gui/build.rs` compiles the icon
and embeds version/build metadata into the application with `cargo:rustc-env`; `assets/cutgut.rc`
contains only the icon, not a Windows `VERSIONINFO` resource. FFmpeg is only needed at runtime.

```bat
cargo build --release --manifest-path cutgut-gui\Cargo.toml
copy target\release\cutgut-gui.exe CutGut.exe
```

The engine and CLI are a separate crate:

```bat
cargo build --release --manifest-path cutgut-rs\Cargo.toml
target\release\cutgut.exe --help
```

Tests use a real FFmpeg. The export tests cut a short generated clip, check that the cut
starts and ends where it should and that the result stays under the byte limit:

```bat
cargo test --manifest-path cutgut-rs\Cargo.toml
cargo test --manifest-path cutgut-gui\Cargo.toml
```

The same checks run on `windows-latest` in GitHub Actions on every push.
