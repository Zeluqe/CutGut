use std::collections::HashMap;
use std::ffi::{c_void, CStr, CString};
use std::io::Write;
use std::process::ChildStdin;
use std::ptr;

use ffmpeg_sys_next as ff;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11DeviceContext, D3D11_BIND_RENDER_TARGET, D3D11_BIND_VIDEO_ENCODER,
};
use windows_core::Interface;

use super::super::engine_log;

use super::api;
use super::ffmpeg_loader::ensure_loaded;

const AVERROR_EAGAIN: i32 = -libc::EAGAIN;
const AVERROR_EOF: i32 =
    -((b'E' as i32) | ((b'O' as i32) << 8) | ((b'F' as i32) << 16) | ((b' ' as i32) << 24));
const AVIO_BUFFER_BYTES: usize = 64 * 1024;

pub fn error_string(code: i32) -> String {
    unsafe {
        let mut buffer = [0i8; 256];
        if api::av_strerror(code, buffer.as_mut_ptr(), buffer.len()) == 0 {
            CStr::from_ptr(buffer.as_ptr())
                .to_string_lossy()
                .into_owned()
        } else {
            format!("FFmpeg error {code}")
        }
    }
}

fn check(code: i32, operation: &str) -> Result<(), String> {
    if code < 0 {
        Err(format!("{operation}: {}", error_string(code)))
    } else {
        Ok(())
    }
}

pub fn qpc_rescale(delta: i64, frequency: i64, time_base: ff::AVRational) -> i64 {
    unsafe {
        api::av_rescale_q_rnd(
            delta,
            ff::AVRational {
                num: 1,
                den: frequency.clamp(1, i32::MAX as i64) as i32,
            },
            time_base,
            ff::AVRounding::AV_ROUND_NEAR_INF,
        )
    }
}

pub struct Frame {
    raw: *mut ff::AVFrame,
}

impl Frame {
    pub fn clone_ref(&self) -> Result<Self, String> {
        let raw = unsafe { api::av_frame_clone(self.raw) };
        if raw.is_null() {
            Err("av_frame_clone returned NULL".into())
        } else {
            Ok(Self { raw })
        }
    }

    pub fn texture_ptr(&self) -> *mut c_void {
        unsafe { (*self.raw).data[0].cast() }
    }

    pub fn texture_index(&self) -> isize {
        unsafe { (*self.raw).data[1] as isize }
    }

    fn set_pts(&mut self, pts: i64, fps: u32) {
        unsafe {
            (*self.raw).pts = pts;
            (*self.raw).best_effort_timestamp = pts;
            (*self.raw).color_range = ff::AVColorRange::AVCOL_RANGE_MPEG;
            (*self.raw).colorspace = ff::AVColorSpace::AVCOL_SPC_BT709;
            (*self.raw).color_primaries = ff::AVColorPrimaries::AVCOL_PRI_BT709;
            (*self.raw).color_trc = ff::AVColorTransferCharacteristic::AVCOL_TRC_BT709;
            (*self.raw).time_base = ff::AVRational {
                num: 1,
                den: fps as i32,
            };
        }
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        unsafe { api::av_frame_free(&mut self.raw) };
    }
}

pub struct EncoderSettings {
    pub codec_name: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_mbps: u32,
    pub qpc_start: i64,
    pub qpc_frequency: i64,
}

pub struct Encoder {
    device_ref: *mut ff::AVBufferRef,
    frames_ref: *mut ff::AVBufferRef,
    codec: *mut ff::AVCodecContext,
    pending: HashMap<i64, i64>,
    encoder_packets: u64,
    qpc_start: i64,
    qpc_frequency: i64,
    fps: u32,
}

impl Encoder {
    pub fn new(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        settings: EncoderSettings,
    ) -> Result<Self, String> {
        let codec_name = settings.codec_name.clone();
        if !matches!(codec_name.as_str(), "h264_nvenc" | "av1_nvenc") {
            return Err(format!("dxgi_hw does not support encoder {codec_name}"));
        }
        ensure_loaded()?;
        let mut this = Self {
            device_ref: ptr::null_mut(),
            frames_ref: ptr::null_mut(),
            codec: ptr::null_mut(),
            pending: HashMap::new(),
            encoder_packets: 0,
            qpc_start: settings.qpc_start,
            qpc_frequency: settings.qpc_frequency,
            fps: settings.fps,
        };
        unsafe {
            this.init(device, context, settings, &codec_name)?;
        }
        Ok(this)
    }

