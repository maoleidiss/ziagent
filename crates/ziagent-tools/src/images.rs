use crate::workspace::Workspace;
use base64::Engine;
use flate2::{Compression, Crc, write::ZlibEncoder};
use std::{fmt, io::{self, Write as _}, path::Path};
use ziagent_core::message::{ImageMediaType, MimeType as _};

pub(crate) const MOST_BYTES: u64 = 5 * 1024 * 1024 / 4 * 3;
const MAX_RAW_BMP_READ_BYTES: u64 = 16 * 1024 * 1024;
const MAX_BMP_DIM: u32 = 16_384;
const MAX_BMP_PIXELS: u64 = 64_000_000;

const EXTENSIONS: [&str; 8] = ["png", "jpg", "jpeg", "gif", "webp", "bmp", "dib", "ico"];

pub fn is_image_path(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            EXTENSIONS
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
}

pub(crate) struct Image {
    pub bytes: Vec<u8>,

    pub media_type: ImageMediaType,
}

impl Image {
    pub fn base64(&self) -> String {
        base64::engine::general_purpose::STANDARD.encode(&self.bytes)
    }
}

#[derive(Debug)]
pub(crate) enum NoImage {
    Read(io::Error),

    Other,

    TooLarge(u64),
}

impl fmt::Display for NoImage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(failure) => write!(formatter, "{failure}"),
            Self::Other => write!(formatter, "it is not a PNG, JPEG, GIF, WebP or BMP image"),
            Self::TooLarge(size) => write!(
                formatter,
                "it is an image of {} KB, more than the {} KB a provider takes",
                size.div_ceil(1024),
                MOST_BYTES / 1024
            ),
        }
    }
}

pub fn parse_image_media_type(raw: &str) -> Option<ImageMediaType> {
    let clean = raw.trim().to_ascii_lowercase();
    ImageMediaType::from_mime_type(&clean).or_else(|| match clean.as_str() {
        "png" | "image/x-png" => Some(ImageMediaType::PNG),
        "jpg" | "jpeg" | "image/jpg" | "image/pjpeg" => Some(ImageMediaType::JPEG),
        "webp" => Some(ImageMediaType::WEBP),
        "gif" => Some(ImageMediaType::GIF),
        "heic" => Some(ImageMediaType::HEIC),
        "heif" => Some(ImageMediaType::HEIF),
        _ => None,
    })
}

fn is_bmp_mime(raw: Option<&str>) -> bool {
    raw.is_some_and(|s| {
        matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "bmp" | "dib" | "image/bmp" | "image/x-ms-bmp" | "image/x-bmp" | "image/dib"
        )
    })
}

fn looks_like_bmp_or_dib(bytes: &[u8], declared_mime: Option<&str>) -> bool {
    (bytes.len() >= 26 && &bytes[..2] == b"BM")
        || (is_bmp_mime(declared_mime)
            && bytes.len() >= 40
            && matches!(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]), 12 | 40 | 52 | 56 | 108 | 124))
}

fn looks_like_ico(bytes: &[u8]) -> bool {
    bytes.len() >= 22 && bytes[0..4] == [0, 0, 1, 0]
}

fn sniff_heic_heif(bytes: &[u8]) -> Option<ImageMediaType> {
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        let brand = &bytes[8..12];
        if matches!(brand, b"heic" | b"heix" | b"hevc" | b"hevx") {
            return Some(ImageMediaType::HEIC);
        }
        if matches!(brand, b"mif1" | b"msf1" | b"heif") {
            return Some(ImageMediaType::HEIF);
        }
    }
    None
}

