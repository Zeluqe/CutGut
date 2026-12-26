use std::mem;
use std::ptr;

use super::super::dxgi_capture::{qpc_frequency, qpc_now};
use super::ffmpeg::{Encoder, EncoderSettings, Frame};
use windows::Win32::Foundation::{HMODULE, RECT};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, D3D11_VIDEO_COLOR_YCbCrA, ID3D11Device, ID3D11DeviceContext,
    ID3D11Texture2D, ID3D11VideoContext, ID3D11VideoContext1, ID3D11VideoDevice,
    ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator, ID3D11VideoProcessorInputView,
    D3D11_BIND_RENDER_TARGET, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
    D3D11_SDK_VERSION, D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11_VIDEO_COLOR, D3D11_VIDEO_COLOR_0,
    D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
    D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT, D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VIDEO_USAGE_OPTIMAL_SPEED, D3D11_VPIV_DIMENSION_TEXTURE2D,
    D3D11_VPOV_DIMENSION_TEXTURE2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGIAdapter, IDXGIDevice, IDXGIOutput, IDXGIOutput1, IDXGIOutputDuplication, IDXGIResource,
    DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
};
use windows_core::{Interface, BOOL};

use super::super::engine_log;

pub const MAP_READ_CALLS: u32 = 0;
const NVIDIA_VENDOR_ID: u32 = 0x10de;

fn create_texture(
    device: &ID3D11Device,
    desc: &D3D11_TEXTURE2D_DESC,
) -> Result<ID3D11Texture2D, String> {
    let mut texture = None;
    unsafe { device.CreateTexture2D(desc, None, Some(&mut texture)) }
        .map_err(|error| format!("CreateTexture2D {}x{}: {error}", desc.Width, desc.Height))?;
    texture.ok_or_else(|| "CreateTexture2D returned NULL".to_string())
}

fn create_device() -> Result<(ID3D11Device, ID3D11DeviceContext), String> {
    let mut device = None;
    let mut context = None;
    unsafe {
        D3D11CreateDevice(
            None::<&IDXGIAdapter>,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE(ptr::null_mut()),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            Some(&[D3D_FEATURE_LEVEL_11_0]),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )
    }
    .map_err(|error| format!("D3D11CreateDevice: {error}"))?;
    Ok((
        device.ok_or_else(|| "D3D11CreateDevice returned no device".to_string())?,
        context.ok_or_else(|| "D3D11CreateDevice returned no context".to_string())?,
    ))
}

fn device_output(device: &ID3D11Device, output_idx: u32) -> Result<IDXGIOutput, String> {
    let dxgi_device: IDXGIDevice = device
        .cast()
        .map_err(|error| format!("IDXGIDevice cast: {error}"))?;
    let adapter =
        unsafe { dxgi_device.GetAdapter() }.map_err(|error| format!("GetAdapter: {error}"))?;
    unsafe { adapter.EnumOutputs(output_idx) }
        .map_err(|error| format!("EnumOutputs({output_idx}): {error}"))
}

fn output_dimensions(device: &ID3D11Device, output_idx: u32) -> Result<(u32, u32), String> {
    let desc = unsafe { device_output(device, output_idx)?.GetDesc() }
        .map_err(|error| format!("output GetDesc: {error}"))?;
    let width = desc.DesktopCoordinates.right - desc.DesktopCoordinates.left;
    let height = desc.DesktopCoordinates.bottom - desc.DesktopCoordinates.top;
    if width <= 0 || height <= 0 {
        return Err(format!("invalid output dimensions {width}x{height}"));
    }
    Ok((width as u32, height as u32))
}

fn create_duplication(
    device: &ID3D11Device,
    output_idx: u32,
) -> Result<IDXGIOutputDuplication, String> {
    let output1: IDXGIOutput1 = device_output(device, output_idx)?
        .cast()
        .map_err(|error| format!("IDXGIOutput1 cast: {error}"))?;
    unsafe { output1.DuplicateOutput(device) }
        .map_err(|error| format!("DuplicateOutput({output_idx}): {error}"))
}

