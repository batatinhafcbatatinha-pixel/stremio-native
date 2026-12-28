//! The seasonal themes' calendar (the same dates as @stremio/themes, which the
//! web fork uses) and their drawings: the lights at the top corners, the
//! texture of the page, the scene of the settings and the logo.

use chrono::{Datelike, NaiveDate};
use serde_json::Value;
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

/// Days around Easter Sunday, the western or the orthodox one.
fn near_easter(date: NaiveDate, from: i64, until: i64) -> bool {
    let year = i64::from(date.year());
    let century = year / 100;
    let correction = century - century / 4;
    let cycle = year % 19;
    let moon = (19 * cycle + 15 + correction - (8 * century + 13) / 25) % 30;
    let western = moon - i64::from(moon == 29 || (moon == 28 && cycle > 10));
    let orthodox = (19 * cycle + 15) % 30 + correction - 2;
    // 1 for the first of March.
    let Some(march) = NaiveDate::from_ymd_opt(date.year(), 3, 1) else { return false };
    let march_day = date.signed_duration_since(march).num_days() + 1;
    [western, orthodox].into_iter().any(|offset| {
        let sunday = 28 + offset - (year + year / 4 + offset + 2 - correction) % 7;
        (sunday + from..=sunday + until).contains(&march_day)
    })
}

/// Whether a theme's `season` ({from, until}: month * 100 + day, or days around Easter) covers the date.
pub fn in_season(season: &Value, date: NaiveDate) -> bool {
    let (Some(from), Some(until)) = (season["from"].as_i64(), season["until"].as_i64()) else { return false };
    if season["event"] == "easter" {
        return near_easter(date, from, until);
    }
    let today = i64::from(date.month() * 100 + date.day());
    // New Year's goes over the end of the year.
    if from <= until { (from..=until).contains(&today) } else { today >= from || today <= until }
}

pub fn today() -> NaiveDate {
    chrono::Local::now().date_naive()
}

#[derive(Default)]
pub struct Art {
    pub lights: Image,
    pub lights_right: Image,
    pub texture: Image,
    pub scene: Image,
    pub logo: Image,
}

macro_rules! files {
    ($id:literal) => {
        (
            include_bytes!(concat!("../images/seasons/", $id, "-lights.svg")).as_slice(),
            include_bytes!(concat!("../images/seasons/", $id, "-lights-right.svg")).as_slice(),
            include_bytes!(concat!("../images/seasons/", $id, "-texture.svg")).as_slice(),
            include_bytes!(concat!("../images/seasons/", $id, "-scene.svg")).as_slice(),
            include_bytes!(concat!("../images/seasons/", $id, "-logo.png")).as_slice(),
        )
    };
}

/// The drawings of a seasonal theme; none for the other themes.
pub fn art(id: &str) -> Option<Art> {
    let (lights, lights_right, texture, scene, logo) = match id {
        "christmas" => files!("christmas"),
        "newyear" => files!("newyear"),
        "valentine" => files!("valentine"),
        "easter" => files!("easter"),
        "solstice" => files!("solstice"),
        "halloween" => files!("halloween"),
        _ => return None,
    };
    let svg = |data: &[u8]| Image::load_from_svg_data(data).ok();
    let logo = image::load_from_memory(logo).ok()?.to_rgba8();
    Some(Art {
        lights: svg(lights)?,
        lights_right: svg(lights_right)?,
        texture: svg(texture)?,
        scene: svg(scene)?,
        logo: Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(logo.as_raw(), logo.width(), logo.height())),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on(year: i32, month: u32, day: u32) -> String {
        crate::themes::seasonal_on(NaiveDate::from_ymd_opt(year, month, day).unwrap()).unwrap_or_default()
    }

    #[test]
    fn follows_the_dates_of_the_web_app() {
        assert_eq!(on(2026, 11, 24), "");
        assert_eq!(on(2026, 11, 25), "christmas");
        assert_eq!(on(2026, 12, 28), "christmas");
        assert_eq!(on(2026, 12, 29), "newyear");
        assert_eq!(on(2027, 1, 5), "newyear");
        assert_eq!(on(2027, 1, 6), "");
        assert_eq!(on(2027, 2, 14), "valentine");
        assert_eq!(on(2027, 10, 31), "halloween");
        // Western Easter: 28 March 2027. Orthodox: 2 May 2027.
        assert_eq!(on(2027, 3, 20), "");
        assert_eq!(on(2027, 3, 21), "easter");
        assert_eq!(on(2027, 4, 15), "");
        assert_eq!(on(2027, 5, 2), "easter");
    }

    #[test]
    fn every_seasonal_theme_has_its_drawings() {
        for theme in crate::themes::built_in().iter().filter(|t| t.json["season"].is_object()) {
            assert!(art(&theme.id).is_some(), "{}", theme.id);
        }
        assert!(art("night").is_none());
    }
}
