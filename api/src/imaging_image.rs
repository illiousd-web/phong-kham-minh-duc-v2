//! K20: only decoded pixels cross the upload/storage boundary. No filename,
//! MIME, input metadata, OS paths or decoder diagnostics are persisted here.
use flate2::{Decompress, FlushDecompress, Status};
use image::{
    DynamicImage, Limits, RgbImage,
    codecs::png::{PngDecoder, PngEncoder},
    metadata::Orientation,
};
use sha2::{Digest, Sha256};
use std::io::{self, Cursor, Write};
use zune_jpeg::{
    JpegDecoder,
    zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions},
};

type Checked<T> = Result<T, &'static str>;
const BAD: &str = "IMAGING_INVALID_IMAGE";
const LIMIT: &str = "IMAGING_IMAGE_LIMIT";
const CONFIG: &str = "IMAGING_INVALID_CONFIG";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
// Leave room beneath K10's 8 MiB line limit even with bytea hex expansion.
const MAX_STORED: usize = 3 * 1024 * 1024;

pub(super) struct Sanitized {
    pub(super) bytes: Vec<u8>,
    pub(super) source_mime: &'static str,
    pub(super) mime: &'static str,
    pub(super) width: i32,
    pub(super) height: i32,
    pub(super) sha256: String,
}

#[derive(Clone, Copy)]
struct Bounds {
    bytes: usize,
    side: usize,
    pixels: usize,
}

impl Bounds {
    fn configured() -> Checked<Self> {
        fn setting(key: &str, default: usize, max: usize) -> Checked<usize> {
            match std::env::var(key) {
                Err(std::env::VarError::NotPresent) => Ok(default),
                Ok(s) => s
                    .parse::<usize>()
                    .ok()
                    .filter(|n| (1..=max).contains(n))
                    .ok_or(CONFIG),
                Err(_) => Err(CONFIG),
            }
        }
        Ok(Self {
            bytes: setting("V2_IMAGING_MAX_INPUT_BYTES", 8 << 20, 12 << 20)?,
            side: setting("V2_IMAGING_MAX_SIDE", 4096, 8192)?,
            pixels: setting("V2_IMAGING_MAX_PIXELS", 12_000_000, 16_777_216)?,
        })
    }

    fn check(self, w: usize, h: usize) -> Checked<()> {
        if w == 0 || h == 0 {
            return Err(BAD);
        }
        if w > self.side || h > self.side || w > self.pixels / h {
            return Err(LIMIT);
        }
        Ok(())
    }
}

pub(super) fn input_limit() -> Checked<usize> {
    Ok(Bounds::configured()?.bytes)
}

pub(super) fn sanitize(bytes: &[u8]) -> Checked<Sanitized> {
    process(bytes, Bounds::configured()?)
}

// Bound the encoder's sink too: a tiny upload can expand greatly on re-encoding.
#[derive(Default)]
struct Output {
    buf: Vec<u8>,
    exceeded: bool,
}

