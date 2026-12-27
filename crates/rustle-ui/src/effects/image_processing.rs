//! Bounded artwork preprocessing: OKLCH artistic adjustment, linear premultiplied
//! filtering, and a single final sRGB byte encoding. Original artwork is untouched.
use crate::color::Oklcha;
use image::{DynamicImage, RgbaImage};

pub const PLAYLIST_FOOTER_WIDTH: u32 = 160;
pub const PLAYLIST_FOOTER_HEIGHT: u32 = 56;

pub struct ProcessedImage {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}
impl ProcessedImage {
    pub fn from_rgba(width: u32, height: u32, data: Vec<u8>) -> Self {
        Self {
            width,
            height,
            data,
        }
    }
    pub fn as_rgba(&self) -> &[u8] {
        &self.data
    }
}

fn process(rgba: RgbaImage, footer: bool) -> ProcessedImage {
    let (width, height) = rgba.dimensions();
    let mut pixels: Vec<[f32; 4]> = rgba
        .pixels()
        .map(|p| {
            let source = Oklcha::from_color(iced::Color::from_rgba8(
                p[0],
                p[1],
                p[2],
                f32::from(p[3]) / 255.0,
            ));
            // Bound L even for a white cover so the artwork foreground remains readable.
            let l = 0.08 + source.lightness() * if footer { 0.40 } else { 0.42 };
            let c = (source.chroma() * if footer { 1.05 } else { 1.45 }).min(0.12);
            let [r, g, b, a] = source
                .with_lightness(l)
                .with_chroma(c)
                .to_color()
                .into_linear();
            [r * a, g * a, b * a, a]
        })
        .collect();
    blur(
        &mut pixels,
        width as usize,
        height as usize,
        if footer { 9 } else { 2 },
        if footer { 3 } else { 4 },
    );
    let data = pixels
        .into_iter()
        .flat_map(|[r, g, b, a]| {
            if a <= 0.000001 {
                [0, 0, 0, 0]
            } else {
                iced::Color::from_linear_rgba(
                    (r / a).clamp(0.0, 1.0),
                    (g / a).clamp(0.0, 1.0),
                    (b / a).clamp(0.0, 1.0),
                    a.clamp(0.0, 1.0),
                )
                .into_rgba8()
            }
        })
        .collect();
    ProcessedImage::from_rgba(width, height, data)
}

/// Separable box filter on linear premultiplied samples, with replicated edges.
fn blur(pixels: &mut Vec<[f32; 4]>, width: usize, height: usize, radius: usize, passes: usize) {
    let mut scratch = vec![[0.0; 4]; pixels.len()];
    for _ in 0..passes {
        for (count, length, step, stride) in [(height, width, width, 1), (width, height, 1, width)]
        {
            for line in 0..count {
                let index = |offset: usize| line * step + offset.min(length - 1) * stride;
                let mut sum = pixels[index(0)].map(|value| f64::from(value) * (radius + 1) as f64);
                for offset in 1..=radius {
                    for (total, value) in sum.iter_mut().zip(pixels[index(offset)]) {
                        *total += f64::from(value);
                    }
                }
                for offset in 0..length {
                    scratch[index(offset)] =
                        sum.map(|value| (value / (2 * radius + 1) as f64) as f32);
                    let outgoing = pixels[index(offset.saturating_sub(radius))];
                    let incoming = pixels[index(offset + radius + 1)];
                    for channel in 0..4 {
                        sum[channel] += f64::from(incoming[channel]) - f64::from(outgoing[channel]);
                    }
                }
            }
            std::mem::swap(pixels, &mut scratch);
        }
    }
}

pub fn process_image_for_background(image: &DynamicImage, target_size: u32) -> ProcessedImage {
    let size = target_size.clamp(1, 128);
    process(
        image
            .resize_exact(size, size, image::imageops::FilterType::Nearest)
            .to_rgba8(),
        false,
    )
}

pub fn process_image_for_playlist_footer(image: &DynamicImage) -> ProcessedImage {
    let rgba = image
        .flipv()
        .resize_to_fill(
            PLAYLIST_FOOTER_WIDTH,
            PLAYLIST_FOOTER_HEIGHT,
            image::imageops::FilterType::Nearest,
        )
        .to_rgba8();
    process(rgba, true)
}