    unsafe fn init(
        &mut self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        settings: EncoderSettings,
        codec_name: &str,
    ) -> Result<(), String> {
        let EncoderSettings {
            width,
            height,
            fps,
            bitrate_mbps,
            ..
        } = settings;
        let ffmpeg_name =
            CString::new(codec_name).map_err(|_| "FFmpeg codec contains NUL".to_string())?;
        let encoder = unsafe { api::avcodec_find_encoder_by_name(ffmpeg_name.as_ptr()) };
        if encoder.is_null() {
            return Err(format!("encoder {codec_name} is unavailable"));
        }
        let d3d11_format = unsafe { api::av_get_pix_fmt(c"d3d11".as_ptr()) };
        if d3d11_format != ff::AVPixelFormat::AV_PIX_FMT_D3D11 {
            return Err(format!(
                "AV_PIX_FMT_D3D11 lookup mismatch: {d3d11_format:?}"
            ));
        }
        self.device_ref =
            unsafe { api::av_hwdevice_ctx_alloc(ff::AVHWDeviceType::AV_HWDEVICE_TYPE_D3D11VA) };
        if self.device_ref.is_null() {
            return Err("av_hwdevice_ctx_alloc(D3D11VA) returned NULL".into());
        }
        let hw_device = unsafe { (*(*self.device_ref).data.cast::<ff::AVHWDeviceContext>()).hwctx };
        if hw_device.is_null() {
            return Err("AVHWDeviceContext.hwctx is NULL".into());
        }
        let d3d11 = hw_device.cast::<ff::AVD3D11VADeviceContext>();
        unsafe {
            (*d3d11).device = device.clone().into_raw().cast();
            (*d3d11).device_context = context.clone().into_raw().cast();
            check(
                api::av_hwdevice_ctx_init(self.device_ref),
                "av_hwdevice_ctx_init(existing ID3D11Device)",
            )?;
        }

        self.frames_ref = unsafe { api::av_hwframe_ctx_alloc(self.device_ref) };
        if self.frames_ref.is_null() {
            return Err("av_hwframe_ctx_alloc returned NULL".into());
        }
        let frames = unsafe { (*self.frames_ref).data.cast::<ff::AVHWFramesContext>() };
        unsafe {
            (*frames).format = ff::AVPixelFormat::AV_PIX_FMT_D3D11;
            (*frames).sw_format = ff::AVPixelFormat::AV_PIX_FMT_NV12;
            (*frames).width = width as i32;
            (*frames).height = height as i32;
            // Non-array textures are required by D3D11 Video Processor output,
            // whose output view has no ArraySlice field.
            (*frames).initial_pool_size = 0;
            let d3d11_frames = (*frames).hwctx.cast::<ff::AVD3D11VAFramesContext>();
            (*d3d11_frames).BindFlags =
                D3D11_BIND_RENDER_TARGET.0 as u32 | D3D11_BIND_VIDEO_ENCODER.0 as u32;
            (*d3d11_frames).MiscFlags = 0;
            check(
                api::av_hwframe_ctx_init(self.frames_ref),
                "av_hwframe_ctx_init(NV12 pool)",
            )?;
        }

        self.codec = unsafe { api::avcodec_alloc_context3(encoder) };
        if self.codec.is_null() {
            return Err("avcodec_alloc_context3 returned NULL".into());
        }
        let bitrate = u64::from(bitrate_mbps.max(1)) * 1_000_000;
        unsafe {
            (*self.codec).width = width as i32;
            (*self.codec).height = height as i32;
            (*self.codec).coded_width = width as i32;
            (*self.codec).coded_height = height as i32;
            (*self.codec).time_base = ff::AVRational {
                num: 1,
                den: fps as i32,
            };
            (*self.codec).framerate = ff::AVRational {
                num: fps as i32,
                den: 1,
            };
            (*self.codec).sample_aspect_ratio = ff::AVRational { num: 1, den: 1 };
            (*self.codec).pix_fmt = ff::AVPixelFormat::AV_PIX_FMT_D3D11;
            (*self.codec).color_range = ff::AVColorRange::AVCOL_RANGE_MPEG;
            (*self.codec).colorspace = ff::AVColorSpace::AVCOL_SPC_BT709;
            (*self.codec).color_primaries = ff::AVColorPrimaries::AVCOL_PRI_BT709;
            (*self.codec).color_trc = ff::AVColorTransferCharacteristic::AVCOL_TRC_BT709;
            (*self.codec).max_b_frames = 0;
            (*self.codec).gop_size = fps as i32;
            (*self.codec).bit_rate = bitrate as i64;
            (*self.codec).rc_max_rate = bitrate as i64;
            (*self.codec).rc_min_rate = 0;
            (*self.codec).rc_buffer_size = (bitrate / 2).min(i32::MAX as u64) as i32;
            (*self.codec).hw_frames_ctx = api::av_buffer_ref(self.frames_ref);
            if (*self.codec).hw_frames_ctx.is_null() {
                return Err("av_buffer_ref(hw_frames_ctx) returned NULL".into());
            }
            check(
                api::av_opt_set(
                    self.codec.cast(),
                    c"preset".as_ptr(),
                    c"p3".as_ptr(),
                    ff::AV_OPT_SEARCH_CHILDREN,
                ),
                "NVENC preset=p3",
            )?;
            check(
                api::av_opt_set(
                    self.codec.cast(),
                    c"tune".as_ptr(),
                    c"ull".as_ptr(),
                    ff::AV_OPT_SEARCH_CHILDREN,
                ),
                "NVENC tune=ull",
            )?;
            check(
                api::av_opt_set(
                    self.codec.cast(),
                    c"rc".as_ptr(),
                    c"vbr".as_ptr(),
                    ff::AV_OPT_SEARCH_CHILDREN,
                ),
                "NVENC rc=vbr",
            )?;
            check(
                api::av_opt_set_int(
                    self.codec.cast(),
                    c"bf".as_ptr(),
                    0,
                    ff::AV_OPT_SEARCH_CHILDREN,
                ),
                "NVENC bf=0",
            )?;
            check(
                api::av_opt_set_int(
                    self.codec.cast(),
                    c"surfaces".as_ptr(),
                    8,
                    ff::AV_OPT_SEARCH_CHILDREN,
                ),
                "NVENC surfaces=8",
            )?;
            check(
                api::avcodec_open2(self.codec, encoder, ptr::null_mut()),
                &format!("avcodec_open2({codec_name},D3D11)"),
            )?;
        }
        engine_log(&format!("DXGI_HW: encoder codec={codec_name}"));
        engine_log("DXGI_HW: NV12 color_range=AVCOL_RANGE_MPEG, colorspace/primaries/trc=BT709");
        Ok(())
    }