pub fn ico_to_png(bytes: &[u8]) -> Result<Vec<u8>, String> {
    if !looks_like_ico(bytes) {
        return Err("ICO 文件头无效".to_owned());
    }
    let count = u16::from_le_bytes([bytes[4], bytes[5]]) as usize;
    let mut best_png: Option<&[u8]> = None;
    let mut best_dib: Option<&[u8]> = None;
    let mut best_area = 0u32;
    for i in 0..count.min(64) {
        let off = 6 + i * 16;
        if off + 16 > bytes.len() {
            break;
        }
        let w = if bytes[off] == 0 { 256 } else { bytes[off] as u32 };
        let h = if bytes[off + 1] == 0 { 256 } else { bytes[off + 1] as u32 };
        let size = u32::from_le_bytes([bytes[off + 8], bytes[off + 9], bytes[off + 10], bytes[off + 11]]) as usize;
        let data_off = u32::from_le_bytes([bytes[off + 12], bytes[off + 13], bytes[off + 14], bytes[off + 15]]) as usize;
        let Some(slice) = bytes.get(data_off..data_off.saturating_add(size)) else {
            continue;
        };
        let area = w * h;
        if slice.starts_with(b"\x89PNG\r\n\x1a\n") {
            if area >= best_area {
                best_area = area;
                best_png = Some(slice);
            }
        } else if slice.len() >= 40 && best_png.is_none() && area >= best_area {
            best_area = area;
            best_dib = Some(slice);
        }
    }
    if let Some(png) = best_png {
        return Ok(png.to_vec());
    }
    if let Some(dib) = best_dib {
        // ICO 内嵌 DIB 高度为双倍（含 AND 掩码），修正为正高度视图供 bmp_to_png 复用。
        let mut patched = dib.to_vec();
        let h_raw = i32::from_le_bytes([patched[8], patched[9], patched[10], patched[11]]);
        if h_raw > 1 {
            patched[8..12].copy_from_slice(&(h_raw / 2).to_le_bytes());
        }
        return bmp_to_png(&patched);
    }
    Err("ICO 内无有效图像帧".to_owned())
}

pub fn normalize_image_bytes(
    declared_mime: Option<&str>,
    bytes: Vec<u8>,
) -> Result<(ImageMediaType, Vec<u8>), String> {
    if bytes.is_empty() {
        return Err("图片数据为空".to_owned());
    }
    if let Some(sniffed) = ImageMediaType::sniff(&bytes) {
        return Ok((sniffed, bytes));
    }
    if looks_like_bmp_or_dib(&bytes, declared_mime) {
        let png = bmp_to_png(&bytes)?;
        return Ok((ImageMediaType::PNG, png));
    }
    if looks_like_ico(&bytes) {
        let png = ico_to_png(&bytes)?;
        return Ok((ImageMediaType::PNG, png));
    }
    if let Some(mt) = sniff_heic_heif(&bytes) {
        return Ok((mt, bytes));
    }
    if let Some(raw) = declared_mime
        && let Some(mt) = parse_image_media_type(raw)
        && matches!(mt, ImageMediaType::HEIC | ImageMediaType::HEIF)
    {
        return Ok((mt, bytes));
    }
    let label = declared_mime.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("unknown");
    Err(format!("unsupported image format: {label}"))
}

