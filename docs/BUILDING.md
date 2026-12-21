# Building from source

Rust stable with the MSVC toolchain is enough. The build script embeds the icon and
version info, so the Windows SDK has to be present; FFmpeg is only needed at runtime.

```bat
cargo build --release --manifest-path cutgut-gui\Cargo.toml
copy cutgut-gui\target\release\cutgut-gui.exe CutGut.exe
```

The engine and CLI are a separate crate:

```bat
cargo build --release --manifest-path cutgut-rs\Cargo.toml
cutgut-rs\target\release\cutgut.exe --help
```

Tests use a real FFmpeg. The export tests cut a short generated clip, check that the cut
starts and ends where it should and that the result stays under the byte limit:

```bat
cargo test --manifest-path cutgut-rs\Cargo.toml
cargo test --manifest-path cutgut-gui\Cargo.toml
```

The same checks run on `windows-latest` in GitHub Actions on every push.
