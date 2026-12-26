use std::mem;
use std::ptr;

use windows::Win32::Foundation::{HMODULE, RECT};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
    D3D11_SDK_VERSION, D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11_VIDEO_COLOR, D3D11_VIDEO_COLOR_0, D3D11_VIDEO_COLOR_YCbCrA,
    D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
    D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT, D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VIDEO_USAGE_OPTIMAL_SPEED, D3D11_VPIV_DIMENSION_TEXTURE2D,
    D3D11_VPOV_DIMENSION_TEXTURE2D, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext,
    ID3D11Texture2D, ID3D11VideoContext, ID3D11VideoDevice, ID3D11VideoProcessor,
    ID3D11VideoProcessorInputView,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO, IDXGIAdapter,
    IDXGIDevice, IDXGIOutput, IDXGIOutput1, IDXGIOutputDuplication, IDXGIResource,
};
use windows_core::{BOOL, Interface};

use crate::ffmpeg::{FFmpeg, Frame};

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

fn device_output(device: &ID3D11Device, output_idx: u32) -> Result<IDXGIOutput, String> {
    let dxgi_device: IDXGIDevice = device
        .cast()
        .map_err(|error| format!("IDXGIDevice cast: {error}"))?;
    let adapter = unsafe { dxgi_device.GetAdapter() }
        .map_err(|error| format!("IDXGIDevice::GetAdapter: {error}"))?;
    unsafe { adapter.EnumOutputs(output_idx) }
        .map_err(|error| format!("IDXGIAdapter::EnumOutputs({output_idx}): {error}"))
}

fn output_dimensions(device: &ID3D11Device, output_idx: u32) -> Result<(u32, u32), String> {
    let desc = unsafe { device_output(device, output_idx)?.GetDesc() }
        .map_err(|error| format!("IDXGIOutput::GetDesc: {error}"))?;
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
    let output = device_output(device, output_idx)?;
    let output1: IDXGIOutput1 = output
        .cast()
        .map_err(|error| format!("IDXGIOutput1 cast: {error}"))?;
    unsafe { output1.DuplicateOutput(device) }
        .map_err(|error| format!("DuplicateOutput({output_idx}): {error}"))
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
    enumerator: windows::Win32::Graphics::Direct3D11::ID3D11VideoProcessorEnumerator,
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
        if source_width == 0
            || source_height == 0
            || output_width == 0
            || output_height == 0
            || output_width % 2 != 0
            || output_height % 2 != 0
        {
            return Err(format!(
                "invalid BGRA/NV12 geometry {source_width}x{source_height} -> {output_width}x{output_height}"
            ));
        }
        let video_device: ID3D11VideoDevice = device
            .cast()
            .map_err(|error| format!("ID3D11VideoDevice cast: {error}"))?;
        let video_context: ID3D11VideoContext = context
            .cast()
            .map_err(|error| format!("ID3D11VideoContext cast: {error}"))?;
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
            return Err("BGRA video processor input is unsupported".into());
        }
        let output_support = unsafe { enumerator.CheckVideoProcessorFormat(DXGI_FORMAT_NV12) }
            .map_err(|error| format!("CheckVideoProcessorFormat(NV12): {error}"))?;
        if output_support & D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT.0 as u32 == 0 {
            return Err("NV12 video processor output is unsupported".into());
        }
        let processor = unsafe { video_device.CreateVideoProcessor(&enumerator, 0) }
            .map_err(|error| format!("CreateVideoProcessor: {error}"))?;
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
        })
    }

    fn convert(
        &self,
        context: &ID3D11DeviceContext,
        source: &ID3D11Texture2D,
        output: &Frame,
    ) -> Result<(), String> {
        let mut output_raw = output.texture_ptr();
        let output_texture: &ID3D11Texture2D =
            unsafe { Interface::from_raw_borrowed(&mut output_raw) }
                .ok_or_else(|| "AVFrame D3D11 texture was NULL".to_string())?;
        let view_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };
        let mut output_view = None;
        unsafe {
            self.video_device.CreateVideoProcessorOutputView(
                output_texture,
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
        // Submit GPU work before releasing the acquired desktop resource.
        // Flush is not a CPU readback and no mapped pointer is created.
        unsafe { context.Flush() };
        Ok(())
    }
}

pub enum PollResult {
    NewFrame(Frame),
    NoFrame,
    UnchangedDesktop,
    AccessLost,
    Fatal(String),
}

pub struct Capture {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    duplication: Option<IDXGIOutputDuplication>,
    processor: Nv12Processor,
    output_idx: u32,
    width: u32,
    height: u32,
    fps: u32,
    logged_texture: bool,
}

