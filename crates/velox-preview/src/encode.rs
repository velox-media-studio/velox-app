//! A grabbed frame as a JPEG.

use crate::grabber::GrabbedFrame;
use image::codecs::jpeg::JpegEncoder;
use image::ExtendedColorType;

const QUALITY: u8 = 60;
/// Far past what a picture above a seek bar needs; anything bigger is a mistake.
const MAX_SIDE: u32 = 4096;

pub(crate) fn jpeg(frame: &GrabbedFrame) -> Option<Vec<u8>> {
    let (width, height) = (frame.width, frame.height);
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
        return None;
    }
    let pixels = width as usize * height as usize;
    if frame.bgra.len() != pixels * 4 {
        return None;
    }
    let mut rgb = vec![0u8; pixels * 3];
    let (out, _) = rgb.as_chunks_mut::<3>();
    let (pixels_in, _) = frame.bgra.as_chunks::<4>();
    for (out, &[blue, green, red, _]) in out.iter_mut().zip(pixels_in) {
        *out = [red, green, blue];
    }
    let mut jpeg = Vec::with_capacity(pixels / 8);
    JpegEncoder::new_with_quality(&mut jpeg, QUALITY)
        .encode(&rgb, width, height, ExtendedColorType::Rgb8)
        .ok()?;
    Some(jpeg)
}

/// Width and height of a whole JPEG; `None` for anything cut short or else.
pub(crate) fn jpeg_size(data: &[u8]) -> Option<(u32, u32)> {
    if !data.starts_with(&[0xFF, 0xD8]) || !data.ends_with(&[0xFF, 0xD9]) {
        return None;
    }
    let mut at = 2;
    loop {
        let head = data.get(at..at + 4)?;
        if head[0] != 0xFF {
            return None;
        }
        let length = usize::from(u16::from_be_bytes([head[2], head[3]]));
        // Start of frame; C4, C8 and CC are other things in the same range.
        if matches!(head[1], 0xC0..=0xCF) && !matches!(head[1], 0xC4 | 0xC8 | 0xCC) {
            let size = data.get(at + 5..at + 9)?;
            let height = u32::from(u16::from_be_bytes([size[0], size[1]]));
            let width = u32::from(u16::from_be_bytes([size[2], size[3]]));
            return (width > 0 && height > 0).then_some((width, height));
        }
        // Start of scan: the frame header had to come before it.
        if head[1] == 0xDA || length < 2 {
            return None;
        }
        at += 2 + length;
    }
}
