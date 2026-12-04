//! Real file/folder icons for result rows (Windows only).
//!
//! Uses `SHGetFileInfo` to get the system icon for a path, reads its
//! pixels, composites over white (our UI is light), and returns a
//! 24-bit BMP as a data URL. Chromium (WebView2) renders BMP data
//! URLs, so no image crate is needed. Results are cached per path.
//! Non-Windows builds return None (no icon).

#[cfg(windows)]
mod win {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};

    type HWND = isize;
    type HICON = isize;
    type HBITMAP = isize;
    type HDC = isize;
    type BOOL = i32;

    #[repr(C)]
    struct ShFileInfoW {
        h_icon: HICON,
        i_icon: i32,
        dw_attributes: u32,
        sz_display_name: [u16; 260],
        sz_type_name: [u16; 80],
    }

    #[repr(C)]
    struct IconInfo {
        f_icon: BOOL,
        x_hotspot: u32,
        y_hotspot: u32,
        hbm_mask: HBITMAP,
        hbm_color: HBITMAP,
    }

    #[repr(C)]
    struct Bitmap {
        bm_type: i32,
        bm_width: i32,
        bm_height: i32,
        bm_width_bytes: i32,
        bm_planes: u16,
        bm_bits_pixel: u16,
        bm_bits: *mut core::ffi::c_void,
    }

    #[repr(C)]
    struct BitmapInfoHeader {
        bi_size: u32,
        bi_width: i32,
        bi_height: i32,
        bi_planes: u16,
        bi_bit_count: u16,
        bi_compression: u32,
        bi_size_image: u32,
        bi_x_pels_per_meter: i32,
        bi_y_pels_per_meter: i32,
        bi_clr_used: u32,
        bi_clr_important: u32,
    }

    #[repr(C)]
    struct BitmapInfo {
        header: BitmapInfoHeader,
    }

    const SHGFI_ICON: u32 = 0x0000_0100;
    const SHGFI_SMALLICON: u32 = 0x0000_0001;
    const DIB_RGB_COLORS: u32 = 0;

    #[link(name = "shell32")]
    extern "system" {
        fn SHGetFileInfoW(
            psz_path: *const u16,
            dw_file_attributes: u32,
            psfi: *mut ShFileInfoW,
            cb_file_info: u32,
            u_flags: u32,
        ) -> usize;
    }

    #[link(name = "user32")]
    extern "system" {
        fn DestroyIcon(hicon: HICON) -> BOOL;
        fn GetIconInfo(hicon: HICON, piconinfo: *mut IconInfo) -> BOOL;
    }

    #[link(name = "gdi32")]
    extern "system" {
        fn GetObjectW(hgdiobj: isize, cb_buffer: i32, lpv_object: *mut core::ffi::c_void) -> i32;
        fn CreateCompatibleDC(hdc: HDC) -> HDC;
        fn DeleteDC(hdc: HDC) -> BOOL;
        fn DeleteObject(hobject: isize) -> BOOL;
        fn GetDIBits(
            hdc: HDC,
            hbmp: HBITMAP,
            u_start_scan: u32,
            c_scan_lines: u32,
            lpv_bits: *mut core::ffi::c_void,
            lpbmi: *mut BitmapInfo,
            u_usage: u32,
        ) -> i32;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    fn base64(data: &[u8]) -> String {
        let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
        for chunk in data.chunks(3) {
            let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
            let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
            out.push(B64[(n >> 18) as usize & 63] as char);
            out.push(B64[(n >> 12) as usize & 63] as char);
            out.push(if chunk.len() > 1 { B64[(n >> 6) as usize & 63] as char } else { '=' });
            out.push(if chunk.len() > 2 { B64[n as usize & 63] as char } else { '=' });
        }
        out
    }

    fn extract_uncached(path: &str) -> Option<String> {
        unsafe {
            let wpath = wide(path);
            let mut info = ShFileInfoW {
                h_icon: 0,
                i_icon: 0,
                dw_attributes: 0,
                sz_display_name: [0; 260],
                sz_type_name: [0; 80],
            };
            let got = SHGetFileInfoW(
                wpath.as_ptr(),
                0,
                &mut info as *mut ShFileInfoW,
                std::mem::size_of::<ShFileInfoW>() as u32,
                SHGFI_ICON | SHGFI_SMALLICON,
            );
            if got == 0 || info.h_icon == 0 {
                return None;
            }
            let hicon = info.h_icon;
            let result = (|| {
                let mut ii = IconInfo {
                    f_icon: 0,
                    x_hotspot: 0,
                    y_hotspot: 0,
                    hbm_mask: 0,
                    hbm_color: 0,
                };
                if GetIconInfo(hicon, &mut ii as *mut IconInfo) == 0 || ii.hbm_color == 0 {
                    return None;
                }
                let mut bm = Bitmap {
                    bm_type: 0,
                    bm_width: 0,
                    bm_height: 0,
                    bm_width_bytes: 0,
                    bm_planes: 0,
                    bm_bits_pixel: 0,
                    bm_bits: std::ptr::null_mut(),
                };
                if GetObjectW(
                    ii.hbm_color,
                    std::mem::size_of::<Bitmap>() as i32,
                    &mut bm as *mut Bitmap as *mut core::ffi::c_void,
                ) == 0
                {
                    let _ = DeleteObject(ii.hbm_mask);
                    let _ = DeleteObject(ii.hbm_color);
                    return None;
                }
                let (w, h) = (bm.bm_width, bm.bm_height);
                if w <= 0 || h <= 0 || w > 256 || h > 256 {
                    let _ = DeleteObject(ii.hbm_mask);
                    let _ = DeleteObject(ii.hbm_color);
                    return None;
                }
                let hdc = CreateCompatibleDC(0);
                if hdc == 0 {
                    let _ = DeleteObject(ii.hbm_mask);
                    let _ = DeleteObject(ii.hbm_color);
                    return None;
                }
                let mut bmi = BitmapInfo {
                    header: BitmapInfoHeader {
                        bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
                        bi_width: w,
                        // Negative height = top-down DIB, rows in order.
                        bi_height: -h,
                        bi_planes: 1,
                        bi_bit_count: 32,
                        bi_compression: 0,
                        bi_size_image: 0,
                        bi_x_pels_per_meter: 0,
                        bi_y_pels_per_meter: 0,
                        bi_clr_used: 0,
                        bi_clr_important: 0,
                    },
                };
                let mut px = vec![0u8; (w * h * 4) as usize];
                let lines = GetDIBits(
                    hdc,
                    ii.hbm_color,
                    0,
                    h as u32,
                    px.as_mut_ptr() as *mut core::ffi::c_void,
                    &mut bmi as *mut BitmapInfo,
                    DIB_RGB_COLORS,
                );
                let _ = DeleteDC(hdc);
                let _ = DeleteObject(ii.hbm_mask);
                let _ = DeleteObject(ii.hbm_color);
                if lines == 0 {
                    return None;
                }
                // Build a 24-bit BMP, compositing over white so
                // transparency looks right on our light UI.
                let row_bytes = ((w * 3 + 3) / 4 * 4) as usize;
                let mut bmp = Vec::with_capacity(54 + row_bytes * h as usize);
                let file_size = (54 + row_bytes * h as usize) as u32;
                bmp.extend_from_slice(b"BM");
                bmp.extend_from_slice(&file_size.to_le_bytes());
                bmp.extend_from_slice(&[0, 0, 0, 0]);
                bmp.extend_from_slice(&54u32.to_le_bytes());
                bmp.extend_from_slice(&40u32.to_le_bytes());
                bmp.extend_from_slice(&w.to_le_bytes());
                bmp.extend_from_slice(&h.to_le_bytes());
                bmp.extend_from_slice(&1u16.to_le_bytes());
                bmp.extend_from_slice(&24u16.to_le_bytes());
                bmp.extend_from_slice(&0u32.to_le_bytes());
                bmp.extend_from_slice(&((row_bytes * h as usize) as u32).to_le_bytes());
                bmp.extend_from_slice(&[0u8; 16]);
                // BMP rows are bottom-up.
                for y in (0..h).rev() {
                    for x in 0..w {
                        let i = ((y * w + x) * 4) as usize;
                        let b = px[i] as f32;
                        let g = px[i + 1] as f32;
                        let r = px[i + 2] as f32;
                        let a = px[i + 3] as f32 / 255.0;
                        bmp.push((b * a + 255.0 * (1.0 - a)) as u8);
                        bmp.push((g * a + 255.0 * (1.0 - a)) as u8);
                        bmp.push((r * a + 255.0 * (1.0 - a)) as u8);
                    }
                    for _ in 0..(row_bytes - (w * 3) as usize) {
                        bmp.push(0);
                    }
                }
                Some(format!("data:image/bmp;base64,{}", base64(&bmp)))
            })();
            let _ = DestroyIcon(hicon);
            result
        }
    }

    fn cache() -> &'static Mutex<HashMap<String, Option<String>>> {
        static CACHE: OnceLock<Mutex<HashMap<String, Option<String>>>> = OnceLock::new();
        CACHE.get_or_init(|| Mutex::new(HashMap::new()))
    }

    /// Data URL for the system icon of `path`, or None when unavailable.
    pub fn extract(path: &str) -> Option<String> {
        {
            let c = cache().lock().unwrap();
            if let Some(v) = c.get(path) {
                return v.clone();
            }
        }
        let v = extract_uncached(path);
        cache().lock().unwrap().insert(path.to_string(), v.clone());
        v
    }
}

#[cfg(windows)]
pub use win::extract;

/// Non-Windows builds have no system icons to extract.
#[cfg(not(windows))]
pub fn extract(_path: &str) -> Option<String> {
    None
}