pub fn bmp_to_png(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let (dib, px_off_hint) = if bytes.starts_with(b"BM") {
        if bytes.len() < 26 {
            return Err("BMP 文件头不完整".to_owned());
        }
        let off = u32::from_le_bytes([bytes[10], bytes[11], bytes[12], bytes[13]]) as usize;
        (&bytes[14..], Some(off))
    } else {
        (bytes, None)
    };
    if dib.len() < 12 {
        return Err("BMP DIB 头不完整".to_owned());
    }
    let dib_size = u32::from_le_bytes([dib[0], dib[1], dib[2], dib[3]]) as usize;
    let (w, h, top_down, bpp, comp, clr_used, extra_masks, r_m, g_m, b_m, a_m) = if dib_size == 12 {
        let w = u16::from_le_bytes([dib[4], dib[5]]) as u32;
        let h = u16::from_le_bytes([dib[6], dib[7]]) as u32;
        let bpp = u16::from_le_bytes([dib[10], dib[11]]);
        (w, h, false, bpp, 0u32, 0u32, 0usize, 0x00FF_0000u32, 0x0000_FF00u32, 0x0000_00FFu32, 0u32)
    } else {
        if dib_size < 40 || dib.len() < dib_size {
            return Err("不支持的 BMP DIB 头大小".to_owned());
        }
        let w_i = i32::from_le_bytes([dib[4], dib[5], dib[6], dib[7]]);
        let h_i = i32::from_le_bytes([dib[8], dib[9], dib[10], dib[11]]);
        if w_i <= 0 || h_i == 0 {
            return Err("BMP 图片尺寸无效".to_owned());
        }
        let bpp = u16::from_le_bytes([dib[14], dib[15]]);
        let comp = u32::from_le_bytes([dib[16], dib[17], dib[18], dib[19]]);
        let clr_used = u32::from_le_bytes([dib[32], dib[33], dib[34], dib[35]]);
        let extra = if dib_size == 40 && (comp == 3 || comp == 6) {
            if comp == 6 { 16 } else { 12 }
        } else {
            0
        };
        if dib.len() < dib_size + extra {
            return Err("BMP 掩码数据不完整".to_owned());
        }
        let has_masks = (comp == 3 || comp == 6) && (bpp == 16 || bpp == 32) && dib.len() >= 52;
        let (r_m, g_m, b_m, a_m) = if has_masks {
            let r = u32::from_le_bytes([dib[40], dib[41], dib[42], dib[43]]);
            let g = u32::from_le_bytes([dib[44], dib[45], dib[46], dib[47]]);
            let b = u32::from_le_bytes([dib[48], dib[49], dib[50], dib[51]]);
            let a = if dib_size >= 56 || comp == 6 {
                u32::from_le_bytes([dib[52], dib[53], dib[54], dib[55]])
            } else {
                0
            };
            if r == 0 && g == 0 && b == 0 {
                if bpp == 16 { (0x7C00, 0x03E0, 0x001F, 0) } else { (0x00FF_0000, 0x0000_FF00, 0x0000_00FF, a) }
            } else {
                (r, g, b, a)
            }
        } else if bpp == 16 {
            (0x7C00, 0x03E0, 0x001F, 0)
        } else {
            (0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0)
        };
        (w_i as u32, h_i.unsigned_abs(), h_i < 0, bpp, comp, clr_used, extra, r_m, g_m, b_m, a_m)
    };
    if w == 0 || h == 0 || w > MAX_BMP_DIM || h > MAX_BMP_DIM || u64::from(w) * u64::from(h) > MAX_BMP_PIXELS {
        return Err("BMP 图片尺寸超出允许上限".to_owned());
    }
    if !matches!(bpp, 1 | 4 | 8 | 16 | 24 | 32) {
        return Err(format!("不支持的 BMP 色深：{bpp} bpp"));
    }
    if !(comp == 0 || ((comp == 3 || comp == 6) && (bpp == 16 || bpp == 32))) {
        return Err(format!("不支持的 BMP 压缩格式：{comp}"));
    }

    let palette_entries = if bpp <= 8 {
        if clr_used > 0 { (clr_used as usize).min(1 << bpp) } else { 1 << bpp }
    } else {
        0
    };
    let palette_entry_bytes = if dib_size == 12 { 3 } else { 4 };
    let palette_off = dib_size + extra_masks;
    let palette_bytes = palette_entries * palette_entry_bytes;
    let header_total = (if px_off_hint.is_some() { 14 } else { 0 }) + palette_off + palette_bytes;
    if bytes.len() < header_total {
        return Err("BMP 调色板数据不完整".to_owned());
    }
    let palette = &dib[palette_off..palette_off + palette_bytes];
    let px_off = px_off_hint.filter(|&o| o >= header_total && o < bytes.len()).unwrap_or(header_total);
    let stride = ((w as usize * bpp as usize + 31) / 32) * 4;
    let pixels = bytes.get(px_off..).ok_or_else(|| "BMP 像素数据越界".to_owned())?;
    if pixels.len() < stride * (h as usize) {
        return Err("BMP 像素数据不完整".to_owned());
    }

    let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
    let mut saw_nonzero_alpha = false;
    for dst_y in 0..h as usize {
        let src_y = if top_down { dst_y } else { h as usize - 1 - dst_y };
        let row = &pixels[src_y * stride..(src_y + 1) * stride];
        let out_row = &mut rgba[dst_y * (w as usize) * 4..(dst_y + 1) * (w as usize) * 4];
        match bpp {
            1 | 4 | 8 => {
                let shift_base = 8 - bpp as usize;
                let mask = (1u8 << bpp) - 1;
                let ppb = 8 / bpp as usize;
                for x in 0..w as usize {
                    let byte = row[x / ppb];
                    let shift = shift_base - (x % ppb) * (bpp as usize);
                    let idx = ((byte >> shift) & mask) as usize;
                    let p_off = idx * palette_entry_bytes;
                    let dst = &mut out_row[x * 4..x * 4 + 4];
                    if p_off + 2 < palette.len() {
                        dst[0] = palette[p_off + 2];
                        dst[1] = palette[p_off + 1];
                        dst[2] = palette[p_off];
                    }
                    dst[3] = 255;
                }
            }
            16 => {
                for x in 0..w as usize {
                    let v = u16::from_le_bytes([row[x * 2], row[x * 2 + 1]]) as u32;
                    let a = if a_m != 0 { extract_channel(v, a_m) } else { 255 };
                    if a_m != 0 && a != 0 {
                        saw_nonzero_alpha = true;
                    }
                    let dst = &mut out_row[x * 4..x * 4 + 4];
                    dst[0] = extract_channel(v, r_m);
                    dst[1] = extract_channel(v, g_m);
                    dst[2] = extract_channel(v, b_m);
                    dst[3] = a;
                }
            }
            24 => {
                for x in 0..w as usize {
                    let dst = &mut out_row[x * 4..x * 4 + 4];
                    dst[0] = row[x * 3 + 2];
                    dst[1] = row[x * 3 + 1];
                    dst[2] = row[x * 3];
                    dst[3] = 255;
                }
            }
            32 => {
                for x in 0..w as usize {
                    let v = u32::from_le_bytes([row[x * 4], row[x * 4 + 1], row[x * 4 + 2], row[x * 4 + 3]]);
                    let a = if a_m != 0 { extract_channel(v, a_m) } else { 255 };
                    if a_m != 0 && a != 0 {
                        saw_nonzero_alpha = true;
                    }
                    let dst = &mut out_row[x * 4..x * 4 + 4];
                    dst[0] = extract_channel(v, r_m);
                    dst[1] = extract_channel(v, g_m);
                    dst[2] = extract_channel(v, b_m);
                    dst[3] = a;
                }
            }
            _ => unreachable!(),
        }
    }
    if a_m != 0 && !saw_nonzero_alpha {
        for px in rgba.chunks_exact_mut(4) {
            px[3] = 255;
        }
    }
    encode_png_rgba(w, h, &rgba)
}