    pub fn frame(&self) -> Result<Frame, String> {
        let raw = unsafe { api::av_frame_alloc() };
        if raw.is_null() {
            return Err("av_frame_alloc returned NULL".into());
        }
        let result = unsafe { api::av_hwframe_get_buffer(self.frames_ref, raw, 0) };
        if result < 0 {
            let mut raw = raw;
            unsafe { api::av_frame_free(&mut raw) };
            return Err(format!("av_hwframe_get_buffer: {}", error_string(result)));
        }
        Ok(Frame { raw })
    }

    pub fn codec_time_base(&self) -> ff::AVRational {
        unsafe { (*self.codec).time_base }
    }

    pub fn codec_ptr(&self) -> *const ff::AVCodecContext {
        self.codec
    }

    fn pts_from_qpc(&self, qpc: i64) -> i64 {
        let delta =
            (qpc as i128 - self.qpc_start as i128).clamp(i64::MIN as i128, i64::MAX as i128) as i64;
        qpc_rescale(
            delta,
            self.qpc_frequency,
            ff::AVRational {
                num: 1,
                den: self.fps as i32,
            },
        )
    }

    pub fn encode(&mut self, muxer: &mut Muxer, mut frame: Frame, qpc: i64) -> Result<(), String> {
        let pts = self.pts_from_qpc(qpc);
        frame.set_pts(pts, self.fps);
        for attempt in 0..2 {
            let result = unsafe { api::avcodec_send_frame(self.codec, frame.raw) };
            if result == AVERROR_EAGAIN && attempt == 0 {
                self.drain(muxer)?;
                continue;
            }
            check(result, "avcodec_send_frame(D3D11)")?;
            self.pending.insert(pts, qpc);
            break;
        }
        self.drain(muxer)
    }

    pub fn encoder_packet_count(&self) -> u64 {
        self.encoder_packets
    }

