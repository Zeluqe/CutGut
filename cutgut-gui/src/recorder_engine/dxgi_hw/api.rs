//! Only the 33 C functions used by this backend are dynamically resolved.
//! Layouts and enums still come from ffmpeg-sys-next generated for this SDK;
//! production executables do not directly reference these imported symbols.

use std::ffi::{c_void, CString};

use super::ffmpeg_loader::{resolve, AvLibrary};
use ffmpeg_sys_next as ff;

fn missing(name: CString) -> String {
    format!(
        "missing required FFmpeg 9.1 symbol: {}",
        name.to_string_lossy()
    )
}

macro_rules! ffi {
    ($name:ident, $library:ident, ($($argument:ident : $type:ty),* $(,)?) -> $result:ty) => {
        pub(in super::super) unsafe fn $name($($argument: $type),*) -> $result {
            let symbol: unsafe extern "C" fn($($type),*) -> $result = match unsafe {
                resolve(AvLibrary::$library, concat!(stringify!($name), "\0").as_bytes())
            } {
                Ok(symbol) => symbol,
                Err(error) => {
                    return <$result>::from_error(error, stringify!($name))
                }
            };
            unsafe { symbol($($argument),*) }
        }
    };
}

/// Every declaration has a return value, including `()`, which keeps wrappers
/// infallible at the call site while the foreign-pointer resolver is fallible.
trait ErrorResult {
    fn from_error(error: String, symbol: &str) -> Self;
}

impl ErrorResult for () {
    fn from_error(error: String, symbol: &str) -> Self {
        panic!("{}: {error}", missing(CString::new(symbol).unwrap()))
    }
}

impl<T> ErrorResult for *mut T {
    fn from_error(_error: String, _symbol: &str) -> Self {
        std::ptr::null_mut()
    }
}

impl<T> ErrorResult for *const T {
    fn from_error(_error: String, _symbol: &str) -> Self {
        std::ptr::null()
    }
}

impl ErrorResult for i32 {
    fn from_error(_error: String, _symbol: &str) -> Self {
        -libc::EINVAL
    }
}

impl ErrorResult for u32 {
    fn from_error(_error: String, _symbol: &str) -> Self {
        0
    }
}

impl ErrorResult for i64 {
    fn from_error(_error: String, _symbol: &str) -> Self {
        i64::MIN
    }
}

impl ErrorResult for ff::AVPixelFormat {
    fn from_error(_error: String, _symbol: &str) -> Self {
        Self::AV_PIX_FMT_NONE
    }
}

ffi!(av_strerror, Util, (errnum: i32, errbuf: *mut libc::c_char, errbuf_size: usize) -> i32);
ffi!(av_rescale_q_rnd, Util, (a: i64, bq: ff::AVRational, cq: ff::AVRational, rnd: ff::AVRounding) -> i64);
ffi!(av_dict_set, Util, (pm: *mut *mut ff::AVDictionary, key: *const libc::c_char, value: *const libc::c_char, flags: i32) -> i32);
ffi!(av_get_pix_fmt, Util, (name: *const libc::c_char) -> ff::AVPixelFormat);
ffi!(av_buffer_ref, Util, (buf: *const ff::AVBufferRef) -> *mut ff::AVBufferRef);
ffi!(av_buffer_unref, Util, (buf: *mut *mut ff::AVBufferRef) -> ());
ffi!(av_frame_alloc, Util, () -> *mut ff::AVFrame);
ffi!(av_frame_free, Util, (frame: *mut *mut ff::AVFrame) -> ());
ffi!(av_frame_clone, Util, (src: *const ff::AVFrame) -> *mut ff::AVFrame);
ffi!(av_hwdevice_ctx_alloc, Util, (type_: ff::AVHWDeviceType) -> *mut ff::AVBufferRef);
ffi!(av_hwdevice_ctx_init, Util, (ref_: *mut ff::AVBufferRef) -> i32);
ffi!(av_hwframe_ctx_alloc, Util, (device_ctx: *mut ff::AVBufferRef) -> *mut ff::AVBufferRef);
ffi!(av_hwframe_ctx_init, Util, (ref_: *mut ff::AVBufferRef) -> i32);
ffi!(av_hwframe_get_buffer, Util, (hwframe_ctx: *mut ff::AVBufferRef, frame: *mut ff::AVFrame, flags: i32) -> i32);
ffi!(av_malloc, Util, (size: usize) -> *mut c_void);
ffi!(av_free, Util, (ptr: *mut c_void) -> ());
ffi!(av_opt_set, Util, (obj: *mut c_void, name: *const libc::c_char, val: *const libc::c_char, search_flags: i32) -> i32);
ffi!(av_opt_set_int, Util, (obj: *mut c_void, name: *const libc::c_char, val: i64, search_flags: i32) -> i32);

ffi!(avcodec_find_encoder_by_name, Codec, (name: *const libc::c_char) -> *const ff::AVCodec);
ffi!(avcodec_alloc_context3, Codec, (codec: *const ff::AVCodec) -> *mut ff::AVCodecContext);
ffi!(avcodec_free_context, Codec, (avctx: *mut *mut ff::AVCodecContext) -> ());
ffi!(avcodec_open2, Codec, (avctx: *mut ff::AVCodecContext, codec: *const ff::AVCodec, options: *mut *mut ff::AVDictionary) -> i32);
ffi!(avcodec_parameters_from_context, Codec, (par: *mut ff::AVCodecParameters, codec: *const ff::AVCodecContext) -> i32);
ffi!(avcodec_send_frame, Codec, (avctx: *mut ff::AVCodecContext, frame: *const ff::AVFrame) -> i32);
ffi!(avcodec_receive_packet, Codec, (avctx: *mut ff::AVCodecContext, avpkt: *mut ff::AVPacket) -> i32);
ffi!(av_packet_alloc, Codec, () -> *mut ff::AVPacket);
ffi!(av_packet_free, Codec, (pkt: *mut *mut ff::AVPacket) -> ());
ffi!(av_packet_rescale_ts, Codec, (pkt: *mut ff::AVPacket, tb_src: ff::AVRational, tb_dst: ff::AVRational) -> ());

ffi!(avformat_alloc_output_context2, Format, (ctx: *mut *mut ff::AVFormatContext, oformat: *const ff::AVOutputFormat, format_name: *const libc::c_char, filename: *const libc::c_char) -> i32);
ffi!(avformat_new_stream, Format, (s: *mut ff::AVFormatContext, c: *const ff::AVCodec) -> *mut ff::AVStream);
ffi!(avformat_write_header, Format, (s: *mut ff::AVFormatContext, options: *mut *mut ff::AVDictionary) -> i32);
ffi!(av_interleaved_write_frame, Format, (s: *mut ff::AVFormatContext, pkt: *mut ff::AVPacket) -> i32);
ffi!(av_write_trailer, Format, (s: *mut ff::AVFormatContext) -> i32);
ffi!(avformat_free_context, Format, (s: *mut ff::AVFormatContext) -> ());

ffi!(avio_alloc_context, Format, (buffer: *mut u8, buffer_size: i32, write_flag: i32, opaque: *mut c_void, read_packet: Option<unsafe extern "C" fn(*mut c_void, *mut u8, i32) -> i32>, write_packet: Option<unsafe extern "C" fn(*mut c_void, *const u8, i32) -> i32>, seek: Option<unsafe extern "C" fn(*mut c_void, i64, i32) -> i64>) -> *mut ff::AVIOContext);
ffi!(avio_context_free, Format, (s: *mut *mut ff::AVIOContext) -> ());
ffi!(avio_flush, Format, (s: *mut ff::AVIOContext) -> ());