fn extract_channel(val: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let total_bits = mask.count_ones();
    let raw = (val & mask) >> shift;
    if total_bits == 8 {
        raw as u8
    } else if total_bits > 8 {
        (raw >> (total_bits - 8)) as u8
    } else {
        let max_v = (1u32 << total_bits) - 1;
        ((raw * 255 + max_v / 2) / max_v) as u8
    }
}

pub fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 || &bytes[..8] != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    Some((
        u32::from_be_bytes(bytes[16..20].try_into().ok()?),
        u32::from_be_bytes(bytes[20..24].try_into().ok()?),
    ))
}

pub fn decode_png_rgba(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    use std::io::Read as _;
    if bytes.len() < 8 || &bytes[..8] != b"\x89PNG\r\n\x1a\n" {
        return Err("not a PNG".into());
    }
    let mut pos = 8usize;
    let mut dims: Option<(u32, u32)> = None;
    let mut bit_depth = 0u8;
    let mut color_type = 0u8;
    let mut interlace = 0u8;
    let mut idat: Vec<u8> = Vec::new();
    while pos + 12 <= bytes.len() {
        let len = u32::from_be_bytes(bytes[pos..pos + 4].try_into().unwrap()) as usize;
        let kind = &bytes[pos + 4..pos + 8];
        let data_start = pos + 8;
        let data_end = data_start
            .checked_add(len)
            .ok_or_else(|| "PNG chunk size overflow".to_owned())?;
        if data_end + 4 > bytes.len() {
            return Err("truncated PNG chunk".into());
        }
        match kind {
            b"IHDR" if len >= 13 => {
                dims = Some((
                    u32::from_be_bytes(bytes[data_start..data_start + 4].try_into().unwrap()),
                    u32::from_be_bytes(
                        bytes[data_start + 4..data_start + 8].try_into().unwrap(),
                    ),
                ));
                bit_depth = bytes[data_start + 8];
                color_type = bytes[data_start + 9];
                interlace = bytes[data_start + 12];
            }
            b"IDAT" => idat.extend_from_slice(&bytes[data_start..data_end]),
            b"IEND" => break,
            _ => {}
        }
        pos = data_end + 4;
    }
    let (w, h) = dims.ok_or_else(|| "PNG missing IHDR".to_owned())?;
    if bit_depth != 8 || interlace != 0 || !matches!(color_type, 6 | 2) {
        return Err(format!(
            "unsupported PNG (bit_depth={bit_depth} color_type={color_type} interlace={interlace}); only 8-bit RGB/RGBA non-interlaced can be cropped"
        ));
    }
    if w == 0 || h == 0 || (w as u64) * (h as u64) > MAX_BMP_PIXELS {
        return Err("PNG dimensions out of range".into());
    }
    let bpp = if color_type == 6 { 4usize } else { 3usize };
    let row_bytes = (w as usize) * bpp;
    let mut raw = Vec::with_capacity((row_bytes + 1) * h as usize);
    flate2::read::ZlibDecoder::new(&idat[..])
        .read_to_end(&mut raw)
        .map_err(|e| format!("PNG inflate failed: {e}"))?;
    if raw.len() < (row_bytes + 1) * h as usize {
        return Err("truncated PNG image data".into());
    }
    let mut out = vec![0u8; (w as usize) * (h as usize) * 4];
    let mut prev = vec![0u8; row_bytes];
    let mut recon = vec![0u8; row_bytes];
    for y in 0..h as usize {
        let row_start = y * (row_bytes + 1);
        let filter = raw[row_start];
        let row = &raw[row_start + 1..row_start + 1 + row_bytes];
        for i in 0..row_bytes {
            let a = if i >= bpp { recon[i - bpp] } else { 0 };
            let b = prev[i];
            let c = if i >= bpp { prev[i - bpp] } else { 0 };
            let p = a as i32 + b as i32 - c as i32;
            let pa = (p - a as i32).abs();
            let pb = (p - b as i32).abs();
            let pc = (p - c as i32).abs();
            let paeth = if pa <= pb && pa <= pc {
                a
            } else if pb <= pc {
                b
            } else {
                c
            };
            recon[i] = row[i].wrapping_add(match filter {
                0 => 0,
                1 => a,
                2 => b,
                3 => ((a as u16 + b as u16) / 2) as u8,
                4 => paeth,
                _ => return Err(format!("unknown PNG filter {filter}")),
            });
        }
        if bpp == 4 {
            out[y * w as usize * 4..(y + 1) * w as usize * 4].copy_from_slice(&recon);
        } else {
            for x in 0..w as usize {
                let s = x * 3;
                let d = (y * w as usize + x) * 4;
                out[d] = recon[s];
                out[d + 1] = recon[s + 1];
                out[d + 2] = recon[s + 2];
                out[d + 3] = 255;
            }
        }
        std::mem::swap(&mut prev, &mut recon);
    }
    Ok((w, h, out))
}