#[cfg(test)]
mod playlist_footer_tests {
    use super::{PLAYLIST_FOOTER_HEIGHT, PLAYLIST_FOOTER_WIDTH, process_image_for_playlist_footer};
    use image::{DynamicImage, Rgba, RgbaImage};

    #[test]
    fn sliding_blur_matches_replicated_edges_on_both_axes() {
        for (width, height, radius) in [(1, 1, 2), (2, 3, 9), (7, 5, 2), (23, 21, 9)] {
            let source: Vec<_> = (0..width * height)
                .map(|index| [index as f32, 0.25, (index % 3) as f32, 1.0])
                .collect();
            let mut actual = source.clone();
            super::blur(&mut actual, width, height, radius, 1);
            for (index, pixel) in actual.iter().enumerate() {
                let mut expected = [0.0; 4];
                for row in 0..=2 * radius {
                    for column in 0..=2 * radius {
                        let top = (index / width + row).saturating_sub(radius).min(height - 1);
                        let left = (index % width + column)
                            .saturating_sub(radius)
                            .min(width - 1);
                        for (total, value) in expected.iter_mut().zip(source[top * width + left]) {
                            *total += value;
                        }
                    }
                }
                for (value, total) in pixel.iter().zip(expected) {
                    assert!((value - total / (2 * radius + 1).pow(2) as f32).abs() < 0.0001);
                }
            }
        }
    }

    #[test]
    fn transparent_rgb_cannot_contaminate_filtered_artwork() {
        let source = |hidden| {
            DynamicImage::ImageRgba8(RgbaImage::from_fn(32, 32, |x, _| {
                if x < 16 {
                    Rgba([20, 180, 150, 255])
                } else {
                    Rgba(hidden)
                }
            }))
        };
        let black = super::process_image_for_background(&source([0, 0, 0, 0]), 32);
        let red = super::process_image_for_background(&source([255, 0, 0, 0]), 32);
        assert_eq!(black.data, red.data);
        let opaque = super::process_image_for_background(
            &DynamicImage::ImageRgba8(RgbaImage::from_pixel(32, 32, Rgba([20, 180, 150, 255]))),
            32,
        );
        for pixel in black.data.as_chunks::<4>().0.iter().filter(|p| p[3] > 0) {
            for (channel, value) in pixel.iter().enumerate().take(3) {
                assert!(value.abs_diff(opaque.data[channel]) <= 1);
            }
        }
    }

    #[test]
    fn playlist_footer_has_expected_dimensions_and_blended_pixels() {
        let mut source = RgbaImage::new(PLAYLIST_FOOTER_WIDTH, PLAYLIST_FOOTER_HEIGHT);
        for (_x, y, pixel) in source.enumerate_pixels_mut() {
            *pixel = if y < PLAYLIST_FOOTER_HEIGHT / 2 {
                Rgba([255, 32, 32, 255])
            } else {
                Rgba([32, 32, 255, 255])
            };
        }

        let processed = process_image_for_playlist_footer(&DynamicImage::ImageRgba8(source));

        assert_eq!(processed.width, PLAYLIST_FOOTER_WIDTH);
        assert_eq!(processed.height, PLAYLIST_FOOTER_HEIGHT);
        let center = ((PLAYLIST_FOOTER_HEIGHT / 2 * PLAYLIST_FOOTER_WIDTH
            + PLAYLIST_FOOTER_WIDTH / 2)
            * 4) as usize;
        assert!(processed.data[center] > 20);
        assert!(processed.data[center + 2] > 20);
        assert_eq!(processed.data[center + 3], 255);

        let top = ((10 * PLAYLIST_FOOTER_WIDTH + PLAYLIST_FOOTER_WIDTH / 2) * 4) as usize;
        let bottom = (((PLAYLIST_FOOTER_HEIGHT - 10) * PLAYLIST_FOOTER_WIDTH
            + PLAYLIST_FOOTER_WIDTH / 2)
            * 4) as usize;
        assert!(processed.data[top + 2] > processed.data[top]);
        assert!(processed.data[bottom] > processed.data[bottom + 2]);
    }
}
