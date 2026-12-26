use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::path::Path;
use std::ptr;

use ffmpeg_sys_next as ff;
use serde::Serialize;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_VIDEO_ENCODER, ID3D11Device, ID3D11DeviceContext,
};
use windows_core::Interface;

pub const AVERROR_EAGAIN: i32 = -libc::EAGAIN;
pub const AVERROR_EOF: i32 =
    -((b'E' as i32) | ((b'O' as i32) << 8) | ((b'F' as i32) << 16) | ((b' ' as i32) << 24));

pub fn qpc_rescale(delta: i64, frequency: i64, time_base: ff::AVRational) -> i64 {
    unsafe {
        ff::av_rescale_q_rnd(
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

pub fn ff_error(code: i32) -> String {
    unsafe {
        let mut buffer = [0i8; 256];
        if ff::av_strerror(code, buffer.as_mut_ptr(), buffer.len()) == 0 {
            CStr::from_ptr(buffer.as_ptr())
                .to_string_lossy()
                .into_owned()
        } else {
            format!("FFmpeg error {code}")
        }
    }
}

pub fn check(code: i32, operation: &str) -> Result<(), String> {
    if code < 0 {
        Err(format!("{operation}: {}", ff_error(code)))
    } else {
        Ok(())
    }
}

pub struct Frame {
    raw: *mut ff::AVFrame,
}

impl Frame {
    pub fn clone_ref(&self) -> Result<Self, String> {
        let raw = unsafe { ff::av_frame_clone(self.raw) };
        if raw.is_null() {
            Err("av_frame_clone returned NULL".into())
        } else {
            Ok(Self { raw })
        }
    }

    pub fn texture_ptr(&self) -> *mut std::ffi::c_void {
        unsafe { (*self.raw).data[0].cast() }
    }

    pub fn texture_index(&self) -> isize {
        unsafe { (*self.raw).data[1] as isize }
    }

    fn set_pts(&mut self, pts: i64, fps: u32) {
        unsafe {
            (*self.raw).pts = pts;
            (*self.raw).best_effort_timestamp = pts;
            (*self.raw).time_base = ff::AVRational {
                num: 1,
                den: fps as i32,
            };
        }
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        unsafe { ff::av_frame_free(&mut self.raw) };
    }
}

pub struct FFmpeg {
    device_ref: *mut ff::AVBufferRef,
    frames_ref: *mut ff::AVBufferRef,
    codec: *mut ff::AVCodecContext,
    pending_qpc: HashMap<i64, i64>,
    qpc_start: i64,
    qpc_frequency: i64,
    fps: u32,
}

impl FFmpeg {
    pub fn new(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        width: u32,
        height: u32,
        fps: u32,
        qpc_start: i64,
        qpc_frequency: i64,
    ) -> Result<Self, String> {
        let mut this = Self {
            device_ref: ptr::null_mut(),
            frames_ref: ptr::null_mut(),
            codec: ptr::null_mut(),
            pending_qpc: HashMap::new(),
            qpc_start,
            qpc_frequency,
            fps,
        };
        unsafe {
            this.init(device, context, width, height, fps)?;
        }
        Ok(this)
    }

    unsafe fn init(
        &mut self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        width: u32,
        height: u32,
        fps: u32,
    ) -> Result<(), String> {
        unsafe { ff::av_log_set_level(24) };
        println!(
            "PREFLIGHT avutil=0x{:x} avcodec=0x{:x} avformat=0x{:x}",
            unsafe { ff::avutil_version() },
            unsafe { ff::avcodec_version() },
            unsafe { ff::avformat_version() }
        );
        let encoder = unsafe { ff::avcodec_find_encoder_by_name(c"h264_nvenc".as_ptr()) };
        if encoder.is_null() {
            return Err("avcodec_find_encoder_by_name(h264_nvenc) returned NULL".into());
        }
        println!("PREFLIGHT h264_nvenc=FOUND");
        let d3d11_format = unsafe { ff::av_get_pix_fmt(c"d3d11".as_ptr()) };
        if d3d11_format != ff::AVPixelFormat::AV_PIX_FMT_D3D11 {
            return Err(format!(
                "AV_PIX_FMT_D3D11 lookup mismatch: {d3d11_format:?}"
            ));
        }
        println!("PREFLIGHT AV_PIX_FMT_D3D11={}", d3d11_format as i32);

        self.device_ref =
            unsafe { ff::av_hwdevice_ctx_alloc(ff::AVHWDeviceType::AV_HWDEVICE_TYPE_D3D11VA) };
        if self.device_ref.is_null() {
            return Err("av_hwdevice_ctx_alloc(D3D11VA) returned NULL".into());
        }
        let hw_device = unsafe { (*(*self.device_ref).data.cast::<ff::AVHWDeviceContext>()).hwctx };
        if hw_device.is_null() {
            return Err("AVHWDeviceContext.hwctx is NULL".into());
        }
        let d3d11 = hw_device.cast::<ff::AVD3D11VADeviceContext>();
        unsafe {
            // AVHWDeviceContext releases its interfaces. Supply independent
            // owned COM references to the SAME D3D11 device/context.
            (*d3d11).device = device.clone().into_raw().cast();
            (*d3d11).device_context = context.clone().into_raw().cast();
            check(
                ff::av_hwdevice_ctx_init(self.device_ref),
                "av_hwdevice_ctx_init(existing ID3D11Device)",
            )?;
        }
        println!("PREFLIGHT AVHWDeviceContext(existing_ID3D11Device)=OK");

        self.frames_ref = unsafe { ff::av_hwframe_ctx_alloc(self.device_ref) };
        if self.frames_ref.is_null() {
            return Err("av_hwframe_ctx_alloc returned NULL".into());
        }
        let frames = unsafe { (*self.frames_ref).data.cast::<ff::AVHWFramesContext>() };
        unsafe {
            (*frames).format = ff::AVPixelFormat::AV_PIX_FMT_D3D11;
            (*frames).sw_format = ff::AVPixelFormat::AV_PIX_FMT_NV12;
            (*frames).width = width as i32;
            (*frames).height = height as i32;
            (*frames).initial_pool_size = 0;
            let d3d11_frames = (*frames).hwctx.cast::<ff::AVD3D11VAFramesContext>();
            (*d3d11_frames).BindFlags =
                D3D11_BIND_RENDER_TARGET.0 as u32 | D3D11_BIND_VIDEO_ENCODER.0 as u32;
            (*d3d11_frames).MiscFlags = 0;
            check(
                ff::av_hwframe_ctx_init(self.frames_ref),
                "av_hwframe_ctx_init(NV12 pool)",
            )?;
        }
        println!(
            "HARDWARE_FRAME_POOL mode=dynamic_non_array format=NV12 size={width}x{height} surfaces_limit=8"
        );

        self.codec = unsafe { ff::avcodec_alloc_context3(encoder) };
        if self.codec.is_null() {
            return Err("avcodec_alloc_context3 returned NULL".into());
        }
        let tb = ff::AVRational {
            num: 1,
            den: fps as i32,
        };
        let bitrate = 8_000_000i64;
        unsafe {
            (*self.codec).width = width as i32;
            (*self.codec).height = height as i32;
            (*self.codec).coded_width = width as i32;
            (*self.codec).coded_height = height as i32;
            (*self.codec).time_base = tb;
            (*self.codec).framerate = ff::AVRational {
                num: fps as i32,
                den: 1,
            };
            (*self.codec).sample_aspect_ratio = ff::AVRational { num: 1, den: 1 };
            (*self.codec).pix_fmt = ff::AVPixelFormat::AV_PIX_FMT_D3D11;
            (*self.codec).max_b_frames = 0;
            (*self.codec).gop_size = fps as i32;
            (*self.codec).bit_rate = bitrate;
            (*self.codec).rc_max_rate = bitrate;
            (*self.codec).rc_min_rate = 0;
            (*self.codec).rc_buffer_size = (bitrate / 2) as i32;
            (*self.codec).hw_frames_ctx = ff::av_buffer_ref(self.frames_ref);
            if (*self.codec).hw_frames_ctx.is_null() {
                return Err("av_buffer_ref(hw_frames_ctx) returned NULL".into());
            }
            check(
                ff::av_opt_set(
                    self.codec.cast(),
                    c"preset".as_ptr(),
                    c"p3".as_ptr(),
                    ff::AV_OPT_SEARCH_CHILDREN,
                ),
                "NVENC preset=p3",
            )?;
            check(
                ff::av_opt_set(
                    self.codec.cast(),
                    c"tune".as_ptr(),
                    c"ull".as_ptr(),
                    ff::AV_OPT_SEARCH_CHILDREN,
                ),
                "NVENC tune=ull",
            )?;
            check(
                ff::av_opt_set(
                    self.codec.cast(),
                    c"rc".as_ptr(),
                    c"vbr".as_ptr(),
                    ff::AV_OPT_SEARCH_CHILDREN,
                ),
                "NVENC rc=vbr",
            )?;
            check(
                ff::av_opt_set_int(
                    self.codec.cast(),
                    c"bf".as_ptr(),
                    0,
                    ff::AV_OPT_SEARCH_CHILDREN,
                ),
                "NVENC bf=0",
            )?;
            check(
                ff::av_opt_set_int(
                    self.codec.cast(),
                    c"surfaces".as_ptr(),
                    8,
                    ff::AV_OPT_SEARCH_CHILDREN,
                ),
                "NVENC surfaces=8",
            )?;
            check(
                ff::avcodec_open2(self.codec, encoder, ptr::null_mut()),
                "avcodec_open2(h264_nvenc,D3D11)",
            )?;
        }
        println!("ENCODER h264_nvenc=OPEN bf=0 gop={fps} time_base=1/{fps}");
        Ok(())
    }

    pub fn frame(&self) -> Result<Frame, String> {
        let raw = unsafe { ff::av_frame_alloc() };
        if raw.is_null() {
            return Err("av_frame_alloc returned NULL".into());
        }
        let result = unsafe { ff::av_hwframe_get_buffer(self.frames_ref, raw, 0) };
        if result < 0 {
            let mut raw = raw;
            unsafe { ff::av_frame_free(&mut raw) };
            return Err(format!("av_hwframe_get_buffer: {}", ff_error(result)));
        }
        Ok(Frame { raw })
    }

    pub fn pts_from_qpc(&self, qpc: i64) -> i64 {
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

    pub fn codec_time_base(&self) -> ff::AVRational {
        unsafe { (*self.codec).time_base }
    }

    pub fn codec_ptr(&self) -> *const ff::AVCodecContext {
        self.codec
    }

    pub fn encode(&mut self, muxer: &mut Muxer, mut frame: Frame, qpc: i64) -> Result<(), String> {
        let pts = self.pts_from_qpc(qpc);
        frame.set_pts(pts, self.fps);
        let mut attempts = 0;
        loop {
            attempts += 1;
            let result = unsafe { ff::avcodec_send_frame(self.codec, frame.raw) };
            if result == AVERROR_EAGAIN && attempts <= 2 {
                self.drain(muxer)?;
                continue;
            }
            check(result, "avcodec_send_frame(D3D11)")?;
            self.pending_qpc.insert(pts, qpc);
            break;
        }
        self.drain(muxer)
    }

    fn drain(&mut self, muxer: &mut Muxer) -> Result<(), String> {
        let packet = unsafe { ff::av_packet_alloc() };
        if packet.is_null() {
            return Err("av_packet_alloc returned NULL".into());
        }
        let result: Result<(), String> = (|| {
            loop {
                let receive = unsafe { ff::avcodec_receive_packet(self.codec, packet) };
                if receive == AVERROR_EAGAIN || receive == AVERROR_EOF {
                    return Ok(());
                }
                check(receive, "avcodec_receive_packet")?;
                let codec_pts = unsafe { (*packet).pts };
                let qpc = self.pending_qpc.remove(&codec_pts).unwrap_or_else(|| {
                    // bf=0 and a fixed QPC-derived frame grid make this a
                    // diagnostic fallback, not an excuse for unknown PTS.
                    self.qpc_start + codec_pts * self.qpc_frequency / self.fps as i64
                });
                muxer.write_packet(packet, self.codec_time_base(), qpc)?;
            }
        })();
        let mut packet = packet;
        unsafe { ff::av_packet_free(&mut packet) };
        result
    }

    pub fn finish(&mut self, muxer: &mut Muxer) -> Result<(), String> {
        check(
            unsafe { ff::avcodec_send_frame(self.codec, ptr::null()) },
            "avcodec_send_frame(flush)",
        )?;
        self.drain(muxer)?;
        if !self.pending_qpc.is_empty() {
            return Err(format!(
                "{} QPC timestamp(s) missing encoded packets",
                self.pending_qpc.len()
            ));
        }
        muxer.finish()
    }
}

impl Drop for FFmpeg {
    fn drop(&mut self) {
        unsafe {
            if !self.codec.is_null() {
                ff::avcodec_free_context(&mut self.codec);
            }
            if !self.frames_ref.is_null() {
                ff::av_buffer_unref(&mut self.frames_ref);
            }
            if !self.device_ref.is_null() {
                ff::av_buffer_unref(&mut self.device_ref);
            }
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct PacketLog {
    pub sequence: u64,
    pub qpc_tick: i64,
    pub pts: i64,
    pub dts: i64,
}

pub struct Muxer {
    format: *mut ff::AVFormatContext,
    stream: *mut ff::AVStream,
    time_base: ff::AVRational,
    finished: bool,
    packets: Vec<PacketLog>,
}

impl Muxer {
    pub fn new(
        codec: &FFmpeg,
        output: &Path,
        qpc_start: i64,
        qpc_frequency: i64,
    ) -> Result<Self, String> {
        let path = CString::new(output.to_string_lossy().as_bytes())
            .map_err(|_| "output path contains NUL".to_string())?;
        let mut format = ptr::null_mut();
        let result: Result<_, String> = (|| unsafe {
            check(
                ff::avformat_alloc_output_context2(
                    &mut format,
                    ptr::null(),
                    c"nut".as_ptr(),
                    path.as_ptr(),
                ),
                "avformat_alloc_output_context2(nut)",
            )?;
            let stream = ff::avformat_new_stream(format, ptr::null());
            if stream.is_null() {
                return Err("avformat_new_stream returned NULL".into());
            }
            (*stream).id = 0;
            (*stream).time_base = codec.codec_time_base();
            check(
                ff::avcodec_parameters_from_context((*stream).codecpar, codec.codec_ptr()),
                "avcodec_parameters_from_context",
            )?;
            let metadata = [
                (c"cutgut_poc_qpc_start", qpc_start.to_string()),
                (c"cutgut_poc_qpc_frequency", qpc_frequency.to_string()),
                (
                    c"cutgut_poc_pts_origin",
                    "first_QPC_frame_deadline".to_string(),
                ),
                (
                    c"cutgut_poc_backend",
                    "D3D11_NV12_AV_PIX_FMT_D3D11_NVENC".to_string(),
                ),
            ];
            for (key, value) in metadata {
                let value = CString::new(value).map_err(|_| "metadata contains NUL".to_string())?;
                check(
                    ff::av_dict_set(&mut (*format).metadata, key.as_ptr(), value.as_ptr(), 0),
                    "av_dict_set",
                )?;
            }
            if (*(*format).oformat).flags & ff::AVFMT_GLOBALHEADER != 0 {
                (*(codec.codec_ptr() as *mut ff::AVCodecContext)).flags |=
                    ff::AV_CODEC_FLAG_GLOBAL_HEADER as i32;
            }
            check(
                ff::avio_open(&mut (*format).pb, path.as_ptr(), ff::AVIO_FLAG_WRITE),
                "avio_open(nut)",
            )?;
            check(
                ff::avformat_write_header(format, ptr::null_mut()),
                "avformat_write_header(nut)",
            )?;
            Ok(Self {
                format,
                stream,
                time_base: (*stream).time_base,
                finished: false,
                packets: Vec::new(),
            })
        })();
        if result.is_err() && !format.is_null() {
            unsafe {
                if !(*format).pb.is_null() {
                    ff::avio_closep(&mut (*format).pb);
                }
                ff::avformat_free_context(format);
            }
        }
        result
    }

    fn write_packet(
        &mut self,
        packet: *mut ff::AVPacket,
        source_tb: ff::AVRational,
        qpc: i64,
    ) -> Result<(), String> {
        unsafe {
            (*packet).stream_index = (*self.stream).index;
            ff::av_packet_rescale_ts(packet, source_tb, self.time_base);
            let pts = (*packet).pts;
            let dts = (*packet).dts;
            if let Some(previous) = self.packets.last() {
                if pts <= previous.pts {
                    return Err(format!(
                        "non-monotonic PTS: previous={} current={pts}",
                        previous.pts
                    ));
                }
                if dts < previous.dts {
                    return Err(format!(
                        "non-monotonic DTS: previous={} current={dts}",
                        previous.dts
                    ));
                }
            }
            if pts < dts {
                return Err(format!("PTS {pts} precedes DTS {dts}"));
            }
            let sequence = self.packets.len() as u64;
            check(
                ff::av_interleaved_write_frame(self.format, packet),
                "av_interleaved_write_frame",
            )?;
            self.packets.push(PacketLog {
                sequence,
                qpc_tick: qpc,
                pts,
                dts,
            });
            println!("PACKET sequence={sequence} qpc_tick={qpc} pts={pts} dts={dts}");
            Ok(())
        }
    }

    fn finish(&mut self) -> Result<(), String> {
        if !self.finished {
            check(
                unsafe { ff::av_write_trailer(self.format) },
                "av_write_trailer(nut)",
            )?;
            self.finished = true;
        }
        Ok(())
    }

    pub fn time_base(&self) -> ff::AVRational {
        self.time_base
    }

    pub fn packets(&self) -> &[PacketLog] {
        &self.packets
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qpc_rescaling_rounds_to_nearest_and_preserves_stream_grid() {
        let codec_time_base = ff::AVRational { num: 1, den: 30 };
        let nut_time_base = ff::AVRational {
            num: 1,
            den: 61_440,
        };
        for index in 1i64..=5 {
            let qpc_delta = index * 10_000_000 / 30;
            assert_eq!(qpc_rescale(qpc_delta, 10_000_000, codec_time_base), index);
            assert_eq!(
                qpc_rescale(qpc_delta, 10_000_000, nut_time_base),
                index * 2048
            );
        }
    }
}

impl Drop for Muxer {
    fn drop(&mut self) {
        unsafe {
            if self.format.is_null() {
                return;
            }
            if !(*self.format).pb.is_null() {
                ff::avio_closep(&mut (*self.format).pb);
            }
            ff::avformat_free_context(self.format);
            self.format = ptr::null_mut();
        }
    }
}
