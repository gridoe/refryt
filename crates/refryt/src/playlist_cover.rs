//! A picture of your own as a playlist's cover: read from a file, cut square and made ready to
//! send. Asking YouTube to take it is `Api::set_playlist_cover`.

use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use image::{DynamicImage, ImageDecoder, ImageReader, Rgb, RgbImage};

/// YouTube refuses a cover smaller than this on a side.
const MIN_SIDE: u32 = 360;
/// Larger pictures are scaled down to this: more than any cover is drawn at.
const MAX_SIDE: u32 = 1200;
/// A file past this is not a photo anyone meant to pick, and reading it whole would hurt.
const MAX_FILE: u64 = 60 * 1024 * 1024;
/// What the dialog's preview is scaled to.
const PREVIEW: u32 = 400;

/// The picture types this build of `image` reads, for the file dialog.
pub const EXTENSIONS: [&str; 4] = ["jpg", "jpeg", "png", "webp"];

/// A picked picture, ready to send, and what to show meanwhile.
#[derive(Clone, Debug)]
pub struct Cover {
    pub jpeg: Arc<Vec<u8>>,
    pub preview: Arc<egui::ColorImage>,
}

/// Read a picked file into a [`Cover`]. The errors are worded for the listener.
pub fn read(path: &Path) -> Result<Cover> {
    read_at_least(path, MIN_SIDE)
}

/// [`read`], for a cover that may be as small as `min_side`: YouTube's own limit is no concern
/// of a picture that stays on this computer.
pub fn read_at_least(path: &Path, min_side: u32) -> Result<Cover> {
    let size = std::fs::metadata(path)
        .context("That file can't be read")?
        .len();
    if size > MAX_FILE {
        bail!("That picture is too large");
    }
    let mut decoder = ImageReader::open(path)
        .and_then(ImageReader::with_guessed_format)
        .context("That file can't be read")?
        .into_decoder()
        .context("That file isn't a JPEG, PNG or WebP picture")?;
    // A phone's photo is stored as the sensor saw it, with a note of which way is up.
    let turned = decoder.orientation();
    let mut picture = DynamicImage::from_decoder(decoder).context("That picture can't be read")?;
    if let Ok(turned) = turned {
        picture.apply_orientation(turned);
    }
    prepare(picture, min_side)
}

/// Cut the middle square out of `picture` and encode it.
fn prepare(picture: DynamicImage, min_side: u32) -> Result<Cover> {
    let (w, h) = (picture.width(), picture.height());
    let side = w.min(h);
    if side < min_side {
        bail!("Pick a picture at least {min_side} pixels wide and high");
    }
    let mut square = picture.crop_imm((w - side) / 2, (h - side) / 2, side, side);
    if side > MAX_SIDE {
        square = square.resize_exact(MAX_SIDE, MAX_SIDE, image::imageops::FilterType::Lanczos3);
    }
    let flat = on_white(&square);
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90)
        .encode_image(&flat)
        .context("That picture can't be converted")?;
    let small = image::imageops::resize(
        &flat,
        PREVIEW,
        PREVIEW,
        image::imageops::FilterType::Triangle,
    );
    Ok(Cover {
        jpeg: Arc::new(jpeg),
        preview: Arc::new(egui::ColorImage::from_rgb(
            [PREVIEW as usize; 2],
            small.as_raw(),
        )),
    })
}

/// A JPEG has no transparency, and dropping the alpha alone would show whatever colour the
/// see-through pixels happen to hold.
fn on_white(picture: &DynamicImage) -> RgbImage {
    if !picture.color().has_alpha() {
        return picture.to_rgb8();
    }
    let rgba = picture.to_rgba8();
    RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let [r, g, b, a] = rgba.get_pixel(x, y).0.map(u32::from);
        Rgb([r, g, b].map(|c| ((c * a + 255 * (255 - a)) / 255) as u8))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sent(cover: &Cover) -> RgbImage {
        image::load_from_memory(&cover.jpeg).unwrap().to_rgb8()
    }

    /// A wide picture loses its sides, not its shape, and a large one comes down to size.
    #[test]
    fn a_picture_is_cut_square_from_its_middle() {
        let wide = RgbImage::from_fn(3000, 1500, |x, _| {
            if (750..2250).contains(&x) {
                Rgb([200, 30, 30])
            } else {
                Rgb([0, 0, 255])
            }
        });
        let cover = prepare(DynamicImage::ImageRgb8(wide), MIN_SIDE).unwrap();
        let out = sent(&cover);
        assert_eq!(out.dimensions(), (MAX_SIDE, MAX_SIDE));
        for x in [4, MAX_SIDE / 2, MAX_SIDE - 5] {
            let [r, _, b] = out.get_pixel(x, 600).0;
            assert!(r > 180 && b < 60, "the sides are still there at {x}");
        }
        assert_eq!(cover.preview.size, [PREVIEW as usize; 2]);
    }

    #[test]
    fn a_picture_youtube_would_refuse_is_refused_here() {
        assert!(prepare(DynamicImage::new_rgb8(2000, MIN_SIDE - 1), MIN_SIDE).is_err());
        assert!(prepare(DynamicImage::new_rgb8(MIN_SIDE, MIN_SIDE), MIN_SIDE).is_ok());
    }

    #[test]
    fn see_through_pixels_become_white() {
        let clear = DynamicImage::new_rgba8(400, 400);
        let [r, g, b] = sent(&prepare(clear, MIN_SIDE).unwrap())
            .get_pixel(200, 200)
            .0;
        assert!(r > 250 && g > 250 && b > 250);
    }
}
