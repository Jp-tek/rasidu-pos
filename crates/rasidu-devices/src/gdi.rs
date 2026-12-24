//! Prints laid-out pages through the printer driver (Windows GDI).
//!
//! A host-based laser printer (for example Canon LBP6030 or HP LaserJet 1020)
//! reads only data that its own driver makes. GDI gives the pages to the driver.
//! The paper size goes to the driver in the DEVMODE, so no print dialog opens.
//! All calls exist on Windows 7 and later.

use std::path::Path;

use crate::error::DeviceError;
use crate::html::PageSize;
use crate::page::Page;

/// The paper size that the driver used, in millimetres (width, height).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PrintedPaper {
    pub width_mm: f32,
    pub height_mm: f32,
}

/// Prints the pages on a system printer through its driver.
///
/// `output_file` writes the driver output to a file instead of the printer.
/// Use it for tests only.
#[cfg(windows)]
pub fn print_pages(
    printer: &str,
    size: PageSize,
    pages: &[Page],
    doc_name: &str,
    output_file: Option<&Path>,
) -> Result<PrintedPaper, DeviceError> {
    win::print(printer, size, pages, doc_name, output_file)
}

/// Direct printing through a driver is available on Windows only.
#[cfg(not(windows))]
pub fn print_pages(
    _printer: &str,
    _size: PageSize,
    _pages: &[Page],
    _doc_name: &str,
    _output_file: Option<&Path>,
) -> Result<PrintedPaper, DeviceError> {
    Err(DeviceError::Unsupported(
        "direct page printing needs Windows".into(),
    ))
}

#[cfg(windows)]
mod win {
    use std::collections::HashMap;
    use std::path::Path;
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Foundation::{GetLastError, HANDLE, RECT};
    use windows_sys::Win32::Graphics::Gdi::{
        CreateDCW, CreateFontW, CreatePen, CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW,
        FillRect, GetDeviceCaps, LineTo, MoveToEx, SelectObject, SetBkMode, SetTextColor, DEVMODEW,
        DMORIENT_PORTRAIT, DMPAPER_A4, DMPAPER_A5, DM_IN_BUFFER, DM_ORIENTATION, DM_OUT_BUFFER,
        DM_PAPERLENGTH, DM_PAPERSIZE, DM_PAPERWIDTH, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT,
        DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_TOP, HDC, HFONT, HGDIOBJ, LOGPIXELSX, LOGPIXELSY,
        PHYSICALHEIGHT, PHYSICALOFFSETX, PHYSICALOFFSETY, PHYSICALWIDTH, PS_SOLID, TRANSPARENT,
    };
    use windows_sys::Win32::Graphics::Printing::{ClosePrinter, DocumentPropertiesW, OpenPrinterW};
    use windows_sys::Win32::Storage::Xps::{
        AbortDoc, EndDoc, EndPage, StartDocW, StartPage, DOCINFOW,
    };

    use super::PrintedPaper;
    use crate::error::DeviceError;
    use crate::html::PageSize;
    use crate::page::{Align, Page, PageOp};
    use crate::template::MonoImage;
    use windows_sys::Win32::Graphics::Gdi::{
        StretchDIBits, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, RGBQUAD, SRCCOPY,
    };

    /// The Win32 error code for an unknown printer name.
    const ERROR_INVALID_PRINTER_NAME: u32 = 1801;
    /// DEVMODE field flag for the form name. The form name can override the paper size.
    const DM_FORMNAME: u32 = 0x0001_0000;
    const IDOK: i32 = 1;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn gdi_error(call: &'static str) -> DeviceError {
        // SAFETY: GetLastError has no preconditions.
        let code = unsafe { GetLastError() };
        DeviceError::Spooler { call, code }
    }