fn letterbox_rect(src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> RECT {
    let sw = src_w.max(1) as u64;
    let sh = src_h.max(1) as u64;
    let dw = dst_w.max(1) as u64;
    let dh = dst_h.max(1) as u64;
    let (scaled_w, scaled_h) = if sw * dh >= dw * sh {
        (dw, ((dw * sh + sw / 2) / sw).clamp(1, dh))
    } else {
        (((dh * sw + sh / 2) / sh).clamp(1, dw), dh)
    };
    let x = (dw - scaled_w) / 2;
    let y = (dh - scaled_h) / 2;
    RECT {
        left: x as i32,
        top: y as i32,
        right: (x + scaled_w) as i32,
        bottom: (y + scaled_h) as i32,
    }
}

struct Nv12Processor {
    video_device: ID3D11VideoDevice,
    video_context: ID3D11VideoContext,
    processor: ID3D11VideoProcessor,
    input_texture: ID3D11Texture2D,
    input_view: ID3D11VideoProcessorInputView,
    enumerator: ID3D11VideoProcessorEnumerator,
    source_width: u32,
    source_height: u32,
}

impl Nv12Processor {
    fn new(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        source_width: u32,
        source_height: u32,
        output_width: u32,
        output_height: u32,
        fps: u32,
    ) -> Result<Self, String> {
        if source_width == 0 || source_height == 0 || output_width == 0 || output_height == 0 {
            return Err("zero-size D3D11 video processor input/output".into());
        }
        if output_width & 1 != 0 || output_height & 1 != 0 {
            return Err("NV12 output dimensions must be even".into());
        }
        let video_device: ID3D11VideoDevice = device
            .cast()
            .map_err(|error| format!("ID3D11VideoDevice: {error}"))?;
        let video_context: ID3D11VideoContext = context
            .cast()
            .map_err(|error| format!("ID3D11VideoContext: {error}"))?;
        let color_context: ID3D11VideoContext1 = video_context.cast().map_err(|error| {
            format!("ID3D11VideoContext1 for explicit color conversion: {error}")
        })?;
        let rate = DXGI_RATIONAL {
            Numerator: fps.max(1),
            Denominator: 1,
        };
        let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: source_width,
            InputHeight: source_height,
            OutputFrameRate: rate,
            OutputWidth: output_width,
            OutputHeight: output_height,
            Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
        };
        let enumerator = unsafe { video_device.CreateVideoProcessorEnumerator(&content) }
            .map_err(|error| format!("CreateVideoProcessorEnumerator: {error}"))?;
        let input_support =
            unsafe { enumerator.CheckVideoProcessorFormat(DXGI_FORMAT_B8G8R8A8_UNORM) }
                .map_err(|error| format!("CheckVideoProcessorFormat(BGRA): {error}"))?;
        if input_support & D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT.0 as u32 == 0 {
            return Err("video processor does not support BGRA input".into());
        }
        let output_support = unsafe { enumerator.CheckVideoProcessorFormat(DXGI_FORMAT_NV12) }
            .map_err(|error| format!("CheckVideoProcessorFormat(NV12): {error}"))?;
        if output_support & D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT.0 as u32 == 0 {
            return Err("video processor does not support NV12 output".into());
        }
        let processor = unsafe { video_device.CreateVideoProcessor(&enumerator, 0) }
            .map_err(|error| format!("CreateVideoProcessor: {error}"))?;
        unsafe {
            color_context.VideoProcessorSetStreamColorSpace1(
                &processor,
                0,
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
            );
            color_context.VideoProcessorSetOutputColorSpace1(
                &processor,
                DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
            );
            let input_color = color_context.VideoProcessorGetStreamColorSpace1(&processor, 0);
            let output_color = color_context.VideoProcessorGetOutputColorSpace1(&processor);
            if input_color != DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709
                || output_color != DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709
            {
                return Err(format!(
                    "video processor color spaces not honored: input={input_color:?}, output={output_color:?}"
                ));
            }
        }
        engine_log(
            "DXGI_HW: color conversion BGRA RGB full → NV12 YCbCr BT.709 limited (VideoContext1)",
        );
        let input_desc = D3D11_TEXTURE2D_DESC {
            Width: source_width,
            Height: source_height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let input_texture = create_texture(device, &input_desc)?;
        let input_view_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV {
                    MipSlice: 0,
                    ArraySlice: 0,
                },
            },
        };
        let mut input_view = None;
        unsafe {
            video_device.CreateVideoProcessorInputView(
                &input_texture,
                &enumerator,
                &input_view_desc,
                Some(&mut input_view),
            )
        }
        .map_err(|error| format!("CreateVideoProcessorInputView: {error}"))?;
        let input_view =
            input_view.ok_or_else(|| "CreateVideoProcessorInputView returned NULL".to_string())?;
        let source_rect = RECT {
            left: 0,
            top: 0,
            right: source_width as i32,
            bottom: source_height as i32,
        };
        let dest_rect = letterbox_rect(source_width, source_height, output_width, output_height);
        let black = D3D11_VIDEO_COLOR {
            Anonymous: D3D11_VIDEO_COLOR_0 {
                YCbCr: D3D11_VIDEO_COLOR_YCbCrA {
                    Y: 16.0 / 255.0,
                    Cb: 0.5,
                    Cr: 0.5,
                    A: 1.0,
                },
            },
        };
        unsafe {
            video_context.VideoProcessorSetStreamFrameFormat(
                &processor,
                0,
                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            );
            video_context.VideoProcessorSetStreamSourceRect(
                &processor,
                0,
                true,
                Some(&source_rect),
            );
            video_context.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&dest_rect));
            video_context.VideoProcessorSetOutputTargetRect(&processor, false, None);
            video_context.VideoProcessorSetOutputBackgroundColor(&processor, true, &black);
        }
        Ok(Self {
            video_device,
            video_context,
            processor,
            input_texture,
            input_view,
            enumerator,
            source_width,
            source_height,
        })
    }

    fn convert(
        &self,
        context: &ID3D11DeviceContext,
        source: &ID3D11Texture2D,
        output: &Frame,
    ) -> Result<(), String> {
        let output_raw = output.texture_ptr();
        let texture: &ID3D11Texture2D = unsafe { Interface::from_raw_borrowed(&output_raw) }
            .ok_or_else(|| "AV_PIX_FMT_D3D11 frame has no texture".to_string())?;
        let view_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };
        let mut output_view = None;
        unsafe {
            self.video_device.CreateVideoProcessorOutputView(
                texture,
                &self.enumerator,
                &view_desc,
                Some(&mut output_view),
            )
        }
        .map_err(|error| format!("CreateVideoProcessorOutputView: {error}"))?;
        let output_view = output_view
            .ok_or_else(|| "CreateVideoProcessorOutputView returned NULL".to_string())?;
        unsafe { context.CopyResource(&self.input_texture, source) };
        let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: BOOL::from(true),
            pInputSurface: mem::ManuallyDrop::new(Some(self.input_view.clone())),
            ..Default::default()
        };
        let result = unsafe {
            self.video_context.VideoProcessorBlt(
                &self.processor,
                &output_view,
                0,
                std::slice::from_ref(&stream),
            )
        };
        unsafe { mem::ManuallyDrop::drop(&mut stream.pInputSurface) };
        result.map_err(|error| format!("VideoProcessorBlt: {error}"))?;
        // Submit GPU work before ReleaseFrame invalidates the Acquire texture.
        // This is not Map() or any other readback.
        unsafe { context.Flush() };
        Ok(())
    }
}

