use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;

use serde::Deserialize;
use windows::core::{GUID, HSTRING, PCWSTR};
use windows::Foundation::Size;
use windows::Management::Deployment::PackageManager;
use windows::Storage::Streams::DataReader;
use windows::Win32::Graphics::Gdi::{
    DeleteObject, GetDC, GetDIBits, ReleaseDC, BITMAPINFO, BI_RGB, DIB_RGB_COLORS,
};
use windows::Win32::Graphics::GdiPlus::{
    GdipCreateBitmapFromScan0, GdipDisposeImage, GdipSaveImageToStream, GdiplusStartup,
    GdiplusStartupInput, GpImage, Status,
};
use windows::Win32::System::Com::{
    CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, STATFLAG_NONAME, STATSTG,
    STREAM_SEEK_SET,
};
use windows::Win32::UI::Shell::{SHCreateMemStream, SHDefExtractIconW};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};

use super::IconSource;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IconQuery {
    pub id: String,
    pub source: IconSource,
}

pub fn load(items: Vec<IconQuery>) -> Result<HashMap<String, String>, String> {
    let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let mut manager: Option<PackageManager> = None;
    let mut out = HashMap::new();
    for item in items {
        let uri = match &item.source {
            IconSource::File { path, index } => file_icon(path, *index),
            IconSource::Package { full_name } => package_logo(&mut manager, full_name),
        };
        if let Some(uri) = uri {
            out.insert(item.id, uri);
        }
    }
    drop(manager);
    if com.is_ok() {
        unsafe { CoUninitialize() };
    }
    Ok(out)
}

fn file_icon(path: &str, index: i32) -> Option<String> {
    let path = crate::registry::expand_env(path.trim().trim_matches('"'));
    if !std::path::Path::new(&path).is_file() {
        return None;
    }
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    let mut icon = HICON::default();
    let hr = unsafe {
        SHDefExtractIconW(PCWSTR(wide.as_ptr()), index, 0, Some(&mut icon), None, 64)
    };
    if hr.is_err() || icon.is_invalid() {
        return None;
    }
    let png = icon_to_png(icon);
    unsafe {
        let _ = DestroyIcon(icon);
    }
    png.map(|bytes| format!("data:image/png;base64,{}", base64(&bytes)))
}

fn icon_to_png(icon: HICON) -> Option<Vec<u8>> {
    unsafe {
        let mut info = ICONINFO::default();
        GetIconInfo(icon, &mut info).ok()?;
        let pixels = read_bgra(&info);
        let _ = DeleteObject(info.hbmColor.into());
        let _ = DeleteObject(info.hbmMask.into());
        let (width, height, bgra) = pixels?;
        encode_png(width, height, &bgra)
    }
}

/// Lit le bitmap couleur d'une icône en BGRA 32 bits, en reconstruisant
/// l'alpha depuis le masque quand le bitmap n'en porte pas.
unsafe fn read_bgra(info: &ICONINFO) -> Option<(i32, i32, Vec<u8>)> {
    if info.hbmColor.is_invalid() {
        return None;
    }
    let hdc = GetDC(None);
    let result = (|| {
        let mut bi = BITMAPINFO::default();
        bi.bmiHeader.biSize = std::mem::size_of_val(&bi.bmiHeader) as u32;
        if GetDIBits(hdc, info.hbmColor, 0, 0, None, &mut bi, DIB_RGB_COLORS) == 0 {
            return None;
        }
        let width = bi.bmiHeader.biWidth;
        let height = bi.bmiHeader.biHeight.abs();
        if !(1..=512).contains(&width) || !(1..=512).contains(&height) {
            return None;
        }

        bi.bmiHeader.biBitCount = 32;
        bi.bmiHeader.biCompression = BI_RGB.0;
        bi.bmiHeader.biHeight = -height;
        bi.bmiHeader.biSizeImage = 0;
        let mut bgra = vec![0u8; (width * height * 4) as usize];
        let copied = GetDIBits(
            hdc,
            info.hbmColor,
            0,
            height as u32,
            Some(bgra.as_mut_ptr() as *mut c_void),
            &mut bi,
            DIB_RGB_COLORS,
        );
        if copied == 0 {
            return None;
        }

        if bgra.as_chunks::<4>().0.iter().all(|px| px[3] == 0) {
            let mut mask_bi = BITMAPINFO { bmiHeader: bi.bmiHeader, ..Default::default() };
            let mut mask = vec![0u8; bgra.len()];
            let ok = GetDIBits(
                hdc,
                info.hbmMask,
                0,
                height as u32,
                Some(mask.as_mut_ptr() as *mut c_void),
                &mut mask_bi,
                DIB_RGB_COLORS,
            );
            for (px, m) in bgra.as_chunks_mut::<4>().0.iter_mut().zip(mask.as_chunks::<4>().0) {
                px[3] = if ok != 0 && m[0] != 0 { 0 } else { 255 };
            }
        }
        Some((width, height, bgra))
    })();
    ReleaseDC(None, hdc);
    result
}