    /// Reads the default DEVMODE of the printer and sets the paper size.
    /// Returns the DEVMODE bytes in u64 storage (aligned).
    fn devmode(name: &[u16], printer: &str, size: PageSize) -> Result<Vec<u64>, DeviceError> {
        let mut handle: HANDLE = null_mut();
        // SAFETY: `name` is NUL-terminated. `handle` is a valid out pointer.
        let ok = unsafe { OpenPrinterW(name.as_ptr(), &mut handle, null()) };
        if ok == 0 || handle.is_null() {
            // SAFETY: GetLastError has no preconditions.
            let code = unsafe { GetLastError() };
            if code == ERROR_INVALID_PRINTER_NAME {
                return Err(DeviceError::PrinterNotFound(printer.to_string()));
            }
            return Err(DeviceError::Spooler {
                call: "OpenPrinterW",
                code,
            });
        }
        struct Closer(HANDLE);
        impl Drop for Closer {
            fn drop(&mut self) {
                // SAFETY: the handle came from OpenPrinterW and is closed once.
                unsafe {
                    ClosePrinter(self.0);
                }
            }
        }
        let closer = Closer(handle);

        // SAFETY: mode 0 with null buffers asks for the DEVMODE size.
        let needed = unsafe {
            DocumentPropertiesW(null_mut(), closer.0, name.as_ptr(), null_mut(), null(), 0)
        };
        let min = std::mem::size_of::<DEVMODEW>() as i32;
        if needed < min {
            return Err(gdi_error("DocumentPropertiesW"));
        }
        let words = (needed as usize).div_ceil(8);
        let mut current: Vec<u64> = vec![0; words];
        // SAFETY: `current` has at least `needed` writable, aligned bytes.
        let r = unsafe {
            DocumentPropertiesW(
                null_mut(),
                closer.0,
                name.as_ptr(),
                current.as_mut_ptr() as *mut DEVMODEW,
                null(),
                DM_OUT_BUFFER,
            )
        };
        if r != IDOK {
            return Err(gdi_error("DocumentPropertiesW"));
        }
        {
            // SAFETY: the buffer holds a DEVMODEW that the driver wrote, and it is aligned.
            let dm = unsafe { &mut *(current.as_mut_ptr() as *mut DEVMODEW) };
            let paper = match size {
                PageSize::A4 => DMPAPER_A4,
                PageSize::A5 => DMPAPER_A5,
            };
            // A printer DEVMODE uses the printer fields of the union.
            dm.Anonymous1.Anonymous1.dmPaperSize = paper as i16;
            dm.Anonymous1.Anonymous1.dmOrientation = DMORIENT_PORTRAIT as i16;
            dm.dmFields |= DM_PAPERSIZE | DM_ORIENTATION;
            // A custom length, width or form name can override the paper size.
            dm.dmFields &= !(DM_PAPERLENGTH | DM_PAPERWIDTH | DM_FORMNAME);
        }
        // Let the driver merge and check the change.
        let mut merged: Vec<u64> = vec![0; words];
        // SAFETY: both buffers have `needed` aligned bytes. The input is a valid DEVMODEW.
        let r = unsafe {
            DocumentPropertiesW(
                null_mut(),
                closer.0,
                name.as_ptr(),
                merged.as_mut_ptr() as *mut DEVMODEW,
                current.as_ptr() as *const DEVMODEW,
                DM_IN_BUFFER | DM_OUT_BUFFER,
            )
        };
        drop(closer);
        Ok(if r == IDOK { merged } else { current })
    }

    /// Deletes the device context on drop.
    struct Dc(HDC);
    impl Drop for Dc {
        fn drop(&mut self) {
            // SAFETY: the DC came from CreateDCW and is deleted once.
            unsafe {
                DeleteDC(self.0);
            }
        }
    }

    /// Deletes GDI objects on drop.
    struct Objects(Vec<HGDIOBJ>);
    impl Drop for Objects {
        fn drop(&mut self) {
            for o in &self.0 {
                // SAFETY: each object came from a GDI create call and is not selected
                // any more (the DC is deleted first or the stock object is selected back).
                unsafe {
                    DeleteObject(*o);
                }
            }
        }
    }

    struct Device {
        dc: HDC,
        dpi_x: f32,
        dpi_y: f32,
        off_x: f32,
        off_y: f32,
        fonts: HashMap<(u32, bool, bool), HFONT>,
    }

    impl Device {
        fn x(&self, mm: f32) -> i32 {
            (mm * self.dpi_x / 25.4 - self.off_x).round() as i32
        }
        fn y(&self, mm: f32) -> i32 {
            (mm * self.dpi_y / 25.4 - self.off_y).round() as i32
        }

        fn font(&mut self, size_pt: f32, bold: bool, mono: bool, keep: &mut Objects) -> HFONT {
            let key = ((size_pt * 10.0).round() as u32, bold, mono);
            if let Some(f) = self.fonts.get(&key) {
                return *f;
            }
            let face = wide(if mono { "Courier New" } else { "Arial" });
            let height = -((size_pt * self.dpi_y / 72.0).round() as i32);
            // SAFETY: plain values and a NUL-terminated face name.
            let f = unsafe {
                CreateFontW(
                    height,
                    0,
                    0,
                    0,
                    if bold { 700 } else { 400 },
                    0,
                    0,
                    0,
                    1, // DEFAULT_CHARSET
                    0, // OUT_DEFAULT_PRECIS
                    0, // CLIP_DEFAULT_PRECIS
                    0, // DEFAULT_QUALITY
                    0, // DEFAULT_PITCH | FF_DONTCARE
                    face.as_ptr(),
                )
            };
            if !f.is_null() {
                keep.0.push(f as HGDIOBJ);
                self.fonts.insert(key, f);
            }
            f
        }

