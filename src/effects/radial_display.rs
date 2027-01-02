use embedded_graphics::prelude::{DrawTarget, Point};

use super::filter_map_display::FilterMapDisplay;

/// Filters out pixels farther than `radius_squared` from `center`.
pub fn make_radial_display<D: DrawTarget>(
    display: &'_ mut D,
    center: Point,
    radius_squared: u64,
) -> impl DrawTarget<Color = D::Color, Error = D::Error> {
    FilterMapDisplay::new(display, move |pixel| {
        let dx = i64::from(pixel.0.x) - i64::from(center.x);
        let dy = i64::from(pixel.0.y) - i64::from(center.y);
        let distance_squared = (dx * dx + dy * dy).unsigned_abs();
        (distance_squared <= radius_squared).then_some(pixel)
    })
}
