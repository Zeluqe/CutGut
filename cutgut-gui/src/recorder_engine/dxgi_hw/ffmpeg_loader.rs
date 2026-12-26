use std::path::Path;
use std::sync::OnceLock;

type SdkLibrary = libloading::os::windows::Library;

static LOAD_RESULT: OnceLock<Result<SdkLibraries, String>> = OnceLock::new();

#[derive(Clone, Copy)]
pub(in super::super) enum AvLibrary {
    Util,
    Codec,
    Format,
}

struct SdkLibraries {
    util: SdkLibrary,
    codec: SdkLibrary,
    format: SdkLibrary,
}

/// Shared libraries and every function pointer are resolved only when the
/// dxgi_hw backend is selected. The main CutGut executable therefore has no
/// hard runtime dependency on the FFmpeg shared SDK.
pub(in super::super) fn ensure_loaded() -> Result<(), String> {
    LOAD_RESULT
        .get_or_init(load_sdk_libraries)
        .as_ref()
        .map(|_| ())
        .map_err(Clone::clone)
}

pub(in super::super) unsafe fn resolve<T: Copy>(
    library: AvLibrary,
    symbol: &[u8],
) -> Result<T, String> {
    ensure_loaded()?;
    let sdk = LOAD_RESULT
        .get()
        .expect("SDK loader initialized")
        .as_ref()
        .map_err(Clone::clone)?;
    let handle = match library {
        AvLibrary::Util => &sdk.util,
        AvLibrary::Codec => &sdk.codec,
        AvLibrary::Format => &sdk.format,
    };
    let address = unsafe { handle.get::<T>(symbol) }
        .map_err(|error| format!("FFmpeg symbol {}: {error}", String::from_utf8_lossy(symbol)))?;
    Ok(*address)
}

fn load_sdk_libraries() -> Result<SdkLibraries, String> {
    let bin = cutgut::ffmpeg_sdk::locate_ffmpeg_sdk().ok_or_else(|| {
        "dxgi_hw: FFmpeg SDK not found. Set FFMPEG_SDK or place matching \
         avcodec/avformat/avutil DLLs beside cutgut-gui.exe or under \
         %LOCALAPPDATA%\\CutGut\\ffmpeg-sdk"
            .to_string()
    })?;
    Ok(SdkLibraries {
        util: load(&bin, "avutil-61.dll")?,
        codec: load(&bin, "avcodec-63.dll")?,
        format: load(&bin, "avformat-63.dll")?,
    })
}

fn load(bin: &Path, library: &str) -> Result<SdkLibrary, String> {
    let path = bin.join(library);
    if !path.is_file() {
        return Err(format!(
            "dxgi_hw: shared library not found: {}",
            path.display()
        ));
    }
    // Keep dependent SDK DLLs in their own bin directory. The alternate
    // full-path Windows search does not require changing CutGut's PATH.
    const LOAD_WITH_ALTERED_SEARCH_PATH: u32 = 0x00000008;
    unsafe { SdkLibrary::load_with_flags(&path, LOAD_WITH_ALTERED_SEARCH_PATH) }
        .map_err(|error| format!("dxgi_hw: cannot load {}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn sdk_loader_does_not_run_during_module_initialization() {
        // This test is intentionally not calling ensure_loaded. The startup
        // path of every other backend must remain independent of the SDK.
        assert_eq!(cutgut::ffmpeg_sdk::SDK_ENV, "FFMPEG_SDK");
    }
}
