//! Explicit, bounded local snapshots. No Office automation, shell preview handlers,
//! external relationships, files on disk besides the original, or background cache.
mod office;
mod window;

use crate::image::{self, Pixels};
use smooth_core::i18n::tr;
use std::io::Read;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::core::{Error, Result, HSTRING};
use windows::Data::Pdf::{PdfDocument, PdfPage};
use windows::Storage::Streams::{DataWriter, InMemoryRandomAccessStream};
use windows::Win32::Foundation::{E_FAIL, HANDLE};
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION, MB_SETFOREGROUND};

const MAX_BYTES: u64 = 24 * 1024 * 1024;
const MAX_TEXT: usize = 96 * 1024;
const SCALE: u32 = 1600;
static OPEN: AtomicBool = AtomicBool::new(false);
fn invalid() -> Error {
    E_FAIL.into()
}

enum View {
    Text(String),
    Bitmap(Pixels),
}

/// Run on a COM-initialized worker thread. The desktop thread never waits on a parser.
pub fn show(path: &str) {
    if OPEN.swap(true, Ordering::AcqRel) {
        window::activate();
        return;
    }
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            OPEN.store(false, Ordering::Release);
        }
    }
    let _reset = Reset;
    let failure = if crate::file_usage::validate(path).is_err() {
        tr("Choose a regular file on a local fixed drive.")
    } else {
        let title = Path::new(path).file_name().and_then(|s| s.to_str()).unwrap_or_default();
        if snapshot(path).and_then(|view| window::display(title, view)).is_ok() {
            return;
        }
        tr("Preview unavailable. Unsupported, protected, unreadable or too large.")
    };
    unsafe {
        MessageBoxW(None, &HSTRING::from(failure), &HSTRING::from(tr("Quick preview")), MB_ICONINFORMATION | MB_SETFOREGROUND);
    }
}

fn snapshot(path: &str) -> Result<View> {
    let ext = Path::new(path).extension().and_then(|s| s.to_str()).ok_or_else(invalid)?.to_ascii_lowercase();
    let text = matches!(
        ext.as_str(),
        "txt"
            | "log"
            | "md"
            | "csv"
            | "tsv"
            | "json"
            | "toml"
            | "ini"
            | "xml"
            | "yaml"
            | "yml"
            | "rs"
            | "py"
            | "js"
            | "ts"
            | "html"
            | "css"
            | "sql"
            | "tex"
            | "bas"
            | "vbs"
            | "ps1"
            | "c"
            | "cpp"
            | "h"
            | "java"
    );
    if !text && !matches!(ext.as_str(), "docx" | "docm" | "xlsx" | "xlsm" | "pdf" | "jpeg" | "jpg" | "png" | "gif" | "bmp" | "tif" | "tiff" | "ico") {
        return Err(invalid());
    }
    let f = std::fs::OpenOptions::new().read(true).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0).open(path).map_err(|_| invalid())?;
    let meta = f.metadata().map_err(|_| invalid())?;
    if !meta.is_file()
        || meta.file_attributes() & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS | FILE_ATTRIBUTE_RECALL_ON_OPEN).0 != 0
        || (!text && meta.len() > MAX_BYTES)
    {
        return Err(invalid());
    }
    // Check the handle as well as the path in case an ancestor changed after validation.
    let mut buf = vec![0u16; 32768];
    let n = unsafe { GetFinalPathNameByHandleW(HANDLE(f.as_raw_handle()), &mut buf, FILE_NAME_NORMALIZED) } as usize;
    let final_path = String::from_utf16(buf.get(..n).ok_or_else(invalid)?).map_err(|_| invalid())?;
    if !final_path.strip_prefix(r"\\?\").is_some_and(|s| s.eq_ignore_ascii_case(path)) {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    f.take(if text { MAX_TEXT as u64 } else { MAX_BYTES + 1 }).read_to_end(&mut bytes).map_err(|_| invalid())?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_BYTES {
        return Err(invalid());
    }
    if text {
        return Ok(View::Text(plain(&bytes)?));
    }
    match ext.as_str() {
        "xlsx" | "xlsm" | "docx" | "docm" => Ok(View::Text(office::excerpt(&bytes, ext.starts_with("xl"))?)),
        "pdf" => Ok(View::Bitmap(pdf(&bytes)?)),
        _ => Ok(View::Bitmap(bitmap(&bytes)?)),
    }
}

fn plain(bytes: &[u8]) -> Result<String> {
    let text = if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        let little = bytes[0] == 0xff;
        let units = bytes[2..].as_chunks::<2>().0.iter().map(|b| if little { u16::from_le_bytes(*b) } else { u16::from_be_bytes(*b) }).collect::<Vec<_>>();
        String::from_utf16_lossy(&units)
    } else {
        let src = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
        match std::str::from_utf8(src) {
            Ok(s) => s.to_owned(),
            Err(e) if e.error_len().is_none() => std::str::from_utf8(&src[..e.valid_up_to()]).map_err(|_| invalid())?.to_owned(),
            Err(_) => return Err(invalid()),
        }
    };
    if text.contains('\0') || text.trim().is_empty() {
        return Err(invalid());
    }
    Ok(text)
}

fn pdf(bytes: &[u8]) -> Result<Pixels> {
    let stream = InMemoryRandomAccessStream::new()?;
    let writer = DataWriter::CreateDataWriter(&stream.GetOutputStreamAt(0)?)?;
    writer.WriteBytes(bytes)?;
    writer.StoreAsync()?.join()?;
    writer.DetachStream()?;
    stream.Seek(0)?;
    let doc = PdfDocument::LoadFromStreamAsync(&stream)?.join()?;
    if doc.IsPasswordProtected()? {
        return Err(invalid());
    }
    let page = doc.GetPage(0)?;
    let size = page.Size()?;
    if ![size.Width, size.Height].iter().all(|v| v.is_finite() && *v > 0.0) {
        return Err(invalid());
    }
    let result = render_page(&page, size.Width, size.Height);
    page.Close()?;
    result
}