pub fn crop_png_rect(bytes: &[u8], x: u32, y: u32, w: u32, h: u32) -> Result<Vec<u8>, String> {
    if w == 0 || h == 0 {
        return Err("crop width/height must be positive".into());
    }
    let (ow, oh, rgba) = decode_png_rgba(bytes)?;
    let x0 = x.min(ow.saturating_sub(1));
    let y0 = y.min(oh.saturating_sub(1));
    let x1 = x0.saturating_add(w).min(ow);
    let y1 = y0.saturating_add(h).min(oh);
    if x1 <= x0 || y1 <= y0 {
        return Err("crop rect outside frame".into());
    }
    let cw = x1 - x0;
    let mut out = Vec::with_capacity((cw as usize) * ((y1 - y0) as usize) * 4);
    for row in y0..y1 {
        let s = ((row * ow + x0) * 4) as usize;
        out.extend_from_slice(&rgba[s..s + (cw as usize) * 4]);
    }
    encode_png_rgba(cw, y1 - y0, &out)
}

#[cfg(test)]
mod crop_tests {
    use super::*;

    #[test]
    fn crop_roundtrip_keeps_requested_pixels() {
        let (w, h) = (4u32, 3u32);
        let mut rgba = Vec::new();
        for y in 0..h {
            for x in 0..w {
                rgba.extend_from_slice(&[(x * 40) as u8, (y * 80) as u8, 99, 255]);
            }
        }
        let png = encode_png_rgba(w, h, &rgba).unwrap();
        assert_eq!(png_dimensions(&png), Some((w, h)));
        let cropped = crop_png_rect(&png, 1, 1, 2, 2).unwrap();
        let (cw, ch, pixels) = decode_png_rgba(&cropped).unwrap();
        assert_eq!((cw, ch), (2, 2));
        assert_eq!(&pixels[..4], &[40, 80, 99, 255]);
    }
}

