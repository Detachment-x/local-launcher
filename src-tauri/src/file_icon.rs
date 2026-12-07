//! Real file/folder icons for result rows (Windows only).
//!
//! Uses `SHGetFileInfo` to get the system icon for a path, reads its
//! pixels, composites over white (our UI is light), and returns a
//! PNG as a data URL. Results are cached per path.
//! Non-Windows builds return None (no icon).

#[cfg(windows)]
mod win {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};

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

    /// Minimal PNG encoder: 8-bit RGBA, filter 0, image data stored
    /// in uncompressed deflate blocks inside a zlib stream. No
    /// compression crate needed; the output is a standard PNG any
    /// browser decodes.
    fn encode_png(width: u32, height: u32, rgba_scanlines: &[u8]) -> Vec<u8> {
        fn crc32(data: &[u8]) -> u32 {
            let mut crc = 0xffff_ffffu32;
            for &b in data {
                crc ^= b as u32;
                for _ in 0..8 {
                    crc = if crc & 1 != 0 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
                }
            }
            !crc
        }
        fn chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            out.extend_from_slice(tag);
            out.extend_from_slice(data);
            let mut crc_data = Vec::with_capacity(4 + data.len());
            crc_data.extend_from_slice(tag);
            crc_data.extend_from_slice(data);
            out.extend_from_slice(&crc32(&crc_data).to_be_bytes());
        }
        let mut out = Vec::new();
        out.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);
        let mut ihdr = Vec::with_capacity(13);
        ihdr.extend_from_slice(&width.to_be_bytes());
        ihdr.extend_from_slice(&height.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit, RGBA, deflate, filter 0, no interlace
        chunk(&mut out, b"IHDR", &ihdr);
        // zlib stream: header 0x78 0x01, then uncompressed deflate
        // blocks (max 65535 bytes each), then Adler-32.
        let mut z = vec![0x78u8, 0x01];
        // Adler-32 of the raw scanline bytes.
        let (mut s1, mut s2): (u32, u32) = (1, 0);
        for &b in rgba_scanlines {
            s1 = (s1 + b as u32) % 65521;
            s2 = (s2 + s1) % 65521;
        }
        let adler = (s2 << 16) | s1;
        let mut rest = rgba_scanlines;
        loop {
            let take = rest.len().min(65535);
            let last = take == rest.len();
            // BFINAL in low bit, BTYPE 00 (uncompressed) in next bits.
            z.push(if last { 1 } else { 0 });
            let len = take as u16;
            z.extend_from_slice(&len.to_le_bytes());
            z.extend_from_slice(&(!len).to_le_bytes());
            z.extend_from_slice(&rest[..take]);
            rest = &rest[take..];
            if last {
                break;
            }
        }
        z.extend_from_slice(&adler.to_be_bytes());
        chunk(&mut out, b"IDAT", &z);
        chunk(&mut out, b"IEND", &[]);
        out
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
                // Build a PNG (RGBA, filter 0 per scanline) with the
                // pixel data stored in uncompressed deflate blocks, so
                // no compression crate is needed. PNG is used instead
                // of BMP because WebView2 reliably decodes PNG data
                // URLs; BMP data URLs rendered as broken images.
                // Composite over white so transparency looks right on
                // our light UI. `px` is top-down BGRA from GetDIBits.
                let mut raw = Vec::with_capacity((h * (1 + w * 4)) as usize);
                for y in 0..h {
                    raw.push(0u8); // filter: none
                    for x in 0..w {
                        let i = ((y * w + x) * 4) as usize;
                        let b = px[i] as f32;
                        let g = px[i + 1] as f32;
                        let r = px[i + 2] as f32;
                        let a = px[i + 3] as f32 / 255.0;
                        raw.push((r * a + 255.0 * (1.0 - a)) as u8);
                        raw.push((g * a + 255.0 * (1.0 - a)) as u8);
                        raw.push((b * a + 255.0 * (1.0 - a)) as u8);
                        raw.push(255u8);
                    }
                }
                let png = encode_png(w as u32, h as u32, &raw);
                Some(format!("data:image/png;base64,{}", base64(&png)))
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
