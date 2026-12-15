//! A picture of the player's own for the game window, its taskbar button and
//! Alt+Tab. It is converted to `game-icon.ico` beside the launcher's settings,
//! so updates keep it and the picked file can be moved or deleted. That file is
//! the whole setting: vodka.exe is told where it is (`LARP_WINDOW_ICON`) and is
//! never modified, since its pipeline manifest is keyed by its own bytes.
use std::{
    fs::{self, File},
    io::{Cursor, Read},
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, anyhow, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{
    DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, RgbaImage, imageops::{self, FilterType},
};
use tauri::{State, async_runtime};

use crate::{Launcher, Reply, platform, reply, settings, settings_write};

const NAME: &str = "game-icon.ico";
/// What Windows asks for at 100% to 300% scaling, and Explorer's largest.
const SIZES: [u32; 8] = [16, 20, 24, 32, 40, 48, 64, 256];
const MAX_BYTES: u64 = 32 << 20;
const MAX_SIDE: u32 = 8192;
/// Twice the size it is shown at, for high-DPI screens.
const PREVIEW: u32 = 80;

#[tauri::command]
pub async fn set_game_icon(state: State<'_, Launcher>, path: PathBuf) -> Reply<String> {
    let state = state.inner().clone();
    async_runtime::spawn_blocking(move || {
        // A large photo takes a moment. Only the write holds up other saves.
        let icon = reply(convert(&path))?;
        let _settings = settings_write(&state.settings_io)?;
        reply((|| {
            platform::ready(&state.base)?;
            settings::atomic_write(&state.base.join(NAME), &icon)?;
            preview(&state.base).context("Reading the saved game icon")
        })())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub fn clear_game_icon(state: State<'_, Launcher>) -> Reply<()> {
    let _settings = settings_write(&state.settings_io)?;
    reply(clear(&state.base))
}

fn clear(base: &Path) -> Result<()> {
    match fs::remove_file(base.join(NAME)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(error).context("Removing the game icon")
        }
        _ => Ok(()),
    }
}

/// Hands the saved icon, if any, to a Play command.
pub(crate) fn apply(child: &mut Command, base: &Path) {
    let icon = base.join(NAME);
    if icon.is_file() {
        child.env("LARP_WINDOW_ICON", icon);
    }
}

/// The saved icon as a small `data:` URL. A missing or damaged file is no icon.
pub(crate) fn preview(base: &Path) -> Option<String> {
    let bytes = read(&base.join(NAME)).ok()?;
    let icon = image::load_from_memory_with_format(&bytes, ImageFormat::Ico).ok()?;
    let mut png = Cursor::new(Vec::new());
    icon.resize(PREVIEW, PREVIEW, FilterType::Triangle)
        .write_to(&mut png, ImageFormat::Png)
        .ok()?;
    Some(format!("data:image/png;base64,{}", STANDARD.encode(png.into_inner())))
}

fn read(path: &Path) -> Result<Vec<u8>> {
    ensure!(path.is_file(), "Choose a PNG, JPEG, WebP, BMP or ICO image.");
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(MAX_BYTES + 1).read_to_end(&mut bytes))
        .with_context(|| format!("Reading {}", path.display()))?;
    ensure!(
        bytes.len() as u64 <= MAX_BYTES,
        "This image is too large. Choose one up to 32 MB and 8192 × 8192 pixels."
    );
    Ok(bytes)
}

fn convert(path: &Path) -> Result<Vec<u8>> {
    let picture = decode(&read(path)?).map_err(|error| match error {
        image::ImageError::Limits(_) => {
            anyhow!("This image is too large. Choose one up to 32 MB and 8192 × 8192 pixels.")
        }
        _ => anyhow!("Choose a PNG, JPEG, WebP, BMP or ICO image."),
    })?;
    encode(picture)
}

/// Goes by the contents, not the file's extension.
fn decode(bytes: &[u8]) -> image::ImageResult<DynamicImage> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    // Phone photos are often stored sideways, with a note to turn them.
    let orientation = decoder.orientation()?;
    let mut picture = DynamicImage::from_decoder(decoder)?;
    picture.apply_orientation(orientation);
    Ok(picture)
}

fn encode(picture: DynamicImage) -> Result<Vec<u8>> {
    // Scale with premultiplied alpha, or the colour hidden in transparent
    // pixels bleeds into the edges.
    let mut picture = picture.into_rgba8();
    for pixel in picture.pixels_mut() {
        let alpha = u16::from(pixel[3]);
        for channel in &mut pixel.0[..3] {
            *channel = ((u16::from(*channel) * alpha + 127) / 255) as u8;
        }
    }
    let mut picture = DynamicImage::from(picture);
    if picture.width().max(picture.height()) > 1024 {
        picture = picture.resize(1024, 1024, FilterType::Triangle);
    }
    let frames = SIZES
        .iter()
        .map(|&size| {
            let frame = square(&picture, size);
            // The usual layout: only the largest picture is a PNG.
            if size < 256 {
                return Ok(bitmap(&frame));
            }
            let mut png = Cursor::new(Vec::new());
            frame.write_to(&mut png, ImageFormat::Png)?;
            Ok(png.into_inner())
        })
        .collect::<Result<Vec<_>>>()?;

    let mut icon = Vec::new();
    for field in [0, 1, SIZES.len() as u16] {
        icon.extend(field.to_le_bytes());
    }
    let mut offset = 6 + 16 * SIZES.len();
    for (size, frame) in SIZES.iter().zip(&frames) {
        // 256 is written as 0.
        icon.extend([*size as u8, *size as u8, 0, 0, 1, 0, 32, 0]);
        icon.extend((frame.len() as u32).to_le_bytes());
        icon.extend((offset as u32).to_le_bytes());
        offset += frame.len();
    }
    icon.extend(frames.into_iter().flatten());
    Ok(icon)
}

/// `picture` (premultiplied) scaled to fit and centred, with straight alpha.
fn square(picture: &DynamicImage, size: u32) -> RgbaImage {
    let mut fitted = picture.resize(size, size, FilterType::Lanczos3).into_rgba8();
    for pixel in fitted.pixels_mut() {
        let alpha = u16::from(pixel[3]).max(1);
        for channel in &mut pixel.0[..3] {
            *channel = ((u16::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
        }
    }
    let mut frame = RgbaImage::new(size, size);
    let (x, y) = ((size - fitted.width()) / 2, (size - fitted.height()) / 2);
    imageops::replace(&mut frame, &fitted, x.into(), y.into());
    frame
}

/// A 32-bit icon bitmap: the header with doubled height, the rows bottom up
/// as BGRA, then the 1-bit mask for what ignores alpha.
fn bitmap(frame: &RgbaImage) -> Vec<u8> {
    let (width, height) = frame.dimensions();
    let mut out = Vec::new();
    for field in [40, width, height * 2, 1 | 32 << 16, 0, 0, 0, 0, 0, 0] {
        out.extend(field.to_le_bytes());
    }
    for row in frame.rows().rev() {
        out.extend(row.flat_map(|pixel| [pixel[2], pixel[1], pixel[0], pixel[3]]));
    }
    for row in frame.rows().rev() {
        let mut mask = vec![0; width.div_ceil(32) as usize * 4];
        for (x, pixel) in row.enumerate() {
            if pixel[3] == 0 {
                mask[x / 8] |= 0x80 >> (x % 8);
            }
        }
        out.extend(mask);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    const RED: Rgba<u8> = Rgba([255, 0, 0, 255]);

    fn saved(dir: &Path, name: &str, picture: &DynamicImage, format: ImageFormat) -> PathBuf {
        let path = dir.join(name);
        picture.save_with_format(&path, format).unwrap();
        path
    }

    /// Every picture in `icon`, read back on its own.
    fn frames(icon: &[u8]) -> Vec<RgbaImage> {
        (0..usize::from(icon[4]))
            .map(|i| {
                let entry = &icon[6 + i * 16..][..16];
                let field = |at: usize| u32::from_le_bytes(entry[at..at + 4].try_into().unwrap()) as usize;
                let mut single = vec![0, 0, 1, 0, 1, 0];
                single.extend(&entry[..12]);
                single.extend(22u32.to_le_bytes());
                single.extend(&icon[field(12)..][..field(8)]);
                image::load_from_memory_with_format(&single, ImageFormat::Ico).unwrap().into_rgba8()
            })
            .collect()
    }

    #[test]
    fn a_wide_picture_is_centred_at_every_size_without_dark_edges() {
        // Red on the left, transparent black on the right.
        let picture = RgbaImage::from_fn(200, 100, |x, _| if x < 100 { RED } else { Rgba([0; 4]) });
        let icon = encode(picture.into()).unwrap();
        let frames = frames(&icon);
        assert_eq!(frames.iter().map(|f| f.width()).collect::<Vec<_>>(), SIZES);
        for frame in frames {
            let size = frame.width();
            assert_eq!(frame.height(), size);
            assert_eq!(*frame.get_pixel(size / 4, size / 2), RED);
            assert_eq!(frame.get_pixel(size / 4, 0)[3], 0);
            assert_eq!(frame.get_pixel(size / 4, size - 1)[3], 0);
            assert_eq!(frame.get_pixel(size - 1, size / 2)[3], 0);
            for pixel in frame.pixels().filter(|pixel| pixel[3] > 8) {
                assert!(pixel[0] > 240 && pixel[1] == 0, "{size}: {pixel:?}");
            }
        }
    }

    #[test]
    fn the_picture_keeps_its_top_at_the_top() {
        let picture = RgbaImage::from_fn(64, 64, |_, y| if y < 32 { RED } else { Rgba([0, 0, 255, 255]) });
        for frame in frames(&encode(picture.into()).unwrap()) {
            assert_eq!(*frame.get_pixel(8, 0), RED);
            assert_eq!(*frame.get_pixel(8, frame.height() - 1), Rgba([0, 0, 255, 255]));
        }
    }

    #[test]
    fn every_offered_format_works_whatever_the_extension_says() {
        let dir = tempfile::tempdir().unwrap();
        let picture = DynamicImage::from(image::RgbImage::from_pixel(48, 48, image::Rgb([255, 0, 0])));
        for format in [ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::WebP, ImageFormat::Bmp] {
            let path = saved(dir.path(), "picture.png", &picture, format);
            assert_eq!(frames(&convert(&path).unwrap()).len(), SIZES.len(), "{format:?}");
        }
        let icon = dir.path().join("own.ico");
        fs::write(&icon, encode(picture).unwrap()).unwrap();
        assert_eq!(*frames(&convert(&icon).unwrap())[7].get_pixel(128, 128), RED);
    }

    #[test]
    fn unusable_files_are_refused_with_a_plain_reason() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("picture.png");
        let reason = || convert(&path).unwrap_err().to_string();
        let format = "Choose a PNG, JPEG, WebP, BMP or ICO image.";
        let size = "This image is too large. Choose one up to 32 MB and 8192 × 8192 pixels.";
        assert_eq!(reason(), format);
        for bytes in [&b""[..], b"<svg/>", b"\x89PNG\r\n\x1a\ntruncated"] {
            fs::write(&path, bytes).unwrap();
            assert_eq!(reason(), format);
        }
        saved(dir.path(), "picture.png", &RgbaImage::new(MAX_SIDE + 1, 1).into(), ImageFormat::Png);
        assert_eq!(reason(), size);
        File::create(&path).unwrap().set_len(MAX_BYTES + 1).unwrap();
        assert_eq!(reason(), size);
    }

    #[test]
    fn the_saved_file_is_the_whole_setting() {
        let base = tempfile::tempdir().unwrap();
        let passed = || {
            let mut child = Command::new("vodka.exe");
            apply(&mut child, base.path());
            child.get_envs().next().map(|(key, value)| (key.to_owned(), value.unwrap().to_owned()))
        };
        assert_eq!((passed(), preview(base.path())), (None, None));

        let file = base.path().join(NAME);
        fs::write(&file, encode(RgbaImage::from_pixel(8, 8, RED).into()).unwrap()).unwrap();
        assert_eq!(passed(), Some(("LARP_WINDOW_ICON".into(), file.clone().into())));
        assert!(preview(base.path()).unwrap().starts_with("data:image/png;base64,iVBOR"));

        fs::write(&file, b"damaged").unwrap();
        assert_eq!(preview(base.path()), None);
        clear(base.path()).unwrap();
        clear(base.path()).unwrap();
        assert_eq!(passed(), None);
    }
}
