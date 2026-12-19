use std::io::{Cursor, Read};

use image::codecs::{png::PngEncoder, webp};
use image::{DynamicImage, GenericImageView, ImageDecoder, ImageEncoder, RgbImage, RgbaImage};
use zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};

pub(super) const MAX_INPUT: usize = 2 * 1024 * 1024;
pub(super) const MAX_PNG: usize = 32 * 1024;
const MAX_EDGE: u32 = 4096;
const MAX_PIXELS: u32 = 4_194_304;
const THUMBNAIL_EDGE: u32 = 64;

pub(super) fn read_bounded(input: impl Read) -> Option<Vec<u8>> {
    let mut bytes = Vec::with_capacity(MAX_INPUT + 1);
    input
        .take((MAX_INPUT + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= MAX_INPUT).then_some(bytes)
}

fn check_size(width: u32, height: u32, max_pixels: u32) -> Option<()> {
    (width > 0
        && height > 0
        && width <= MAX_EDGE
        && height <= MAX_EDGE
        && width.checked_mul(height)? <= max_pixels)
        .then_some(())
}

fn decode_png(bytes: &[u8]) -> Option<DynamicImage> {
    let mut decoder = png::Decoder::new_with_limits(
        Cursor::new(bytes),
        png::Limits {
            bytes: 16 * 1024 * 1024,
        },
    );
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    let info = decoder.read_header_info().ok()?;
    check_size(info.width, info.height, MAX_PIXELS)?;
    let mut reader = decoder.read_info().ok()?;
    if reader.info().animation_control.is_some() {
        return None;
    }
    let mut pixels = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut pixels).ok()?;
    reader.finish().ok()?;
    if reader.info().animation_control.is_some() {
        return None;
    }
    let (w, h) = (info.width, info.height);
    match info.color_type {
        png::ColorType::Grayscale => {
            image::GrayImage::from_raw(w, h, pixels).map(DynamicImage::ImageLuma8)
        }
        png::ColorType::GrayscaleAlpha => {
            image::GrayAlphaImage::from_raw(w, h, pixels).map(DynamicImage::ImageLumaA8)
        }
        png::ColorType::Rgb => RgbImage::from_raw(w, h, pixels).map(DynamicImage::ImageRgb8),
        png::ColorType::Rgba => RgbaImage::from_raw(w, h, pixels).map(DynamicImage::ImageRgba8),
        png::ColorType::Indexed => None,
    }
}

fn decode_jpeg(bytes: &[u8]) -> Option<DynamicImage> {
    if !bytes.ends_with(b"\xff\xd9") {
        return None;
    }
    let options = DecoderOptions::default()
        .set_strict_mode(true)
        .set_max_width(MAX_EDGE as usize)
        .set_max_height(MAX_EDGE as usize)
        .jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut decoder = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    decoder.decode_headers().ok()?;
    let (width, height) = decoder.dimensions()?;
    // Allow for progressive coefficient planes, MCU padding and decoder scratch.
    check_size(width as u32, height as u32, 1_048_576)?;
    let rgb = RgbImage::from_raw(width as u32, height as u32, decoder.decode().ok()?)?;
    Some(DynamicImage::ImageRgb8(rgb))
}

fn decode_webp(bytes: &[u8]) -> Option<DynamicImage> {
    let riff_size = u32::from_le_bytes(bytes.get(4..8)?.try_into().ok()?) as usize;
    if riff_size != bytes.len().checked_sub(8)? {
        return None;
    }
    let mut chunks = bytes.get(12..)?;
    let mut coded_size = None;
    while !chunks.is_empty() {
        let kind = chunks.get(..4)?;
        let length = u32::from_le_bytes(chunks.get(4..8)?.try_into().ok()?) as usize;
        let payload = chunks.get(8..8_usize.checked_add(length)?)?;
        let size = match kind {
            b"VP8 " if payload.get(3..6)? == b"\x9d\x01\x2a" => {
                let width = u16::from_le_bytes(payload.get(6..8)?.try_into().ok()?) & 0x3fff;
                let height = u16::from_le_bytes(payload.get(8..10)?.try_into().ok()?) & 0x3fff;
                Some((u32::from(width), u32::from(height)))
            }
            b"VP8L" if payload.first() == Some(&0x2f) => {
                let bits = u32::from_le_bytes(payload.get(1..5)?.try_into().ok()?);
                Some(((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1))
            }
            b"VP8 " | b"VP8L" | b"ANIM" | b"ANMF" => return None,
            _ => None,
        };
        if let Some((width, height)) = size {
            check_size(width, height, 1_048_576)?;
            if coded_size.replace((width, height)).is_some() {
                return None;
            }
        }
        chunks = chunks.get(8_usize.checked_add(length)?.checked_add(length & 1)?..)?;
    }
    let decoder = webp::WebPDecoder::new(Cursor::new(bytes)).ok()?;
    let (width, height) = decoder.dimensions();
    // Leave space for lossless transforms or VP8 planes and alpha scratch.
    check_size(width, height, 1_048_576)?;
    if decoder.has_animation() || coded_size != Some((width, height)) {
        return None;
    }
    DynamicImage::from_decoder(decoder).ok()
}

fn decode_gif(bytes: &[u8]) -> Option<DynamicImage> {
    let mut options = gif::DecodeOptions::new();
    options.set_color_output(gif::ColorOutput::RGBA);
    options.set_memory_limit(gif::MemoryLimit::Bytes(
        (16_u64 * 1024 * 1024).try_into().ok()?,
    ));
    options.check_frame_consistency(true);
    options.check_lzw_end_code(true);
    let mut decoder = options.read_info(Cursor::new(bytes)).ok()?;
    let (width, height) = (u32::from(decoder.width()), u32::from(decoder.height()));
    check_size(width, height, MAX_PIXELS)?;
    let frame = decoder.read_next_frame().ok()??;
    let (left, top, frame_width, frame_height) = (
        u32::from(frame.left),
        u32::from(frame.top),
        u32::from(frame.width),
        u32::from(frame.height),
    );
    check_size(frame_width, frame_height, MAX_PIXELS)?;
    let mut canvas = RgbaImage::new(width, height);
    for (row, pixels) in frame
        .buffer
        .chunks_exact(frame_width as usize * 4)
        .enumerate()
    {
        let offset = ((top as usize + row) * width as usize + left as usize) * 4;
        canvas
            .as_flat_samples_mut()
            .samples
            .get_mut(offset..offset + pixels.len())?
            .copy_from_slice(pixels);
    }
    Some(DynamicImage::ImageRgba8(canvas))
}

pub(super) fn thumbnail(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.len() > MAX_INPUT {
        return None;
    }
    let image = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        decode_png(bytes)?
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        decode_jpeg(bytes)?
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        decode_webp(bytes)?
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        decode_gif(bytes)?
    } else {
        return None;
    };

    let (width, height) = (image.width(), image.height());
    let edge = width.min(height);
    let square = image.view((width - edge) / 2, (height - edge) / 2, edge, edge);
    let thumbnail = image::imageops::resize(
        &*square,
        THUMBNAIL_EDGE,
        THUMBNAIL_EDGE,
        image::imageops::FilterType::Triangle,
    );
    let mut encoded = Vec::new();
    PngEncoder::new(&mut encoded)
        .write_image(
            thumbnail.as_raw(),
            THUMBNAIL_EDGE,
            THUMBNAIL_EDGE,
            image::ExtendedColorType::Rgba8,
        )
        .ok()?;
    (encoded.len() <= MAX_PNG).then_some(encoded)
}
