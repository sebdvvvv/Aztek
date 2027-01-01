//! Writing images: OpenEXR with every AOV as channels of one part (`diffuse_direct.R` and so on, the beauty as plain R,
//! G, B, A), through the pure Rust exr crate; PNG, TIFF, JPEG and TGA as 8 bits, sRGB encoded. With colour management's
//! output transform on, the beauty is written through it instead, in every format, as the reference writes it.

use std::path::Path;

use glam::Vec4;

use crate::film::Film;
use crate::texture::linear_to_srgb;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Exr,
    Png,
    Tiff,
    Jpeg,
    Tga,
}

impl Format {
    pub fn from_name(s: &str) -> Option<Format> {
        Some(match s.to_ascii_lowercase().trim_start_matches('.') {
            "exr" | "openexr" => Format::Exr,
            "png" => Format::Png,
            "tif" | "tiff" => Format::Tiff,
            "jpg" | "jpeg" => Format::Jpeg,
            "tga" | "targa" => Format::Tga,
            _ => return None,
        })
    }
    pub fn extension(self) -> &'static str {
        match self {
            Format::Exr => "exr",
            Format::Png => "png",
            Format::Tiff => "tif",
            Format::Jpeg => "jpg",
            Format::Tga => "tga",
        }
    }
    pub fn of_path(p: &Path) -> Option<Format> {
        Format::from_name(p.extension()?.to_str()?)
    }
}