        fn draw(&mut self, op: &PageOp, keep: &mut Objects) {
            match op {
                PageOp::Text {
                    x,
                    y,
                    w,
                    size_pt,
                    bold,
                    mono,
                    align,
                    text,
                } => {
                    let f = self.font(*size_pt, *bold, *mono, keep);
                    if !f.is_null() {
                        // SAFETY: the DC and the font are valid.
                        unsafe {
                            SelectObject(self.dc, f as HGDIOBJ);
                        }
                    }
                    let mut rc = RECT {
                        left: self.x(*x),
                        top: self.y(*y),
                        right: self.x(x + w),
                        bottom: self.y(y + size_pt * 25.4 / 72.0 * 1.6),
                    };
                    let a = match align {
                        Align::Left => DT_LEFT,
                        Align::Center => DT_CENTER,
                        Align::Right => DT_RIGHT,
                    };
                    let t: Vec<u16> = text.encode_utf16().collect();
                    let len = i32::try_from(t.len()).unwrap_or(i32::MAX);
                    // SAFETY: `t` and `rc` live for the call. Without DT_MODIFYSTRING the
                    // text buffer is not written.
                    unsafe {
                        DrawTextW(
                            self.dc,
                            t.as_ptr(),
                            len,
                            &mut rc,
                            a | DT_TOP | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
                        );
                    }
                }
                PageOp::Line {
                    x1,
                    y1,
                    x2,
                    y2,
                    width_mm,
                } => {
                    let px = ((width_mm * self.dpi_x / 25.4).round() as i32).max(1);
                    // SAFETY: plain values.
                    let pen = unsafe { CreatePen(PS_SOLID, px, 0) };
                    if pen.is_null() {
                        return;
                    }
                    // SAFETY: the DC and the pen are valid. The old pen is selected back
                    // before the pen is deleted.
                    unsafe {
                        let old = SelectObject(self.dc, pen as HGDIOBJ);
                        MoveToEx(self.dc, self.x(*x1), self.y(*y1), null_mut());
                        LineTo(self.dc, self.x(*x2), self.y(*y2));
                        SelectObject(self.dc, old);
                        DeleteObject(pen as HGDIOBJ);
                    }
                }
                PageOp::Fill { x, y, w, h, gray } => {
                    let g = u32::from(*gray);
                    // SAFETY: plain values.
                    let brush = unsafe { CreateSolidBrush(g | (g << 8) | (g << 16)) };
                    if brush.is_null() {
                        return;
                    }
                    let rc = RECT {
                        left: self.x(*x),
                        top: self.y(*y),
                        right: self.x(x + w),
                        bottom: self.y(y + h),
                    };
                    // SAFETY: the DC, the rectangle and the brush are valid. FillRect does
                    // not select the brush.
                    unsafe {
                        FillRect(self.dc, &rc, brush);
                        DeleteObject(brush as HGDIOBJ);
                    }
                }
                PageOp::Image { x, y, w, h, image } => self.image(*x, *y, *w, *h, image),
            }
        }