fn encode_png(width: i32, height: i32, bgra: &[u8]) -> Option<Vec<u8>> {
    gdiplus_ready()?;
    const PIXEL_FORMAT_32BPP_ARGB: i32 = 0x0026200A;
    const PNG_ENCODER: GUID = GUID::from_u128(0x557cf406_1a04_11d3_9a73_0000f81ef32e);
    unsafe {
        let mut bitmap = std::ptr::null_mut();
        let status = GdipCreateBitmapFromScan0(
            width,
            height,
            width * 4,
            PIXEL_FORMAT_32BPP_ARGB,
            Some(bgra.as_ptr()),
            &mut bitmap,
        );
        if status != Status(0) || bitmap.is_null() {
            return None;
        }
        let image = bitmap as *mut GpImage;
        let stream = SHCreateMemStream(None)?;
        let status = GdipSaveImageToStream(image, &stream, &PNG_ENCODER, std::ptr::null());
        GdipDisposeImage(image);
        if status != Status(0) {
            return None;
        }

        stream.Seek(0, STREAM_SEEK_SET, None).ok()?;
        let mut stat = STATSTG::default();
        stream.Stat(&mut stat, STATFLAG_NONAME).ok()?;
        let size = stat.cbSize as usize;
        if size == 0 {
            return None;
        }
        let mut bytes = vec![0u8; size];
        let mut read = 0u32;
        if stream
            .Read(bytes.as_mut_ptr() as *mut c_void, size as u32, Some(&mut read))
            .is_err()
            || read == 0
        {
            return None;
        }
        bytes.truncate(read as usize);
        Some(bytes)
    }
}

fn gdiplus_ready() -> Option<()> {
    static STARTED: OnceLock<bool> = OnceLock::new();
    let ok = *STARTED.get_or_init(|| {
        let input = GdiplusStartupInput {
            GdiplusVersion: 1,
            ..Default::default()
        };
        let mut token = 0usize;
        unsafe { GdiplusStartup(&mut token, &input, std::ptr::null_mut()) == Status(0) }
    });
    ok.then_some(())
}

fn package_logo(manager: &mut Option<PackageManager>, full_name: &str) -> Option<String> {
    if manager.is_none() {
        *manager = PackageManager::new().ok();
    }
    let package = manager
        .as_ref()?
        .FindPackageByUserSecurityIdPackageFullName(&HSTRING::new(), &HSTRING::from(full_name))
        .ok()?;
    let logo = package
        .GetLogoAsRandomAccessStreamReference(Size { Width: 64.0, Height: 64.0 })
        .ok()?;
    let stream = logo.OpenReadAsync().ok()?.get().ok()?;
    let size = stream.Size().ok()?;
    if size == 0 || size > 4_000_000 {
        return None;
    }
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0).ok()?).ok()?;
    reader.LoadAsync(size as u32).ok()?.get().ok()?;
    let mut bytes = vec![0u8; size as usize];
    reader.ReadBytes(&mut bytes).ok()?;
    let mime = stream
        .ContentType()
        .map(|h| h.to_string())
        .ok()
        .filter(|m| m.starts_with("image/"))
        .unwrap_or_else(|| "image/png".to_string());
    Some(format!("data:{mime};base64,{}", base64(&bytes)))
}

fn base64(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = u32::from_be_bytes([
            0,
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ]);
        out.push(TABLE[(n >> 18 & 63) as usize] as char);
        out.push(TABLE[(n >> 12 & 63) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[(n >> 6 & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(n & 63) as usize] as char } else { '=' });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extraction_png_reelle() {
        let _serial = crate::testlock::serial();
        let queries = vec![
            IconQuery {
                id: "dll".into(),
                source: IconSource::File { path: r"C:\Windows\System32\shell32.dll".into(), index: 0 },
            },
            IconQuery {
                id: "exe".into(),
                source: IconSource::File { path: r"C:\Windows\explorer.exe".into(), index: 0 },
            },
        ];
        let out = load(queries).unwrap();
        assert!(!out.is_empty(), "aucune icône extraite");
        for uri in out.values() {
            assert!(uri.starts_with("data:image/png;base64,"), "pas un data URI png");
            assert!(uri.len() > 200, "png suspicieusement vide");
        }
    }

    /// Bout en bout : les sources résolues pour l'inventaire réel donnent bien
    /// des images — preuve que le repli sur l'exécutable principal fonctionne,
    /// pas seulement le DisplayIcon.
    #[test]
    fn icones_des_programmes_installes() {
        let _serial = crate::testlock::serial();
        let inventory = crate::inventory::collect().unwrap();
        let sample: Vec<IconQuery> = inventory
            .programs
            .iter()
            .filter(|p| p.icon.is_some())
            .take(24)
            .map(|p| IconQuery { id: p.id.clone(), source: p.icon.clone().unwrap() })
            .collect();
        let asked = sample.len();
        assert!(asked > 0, "aucun programme n'a de source d'icône");
        let out = load(sample).unwrap();
        println!("icônes programmes : {} / {} extraites", out.len(), asked);
        for uri in out.values() {
            assert!(uri.starts_with("data:image/"), "pas un data URI image");
        }
        assert!(out.len() * 3 >= asked * 2, "plus d'un tiers des icônes échouent");
    }
}
