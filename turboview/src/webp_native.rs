//! Native libwebp fast path for static WebP images.
//!
//! libwebp can scale during decoding (`WebPDecoderOptions::use_scaling`) and
//! emit BGRA directly, avoiding WIC's full-frame pipeline and the extra
//! RGBA-to-BGRA copy. Animated WebP is deliberately left to the generic
//! `image` crate fallback; `WebPDecode` returns UNSUPPORTED_FEATURE for it.

use anyhow::{Context, Result, bail};
use libwebp_sys::{
    VP8StatusCode, WEBP_CSP_MODE, WebPBitstreamFeatures, WebPDecode, WebPDecoderConfig,
    WebPFreeDecBuffer, WebPGetFeatures, WebPRGBABuffer,
};
use std::mem::MaybeUninit;

const MAX_OUTPUT_BYTES: usize = 512 * 1024 * 1024;

/// Decodes a static WebP image and scales it to fit within `max_dim` on its
/// longest side. Returns `(src_width, src_height, out_width, out_height, bgra)`.
pub fn decode_scaled(data: &[u8], max_dim: u32) -> Result<(u32, u32, u32, u32, Vec<u8>)> {
    if max_dim == 0 {
        bail!("libwebp max_dim must be greater than zero");
    }
    if data.is_empty() {
        bail!("empty WebP data");
    }

    let mut features = MaybeUninit::<WebPBitstreamFeatures>::zeroed();
    let status = unsafe { WebPGetFeatures(data.as_ptr(), data.len(), features.as_mut_ptr()) };
    if status != VP8StatusCode::VP8_STATUS_OK {
        bail!("WebP header parse failed: {status:?}");
    }
    let features = unsafe { features.assume_init() };
    if features.has_animation != 0 {
        bail!("animated WebP is left to the generic fallback");
    }
    if features.width <= 0 || features.height <= 0 {
        bail!("WebP returned an empty image");
    }

    let src_width = features.width as u32;
    let src_height = features.height as u32;
    crate::limits::check_dimensions(src_width, src_height)?;
    let (out_width, out_height) = scaled_dimensions(src_width, src_height, max_dim);
    let scaled = out_width != src_width || out_height != src_height;

    let stride = out_width
        .checked_mul(4)
        .context("WebP output stride overflow")?;
    let stride_i32 = i32::try_from(stride).context("WebP output stride is too large")?;
    let byte_len = (stride as usize)
        .checked_mul(out_height as usize)
        .context("WebP output buffer size overflow")?;
    if byte_len > MAX_OUTPUT_BYTES || byte_len > isize::MAX as usize {
        bail!("WebP output buffer is too large: {byte_len} bytes");
    }
    let mut pixels = Vec::new();
    pixels
        .try_reserve_exact(byte_len)
        .context("reserve WebP output buffer")?;
    pixels.resize(byte_len, 0);

    let mut config =
        WebPDecoderConfig::new().map_err(|_| anyhow::anyhow!("init WebP decoder config"))?;
    config.output.colorspace = WEBP_CSP_MODE::MODE_BGRA;
    config.output.is_external_memory = 1;
    config.output.u.RGBA = WebPRGBABuffer {
        rgba: pixels.as_mut_ptr(),
        stride: stride_i32,
        size: byte_len,
    };
    if scaled {
        config.options.use_scaling = 1;
        config.options.scaled_width = out_width as i32;
        config.options.scaled_height = out_height as i32;
    }
    config.options.use_threads = 1;

    let status = unsafe { WebPDecode(data.as_ptr(), data.len(), &mut config) };
    // External memory is not owned by libwebp; this only clears bookkeeping.
    unsafe { WebPFreeDecBuffer(&mut config.output) };
    if status != VP8StatusCode::VP8_STATUS_OK {
        bail!("WebP decode failed: {status:?}");
    }

    Ok((src_width, src_height, out_width, out_height, pixels))
}

/// Same rounding as the WIC path: scale the longest side down to `max_dim`,
/// keep aspect ratio, and never produce a zero dimension.
fn scaled_dimensions(src_width: u32, src_height: u32, max_dim: u32) -> (u32, u32) {
    let longest = src_width.max(src_height);
    if longest <= max_dim {
        return (src_width, src_height);
    }
    let scale_num = max_dim as u64;
    let scale_den = longest as u64;
    let width = (src_width as u64)
        .checked_mul(scale_num)
        .and_then(|v| v.checked_add(scale_den / 2))
        .and_then(|v| v.checked_div(scale_den))
        .unwrap_or(0)
        .max(1);
    let height = (src_height as u64)
        .checked_mul(scale_num)
        .and_then(|v| v.checked_add(scale_den / 2))
        .and_then(|v| v.checked_div(scale_den))
        .unwrap_or(0)
        .max(1);
    (width as u32, height as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_and_outputs_bgra() {
        let (src_w, src_h) = (64u32, 32u32);
        // Solid red RGBA image, encoded losslessly by the image crate.
        let red = vec![255u8; (src_w * src_h * 4) as usize]
            .chunks_exact(4)
            .flat_map(|_| [255u8, 0, 0, 255])
            .collect::<Vec<_>>();
        let mut encoded = Vec::new();
        image::codecs::webp::WebPEncoder::new_lossless(&mut encoded)
            .encode(&red, src_w, src_h, image::ExtendedColorType::Rgba8)
            .expect("encode WebP fixture");

        let (w, h, out_w, out_h, pixels) = decode_scaled(&encoded, 16).expect("native WebP decode");
        assert_eq!((w, h), (src_w, src_h));
        assert_eq!((out_w, out_h), (16, 8));
        assert_eq!(pixels.len(), (out_w * out_h * 4) as usize);
        assert_eq!(&pixels[..4], &[0, 0, 255, 255]);
    }

    #[test]
    fn rejects_animated_webp() {
        // A minimal RIFF/WEBP/VP8X animation header; the native path declines it.
        let mut data = Vec::from(*b"RIFF");
        data.extend_from_slice(&22u32.to_le_bytes());
        data.extend_from_slice(b"WEBP");
        data.extend_from_slice(b"VP8X");
        data.extend_from_slice(&10u32.to_le_bytes());
        data.extend_from_slice(&[
            0x02, 0, 0, 0, 0, 0, 0, 0, 0x01, 0x00, 0x00, 0x00, 0x01, 0x00,
        ]);
        assert!(decode_scaled(&data, 64).is_err());
    }
}