    fn drain(&mut self, muxer: &mut Muxer) -> Result<(), String> {
        let packet = unsafe { api::av_packet_alloc() };
        if packet.is_null() {
            return Err("av_packet_alloc returned NULL".into());
        }
        let result: Result<(), String> = (|| loop {
            let receive = unsafe { api::avcodec_receive_packet(self.codec, packet) };
            if receive == AVERROR_EAGAIN || receive == AVERROR_EOF {
                return Ok(());
            }
            check(receive, "avcodec_receive_packet")?;
            self.encoder_packets += 1;
            let codec_pts = unsafe { (*packet).pts };
            let qpc = self.pending.remove(&codec_pts).unwrap_or_else(|| {
                self.qpc_start + codec_pts * self.qpc_frequency / self.fps as i64
            });
            muxer.write_packet(packet, self.codec_time_base(), qpc)?;
        })();
        let mut packet = packet;
        unsafe { api::av_packet_free(&mut packet) };
        result
    }

    pub fn finish(&mut self, muxer: &mut Muxer) -> Result<(), String> {
        check(
            unsafe { api::avcodec_send_frame(self.codec, ptr::null()) },
            "avcodec_send_frame(flush)",
        )?;
        self.drain(muxer)?;
        if !self.pending.is_empty() {
            return Err(format!(
                "{} packets lack QPC timestamps",
                self.pending.len()
            ));
        }
        muxer.finish()
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe {
            if !self.codec.is_null() {
                api::avcodec_free_context(&mut self.codec);
            }
            if !self.frames_ref.is_null() {
                api::av_buffer_unref(&mut self.frames_ref);
            }
            if !self.device_ref.is_null() {
                api::av_buffer_unref(&mut self.device_ref);
            }
        }
    }
}

pub struct Muxer {
    format: *mut ff::AVFormatContext,
    stream: *mut ff::AVStream,
    time_base: ff::AVRational,
    writer: Option<Box<ChildStdin>>,
    last_pts: Option<i64>,
    last_dts: Option<i64>,
    packets: u64,
    finished: bool,
}

impl Muxer {
    pub fn new(
        encoder: &Encoder,
        writer: Box<ChildStdin>,
        qpc_start: i64,
        qpc_frequency: i64,
    ) -> Result<Self, String> {
        let this = Self {
            format: ptr::null_mut(),
            stream: ptr::null_mut(),
            time_base: encoder.codec_time_base(),
            writer: Some(writer),
            last_pts: None,
            last_dts: None,
            packets: 0,
            finished: false,
        };
        // delegate to a helper so all early errors leave one Drop path
        let mut this = this;
        unsafe { this.init(encoder, qpc_start, qpc_frequency)? };
        Ok(this)
    }

    unsafe fn init(
        &mut self,
        encoder: &Encoder,
        qpc_start: i64,
        qpc_frequency: i64,
    ) -> Result<(), String> {
        unsafe {
            check(
                api::avformat_alloc_output_context2(
                    &mut self.format,
                    ptr::null(),
                    c"nut".as_ptr(),
                    c"pipe:0".as_ptr(),
                ),
                "avformat_alloc_output_context2(nut)",
            )?;
            self.stream = api::avformat_new_stream(self.format, ptr::null());
            if self.stream.is_null() {
                return Err("avformat_new_stream returned NULL".into());
            }
            (*self.stream).time_base = encoder.codec_time_base();
            check(
                api::avcodec_parameters_from_context((*self.stream).codecpar, encoder.codec_ptr()),
                "avcodec_parameters_from_context",
            )?;
            for (key, value) in [
                (c"cutgut_dxgi_hw_qpc_start", qpc_start.to_string()),
                (c"cutgut_dxgi_hw_qpc_frequency", qpc_frequency.to_string()),
            ] {
                let value = CString::new(value).map_err(|_| "metadata NUL".to_string())?;
                check(
                    api::av_dict_set(
                        &mut (*self.format).metadata,
                        key.as_ptr(),
                        value.as_ptr(),
                        0,
                    ),
                    "av_dict_set",
                )?;
            }
            let opaque = self.writer.as_mut().unwrap().as_mut() as *mut ChildStdin;
            let buffer = api::av_malloc(AVIO_BUFFER_BYTES).cast::<u8>();
            if buffer.is_null() {
                return Err("av_malloc(AVIO buffer) returned NULL".into());
            }
            (*self.format).pb = api::avio_alloc_context(
                buffer,
                AVIO_BUFFER_BYTES as i32,
                1,
                opaque.cast(),
                None,
                Some(write_stdin),
                None,
            );
            if (*self.format).pb.is_null() {
                api::av_free(buffer.cast());
                return Err("avio_alloc_context returned NULL".into());
            }
            (*self.format).flags |= ff::AVFMT_FLAG_CUSTOM_IO;
            check(
                api::avformat_write_header(self.format, ptr::null_mut()),
                "avformat_write_header(custom NUT AVIO)",
            )?;
            self.time_base = (*self.stream).time_base;
            if self.time_base.num <= 0 || self.time_base.den <= 0 {
                return Err(format!(
                    "invalid NUT AVStream.time_base {}/{}",
                    self.time_base.num, self.time_base.den
                ));
            }
            engine_log(&format!(
                "DXGI_HW: NUT AVStream.time_base={}/{} after avformat_write_header",
                self.time_base.num, self.time_base.den
            ));
        }
        Ok(())
    }