/// 8 bit sRGB from linear, after exposure (stops) and a display gamma on top of sRGB (1 leaves it).
pub fn to_rgba8(px: &[Vec4], exposure: f32, gamma: f32) -> Vec<u8> {
    let k = 2f32.powf(exposure);
    let g = if gamma > 0.0 { 1.0 / gamma } else { 1.0 };
    let mut out = Vec::with_capacity(px.len() * 4);
    for p in px {
        for c in [p.x, p.y, p.z] {
            let v = linear_to_srgb((c * k).max(0.0)).min(1.0).powf(g);
            out.push((v * 255.0 + 0.5) as u8);
        }
        out.push((p.w.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
    }
    out
}

/// 8 bits of display values, after a display gamma (1 leaves them).
pub fn display_rgba8(px: &[Vec4], gamma: f32) -> Vec<u8> {
    let g = if gamma > 0.0 { 1.0 / gamma } else { 1.0 };
    let mut out = Vec::with_capacity(px.len() * 4);
    for p in px {
        for c in [p.x, p.y, p.z] {
            out.push((c.clamp(0.0, 1.0).powf(g) * 255.0 + 0.5) as u8);
        }
        out.push((p.w.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
    }
    out
}

/// 8 bits as the Render View shows a picture: through the view transform of the colour management given, after exposure
/// (stops) and a display gamma; with colour management off, the values as they are.
pub fn view_rgba8(cm: &crate::color::Management, px: &[Vec4], exposure: f32, gamma: f32) -> Vec<u8> {
    display_rgba8(&cm.view(px, exposure), gamma)
}

/// Writes one image of pixels in 8 bits.
pub fn write_ldr(path: &Path, w: u32, h: u32, px: &[Vec4], fmt: Format) -> Result<(), String> {
    write_ldr_bytes(path, w, h, to_rgba8(px, 0.0, 1.0), fmt, px, false)
}

fn write_ldr_bytes(path: &Path, w: u32, h: u32, mut bytes: Vec<u8>, fmt: Format, px: &[Vec4], alpha: bool) -> Result<(), String> {
    // Opaque unless the picture has an alpha to keep: what shows behind the objects is part of it. EXR keeps alpha.
    if !alpha {
        for a in bytes.iter_mut().skip(3).step_by(4) {
            *a = 255;
        }
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    match fmt {
        Format::Jpeg => {
            let rgb: Vec<u8> = bytes.chunks(4).flat_map(|c| [c[0], c[1], c[2]]).collect();
            // AW_JPEG_Q_FACTOR, as the reference names it: 1 to 100.
            match std::env::var("AW_JPEG_Q_FACTOR").ok().and_then(|v| v.trim().parse::<u8>().ok()).filter(|q| (1..=100).contains(q)) {
                Some(quality) => {
                    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
                    let mut out = std::io::BufWriter::new(file);
                    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality).encode(&rgb, w, h, image::ExtendedColorType::Rgb8).map_err(|e| e.to_string())
                }
                None => image::save_buffer_with_format(path, &rgb, w, h, image::ColorType::Rgb8, image::ImageFormat::Jpeg).map_err(|e| e.to_string()),
            }
        }
        Format::Png => image::save_buffer_with_format(path, &bytes, w, h, image::ColorType::Rgba8, image::ImageFormat::Png).map_err(|e| e.to_string()),
        Format::Tiff if alpha => {
            use tiff::encoder::{colortype::RGBA8, TiffEncoder};
            let write = || -> tiff::TiffResult<()> {
                let mut out = std::io::BufWriter::new(std::fs::File::create(path)?);
                let mut enc = TiffEncoder::new(&mut out)?;
                let mut image = enc.new_image::<RGBA8>(w, h)?;
                // The fourth channel is alpha the colours aren't multiplied by.
                image.encoder().write_tag(tiff::tags::Tag::ExtraSamples, &[2u16][..])?;
                image.write_data(&bytes)?;
                std::io::Write::flush(&mut out)?;
                Ok(())
            };
            write().map_err(|e| format!("{}: {e}", path.display()))
        }
        Format::Tiff => image::save_buffer_with_format(path, &bytes, w, h, image::ColorType::Rgba8, image::ImageFormat::Tiff).map_err(|e| e.to_string()),
        Format::Tga => image::save_buffer_with_format(path, &bytes, w, h, image::ColorType::Rgba8, image::ImageFormat::Tga).map_err(|e| e.to_string()),
        Format::Exr => write_exr(path, w, h, &[("RGBA".to_string(), px.to_vec())], false),
    }
}

/// Writes AOVs as channels of one EXR. `half` stores 16 bit floats.
pub fn write_exr(path: &Path, w: u32, h: u32, layers: &[(String, Vec<Vec4>)], half: bool) -> Result<(), String> {
    use exr::prelude::*;
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let mut channels: Vec<AnyChannel<FlatSamples>> = Vec::new();
    for (name, px) in layers {
        let prefix = if name == "RGBA" || name == "beauty" { String::new() } else { format!("{name}.") };
        let names: &[&str] = if matches!(name.as_str(), "Z") { &["Z"] } else { &["R", "G", "B", "A"] };
        for (k, c) in names.iter().enumerate() {
            let data: Vec<f32> = px.iter().map(|p| p[k]).collect();
            let label = if name == "Z" { "Z".to_string() } else { format!("{prefix}{c}") };
            let samples = if half { FlatSamples::F16(data.iter().map(|&x| f16::from_f32(x)).collect()) } else { FlatSamples::F32(data) };
            channels.push(AnyChannel::new(label.as_str(), samples));
        }
    }
    let channels = AnyChannels::sort(channels.into());
    let layer = Layer::new((w as usize, h as usize), LayerAttributes::named("harold"), Encoding::FAST_LOSSLESS, channels);
    let image = Image::from_layer(layer);
    image.write().to_file(path).map_err(|e| e.to_string())
}

/// How a picture is packed into its file. What a format doesn't have is passed over.
#[derive(Clone, Debug)]
pub struct Encode {
    /// EXR: none, rle, zips, zip, piz, pxr24, b44 or b44a. TIFF: none, lzw, deflate or packbits. PNG: none, fast, default
    /// or best. TGA: none or rle. Empty for the format's usual one.
    pub compression: String,
    /// Per channel: 16 or 32 in EXR, 8 or 16 in TIFF and PNG.
    pub bits: u8,
    /// JPEG, 1 to 100.
    pub quality: u8,
    /// TIFF, PNG and TGA with the picture's alpha, for one with nothing behind its objects; opaque without. EXR always has it
    /// and JPEG can't.
    pub alpha: bool,
}

impl Default for Encode {
    fn default() -> Self {
        Encode { compression: String::new(), bits: 0, quality: 95, alpha: false }
    }
}

/// A picture as it is kept beside an alpha of its own: the colours of what covers a pixel partly, whole. Light where nothing
/// is, a glow's or a lamp's, is as opaque as it is bright, or it would be lost.
fn unassociated(px: &[Vec4]) -> Vec<Vec4> {
    px.iter()
        .map(|p| {
            let a = if p.w > 0.0 { p.w.min(1.0) } else { p.truncate().max_element().clamp(0.0, 1.0) };
            if a > 0.0 { (p.truncate() / a).extend(a) } else { Vec4::ZERO }
        })
        .collect()
}

/// Writes a picture from the rendering space: EXR as it is, with its alpha; the others as the views show them, through the
/// view transform of `cm`, opaque unless asked for alpha.
pub fn write_picture(path: &Path, w: u32, h: u32, px: &[Vec4], fmt: Format, cm: &crate::color::Management, e: &Encode) -> Result<(), String> {
    use image::codecs::{jpeg::JpegEncoder, png, tga::TgaEncoder};
    use image::{ExtendedColorType, ImageEncoder};
    use std::io::Write;
    use tiff::encoder::{colortype, Compression as Tiff, DeflateLevel, TiffEncoder};
    let unknown = || format!("{} has no compression called {}", fmt.extension(), e.compression);
    let text = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let packed = e.compression.to_ascii_lowercase();
    if fmt == Format::Exr {
        use exr::prelude::*;
        let compression = match packed.as_str() {
            "none" => Compression::Uncompressed,
            "rle" => Compression::RLE,
            "zips" => Compression::ZIP1,
            "" | "zip" => Compression::ZIP16,
            "piz" => Compression::PIZ,
            "pxr24" => Compression::PXR24,
            "b44" => Compression::B44,
            "b44a" => Compression::B44A,
            _ => return Err(unknown()),
        };
        let half = e.bits != 32;
        let channel = |k: usize, name: &str| {
            let v = px.iter().map(|p| p[k]);
            AnyChannel::new(name, if half { FlatSamples::F16(v.map(f16::from_f32).collect()) } else { FlatSamples::F32(v.collect()) })
        };
        let channels = AnyChannels::sort(vec![channel(0, "R"), channel(1, "G"), channel(2, "B"), channel(3, "A")].into());
        let encoding = Encoding { compression, blocks: Blocks::ScanLines, line_order: LineOrder::Increasing };
        let layer = Layer::new((w as usize, h as usize), LayerAttributes::named("harold"), encoding, channels);
        return Image::from_layer(layer).write().to_file(path).map_err(|e| text(&e));
    }
    let alpha = e.alpha && fmt != Format::Jpeg;
    let mut shown = if alpha { cm.view(&unassociated(px), 0.0) } else { cm.view(px, 0.0) };
    for p in shown.iter_mut().filter(|p| alpha && p.w <= 0.0) {
        *p = Vec4::ZERO;
    }
    let values = || shown.iter().flat_map(|p| p.to_array().into_iter().take(if alpha { 4 } else { 3 })).map(|c| if c.is_nan() { 0.0 } else { c.clamp(0.0, 1.0) });
    let wide = e.bits == 16 && matches!(fmt, Format::Png | Format::Tiff);
    let eight: Vec<u8> = if wide { Vec::new() } else { values().map(|c| (c * 255.0 + 0.5) as u8).collect() };
    let sixteen: Vec<u16> = if wide { values().map(|c| (c * 65535.0 + 0.5) as u16).collect() } else { Vec::new() };
    // What can't be written is known before the file is touched.
    let tiff = match packed.as_str() {
        "none" => Some(Tiff::Uncompressed),
        "" | "lzw" => Some(Tiff::Lzw),
        "deflate" => Some(Tiff::Deflate(DeflateLevel::default())),
        "packbits" => Some(Tiff::Packbits),
        _ => None,
    };
    let level = match packed.as_str() {
        "none" => Some(png::CompressionType::Uncompressed),
        "fast" => Some(png::CompressionType::Fast),
        "" | "default" => Some(png::CompressionType::Default),
        "best" => Some(png::CompressionType::Best),
        _ => None,
    };
    let known = match fmt {
        Format::Tiff => tiff.is_some(),
        Format::Png => level.is_some(),
        Format::Tga => matches!(packed.as_str(), "" | "none" | "rle"),
        _ => true,
    };
    if !known {
        return Err(unknown());
    }
    let mut out = std::io::BufWriter::new(std::fs::File::create(path).map_err(|e| text(&e))?);
    match fmt {
        Format::Tiff => {
            let mut enc = TiffEncoder::new(&mut out).map_err(|e| text(&e))?.with_compression(tiff.unwrap_or(Tiff::Lzw));
            // The fourth channel is alpha the colours aren't multiplied by.
            macro_rules! with_alpha {
                ($color:ty, $data:expr) => {{
                    let mut image = enc.new_image::<$color>(w, h).map_err(|e| text(&e))?;
                    image.encoder().write_tag(tiff::tags::Tag::ExtraSamples, &[2u16][..]).map_err(|e| text(&e))?;
                    image.write_data($data)
                }};
            }
            match (alpha, wide) {
                (false, false) => enc.write_image::<colortype::RGB8>(w, h, &eight),
                (false, true) => enc.write_image::<colortype::RGB16>(w, h, &sixteen),
                (true, false) => with_alpha!(colortype::RGBA8, &eight),
                (true, true) => with_alpha!(colortype::RGBA16, &sixteen),
            }
            .map_err(|e| text(&e))?;
        }
        Format::Png => {
            let enc = png::PngEncoder::new_with_quality(&mut out, level.unwrap_or_default(), png::FilterType::Adaptive);
            if wide {
                enc.write_image(bytemuck::cast_slice(&sixteen), w, h, if alpha { ExtendedColorType::Rgba16 } else { ExtendedColorType::Rgb16 })
            } else {
                enc.write_image(&eight, w, h, if alpha { ExtendedColorType::Rgba8 } else { ExtendedColorType::Rgb8 })
            }
            .map_err(|e| text(&e))?;
        }
        Format::Jpeg => JpegEncoder::new_with_quality(&mut out, e.quality.clamp(1, 100)).encode(&eight, w, h, ExtendedColorType::Rgb8).map_err(|e| text(&e))?,
        Format::Tga => {
            let enc = TgaEncoder::new(&mut out);
            let enc = if packed == "none" { enc.disable_rle() } else { enc };
            enc.encode(&eight, w, h, if alpha { ExtendedColorType::Rgba8 } else { ExtendedColorType::Rgb8 }).map_err(|e| text(&e))?;
        }
        Format::Exr => {}
    }
    out.flush().map_err(|e| text(&e))
}

/// Readies layers for their files and names those now in display values: the output transform, when on, takes the beauty and its denoised copy
/// there. With `alpha` their colours are first set apart from it, as 8 bit files keep them.
fn finish_layers(layers: &mut [(String, Vec<Vec4>)], alpha: bool) -> Vec<String> {
    let cm = crate::color::current();
    let mut transformed = Vec::new();
    for (name, px) in layers.iter_mut().filter(|(n, _)| is_beauty(n)) {
        if alpha {
            *px = unassociated(px);
        }
        if cm.apply_output(px) {
            transformed.push(name.clone());
        }
        // Where there is nothing, no colour of the transform's.
        for p in px.iter_mut().filter(|p| alpha && p.w <= 0.0) {
            *p = Vec4::ZERO;
        }
    }
    transformed
}

/// The beauty under either of its names, and its denoised copy.
fn is_beauty(name: &str) -> bool {
    matches!(name, "RGBA" | "beauty" | "denoised")
}

/// Writes a film: every AOV into one EXR, or for 8 bit formats the beauty to `path` and each AOV beside it with its
/// name before the extension. `alpha` keeps the beauty's in TIFF, PNG and TGA, for a picture with nothing behind its
/// objects (`Scene::open_background`); without it they are opaque. EXR always has it.
pub fn write_film(film: &Film, path: &Path, fmt: Format, half: bool, extra: &[(String, Vec<Vec4>)], alpha: bool) -> Result<Vec<String>, String> {
    let mut layers: Vec<(String, Vec<Vec4>)> = film.aovs.iter().enumerate().map(|(i, (n, _))| (n.clone(), film.pixels(i))).collect();
    // An extra layer with a film layer's name takes its place: the beauty after the imagers.
    for (name, px) in extra {
        match layers.iter_mut().find(|(n, _)| n == name) {
            Some(l) => l.1 = px.clone(),
            None => layers.push((name.clone(), px.clone())),
        }
    }
    let alpha = alpha && !matches!(fmt, Format::Exr | Format::Jpeg);
    let transformed = finish_layers(&mut layers, alpha);
    if fmt == Format::Exr {
        write_exr(path, film.width, film.height, &layers, half)?;
        return Ok(vec![path.display().to_string()]);
    }
    let mut written = Vec::new();
    for (name, px) in &layers {
        let p = if name == "RGBA" {
            path.to_path_buf()
        } else {
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("image");
            path.with_file_name(format!("{stem}_{name}.{}", fmt.extension()))
        };
        write_ldr_layer(&p, film.width, film.height, name, px, fmt, transformed.contains(name), alpha && is_beauty(name))?;
        written.push(p.display().to_string());
    }
    Ok(written)
}

/// One layer to an 8 bit file: depth as grey for a look at it, a layer the output transform took to display values as
/// such.
#[allow(clippy::too_many_arguments)]
fn write_ldr_layer(p: &Path, w: u32, h: u32, name: &str, px: &[Vec4], fmt: Format, display: bool, alpha: bool) -> Result<(), String> {
    let px: Vec<Vec4> = if name == "Z" {
        // Depth as grey, nearest white, for a quick look.
        let far = px.iter().map(|p| p.x).filter(|z| z.is_finite()).fold(0.0f32, f32::max).max(1e-6);
        px.iter().map(|p| if p.x.is_finite() { Vec4::new(1.0 - p.x / far, 1.0 - p.x / far, 1.0 - p.x / far, 1.0) } else { Vec4::ZERO }).collect()
    } else {
        px.to_vec()
    };
    let bytes = if display { display_rgba8(&px, 1.0) } else { to_rgba8(&px, 0.0, 1.0) };
    write_ldr_bytes(p, w, h, bytes, fmt, &px, alpha)
}

/// Layers through a driver of their own: all in one EXR at `merged` when it gives one, else each to the path
/// `path_of` gives it. The beauty and its denoised copy go through the output transform and keep their `alpha`, as `write_film` does.
#[allow(clippy::too_many_arguments)]
pub fn write_layers(w: u32, h: u32, layers: &[(String, Vec<Vec4>)], fmt: Format, half: bool, alpha: bool, merged: Option<&Path>, path_of: impl Fn(&str) -> std::path::PathBuf) -> Result<Vec<String>, String> {
    let alpha = alpha && !matches!(fmt, Format::Exr | Format::Jpeg);
    let mut layers = layers.to_vec();
    let transformed = finish_layers(&mut layers, alpha);
    if let (Format::Exr, Some(path)) = (fmt, merged) {
        write_exr(path, w, h, &layers, half)?;
        return Ok(vec![path.display().to_string()]);
    }
    let mut written = Vec::new();
    for (name, px) in &layers {
        let p = path_of(name);
        if fmt == Format::Exr {
            write_exr(&p, w, h, std::slice::from_ref(&(name.clone(), px.clone())), half)?;
        } else {
            write_ldr_layer(&p, w, h, name, px, fmt, transformed.contains(name), alpha && is_beauty(name))?;
        }
        written.push(p.display().to_string());
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every format with each of its compressions and depths reads back as it was; the packed ones are smaller.
    #[test]
    fn pictures_read_back_in_every_format_and_compression() {
        let (w, h) = (70, 50);
        let px: Vec<Vec4> = (0..w * h).map(|i| Vec4::new((i % w / 10) as f32 / 8.0, (i / w / 10) as f32 / 6.0, 0.25, 0.5)).collect();
        let cm = crate::color::current();
        let shown = cm.view(&px, 0.0);
        let dir = std::env::temp_dir().join(format!("aztek_pictures_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (fmt, bits, packs) in [
            (Format::Exr, vec![16, 32], vec!["none", "rle", "zips", "zip", "piz", "pxr24", "b44", "b44a"]),
            (Format::Tiff, vec![8, 16], vec!["none", "lzw", "deflate", "packbits"]),
            (Format::Png, vec![8, 16], vec!["none", "fast", "default", "best"]),
            (Format::Tga, vec![8], vec!["none", "rle"]),
            (Format::Jpeg, vec![8], vec![""]),
        ] {
            for bits in bits {
                let mut plain = None;
                for pack in &packs {
                    let what = format!("{} {bits} {pack}", fmt.extension());
                    let path = dir.join(format!("{bits}_{pack}.{}", fmt.extension()));
                    write_picture(&path, w, h, &px, fmt, &cm, &Encode { compression: pack.to_string(), bits, quality: 100, ..Default::default() }).unwrap_or_else(|e| panic!("{what}: {e}"));
                    let size = std::fs::metadata(&path).unwrap().len();
                    let most = *plain.get_or_insert(size);
                    // The block compressions leave 32 bit floats alone, and PackBits packs equal bytes alone, which colours aren't.
                    assert!(*pack == packs[0] || size < most || (bits == 32 && pack.starts_with("b44")) || *pack == "packbits", "{what}: {size} of {most}");
                    let (got, want): (Vec<[f32; 4]>, &[Vec4]) = if fmt == Format::Exr {
                        let image = exr::prelude::read_first_rgba_layer_from_file(&path, |r, _| vec![[0f32; 4]; r.width() * r.height()], |v: &mut Vec<[f32; 4]>, p, (r, g, b, a): (f32, f32, f32, f32)| v[p.y() * 70 + p.x()] = [r, g, b, a]).unwrap();
                        (image.layer_data.channel_data.pixels, &px)
                    } else {
                        let image = image::open(&path).unwrap();
                        assert_eq!((image.width(), image.height()), (w, h), "{what}");
                        assert_eq!(image.color().bits_per_pixel() as u8, bits * 3, "{what}");
                        (image.to_rgba32f().pixels().map(|p| p.0).collect(), &shown)
                    };
                    let slack = if fmt == Format::Jpeg { 0.25 } else if pack.starts_with("b44") { 0.05 } else { 0.003 };
                    for (k, (a, b)) in got.iter().zip(want).enumerate() {
                        for c in 0..3 {
                            assert!((a[c] - b[c].clamp(0.0, 1.0)).abs() < slack, "{what}: pixel {k}: {a:?} against {b:?}");
                        }
                    }
                }
                assert!(fmt == Format::Jpeg || write_picture(&dir.join("bad"), w, h, &px, fmt, &cm, &Encode { compression: "nope".into(), ..Default::default() }).is_err());
            }
        }
        assert!(!dir.join("bad").exists(), "nothing is written when it can't be");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// With alpha: nothing is clear, an edge keeps its object's colour whole, and a glow over nothing stays.
    #[test]
    fn pictures_keep_their_alpha() {
        let cm = crate::color::current();
        let object = Vec4::new(0.5, 0.25, 0.125, 1.0);
        let px = [object, object * 0.5, Vec4::ZERO, Vec4::new(0.2, 0.2, 0.2, 0.0)];
        let (solid, white) = (cm.view(&[object], 0.0)[0], cm.view(&[Vec4::ONE], 0.0)[0]);
        let dir = std::env::temp_dir().join(format!("aztek_alpha_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (fmt, bits) in [(Format::Tiff, 8), (Format::Tiff, 16), (Format::Png, 8), (Format::Png, 16), (Format::Tga, 8), (Format::Jpeg, 8)] {
            let path = dir.join(format!("{bits}.{}", fmt.extension()));
            write_picture(&path, 4, 1, &px, fmt, &cm, &Encode { bits, alpha: true, ..Default::default() }).unwrap();
            let image = image::open(&path).unwrap();
            let what = format!("{} {bits}", fmt.extension());
            assert_eq!(image.color().has_alpha(), fmt != Format::Jpeg, "{what}");
            if fmt == Format::Jpeg {
                continue;
            }
            let got: Vec<Vec4> = image.to_rgba32f().pixels().map(|p| Vec4::from_array(p.0)).collect();
            for (k, a) in [(0, 1.0), (1, 0.5)] {
                assert!((got[k] - solid.truncate().extend(a)).abs().max_element() < 0.006, "{what}: {} against {solid}", got[k]);
            }
            assert_eq!(got[2], Vec4::ZERO, "{what}");
            assert!((got[3] - white.truncate().extend(0.2)).abs().max_element() < 0.006, "{what}: {} against {white}", got[3]);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The films written to files too, through the default driver and an AOV's own: the beauty has its alpha where it was
    /// asked for and is opaque where it wasn't, as the other AOVs are.
    #[test]
    fn films_keep_their_alpha() {
        let object = Vec4::new(0.5, 0.25, 0.125, 1.0);
        let px = [object, object * 0.5, Vec4::ZERO, Vec4::ZERO];
        let mut film = Film::new(4, 1, &[], &[]);
        for (i, p) in px.iter().enumerate() {
            film.sums[0][i] = *p;
            film.weights[i] = 1.0;
        }
        let other = ("diffuse".to_string(), px.to_vec());
        let dir = std::env::temp_dir().join(format!("aztek_film_alpha_{}", std::process::id()));
        for fmt in [Format::Png, Format::Tiff, Format::Tga] {
            let ext = fmt.extension();
            let alphas = |p: &Path| image::open(p).unwrap().to_rgba8().pixels().map(|p| p.0[3]).collect::<Vec<_>>();
            let path = dir.join(format!("film.{ext}"));
            let files = write_film(&film, &path, fmt, false, std::slice::from_ref(&other), true).unwrap();
            assert_eq!(files.len(), 2);
            assert_eq!(alphas(&path), [255, 128, 0, 0], "{ext}");
            assert_eq!(alphas(Path::new(&files[1])), [255; 4], "{ext}: an AOV");
            let image = image::open(&path).unwrap().to_rgba8();
            let (whole, edge) = (image.get_pixel(0, 0).0, image.get_pixel(1, 0).0);
            assert!((0..3).all(|c| whole[c].abs_diff(edge[c]) <= 1), "{ext}: no dark fringe: {whole:?} {edge:?}");
            write_film(&film, &path, fmt, false, &[], false).unwrap();
            assert_eq!(alphas(&path), [255; 4], "{ext}: something behind");
            let own = dir.join(format!("own.{ext}"));
            for name in ["RGBA", "beauty"] {
                write_layers(4, 1, &[(name.to_string(), px.to_vec())], fmt, false, true, None, |_| own.clone()).unwrap();
                assert_eq!(alphas(&own), [255, 128, 0, 0], "{ext}: {name} in a driver of its own");
                assert_eq!(image::open(&own).unwrap().to_rgba8(), image, "{ext}: {name} as the film's own");
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