impl Capture {
    pub fn new(output_idx: u32, width: u32, height: u32, fps: u32) -> Result<Self, String> {
        let (device, context) = create_device()?;
        let dxgi_device: IDXGIDevice = device
            .cast()
            .map_err(|error| format!("IDXGIDevice cast: {error}"))?;
        let adapter =
            unsafe { dxgi_device.GetAdapter() }.map_err(|error| format!("GetAdapter: {error}"))?;
        let adapter_desc =
            unsafe { adapter.GetDesc() }.map_err(|error| format!("adapter GetDesc: {error}"))?;
        let end = adapter_desc
            .Description
            .iter()
            .position(|c| *c == 0)
            .unwrap_or(adapter_desc.Description.len());
        let name = String::from_utf16_lossy(&adapter_desc.Description[..end]);
        println!(
            "D3D11_ADAPTER name={name} vendor_id=0x{:x}",
            adapter_desc.VendorId
        );
        if adapter_desc.VendorId != NVIDIA_VENDOR_ID {
            return Err(format!(
                "PoC requires NVIDIA adapter, got {name} (vendor=0x{:x})",
                adapter_desc.VendorId
            ));
        }
        let (source_width, source_height) = output_dimensions(&device, output_idx)?;
        println!(
            "DXGI_OUTPUT index={output_idx} source={source_width}x{source_height} fixed={width}x{height}"
        );
        let duplication = create_duplication(&device, output_idx)?;
        let processor = Nv12Processor::new(
            &device,
            &context,
            source_width,
            source_height,
            width,
            height,
            fps,
        )?;
        Ok(Self {
            device,
            context,
            duplication: Some(duplication),
            processor,
            output_idx,
            width,
            height,
            fps,
            logged_texture: false,
        })
    }

    pub fn has_duplication(&self) -> bool {
        self.duplication.is_some()
    }

    pub fn drop_duplication(&mut self) {
        self.duplication = None;
    }

    pub fn recover(&mut self) -> Result<(), String> {
        self.duplication = None;
        let duplication = create_duplication(&self.device, self.output_idx)?;
        let (source_width, source_height) = output_dimensions(&self.device, self.output_idx)?;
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
        self.duplication = Some(duplication);
        Ok(())
    }

    pub fn poll(&mut self, ffmpeg: &FFmpeg) -> PollResult {
        let Some(duplication) = self.duplication.clone() else {
            return PollResult::AccessLost;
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
                    if desc.Width != self.processor.input_texture_desc().0
                        || desc.Height != self.processor.input_texture_desc().1
                    {
                        return Err(format!(
                            "acquired texture changed dimensions to {}x{}",
                            desc.Width, desc.Height
                        ));
                    }
                    let frame = ffmpeg.frame()?;
                    if !self.logged_texture {
                        let mut raw = frame.texture_ptr();
                        let texture: &ID3D11Texture2D =
                            unsafe { Interface::from_raw_borrowed(&mut raw) }
                                .ok_or_else(|| "AVFrame texture is NULL".to_string())?;
                        let mut output_desc = D3D11_TEXTURE2D_DESC::default();
                        unsafe { texture.GetDesc(&mut output_desc) };
                        println!(
                            "AVFRAME_TEXTURE array_size={} index={} format={} size={}x{} bind_flags=0x{:x} cpu_access=0x{:x}",
                            output_desc.ArraySize,
                            frame.texture_index(),
                            output_desc.Format.0,
                            output_desc.Width,
                            output_desc.Height,
                            output_desc.BindFlags,
                            output_desc.CPUAccessFlags,
                        );
                        if output_desc.ArraySize != 1
                            || frame.texture_index() != 0
                            || output_desc.CPUAccessFlags != 0
                        {
                            return Err("PoC requires non-array GPU-only NV12 textures".into());
                        }
                        self.logged_texture = true;
                    }
                    self.processor.convert(&self.context, &source, &frame)?;
                    Ok(Some(frame))
                })();
                let released = unsafe { duplication.ReleaseFrame() };
                match released {
                    Err(error) if error.code() == DXGI_ERROR_ACCESS_LOST => PollResult::AccessLost,
                    Err(error) => PollResult::Fatal(format!("ReleaseFrame: {error}")),
                    Ok(()) => match result {
                        Ok(Some(frame)) => PollResult::NewFrame(frame),
                        Ok(None) => PollResult::UnchangedDesktop,
                        Err(error) => PollResult::Fatal(error),
                    },
                }
            }
            Err(error) if error.code() == DXGI_ERROR_WAIT_TIMEOUT => PollResult::NoFrame,
            Err(error) if error.code() == DXGI_ERROR_ACCESS_LOST => PollResult::AccessLost,
            Err(error) => PollResult::Fatal(format!("AcquireNextFrame: {error}")),
        }
    }
}

impl Nv12Processor {
    fn input_texture_desc(&self) -> (u32, u32) {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { self.input_texture.GetDesc(&mut desc) };
        (desc.Width, desc.Height)
    }
}