impl Write for Output {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.len() > MAX_STORED - self.buf.len() {
            self.exceeded = true;
            return Err(io::Error::other(LIMIT));
        }
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

// Explicitly reject secondary document/archive containers tucked into
// optional image metadata, even though the metadata itself is never stored.
// Do not reject JPEG thumbnails embedded in normal camera EXIF.
fn foreign_container(data: &[u8]) -> bool {
    data.windows(4)
        .any(|tag| matches!(tag, b"PK\x03\x04" | b"PK\x05\x06" | b"%PDF"))
}

fn process(bytes: &[u8], bounds: Bounds) -> Checked<Sanitized> {
    if bytes.len() > bounds.bytes {
        return Err(LIMIT);
    }
    let png = bytes.starts_with(PNG);
    let (mut image, orientation) = if png {
        decode_png(bytes, bounds)?
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        decode_jpeg(bytes, bounds)?
    } else {
        return Err(BAD);
    };
    image.apply_orientation(orientation);
    let mut output = Output::default();
    // Never introduce an extra JPEG compression step on diagnostic pixels.
    // Reject outputs above the cap instead of lossy encoding or resizing.
    let result = image.write_with_encoder(PngEncoder::new(&mut output));
    if output.exceeded {
        return Err(LIMIT);
    }
    result.map_err(|_| BAD)?;
    Ok(Sanitized {
        mime: "image/png",
        source_mime: if png { "image/png" } else { "image/jpeg" },
        width: image.width() as i32,
        height: image.height() as i32,
        sha256: hex::encode(Sha256::digest(&output.buf)),
        bytes: output.buf,
    })
}

fn exif_orientation(slot: &mut Option<Orientation>, tiff: &[u8]) -> Checked<()> {
    if slot.is_some() {
        return Err(BAD);
    }
    *slot = Some(Orientation::from_exif_chunk(tiff).unwrap_or(Orientation::NoTransforms));
    Ok(())
}

// Check exactly the bytes promised by IHDR (one filter byte per row,
// including each non-empty pass of an Adam7 image). Width and height have
// already been capped, so no size computation here can overflow usize.
fn filtered_bytes(w: usize, h: usize, ihdr: &[u8]) -> Checked<usize> {
    let channels = match (ihdr[9], ihdr[8]) {
        (0, 1 | 2 | 4 | 8 | 16) | (3, 1 | 2 | 4 | 8) => 1,
        (2, 8 | 16) => 3,
        (4, 8 | 16) => 2,
        (6, 8 | 16) => 4,
        _ => return Err(BAD),
    };
    let passes: &[(usize, usize, usize, usize)] = match ihdr[12] {
        0 => &[(0, 0, 1, 1)],
        1 => &[
            (0, 0, 8, 8),
            (4, 0, 8, 8),
            (0, 4, 4, 8),
            (2, 0, 4, 4),
            (0, 2, 2, 4),
            (1, 0, 2, 2),
            (0, 1, 1, 2),
        ],
        _ => return Err(BAD),
    };
    let bits = channels * usize::from(ihdr[8]);
    Ok(passes
        .iter()
        .map(|&(x, y, dx, dy)| {
            if w <= x || h <= y {
                return 0;
            }
            let row_bits = (w - x).div_ceil(dx) * bits;
            (1 + row_bits.div_ceil(8)) * (h - y).div_ceil(dy)
        })
        .sum())
}

// A decoder may accept the first image and ignore trailing data. Require
// exactly one complete zlib stream across contiguous IDAT chunks.
fn check_idat(stream: &[u8], expected: usize) -> Checked<()> {
    let mut decoder = Decompress::new(true);
    let mut scratch = [0; 16384];
    loop {
        let start = (decoder.total_in(), decoder.total_out());
        let status = decoder
            .decompress(
                &stream[start.0 as usize..],
                &mut scratch,
                FlushDecompress::None,
            )
            .map_err(|_| BAD)?;
        if decoder.total_out() > expected as u64 {
            return Err(LIMIT);
        }
        if status == Status::StreamEnd {
            return (decoder.total_in() == stream.len() as u64
                && decoder.total_out() == expected as u64)
                .then_some(())
                .ok_or(BAD);
        }
        if start == (decoder.total_in(), decoder.total_out()) {
            return Err(BAD);
        }
    }
}

fn decode_png(bytes: &[u8], bounds: Bounds) -> Checked<(DynamicImage, Orientation)> {
    let mut rest = &bytes[PNG.len()..];
    let mut clean = PNG.to_vec();
    let mut orientation = None;
    let mut compressed = Vec::new();
    let mut expected_raw = 0;
    let mut started_data = false;
    let mut ended_data = false;
    let mut palette = false;
    let mut transparency = false;
    loop {
        let (header, _) = rest.split_at_checked(8).ok_or(BAD)?;
        let n = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
        let (chunk, next) = rest
            .split_at_checked(n.checked_add(12).ok_or(BAD)?)
            .ok_or(BAD)?;
        let data = &chunk[8..8 + n];
        let tag = &chunk[4..8];
        if !tag.iter().all(u8::is_ascii_alphabetic)
            || !tag[2].is_ascii_uppercase()
            || crc32fast::hash(&chunk[4..8 + n]).to_be_bytes() != chunk[8 + n..]
            || (expected_raw == 0 && tag != b"IHDR")
            || (tag[0].is_ascii_lowercase() && foreign_container(data))
        {
            return Err(BAD);
        }
        rest = next;
        if started_data && tag != b"IDAT" {
            ended_data = true;
        }
        match tag {
            b"IHDR" if expected_raw == 0 && n == 13 => {
                let w = u32::from_be_bytes(data[..4].try_into().unwrap()) as usize;
                let h = u32::from_be_bytes(data[4..8].try_into().unwrap()) as usize;
                bounds.check(w, h)?;
                expected_raw = filtered_bytes(w, h, data)?;
            }
            b"PLTE" if !palette && !started_data && !transparency => palette = true,
            b"tRNS" if !transparency && !started_data => transparency = true,
            b"IDAT" if !ended_data => {
                started_data = true;
                compressed.extend_from_slice(data);
            }
            b"IEND" if n == 0 && rest.is_empty() && !compressed.is_empty() => {
                clean.extend_from_slice(chunk);
                break;
            }
            b"eXIf" => {
                exif_orientation(&mut orientation, data)?;
                continue;
            }
            b"acTL" | b"fcTL" | b"fdAT" | b"tRNS" => return Err(BAD),
            // Drop ancillary profiles and text *before* decoding to avoid
            // decompressing arbitrary metadata. Never copy them to storage.
            _ if tag[0].is_ascii_lowercase() => continue,
            _ => return Err(BAD),
        }
        clean.extend_from_slice(chunk);
    }
    check_idat(&compressed, expected_raw)?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(bounds.side as u32);
    limits.max_image_height = Some(bounds.side as u32);
    limits.max_alloc = Some(160 << 20);
    let decoder = PngDecoder::with_limits(Cursor::new(clean), limits).map_err(|_| BAD)?;
    let image = DynamicImage::from_decoder(decoder).map_err(|_| BAD)?;
    Ok((image, orientation.unwrap_or(Orientation::NoTransforms)))
}

// Walk actual marker boundaries: an EOI inside APP1 (e.g. an EXIF thumbnail)
// is not the end of the picture. Do not just check for an FF D9 suffix.
fn decode_jpeg(bytes: &[u8], bounds: Bounds) -> Checked<(DynamicImage, Orientation)> {
    let mut rest = &bytes[2..];
    let mut orientation = None;
    let mut frame = None;
    let mut scans = 0;
    let mut clean = bytes[..2].to_vec();
    loop {
        rest = rest.strip_prefix(&[0xff]).ok_or(BAD)?;
        while let Some(next) = rest.strip_prefix(&[0xff]) {
            rest = next;
        }
        let (&marker, tail) = rest.split_first().ok_or(BAD)?;
        if marker == 0xd9 && tail.is_empty() && scans > 0 {
            clean.extend_from_slice(&[0xff, marker]);
            break;
        }
        let size = u16::from_be_bytes(tail.get(..2).ok_or(BAD)?.try_into().unwrap()) as usize;
        let (segment, next) = tail.split_at_checked(size).ok_or(BAD)?;
        let data = segment.get(2..).ok_or(BAD)?;
        rest = next;
        if matches!(marker, 0xe0..=0xef | 0xfe) && foreign_container(data) {
            return Err(BAD);
        }
        match marker {
            0xc0..=0xc2 if frame.is_none() && data.len() >= 6 => {
                let h = usize::from(u16::from_be_bytes([data[1], data[2]]));
                let w = usize::from(u16::from_be_bytes([data[3], data[4]]));
                bounds.check(w, h)?;
                frame = Some((w, h));
            }
            0xc4 | 0xdb | 0xdd => {}
            0xda if frame.is_some() && scans < 32 => scans += 1,
            0xe1 if data.starts_with(b"Exif\0\0") => {
                exif_orientation(&mut orientation, &data[6..])?;
                continue;
            }
            0xee if data.starts_with(b"Adobe") && data.len() == 12 => {}
            0xe0..=0xef | 0xfe => continue,
            _ => return Err(BAD),
        }
        clean.extend_from_slice(&[0xff, marker]);
        clean.extend_from_slice(segment);
        if marker == 0xda {
            // Entropy data uses FF 00 for a literal FF, plus optional restart
            // markers. Anything else resumes the outer marker walk.
            let mut i = 0;
            while let Some(&b) = rest.get(i) {
                if b != 0xff {
                    i += 1;
                } else if matches!(rest.get(i + 1), Some(0 | 0xd0..=0xd7)) {
                    i += 2;
                } else {
                    break;
                }
            }
            if i == 0 {
                return Err(BAD);
            }
            clean.extend_from_slice(&rest[..i]);
            rest = &rest[i..];
        }
    }
    let (w, h) = frame.ok_or(BAD)?;
    // image's default JPEG decoder is deliberately lenient. Use its backend
    // directly in strict mode, with the same caps as the envelope check.
    let options = DecoderOptions::default()
        .set_strict_mode(true)
        .set_max_width(bounds.side)
        .set_max_height(bounds.side)
        .jpeg_set_max_scans(32)
        .jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(clean.as_slice()), options);
    decoder.decode_headers().map_err(|_| BAD)?;
    if decoder.dimensions() != frame {
        return Err(BAD);
    }
    let pixels = decoder.decode().map_err(|_| BAD)?;
    let image = RgbImage::from_raw(w as u32, h as u32, pixels).ok_or(BAD)?;
    Ok((
        DynamicImage::ImageRgb8(image),
        orientation.unwrap_or(Orientation::NoTransforms),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{GenericImageView, ImageDecoder, ImageFormat, Rgb};

    // Synthetic pixels and FICTIONAL tags only: 32x16, white on left.
    fn sample(format: ImageFormat) -> Vec<u8> {
        let rgb = RgbImage::from_fn(32, 16, |x, _| Rgb([if x < 16 { 255 } else { 0 }; 3]));
        let mut file = Cursor::new(Vec::new());
        rgb.write_to(&mut file, format).unwrap();
        file.into_inner()
    }

    fn chunk(tag: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut bytes = (data.len() as u32).to_be_bytes().to_vec();
        bytes.extend_from_slice(tag);
        bytes.extend_from_slice(data);
        bytes.extend_from_slice(&crc32fast::hash(&bytes[4..]).to_be_bytes());
        bytes
    }

    fn segment(marker: u8, data: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0xff, marker];
        bytes.extend_from_slice(&((data.len() + 2) as u16).to_be_bytes());
        bytes.extend_from_slice(data);
        bytes
    }

    #[test]
    fn jpeg_png_apply_exif_before_stripping_metadata_and_hashing() {
        // Little-endian TIFF with orientation 6 (clockwise), GPS IFD pointer
        // and a synthetic ASCII tag, no recorded coordinates.
        let exif = b"II\x2a\0\x08\0\0\0\x02\0\
            \x12\x01\x03\0\x01\0\0\0\x06\0\0\0\
            \x25\x88\x04\0\x01\0\0\0\x26\0\0\0\0\0\0\0\
            \x01\0\x12\0\x02\0\x09\0\0\0\x38\0\0\0\0\0\0\0FAKE-GPS\0";
        for format in [ImageFormat::Png, ImageFormat::Jpeg] {
            let mut raw = sample(format);
            if format == ImageFormat::Png {
                raw.splice(
                    33..33,
                    [
                        chunk(b"eXIf", exif),
                        chunk(b"tEXt", b"Description\0FAKE-XMP"),
                    ]
                    .concat(),
                );
            } else {
                raw.splice(
                    2..2,
                    [
                        segment(0xe1, &[&b"Exif\0\0"[..], exif].concat()),
                        segment(0xe1, b"http://ns.adobe.com/xap/1.0/\0FAKE-XMP"),
                        segment(0xed, b"Photoshop 3.0\0FAKE-IPTC"),
                    ]
                    .concat(),
                );
            }
            let sanitized = sanitize(&raw).unwrap();
            assert_eq!(sanitized.source_mime, format.to_mime_type());
            assert_eq!(sanitized.mime, "image/png");
            assert_eq!((sanitized.width, sanitized.height), (16, 32));
            assert_eq!(
                sanitized.sha256,
                hex::encode(Sha256::digest(&sanitized.bytes))
            );
            assert!(!sanitized.bytes.windows(5).any(|p| p == b"FAKE-"));
            let mut decoder =
                image::ImageReader::with_format(Cursor::new(&sanitized.bytes), ImageFormat::Png)
                    .into_decoder()
                    .unwrap();
            assert!(decoder.exif_metadata().unwrap().is_none());
            assert!(decoder.xmp_metadata().unwrap().is_none());
            assert!(decoder.iptc_metadata().unwrap().is_none());
            let rotated = DynamicImage::from_decoder(decoder).unwrap();
            let expected = image::load_from_memory(&raw).unwrap().rotate90();
            assert_eq!(rotated.to_rgb8(), expected.to_rgb8());
            assert!(rotated.get_pixel(5, 5)[0] > 230);
            assert!(rotated.get_pixel(5, 26)[0] < 25);
        }
    }

    #[test]
    fn reject_fake_truncated_appended_or_concatenated_images() {
        assert_eq!(sanitize(b"FAKE.png").err(), Some(BAD));
        for format in [ImageFormat::Png, ImageFormat::Jpeg] {
            let raw = sample(format);
            assert!(sanitize(&raw).is_ok());
            for end in 0..raw.len() {
                assert!(sanitize(&raw[..end]).is_err());
            }
            for suffix in [&b"FAKE"[..], &raw, &sample(ImageFormat::Png)] {
                assert_eq!(sanitize(&[&raw[..], suffix].concat()).err(), Some(BAD));
            }
        }
    }

    #[test]
    fn reject_embedded_container_signatures_in_optional_segments() {
        let mut png = sample(ImageFormat::Png);
        png.splice(33..33, chunk(b"tEXt", b"Comment\0%PDF-FAKE"));
        assert_eq!(sanitize(&png).err(), Some(BAD));
        let mut jpeg = sample(ImageFormat::Jpeg);
        jpeg.splice(2..2, segment(0xfe, b"FAKE-PK\x03\x04"));
        assert_eq!(sanitize(&jpeg).err(), Some(BAD));
    }

    #[test]
    fn png_grayscale_retains_sixteen_bit_precision() {
        let gray = image::ImageBuffer::from_fn(13, 7, |x, y| image::Luma([(x * 257 + y) as u16]));
        let mut raw = Cursor::new(Vec::new());
        gray.write_to(&mut raw, ImageFormat::Png).unwrap();
        let clean = sanitize(raw.get_ref()).unwrap();
        let decoded = image::load_from_memory(&clean.bytes).unwrap();
        assert_eq!(decoded.as_luma16(), Some(&gray));
    }

    #[test]
    fn reject_corrupt_extra_stream_and_animated_png() {
        let mut bytes = sample(ImageFormat::Png);
        bytes[30] ^= 1;
        assert_eq!(sanitize(&bytes).err(), Some(BAD));
        let mut bytes = sample(ImageFormat::Png);
        bytes.splice(33..33, chunk(b"acTL", &[0; 8]));
        assert_eq!(sanitize(&bytes).err(), Some(BAD));
        let mut bytes = sample(ImageFormat::Png);
        let end = bytes.len() - 12;
        bytes.splice(end..end, chunk(b"IDAT", b"FAKE-extra-stream"));
        assert_eq!(sanitize(&bytes).err(), Some(BAD));
    }

    #[test]
    fn preflight_side_pixel_and_byte_budgets_and_cap_output() {
        let bounds = Bounds {
            bytes: input_limit().unwrap(),
            side: 32,
            pixels: 512,
        };
        for format in [ImageFormat::Png, ImageFormat::Jpeg] {
            let bytes = sample(format);
            assert!(process(&bytes, bounds).is_ok());
            for lower in [
                Bounds { side: 31, ..bounds },
                Bounds {
                    pixels: 511,
                    ..bounds
                },
                Bounds {
                    bytes: bytes.len() - 1,
                    ..bounds
                },
            ] {
                assert_eq!(process(&bytes, lower).err(), Some(LIMIT));
            }
        }
        let mut bytes = sample(ImageFormat::Png);
        let mut ihdr = bytes[16..29].to_vec();
        ihdr[..4].copy_from_slice(&u32::MAX.to_be_bytes());
        bytes.splice(8..33, chunk(b"IHDR", &ihdr));
        assert_eq!(sanitize(&bytes).err(), Some(LIMIT));
        let mut out = Output::default();
        out.write_all(&vec![0; MAX_STORED]).unwrap();
        assert!(out.write_all(&[0]).is_err() && out.exceeded);
        assert_eq!(out.buf.len(), MAX_STORED);
    }
}
