use std::{convert::Infallible, time::Duration};

use chrono::{DateTime, FixedOffset, TimeDelta};
use embedded_graphics::{
    draw_target::DrawTarget,
    image::Image,
    pixelcolor::BinaryColor,
    prelude::{Drawable, Point},
};

use crate::{
    apps::{AppConfig, AppError},
    clock::Clock,
    display::{Display, RefreshMode},
    effects::flip_display::make_flip_display,
};

/// Configuration for the countdown app (`countdown.toml`).
#[derive(Debug, Default, serde_derive::Deserialize, PartialEq, Eq)]
pub struct CountdownConfig {
    /// Path to the bitmap shown once the target time has passed.
    pub dickbutt_path: String,
    /// Target timestamp in RFC 3339 format.
    pub target_time: String,
}

impl CountdownConfig {
    /// Desktop simulator defaults so `mise run sim` works without `/etc`.
    #[cfg(any(all(target_arch = "x86_64", feature = "simulator"), test))]
    #[must_use]
    pub fn simulator_default() -> Self {
        Self {
            dickbutt_path: "./assets/dickbutt.bmp".to_owned(),
            target_time: "2025-04-14T19:00:00+02:00".to_owned(),
        }
    }

    /// Parses the configured target time.
    pub fn target(&self) -> Result<DateTime<FixedOffset>, chrono::ParseError> {
        DateTime::parse_from_rfc3339(&self.target_time)
    }
}

impl AppConfig for CountdownConfig {
    #[cfg(all(target_arch = "x86_64", feature = "simulator"))]
    fn simulator_default() -> Self {
        Self::simulator_default()
    }

    fn validate(&self) -> Result<(), AppError> {
        self.target()?;
        Ok(())
    }
}

fn format_remaining(remaining: TimeDelta) -> String {
    if remaining.num_days() > 0 {
        format!(
            "{} Tage\n{} Stunden\n{} Minuten",
            remaining.num_days(),
            remaining.num_hours() - remaining.num_days() * 24,
            remaining.num_minutes() - remaining.num_hours() * 60,
        )
    } else {
        format!(
            "{} Stunden\n{} Minuten",
            remaining.num_hours(),
            remaining.num_minutes() - remaining.num_hours() * 60,
        )
    }
}

/// Renders the remaining time onto any draw target.
pub fn render_time<D: DrawTarget<Color = BinaryColor, Error = Infallible>>(
    target: &mut D,
    remaining: TimeDelta,
) -> Result<(), AppError> {
    let font = u8g2_fonts::FontRenderer::new::<u8g2_fonts::fonts::u8g2_font_fub17_tr>();
    let text = format_remaining(remaining);
    let text_position = target.bounding_box().center();
    target.clear(BinaryColor::Off)?;
    font.render_aligned(
        text.as_str(),
        text_position,
        u8g2_fonts::types::VerticalPosition::Center,
        u8g2_fonts::types::HorizontalAlignment::Center,
        u8g2_fonts::types::FontColor::Transparent(BinaryColor::On),
        target,
    )?;
    Ok(())
}

/// Renders the expired-countdown bitmap, including its mirrored overlay.
pub fn render_expired<D: DrawTarget<Color = BinaryColor, Error = Infallible>>(
    target: &mut D,
    bitmap: &tinybmp::Bmp<'_, BinaryColor>,
) -> Result<(), AppError> {
    target.clear(BinaryColor::On)?;
    let image = Image::new(bitmap, Point::zero());
    image.draw(target)?;
    image.draw(&mut make_flip_display(target))?;
    Ok(())
}

/// Renders and presents one countdown frame.
pub fn render_frame<D: Display>(
    display: &mut D,
    remaining: TimeDelta,
    bitmap: &tinybmp::Bmp<'_, BinaryColor>,
) -> Result<(), AppError> {
    {
        let mut target = display.target();
        if remaining.num_seconds() > 0 {
            render_time(&mut target, remaining)?;
        } else {
            render_expired(&mut target, bitmap)?;
        }
    }
    display.present();
    Ok(())
}