fn encode_png_rgba(w: u32, h: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let row_bytes = (w as usize) * 4;
    let mut enc = ZlibEncoder::new(Vec::with_capacity(rgba.len() / 2 + 64), Compression::fast());
    let mut filtered = vec![0u8; 1 + row_bytes];
    for row in rgba.chunks_exact(row_bytes) {
        filtered[0] = 1; // PNG Sub filter
        for i in 0..row_bytes {
            let left = if i >= 4 { row[i - 4] } else { 0 };
            filtered[1 + i] = row[i].wrapping_sub(left);
        }
        enc.write_all(&filtered).map_err(|e| format!("PNG 编码失败：{e}"))?;
    }
    let idat = enc.finish().map_err(|e| format!("PNG 压缩失败：{e}"))?;

    let mut out = Vec::with_capacity(64 + idat.len());
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&w.to_be_bytes());
    ihdr[4..8].copy_from_slice(&h.to_be_bytes());
    ihdr[8] = 8;
    ihdr[9] = 6; // RGBA
    write_png_chunk(&mut out, b"IHDR", &ihdr);
    write_png_chunk(&mut out, b"IDAT", &idat);
    write_png_chunk(&mut out, b"IEND", &[]);
    Ok(out)
}

fn write_png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc = Crc::new();
    crc.update(kind);
    crc.update(data);
    out.extend_from_slice(&crc.sum().to_be_bytes());
}

pub(crate) fn image(workspace: &dyn Workspace, path: &Path) -> Result<Image, NoImage> {
    let is_bmp = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "bmp" | "dib"));
    let limit = if is_bmp { MAX_RAW_BMP_READ_BYTES } else { MOST_BYTES };
    let contents = workspace.read(path, limit).map_err(NoImage::Read)?;
    if let Some(media_type) = ImageMediaType::sniff(&contents.bytes) {
        if contents.size > MOST_BYTES {
            return Err(NoImage::TooLarge(contents.size));
        }
        return Ok(Image {
            bytes: contents.bytes,
            media_type,
        });
    }
    if looks_like_bmp_or_dib(&contents.bytes, is_bmp.then_some("image/bmp")) {
        if contents.size > MAX_RAW_BMP_READ_BYTES {
            return Err(NoImage::TooLarge(contents.size));
        }
        let png = bmp_to_png(&contents.bytes).map_err(|_| NoImage::Other)?;
        if png.len() as u64 > MOST_BYTES {
            return Err(NoImage::TooLarge(png.len() as u64));
        }
        return Ok(Image {
            bytes: png,
            media_type: ImageMediaType::PNG,
        });
    }
    if looks_like_ico(&contents.bytes) {
        let png = ico_to_png(&contents.bytes).map_err(|_| NoImage::Other)?;
        if png.len() as u64 > MOST_BYTES {
            return Err(NoImage::TooLarge(png.len() as u64));
        }
        return Ok(Image {
            bytes: png,
            media_type: ImageMediaType::PNG,
        });
    }
    Err(NoImage::Other)
}