pub(in super::super) enum PollOutcome {
    NewFrame(Frame),
    NoFrame,
    AccessLost,
    Error(String),
}

pub(in super::super) struct DxgiHwCapture {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    pub(in super::super) duplication: Option<IDXGIOutputDuplication>,
    processor: Nv12Processor,
    pub output_idx: u32,
    width: u32,
    height: u32,
    pub fps: u32,
    pub bitrate_mbps: u32,
    pub codec_name: String,
    logged_texture: bool,
    pub last_failed: Option<(u32, i64)>,
}

impl DxgiHwCapture {
    pub fn new(
        output_idx: u32,
        width: u32,
        height: u32,
        fps: u32,
        bitrate_mbps: u32,
        codec_name: &str,
    ) -> Result<Self, String> {
        let (device, context) = create_device()?;
        let dxgi_device: IDXGIDevice = device
            .cast()
            .map_err(|error| format!("IDXGIDevice: {error}"))?;
        let adapter_desc = unsafe {
            dxgi_device
                .GetAdapter()
                .and_then(|adapter| adapter.GetDesc())
        }
        .map_err(|error| format!("adapter GetDesc: {error}"))?;
        if adapter_desc.VendorId != NVIDIA_VENDOR_ID {
            return Err("dxgi_hw currently requires a NVIDIA adapter".into());
        }
        let (source_width, source_height) = output_dimensions(&device, output_idx)?;
        let processor = Nv12Processor::new(
            &device,
            &context,
            source_width,
            source_height,
            width,
            height,
            fps,
        )?;
        // Fail before starting FFmpeg if NVIDIA's hardware encoder cannot be
        // initialized. The caller can then use its already-probed ddagrab
        // encoder instead of displaying a late backend error mid-capture.
        drop(Encoder::new(
            &device,
            &context,
            EncoderSettings {
                codec_name: codec_name.to_owned(),
                width,
                height,
                fps,
                bitrate_mbps,
                qpc_start: qpc_now(),
                qpc_frequency: qpc_frequency(),
            },
        )?);
        let duplication = create_duplication(&device, output_idx)?;
        Ok(Self {
            device,
            context,
            duplication: Some(duplication),
            processor,
            output_idx,
            width,
            height,
            fps,
            bitrate_mbps,
            codec_name: codec_name.to_owned(),
            logged_texture: false,
            last_failed: None,
        })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn has_duplication(&self) -> bool {
        self.duplication.is_some()
    }

    pub fn drop_duplication(&mut self) {
        self.duplication = None;
    }

    fn install_output(&mut self, target: u32) -> Result<(), String> {
        self.duplication = None;
        let duplication = create_duplication(&self.device, target)?;
        let (source_width, source_height) = output_dimensions(&self.device, target)?;
        let processor = Nv12Processor::new(
            &self.device,
            &self.context,
            source_width,
            source_height,
            self.width,
            self.height,
            self.fps,
        )?;
        self.processor = processor;
        self.output_idx = target;
        self.duplication = Some(duplication);
        Ok(())
    }

    pub fn try_recover(&mut self) -> Result<(), String> {
        self.install_output(self.output_idx)
    }

    pub fn try_switch_output(&mut self, target: u32) -> Result<(), String> {
        if target == self.output_idx && self.duplication.is_some() {
            return Ok(());
        }
        self.install_output(target)
    }

    pub fn poll(&mut self, encoder: &Encoder) -> PollOutcome {
        let Some(duplication) = self.duplication.clone() else {
            return PollOutcome::AccessLost;
        };
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource: Option<IDXGIResource> = None;
        let acquired = unsafe { duplication.AcquireNextFrame(0, &mut info, &mut resource) };
        match acquired {
            Ok(()) => {
                let result: Result<Option<Frame>, String> = (|| {
                    if info.AccumulatedFrames == 0 {
                        return Ok(None);
                    }
                    let resource = resource
                        .ok_or_else(|| "AcquireNextFrame returned NULL resource".to_string())?;
                    let source: ID3D11Texture2D = resource
                        .cast()
                        .map_err(|error| format!("acquired ID3D11Texture2D cast: {error}"))?;
                    let mut desc = D3D11_TEXTURE2D_DESC::default();
                    unsafe { source.GetDesc(&mut desc) };
                    if desc.Width != self.processor.source_width
                        || desc.Height != self.processor.source_height
                    {
                        return Err(format!(
                            "Acquire texture {}x{} != expected {}x{}",
                            desc.Width,
                            desc.Height,
                            self.processor.source_width,
                            self.processor.source_height
                        ));
                    }
                    let frame = encoder.frame()?;
                    if !self.logged_texture {
                        let raw = frame.texture_ptr();
                        let texture: &ID3D11Texture2D =
                            unsafe { Interface::from_raw_borrowed(&raw) }
                                .ok_or_else(|| "D3D11 pool returned NULL texture".to_string())?;
                        let mut output_desc = D3D11_TEXTURE2D_DESC::default();
                        unsafe { texture.GetDesc(&mut output_desc) };
                        if output_desc.ArraySize != 1
                            || frame.texture_index() != 0
                            || output_desc.CPUAccessFlags != 0
                        {
                            return Err("dxgi_hw requires non-array, GPU-only NV12 textures".into());
                        }
                        engine_log(&format!(
                            "DXGI_HW: NV12 pool texture {}x{}, array_size=1, cpu_access=0, map_read_calls=0",
                            output_desc.Width, output_desc.Height
                        ));
                        self.logged_texture = true;
                    }
                    self.processor.convert(&self.context, &source, &frame)?;
                    Ok(Some(frame))
                })();
                let released = unsafe { duplication.ReleaseFrame() };
                match released {
                    Err(error) if error.code() == DXGI_ERROR_ACCESS_LOST => PollOutcome::AccessLost,
                    Err(error) => PollOutcome::Error(format!("ReleaseFrame: {error}")),
                    Ok(()) => match result {
                        Ok(Some(frame)) => PollOutcome::NewFrame(frame),
                        Ok(None) => PollOutcome::NoFrame,
                        Err(error) => PollOutcome::Error(error),
                    },
                }
            }
            Err(error) if error.code() == DXGI_ERROR_WAIT_TIMEOUT => PollOutcome::NoFrame,
            Err(error) if error.code() == DXGI_ERROR_ACCESS_LOST => PollOutcome::AccessLost,
            Err(error) => PollOutcome::Error(format!("AcquireNextFrame: {error}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letterbox_preserves_aspect_ratio_in_fixed_coded_size() {
        let rect = letterbox_rect(2560, 1080, 1920, 1080);
        assert_eq!(
            (rect.left, rect.top, rect.right, rect.bottom),
            (0, 135, 1920, 945)
        );
        let rect = letterbox_rect(1080, 2560, 1920, 1080);
        assert_eq!(
            (rect.left, rect.top, rect.right, rect.bottom),
            (732, 0, 1188, 1080)
        );
    }
}