/// Runs the countdown forever, refreshing once per minute.
pub fn run<D: Display, C: Clock>(
    display: &mut D,
    config: &CountdownConfig,
    clock: &C,
) -> Result<(), AppError> {
    config.validate()?;
    let target_time = config.target()?;
    let bitmap_data = std::fs::read(&config.dickbutt_path)?;
    let bitmap = tinybmp::Bmp::<BinaryColor>::from_slice(&bitmap_data).map_err(|error| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("invalid bitmap: {error:?}"),
        )
    })?;
    display.set_refresh(RefreshMode::Full);

    loop {
        let remaining = target_time - clock.now();
        render_frame(display, remaining, &bitmap)?;
        clock.sleep(Duration::from_secs(60));
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeDelta;
    use embedded_graphics::pixelcolor::BinaryColor;

    use super::{CountdownConfig, format_remaining, render_expired, render_frame, render_time};
    use crate::{
        apps::AppConfig,
        display::{Display, RefreshMode, test_support::MockDisplay},
    };

    fn test_bitmap() -> tinybmp::Bmp<'static, BinaryColor> {
        tinybmp::Bmp::<BinaryColor>::from_slice(include_bytes!("../../assets/dickbutt.bmp"))
            .unwrap()
    }

    #[test]
    fn sample_config_parses() {
        let config = config::Config::builder()
            .add_source(config::File::from_str(
                include_str!("../../assets/countdown.toml"),
                config::FileFormat::Toml,
            ))
            .build()
            .unwrap()
            .try_deserialize::<CountdownConfig>()
            .unwrap();

        assert_ne!(config.dickbutt_path, "");
        assert!(config.target().is_ok());
    }

    #[test]
    fn simulator_default_has_valid_target() {
        let config = CountdownConfig::simulator_default();
        assert!(config.target().is_ok());
        assert_ne!(config.dickbutt_path, "");
    }

    #[test]
    fn formats_minutes_and_hours() {
        assert_eq!(
            format_remaining(TimeDelta::hours(2) + TimeDelta::minutes(5)),
            "2 Stunden\n5 Minuten"
        );
    }

    #[test]
    fn formats_days_hours_and_minutes() {
        assert_eq!(
            format_remaining(TimeDelta::days(1) + TimeDelta::hours(3) + TimeDelta::minutes(4)),
            "1 Tage\n3 Stunden\n4 Minuten"
        );
    }

    #[test]
    fn renders_time_to_a_draw_target() {
        let mut display = MockDisplay::new(250, 122);
        render_time(&mut display, TimeDelta::minutes(42)).unwrap();
        assert!(display.lit_pixels() > 0);
    }

    #[test]
    fn renders_expired_bitmap_to_a_draw_target() {
        let mut display = MockDisplay::new(250, 122);
        render_expired(&mut display, &test_bitmap()).unwrap();
        assert!(display.lit_pixels() > 0);
    }

    #[test]
    fn frame_presents_both_countdown_and_expired_states() {
        let mut display = MockDisplay::new(250, 122);
        display.set_refresh(RefreshMode::Full);
        render_frame(&mut display, TimeDelta::minutes(5), &test_bitmap()).unwrap();
        assert_eq!(display.presents(), 1);
        assert!(display.lit_pixels() > 0);

        let mut expired = MockDisplay::new(250, 122);
        render_frame(&mut expired, TimeDelta::seconds(-1), &test_bitmap()).unwrap();
        assert_eq!(expired.presents(), 1);
        assert!(expired.lit_pixels() > 0);
    }

    #[test]
    fn validates_config() {
        assert!(CountdownConfig::simulator_default().validate().is_ok());
        assert!(
            CountdownConfig {
                target_time: "not-a-date".to_owned(),
                ..CountdownConfig::default()
            }
            .validate()
            .is_err()
        );
    }
}