    fn write_packet(
        &mut self,
        packet: *mut ff::AVPacket,
        source: ff::AVRational,
        _qpc: i64,
    ) -> Result<(), String> {
        unsafe {
            (*packet).stream_index = (*self.stream).index;
            api::av_packet_rescale_ts(packet, source, self.time_base);
            let pts = (*packet).pts;
            let dts = (*packet).dts;
            if self.last_pts.is_some_and(|previous| pts <= previous) {
                return Err(format!(
                    "dxgi_hw: non-monotonic PTS {pts} after {:?}",
                    self.last_pts
                ));
            }
            if self.last_dts.is_some_and(|previous| dts < previous) {
                return Err(format!(
                    "dxgi_hw: non-monotonic DTS {dts} after {:?}",
                    self.last_dts
                ));
            }
            if pts < dts {
                return Err(format!("dxgi_hw: PTS {pts} precedes DTS {dts}"));
            }
            check(
                api::av_interleaved_write_frame(self.format, packet),
                "av_interleaved_write_frame(NUT)",
            )?;
            self.last_pts = Some(pts);
            self.last_dts = Some(dts);
            self.packets += 1;
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<(), String> {
        if !self.finished {
            unsafe {
                check(api::av_write_trailer(self.format), "av_write_trailer(NUT)")?;
                if !(*self.format).pb.is_null() {
                    api::avio_flush((*self.format).pb);
                }
            }
            self.finished = true;
        }
        Ok(())
    }

    pub fn packet_count(&self) -> u64 {
        self.packets
    }

    pub fn time_base(&self) -> ff::AVRational {
        self.time_base
    }

    pub fn last_timestamps(&self) -> (Option<i64>, Option<i64>) {
        (self.last_pts, self.last_dts)
    }
}

impl Drop for Muxer {
    fn drop(&mut self) {
        unsafe {
            if !self.format.is_null() {
                if !(*self.format).pb.is_null() {
                    api::av_free((*(*self.format).pb).buffer.cast());
                    api::avio_context_free(&mut (*self.format).pb);
                }
                api::avformat_free_context(self.format);
            }
        }
        // Close FFmpeg's stdin last; its NUT demuxer can then see EOF after
        // all queued encoded packets and close the MPEG-TS muxer normally.
        drop(self.writer.take());
    }
}

unsafe extern "C" fn write_stdin(opaque: *mut c_void, data: *const u8, size: i32) -> i32 {
    if opaque.is_null() || data.is_null() || size < 0 {
        return -libc::EINVAL;
    }
    let writer = unsafe { &mut *opaque.cast::<ChildStdin>() };
    let bytes = unsafe { std::slice::from_raw_parts(data, size as usize) };
    match writer.write_all(bytes) {
        Ok(()) => size,
        Err(_) => -libc::EPIPE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qpc_rounding_preserves_a_constant_nut_grid() {
        let fps = ff::AVRational { num: 1, den: 60 };
        let nut = ff::AVRational {
            num: 1,
            den: 61_440,
        };
        for index in 1i64..=5 {
            let qpc = index * 10_000_000 / 60;
            assert_eq!(qpc_rescale(qpc, 10_000_000, fps), index);
            assert_eq!(qpc_rescale(qpc, 10_000_000, nut), index * 1024);
        }
    }

    #[test]
    fn eof_uses_the_real_fferrtag_space_constant() {
        assert_eq!(AVERROR_EOF, -541478725);
    }
}