        /// Draws a black and white image stretched to the box.
        fn image(&self, x: f32, y: f32, w: f32, h: f32, img: &MonoImage) {
            if !img.is_valid() {
                return;
            }
            let (Ok(iw), Ok(ih)) = (i32::try_from(img.width), i32::try_from(img.height)) else {
                return;
            };
            // DIB rows are padded to 4 bytes.
            let src_row = img.row_bytes();
            let dib_row = src_row.div_ceil(4) * 4;
            let mut bits = vec![0u8; dib_row * img.height as usize];
            for r in 0..img.height as usize {
                bits[r * dib_row..r * dib_row + src_row]
                    .copy_from_slice(&img.bits[r * src_row..(r + 1) * src_row]);
            }
            let info = MonoBitmapInfo {
                header: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: iw,
                    // A negative height = rows from top to bottom.
                    biHeight: -ih,
                    biPlanes: 1,
                    biBitCount: 1,
                    biCompression: BI_RGB,
                    biSizeImage: 0,
                    biXPelsPerMeter: 0,
                    biYPelsPerMeter: 0,
                    biClrUsed: 2,
                    biClrImportant: 2,
                },
                // Index 0 = white, index 1 = black (a set bit is black).
                colors: [
                    RGBQUAD {
                        rgbBlue: 255,
                        rgbGreen: 255,
                        rgbRed: 255,
                        rgbReserved: 0,
                    },
                    RGBQUAD {
                        rgbBlue: 0,
                        rgbGreen: 0,
                        rgbRed: 0,
                        rgbReserved: 0,
                    },
                ],
            };
            let (dx, dy) = (self.x(x), self.y(y));
            let (dw, dh) = (self.x(x + w) - dx, self.y(y + h) - dy);
            // SAFETY: `bits` holds `height` rows of `dib_row` bytes. `info` is a
            // BITMAPINFOHEADER followed by two RGBQUAD entries, the layout that a
            // 1-bit BITMAPINFO needs. Both live for the call.
            unsafe {
                StretchDIBits(
                    self.dc,
                    dx,
                    dy,
                    dw,
                    dh,
                    0,
                    0,
                    iw,
                    ih,
                    bits.as_ptr() as *const std::ffi::c_void,
                    &info as *const MonoBitmapInfo as *const BITMAPINFO,
                    DIB_RGB_COLORS,
                    SRCCOPY,
                );
            }
        }
    }

    /// A BITMAPINFO with a palette of two colours.
    #[repr(C)]
    struct MonoBitmapInfo {
        header: BITMAPINFOHEADER,
        colors: [RGBQUAD; 2],
    }

    pub fn print(
        printer: &str,
        size: PageSize,
        pages: &[Page],
        doc_name: &str,
        output_file: Option<&Path>,
    ) -> Result<PrintedPaper, DeviceError> {
        let name = printer.trim();
        if name.is_empty() {
            return Err(DeviceError::InvalidTarget("empty printer name".into()));
        }
        let wname = wide(name);
        let dm = devmode(&wname, name, size)?;
        let driver = wide("WINSPOOL");
        // SAFETY: the strings are NUL-terminated and `dm` holds a valid DEVMODEW.
        let hdc = unsafe {
            CreateDCW(
                driver.as_ptr(),
                wname.as_ptr(),
                null(),
                dm.as_ptr() as *const DEVMODEW,
            )
        };
        if hdc.is_null() {
            return Err(gdi_error("CreateDCW"));
        }
        // Rust drops in reverse order: the DC goes first, then the fonts in `keep`.
        let mut keep = Objects(Vec::new());
        let dc = Dc(hdc);

        // SAFETY: the DC is valid.
        let caps = |i| unsafe { GetDeviceCaps(dc.0, i as i32) } as f32;
        let mut dev = Device {
            dc: dc.0,
            dpi_x: caps(LOGPIXELSX).max(1.0),
            dpi_y: caps(LOGPIXELSY).max(1.0),
            off_x: caps(PHYSICALOFFSETX),
            off_y: caps(PHYSICALOFFSETY),
            fonts: HashMap::new(),
        };
        let paper = PrintedPaper {
            width_mm: caps(PHYSICALWIDTH) * 25.4 / dev.dpi_x,
            height_mm: caps(PHYSICALHEIGHT) * 25.4 / dev.dpi_y,
        };

        let wdoc = wide(doc_name);
        let wout = output_file.map(|p| wide(&p.to_string_lossy()));
        let info = DOCINFOW {
            cbSize: std::mem::size_of::<DOCINFOW>() as i32,
            lpszDocName: wdoc.as_ptr(),
            lpszOutput: wout.as_ref().map(|w| w.as_ptr()).unwrap_or(null()),
            lpszDatatype: null(),
            fwType: 0,
        };
        // SAFETY: the DC is valid. `info` and its strings live for the call.
        if unsafe { StartDocW(dev.dc, &info) } <= 0 {
            return Err(gdi_error("StartDocW"));
        }
        // SAFETY: the DC is valid.
        unsafe {
            SetBkMode(dev.dc, TRANSPARENT as i32);
            SetTextColor(dev.dc, 0);
        }
        let mut result = Ok(());
        for p in pages {
            // SAFETY: a document is open on the DC.
            if unsafe { StartPage(dev.dc) } <= 0 {
                result = Err(gdi_error("StartPage"));
                break;
            }
            for op in &p.ops {
                dev.draw(op, &mut keep);
            }
            // SAFETY: a page is open on the DC.
            if unsafe { EndPage(dev.dc) } <= 0 {
                result = Err(gdi_error("EndPage"));
                break;
            }
        }
        match result {
            Ok(()) => {
                // SAFETY: a document is open on the DC.
                if unsafe { EndDoc(dev.dc) } <= 0 {
                    return Err(gdi_error("EndDoc"));
                }
            }
            Err(e) => {
                // SAFETY: a document is open on the DC.
                unsafe {
                    AbortDoc(dev.dc);
                }
                return Err(e);
            }
        }
        // Fonts are selected into the DC. Delete the DC first, then the fonts.
        drop(dc);
        drop(keep);
        Ok(paper)
    }
}
