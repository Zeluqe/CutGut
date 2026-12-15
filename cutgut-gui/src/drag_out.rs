//! Exposes a local clip as a Windows file drop, with copy-only semantics.

use std::path::Path;

pub fn started(response: &eframe::egui::Response) -> bool {
    cfg!(windows) && response.drag_started_by(eframe::egui::PointerButton::Primary)
}

/// Puts the file on the Windows clipboard as CF_HDROP, so it can be pasted in
/// Explorer or attached in another app. Returns `false` when that failed.
pub fn copy_file_to_clipboard(path: &Path) -> bool {
    #[cfg(windows)]
    {
        imp::copy_to_clipboard_windows(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}

pub fn drag_file_out(path: &Path) {
    #[cfg(windows)]
    imp::drag_file_out_windows(path);
    #[cfg(not(windows))]
    let _ = path;
}
#[cfg(windows)]
mod imp {
    use super::*;
    use std::os::windows::ffi::OsStrExt;
    use std::path::PathBuf;

    use windows::core::{implement, Error, Result, BOOL, HRESULT};
    use windows::Win32::Foundation::{
        GlobalFree, DATA_S_SAMEFORMATETC, DRAGDROP_S_CANCEL, DRAGDROP_S_DROP,
        DRAGDROP_S_USEDEFAULTCURSORS, DV_E_FORMATETC, DV_E_TYMED, E_INVALIDARG, E_NOTIMPL,
        E_OUTOFMEMORY, HANDLE, HGLOBAL, LPARAM, S_OK, WPARAM,
    };
    use windows::Win32::System::Com::{
        IAdviseSink, IDataObject, IDataObject_Impl, IEnumFORMATETC, IEnumSTATDATA, DATADIR_GET,
        DVASPECT_CONTENT, FORMATETC, STGMEDIUM, TYMED_HGLOBAL,
    };
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{
        GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE, GMEM_ZEROINIT,
    };
    use windows::Win32::System::Ole::{
        DoDragDrop, IDropSource, IDropSource_Impl, OleInitialize, OleUninitialize, CF_HDROP,
        DROPEFFECT, DROPEFFECT_COPY,
    };
    use windows::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetActiveWindow, GetAsyncKeyState, GetCapture, ReleaseCapture, VK_LBUTTON,
    };
    use windows::Win32::UI::Shell::SHCreateStdEnumFmtEtc;
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_LBUTTONUP};

    fn hdrop_format() -> FORMATETC {
        FORMATETC {
            cfFormat: CF_HDROP.0,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as u32,
        }
    }

    fn supports(format: &FORMATETC) -> Result<()> {
        if format.cfFormat != CF_HDROP.0 || format.lindex != -1 {
            return Err(Error::from_hresult(DV_E_FORMATETC));
        }
        if format.dwAspect & DVASPECT_CONTENT.0 == 0 {
            return Err(Error::from_hresult(DV_E_FORMATETC));
        }
        if format.tymed & TYMED_HGLOBAL.0 as u32 == 0 {
            return Err(Error::from_hresult(DV_E_TYMED));
        }
        Ok(())
    }

    /// Builds a fresh `CF_HDROP` global-memory block for `path`.
    /// Ownership goes to the drop target (it `GlobalFree`s the `STGMEDIUM`
    /// it receives from `GetData`), so every call allocates a new one.
    fn make_hdrop(path: &Path) -> Option<HGLOBAL> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        // DROPFILES header is 20 bytes: pFiles=20, point=(0,0), fNC=0, fWide=1.
        let mut words: Vec<u16> = vec![20, 0, 0, 0, 0, 0, 0, 0, 1, 0];
        words.extend_from_slice(&wide);
        words.push(0);
        words.push(0);
        let bytes = words.len() * 2;
        // SAFETY: the allocation is exactly `bytes` (words.len() * 2) and
        // the locked pointer is null-checked (block freed on failure)
        // before the copy; ownership of the returned handle passes to the
        // drop target / clipboard consumer, which frees it via the STGMEDIUM.
        unsafe {
            let handle = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes).ok()?;
            let ptr = GlobalLock(handle);
            if ptr.is_null() {
                let _ = GlobalFree(Some(handle));
                return None;
            }
            std::ptr::copy_nonoverlapping(words.as_ptr() as *const u8, ptr as *mut u8, bytes);
            if GlobalUnlock(handle).is_err() {
                crate::log::write("drag", "GlobalUnlock failed for CF_HDROP block");
            }
            Some(handle)
        }
    }

    #[implement(IDataObject)]
    struct FileDataObject {
        path: PathBuf,
    }

    impl IDataObject_Impl for FileDataObject_Impl {
        fn GetData(&self, pformatetcin: *const FORMATETC) -> Result<STGMEDIUM> {
            // SAFETY: `pformatetcin` is null-checked before dereferencing,
            // and format support is validated before allocating. Ownership
            // of the HGLOBAL transfers to the caller inside the returned
            // STGMEDIUM, which releases it with ReleaseStgMedium — it is
            // deliberately not freed here (freeing on success would dangle).
            unsafe {
                if pformatetcin.is_null() {
                    return Err(Error::from_hresult(E_INVALIDARG));
                }
                supports(&*pformatetcin)?;
                let hglobal =
                    make_hdrop(&self.path).ok_or_else(|| Error::from_hresult(E_OUTOFMEMORY))?;
                let mut medium = STGMEDIUM {
                    tymed: TYMED_HGLOBAL.0 as u32,
                    ..Default::default()
                };
                medium.u.hGlobal = hglobal;
                Ok(medium)
            }
        }

        fn GetDataHere(
            &self,
            _pformatetc: *const FORMATETC,
            _pmedium: *mut STGMEDIUM,
        ) -> Result<()> {
            Err(Error::from_hresult(E_NOTIMPL))
        }

        fn QueryGetData(&self, pformatetc: *const FORMATETC) -> HRESULT {
            // SAFETY: `pformatetc` is null-checked before dereferencing
            // the FORMATETC, same as in GetData.
            unsafe {
                if pformatetc.is_null() {
                    return E_INVALIDARG;
                }
                match supports(&*pformatetc) {
                    Ok(()) => S_OK,
                    Err(error) => error.code(),
                }
            }
        }

        fn GetCanonicalFormatEtc(
            &self,
            pformatectin: *const FORMATETC,
            pformatetcout: *mut FORMATETC,
        ) -> HRESULT {
            // SAFETY: both pointers are null-checked before the copy; ptd
            // is nulled as required (no shared DVTARGETDEVICE ownership).
            unsafe {
                if pformatectin.is_null() || pformatetcout.is_null() {
                    return E_INVALIDARG;
                }
                *pformatetcout = *pformatectin;
                (*pformatetcout).ptd = std::ptr::null_mut();
                DATA_S_SAMEFORMATETC
            }
        }

        fn SetData(
            &self,
            _pformatetc: *const FORMATETC,
            _pmedium: *const STGMEDIUM,
            _frelease: BOOL,
        ) -> Result<()> {
            Err(Error::from_hresult(E_NOTIMPL))
        }

        fn EnumFormatEtc(&self, dwdirection: u32) -> Result<IEnumFORMATETC> {
            if dwdirection == DATADIR_GET.0 as u32 {
                // SAFETY: a valid one-element formats array for the call.
                unsafe { SHCreateStdEnumFmtEtc(&[hdrop_format()]) }
            } else {
                Err(Error::from_hresult(E_NOTIMPL))
            }
        }
        fn DAdvise(
            &self,
            _pformatetc: *const FORMATETC,
            _advf: u32,
            _padvsink: windows::core::Ref<IAdviseSink>,
        ) -> Result<u32> {
            Err(Error::from_hresult(E_NOTIMPL))
        }

        fn DUnadvise(&self, _dwconnection: u32) -> Result<()> {
            Err(Error::from_hresult(E_NOTIMPL))
        }

        fn EnumDAdvise(&self) -> Result<IEnumSTATDATA> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
    }

    #[implement(IDropSource)]
    struct FileDropSource;

    impl IDropSource_Impl for FileDropSource_Impl {
        fn QueryContinueDrag(&self, escape: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
            if escape.as_bool() {
                DRAGDROP_S_CANCEL
            } else if keys.contains(MK_LBUTTON) {
                S_OK
            } else {
                DRAGDROP_S_DROP
            }
        }

        fn GiveFeedback(&self, _effect: DROPEFFECT) -> HRESULT {
            DRAGDROP_S_USEDEFAULTCURSORS
        }
    }

    pub(super) fn copy_to_clipboard_windows(path: &Path) -> bool {
        let Ok(path) = std::path::absolute(path) else {
            return false;
        };
        if !path.is_file() {
            return false;
        }
        let Some(hdrop) = make_hdrop(&path) else {
            return false;
        };
        // SAFETY: the clipboard is opened (with a few retries — another app
        // may hold it briefly), emptied and handed the freshly built
        // CF_HDROP block. On success the system owns the HGLOBAL and it
        // must NOT be freed here; on any failure it is freed exactly once.
        // CloseClipboard runs on every path past a successful open.
        unsafe {
            let window = GetActiveWindow();
            let mut opened = false;
            for _ in 0..5 {
                if OpenClipboard(Some(window)).is_ok() {
                    opened = true;
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            if !opened {
                let _ = GlobalFree(Some(hdrop));
                return false;
            }
            let placed = EmptyClipboard().is_ok()
                && SetClipboardData(u32::from(CF_HDROP.0), Some(HANDLE(hdrop.0))).is_ok();
            let _ = CloseClipboard();
            if placed {
                true
            } else {
                let _ = GlobalFree(Some(hdrop));
                false
            }
        }
    }

    pub(super) fn drag_file_out_windows(path: &Path) {
        let Ok(path) = std::path::absolute(path) else {
            return;
        };
        if !path.is_file() {
            return;
        }
        // SAFETY: OleInitialize success is balanced by the OleUninitialize
        // at the end of this block on every path past init (both early
        // returns happen before init). During DoDragDrop the drop target
        // receives STGMEDIUMs from GetData and owns releasing them; our own
        // data/source COM references are dropped via the smart pointers
        // after the call — nothing is freed twice.
        unsafe {
            if GetAsyncKeyState(VK_LBUTTON.0 as i32) >= 0 || OleInitialize(None).is_err() {
                return;
            }
            {
                let data: IDataObject = FileDataObject { path }.into();
                let source: IDropSource = FileDropSource.into();
                let mut effect = DROPEFFECT::default();
                let capture = GetCapture();
                let window = if capture.is_invalid() {
                    GetActiveWindow()
                } else {
                    capture
                };
                if !capture.is_invalid() && ReleaseCapture().is_err() {
                    crate::log::write("drag", "ReleaseCapture failed before drag-out");
                }
                // A cancelled drag (DRAGDROP_S_CANCEL) still has success
                // severity here — only genuine OLE errors get logged.
                let hr = DoDragDrop(&data, &source, DROPEFFECT_COPY, &mut effect);
                if !hr.is_ok() {
                    crate::log::write("drag", format!("DoDragDrop failed: {hr:?}"));
                }
                // OLE consumes the release. Send it through the window's normal
                // input pipeline so egui can finish its original drag gesture.
                if !window.is_invalid()
                    && PostMessageW(Some(window), WM_LBUTTONUP, WPARAM(0), LPARAM(0)).is_err()
                {
                    crate::log::write("drag", "synthetic LBUTTONUP post failed after drag-out");
                }
            }
            OleUninitialize();
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use windows::Win32::System::Ole::ReleaseStgMedium;
        use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};

        #[test]
        fn windows_receives_the_clip_path_on_button_release() {
            let path = PathBuf::from(r"D:\Klipy\Mój zapis.mp4");
            let data: IDataObject = FileDataObject { path: path.clone() }.into();
            let source: IDropSource = FileDropSource.into();
            let mut buffer = [0_u16; 256];
            // SAFETY: the medium from GetData owns the HGLOBAL; it is
            // released exactly once below via ReleaseStgMedium.
            let length = unsafe {
                let mut medium = data.GetData(&hdrop_format()).unwrap();
                let drop = HDROP(medium.u.hGlobal.0);
                let length = DragQueryFileW(drop, 0, Some(&mut buffer));
                ReleaseStgMedium(&mut medium);
                assert_eq!(source.QueryContinueDrag(false, MK_LBUTTON), S_OK);
                assert_eq!(
                    source.QueryContinueDrag(false, MODIFIERKEYS_FLAGS(0)),
                    DRAGDROP_S_DROP
                );
                assert_eq!(
                    source.QueryContinueDrag(true, MK_LBUTTON),
                    DRAGDROP_S_CANCEL
                );
                length
            };
            assert_eq!(
                String::from_utf16(&buffer[..length as usize]).unwrap(),
                path.to_str().unwrap()
            );
        }
    }
}
