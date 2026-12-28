//! Headless preview rendering for simulator frames.
//!
//! The real simulator links SDL2 and needs a display. These screenshots draw
//! the same rendering helpers into [`MockDisplay`] and encode PNGs directly so
//! they work on headless machines as well.

use std::{
    error::Error,
    fs, io,
    path::{Path, PathBuf},
};

use chrono::TimeDelta;
use embedded_graphics::pixelcolor::BinaryColor;

use crate::{
    apps::{countdown, greeter},
    display::test_support::MockDisplay,
};

const WIDTH: u32 = 250;
const HEIGHT: u32 = 122;
const SCALE: u32 = 3;
/// Matches `BinaryColorTheme::OledBlue` in `display/sim.rs`.
const OFF_COLOR: [u8; 3] = [0, 20, 40];
const ON_COLOR: [u8; 3] = [0, 210, 255];
const DICKBUTT_BITMAP: &[u8] = include_bytes!("../assets/dickbutt.bmp");
const HEART_BITMAP: &[u8] = include_bytes!("../assets/heart_full.bmp");

/// Renders all greeter and countdown preview frames into `target/screenshots`
/// (or `WEATHER_PI_SCREENSHOT_DIR` when set).
pub fn export_all() -> Result<(), Box<dyn Error>> {
    let output_dir = std::env::var_os("WEATHER_PI_SCREENSHOT_DIR")
        .map_or_else(|| PathBuf::from("target/screenshots"), PathBuf::from);
    fs::create_dir_all(&output_dir)?;

    let dickbutt = load_bitmap(DICKBUTT_BITMAP)?;
    let heart = load_bitmap(HEART_BITMAP)?;

    let mut display = MockDisplay::new(WIDTH, HEIGHT);
    let remaining = TimeDelta::days(2) + TimeDelta::hours(5) + TimeDelta::minutes(42);
    countdown::render_frame(&mut display, remaining, &dickbutt)?;
    write_png(&display, &output_dir, "countdown-remaining")?;

    let mut display = MockDisplay::new(WIDTH, HEIGHT);
    countdown::render_frame(&mut display, TimeDelta::seconds(-1), &dickbutt)?;
    write_png(&display, &output_dir, "countdown-expired")?;

    let display = MockDisplay::new(WIDTH, HEIGHT);
    write_png(&display, &output_dir, "greeter-idle")?;

    let mut display = MockDisplay::new(WIDTH, HEIGHT);
    greeter::render_greeting(&mut display)?;
    write_png(&display, &output_dir, "greeter-greeting")?;

    // The real app picks a random seed; a fixed one keeps screenshots stable.
    let seed = 7_u64;
    let steps = 10_u64;
    for step in 1..=steps {
        greeter::render_reveal_step(&mut display, &heart, seed, (u64::MAX / steps) * step)?;
        if step == 5 {
            write_png(&display, &output_dir, "greeter-reveal-5")?;
        } else if step == steps {
            write_png(&display, &output_dir, "greeter-reveal-10")?;
        }
    }
    greeter::render_full_heart(&mut display, &heart)?;
    write_png(&display, &output_dir, "greeter-full-heart")?;

    Ok(())
}

fn load_bitmap(bytes: &'static [u8]) -> Result<tinybmp::Bmp<'static, BinaryColor>, Box<dyn Error>> {
    tinybmp::Bmp::from_slice(bytes).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid bitmap: {error:?}"),
        )
        .into()
    })
}

fn write_png(display: &MockDisplay, output_dir: &Path, name: &str) -> Result<(), Box<dyn Error>> {
    let width = WIDTH * SCALE;
    let height = HEIGHT * SCALE;
    let mut data = Vec::with_capacity(usize::try_from(width * height * 3)?);

    for y in 0..HEIGHT {
        let row_start = data.len();
        for x in 0..WIDTH {
            let color = if display.pixel(x, y) == Some(BinaryColor::On) {
                ON_COLOR
            } else {
                OFF_COLOR
            };
            for _ in 0..SCALE {
                data.extend_from_slice(&color);
            }
        }
        let row_end = data.len();
        let row = data[row_start..row_end].to_vec();
        for _ in 1..SCALE {
            data.extend_from_slice(&row);
        }
    }

    let file = fs::File::create(output_dir.join(format!("{name}.png")))?;
    let mut encoder = png::Encoder::new(file, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Best);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&data)?;

    Ok(())
}

#[test]
#[ignore = "writes PNG files; run with `mise run screenshots`"]
fn export_screenshots() {
    export_all().unwrap();
}