// Use the same software rendering path as the desktop. The default WinRT
// PDF renderer can race the native display driver at exit when adapter
// counters are in use. No hardware context, temporary image or encoder.
fn render_page(page: &PdfPage, width: f32, height: f32) -> Result<Pixels> {
    use windows::core::Interface;
    use windows::Win32::Foundation::{HMODULE, POINT};
    use windows::Win32::Graphics::Direct2D::Common::{D2D_COLOR_F, D2D_RECT_F};
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;
    use windows::Win32::Graphics::Direct3D11::*;
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
    use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGISurface};
    use windows::Win32::System::WinRT::Pdf::{PdfCreateRenderer, PDF_RENDER_PARAMS};

    let longest = width.max(height);
    let dimension = |n: f32| ((n / longest * SCALE as f32).round() as u32).clamp(1, SCALE);
    let (w, h) = (dimension(width), dimension(height));
    let params = PDF_RENDER_PARAMS {
        SourceRect: D2D_RECT_F { left: 0.0, top: 0.0, right: width, bottom: height },
        DestinationWidth: w,
        DestinationHeight: h,
        BackgroundColor: D2D_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 1.0 },
        IgnoreHighContrast: false,
    };
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        BindFlags: (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32,
        ..Default::default()
    };
    let row = w as usize * 4;
    let mut bgra = vec![0; row * h as usize];
    unsafe {
        let mut device = None;
        D3D11CreateDevice(None, D3D_DRIVER_TYPE_WARP, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut device), None, None)?;
        let device = device.ok_or_else(invalid)?;
        let context = device.GetImmediateContext()?;
        let renderer = PdfCreateRenderer(&device.cast::<IDXGIDevice>()?)?;
        let texture = |d: &D3D11_TEXTURE2D_DESC| -> Result<ID3D11Texture2D> {
            let mut t = None;
            device.CreateTexture2D(d, None, Some(&mut t))?;
            t.ok_or_else(invalid)
        };
        let target = texture(&desc)?;
        renderer.RenderPageToSurface(page, &target.cast::<IDXGISurface>()?, POINT::default(), Some(&params))?;
        let read = texture(&D3D11_TEXTURE2D_DESC { Usage: D3D11_USAGE_STAGING, BindFlags: 0, CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32, ..desc })?;
        context.CopyResource(&read, &target);
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        context.Map(&read, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
        let stride = map.RowPitch as usize;
        if map.pData.is_null() || stride < row || stride > isize::MAX as usize / h as usize {
            context.Unmap(&read, 0);
            return Err(invalid());
        }
        // A mapped row can have padding. Copy only the requested BGRA pixels.
        for (y, line) in bgra.chunks_exact_mut(row).enumerate() {
            line.copy_from_slice(std::slice::from_raw_parts(map.pData.cast::<u8>().add(y * stride), row));
        }
        context.Unmap(&read, 0);
    }
    Ok(Pixels { w, h, bgra })
}

fn bitmap(bytes: &[u8]) -> Result<Pixels> {
    use windows::Win32::Graphics::Imaging::*;
    // Bind the Windows built-in codec directly. Don't discover or run installed preview plugins.
    let class = match bytes {
        [0x89, b'P', b'N', b'G', ..] => CLSID_WICPngDecoder,
        [0xff, 0xd8, 0xff, ..] => CLSID_WICJpegDecoder,
        [b'G', b'I', b'F', b'8', ..] => CLSID_WICGifDecoder,
        [b'B', b'M', ..] => CLSID_WICBmpDecoder,
        [b'I', b'I', 42, 0, ..] | [b'M', b'M', 0, 42, ..] => CLSID_WICTiffDecoder,
        [0, 0, 1, 0, ..] => CLSID_WICIcoDecoder,
        _ => return Err(invalid()),
    };
    use windows::core::Interface;
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    unsafe {
        let factory = image::wic()?;
        let stream = factory.CreateStream()?;
        stream.InitializeFromMemory(bytes)?;
        let decoder: IWICBitmapDecoder = CoCreateInstance(&class, None, CLSCTX_INPROC_SERVER)?;
        decoder.Initialize(&stream, WICDecodeMetadataCacheOnDemand)?;
        let mut src: IWICBitmapSource = decoder.GetFrame(0)?.cast()?;
        let (mut w, mut h) = (0, 0);
        src.GetSize(&mut w, &mut h)?;
        if w == 0 || h == 0 || w.max(h) > 32768 || u64::from(w) * u64::from(h) > 40_000_000 {
            return Err(invalid());
        }
        if w.max(h) > SCALE {
            let d = w.max(h);
            w = (w * SCALE / d).max(1);
            h = (h * SCALE / d).max(1);
            let scaler = factory.CreateBitmapScaler()?;
            scaler.Initialize(&src, w, h, WICBitmapInterpolationModeFant)?;
            src = scaler.cast()?;
        }
        let cv = factory.CreateFormatConverter()?;
        cv.Initialize(&src, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0., WICBitmapPaletteTypeCustom)?;
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        cv.CopyPixels(std::ptr::null(), w * 4, &mut bgra)?;
        for pixel in bgra.as_chunks_mut::<4>().0 {
            let white = 255 - pixel[3];
            for c in &mut pixel[..3] {
                *c = c.saturating_add(white);
            }
        }
        Ok(Pixels { w, h, bgra })
    }
}
#[cfg(test)]
mod tests;
