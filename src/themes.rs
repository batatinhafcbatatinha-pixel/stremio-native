//! Themes: Stremio's own (Blueberry, Night, Paper…) and the fork's (Cinema,
//! AMOLED, Shinobi…), from assets/themes.json, or one from an https link in
//! the web fork's format (docs/temas.md): only colors and the card corners
//! are read here, every value is checked. The choice is also the account's
//! `interfaceTheme`, so the web and TV apps follow.

use serde_json::Value;
use slint::Color;

const BUILT_IN: &str = include_str!("../assets/themes.json");
pub const URL_PREFIX: &str = "url:";
/// This app's own look, by the name the other apps give theirs. An empty
/// choice is automatic: the seasonal theme while there is one, else this look.
pub const OWN_LOOK: &str = "stremio-tv";

/// The colors the interface uses.
#[derive(Clone, Debug, PartialEq)]
pub struct Palette {
    pub bg: Color,
    pub panel: Color,
    pub raised: Color,
    pub hover: Color,
    pub accent: Color,
    pub accent_text: Color,
    pub text: Color,
    pub dim: Color,
    pub good: Color,
    pub warn: Color,
    pub overlay: Color,
    pub radius: f32,
    pub light: bool,
    pub curtain: Color,
    pub seat: Color,
    pub stage: Color,
}

impl Default for Palette {
    /// This app's own look: a dark cinema, neutral blacks that let the posters
    /// and backdrops carry the color, a violet accent kept for the main action
    /// and progress.
    fn default() -> Self {
        Palette {
            bg: rgb(0x10, 0x10, 0x14),
            panel: rgb(0x18, 0x18, 0x1e),
            raised: rgb(0x22, 0x22, 0x2a),
            hover: rgb(0x2d, 0x2d, 0x37),
            accent: rgb(0x7b, 0x5b, 0xf5),
            accent_text: rgb(0xff, 0xff, 0xff),
            text: rgb(0xf3, 0xf2, 0xf7),
            dim: rgb(0xb3, 0xb1, 0xbd),
            good: rgb(0x4c, 0xc9, 0x8a),
            warn: rgb(0xf2, 0xb3, 0x3d),
            overlay: Color::from_argb_u8(0xeb, 0x11, 0x11, 0x13),
            radius: 8.0,
            light: false,
            curtain: rgb(0x7a, 0x14, 0x24),
            seat: rgb(0x5b, 0x1a, 0x2a),
            stage: rgb(0x08, 0x06, 0x0c),
        }
    }
}

fn rgb(r: u8, g: u8, b: u8) -> Color {
    Color::from_rgb_u8(r, g, b)
}

/// "#rgb", "#rrggbb(aa)", "rgb(1, 2, 3)", "rgb(1 2 3)", "rgba(1, 2, 3, 0.5)", "black", "white", "transparent".
pub fn parse_color(text: &str) -> Option<Color> {
    let t = text.trim().to_ascii_lowercase();
    match t.as_str() {
        "black" => return Some(rgb(0, 0, 0)),
        "white" => return Some(rgb(255, 255, 255)),
        "transparent" => return Some(Color::from_argb_u8(0, 0, 0, 0)),
        _ => {}
    }
    if let Some(hex) = t.strip_prefix('#') {
        let digits: Vec<u8> = hex.chars().map(|c| c.to_digit(16).map(|d| d as u8)).collect::<Option<_>>()?;
        return match digits.len() {
            3 | 4 => {
                let v: Vec<u8> = digits.iter().map(|d| d * 17).collect();
                Some(Color::from_argb_u8(*v.get(3).unwrap_or(&255), v[0], v[1], v[2]))
            }
            6 | 8 => {
                let v: Vec<u8> = digits.chunks(2).map(|c| c[0] * 16 + c[1]).collect();
                Some(Color::from_argb_u8(*v.get(3).unwrap_or(&255), v[0], v[1], v[2]))
            }
            _ => None,
        };
    }
    let inner = t.strip_prefix("rgba(").or_else(|| t.strip_prefix("rgb("))?.strip_suffix(')')?;
    let parts: Vec<&str> = inner.split(|c: char| c == ',' || c == '/' || c.is_whitespace()).filter(|p| !p.is_empty()).collect();
    if parts.len() < 3 {
        return None;
    }
    let channel = |p: &str| -> Option<u8> { p.parse::<f32>().ok().map(|v| v.clamp(0.0, 255.0).round() as u8) };
    let alpha = match parts.get(3) {
        Some(a) if a.ends_with('%') => a.trim_end_matches('%').parse::<f32>().ok()? / 100.0,
        Some(a) => a.parse::<f32>().ok()?,
        None => 1.0,
    };
    Some(Color::from_argb_u8((alpha.clamp(0.0, 1.0) * 255.0).round() as u8, channel(parts[0])?, channel(parts[1])?, channel(parts[2])?))
}

/// `top` drawn over `bottom` with `amount` (0–1) of its strength.
fn mix(bottom: Color, top: Color, amount: f32) -> Color {
    let a = (top.alpha() as f32 / 255.0) * amount;
    let ch = |b: u8, t: u8| ((b as f32) * (1.0 - a) + (t as f32) * a).round() as u8;
    Color::from_argb_u8(255, ch(bottom.red(), top.red()), ch(bottom.green(), top.green()), ch(bottom.blue(), top.blue()))
}

fn opaque(c: Color, over: Color) -> Color {
    mix(over, Color::from_argb_u8(255, c.red(), c.green(), c.blue()), c.alpha() as f32 / 255.0)
}

/// A palette from a theme's variables (Stremio's names).
pub fn palette(theme: &Value) -> Option<Palette> {
    let vars = theme["variables"].as_object().or_else(|| theme["colors"].as_object())?;
    let get = |key: &str| vars.get(key).and_then(Value::as_str).and_then(parse_color);
    let mut p = Palette::default();
    let bg = get("background-color-primary")?;
    p.bg = opaque(bg, rgb(0, 0, 0));
    p.light = theme["scheme"] == "light";
    let secondary = get("background-color-secondary").map(|c| opaque(c, p.bg)).unwrap_or(p.bg);
    p.text = get("foreground-color-primary").map(|c| opaque(c, p.bg)).unwrap_or(if p.light { rgb(20, 20, 20) } else { p.text });
    p.dim = get("foreground-color-secondary").map(|c| opaque(c, p.bg)).unwrap_or_else(|| mix(p.bg, p.text, 0.65));
    p.accent = get("accent-background-color").map(|c| opaque(c, p.bg)).unwrap_or(p.accent);
    p.accent_text = get("accent-foreground-color").map(|c| opaque(c, p.accent)).unwrap_or(p.text);
    p.good = get("success-color").map(|c| opaque(c, p.bg)).unwrap_or(p.good);
    p.warn = get("warning-color").or_else(|| get("notice-color")).map(|c| opaque(c, p.bg)).unwrap_or(p.warn);
    // Panels sit between the two backgrounds; raised parts and hovers lean to the text and the accent.
    p.panel = mix(p.bg, secondary, 0.55);
    p.raised = match get("surface-background-color") {
        Some(surface) => mix(p.panel, surface, 1.0).max_contrast(p.panel, p.text),
        None => mix(p.panel, p.text, 0.08),
    };
    p.hover = mix(p.raised, p.accent, 0.28);
    let modal = get("modal-background-color").map(|c| opaque(c, p.bg)).unwrap_or(p.panel);
    p.overlay = Color::from_argb_u8(0xe6, modal.red(), modal.green(), modal.blue());
    if let Some(radius) = theme["radius"].as_str().and_then(parse_radius) {
        p.radius = radius;
    }
    let theater = &theme["theater"];
    p.curtain = theater["curtain"].as_str().and_then(parse_color).unwrap_or(p.curtain);
    p.seat = theater["seat"].as_str().and_then(parse_color).unwrap_or(p.seat);
    p.stage = theater["stage"].as_str().and_then(parse_color).unwrap_or(p.stage);
    Some(p)
}

trait Contrast {
    fn max_contrast(self, base: Color, text: Color) -> Color;
}

impl Contrast for Color {
    /// A surface too close to its panel is lifted a little towards the text.
    fn max_contrast(self, base: Color, text: Color) -> Color {
        let diff = (self.red() as i32 - base.red() as i32).abs() + (self.green() as i32 - base.green() as i32).abs() + (self.blue() as i32 - base.blue() as i32).abs();
        if diff < 18 {
            mix(base, text, 0.08)
        } else {
            self
        }
    }
}

/// "0.5rem", "8px", "0" → pixels.
fn parse_radius(text: &str) -> Option<f32> {
    let t = text.trim();
    if t == "0" {
        return Some(0.0);
    }
    if let Some(v) = t.strip_suffix("rem") {
        return v.parse::<f32>().ok().map(|r| (r * 16.0).clamp(0.0, 24.0));
    }
    if let Some(v) = t.strip_suffix("px") {
        return v.parse::<f32>().ok().map(|r| r.clamp(0.0, 24.0));
    }
    None
}

pub struct Theme {
    pub id: String,
    pub name: String,
    pub json: Value,
}

/// The built-in themes, this app's own look first.
pub fn built_in() -> Vec<Theme> {
    let mut list = vec![Theme { id: OWN_LOOK.into(), name: "Stremio nativo".into(), json: Value::Null }];
    let themes: Vec<Value> = serde_json::from_str(BUILT_IN).unwrap_or_default();
    list.extend(themes.into_iter().filter_map(|t| Some(Theme { id: t["id"].as_str()?.to_owned(), name: t["name"].as_str()?.to_owned(), json: t })));
    list
}

/// The seasonal theme of a date.
pub fn seasonal_on(date: chrono::NaiveDate) -> Option<String> {
    built_in().into_iter().find(|t| crate::seasons::in_season(&t.json["season"], date)).map(|t| t.id)
}

/// The theme to show: the one chosen, or the season's, or this app's look.
pub fn resolve(id: &str) -> String {
    if id.is_empty() {
        seasonal_on(crate::seasons::today()).unwrap_or_else(|| OWN_LOOK.into())
    } else {
        id.to_owned()
    }
}

/// The themes to choose from: a seasonal one only in its season, or while shown.
pub fn choices(shown: &str) -> Vec<Theme> {
    let season = seasonal_on(crate::seasons::today());
    built_in().into_iter().filter(|t| !t.json["season"].is_object() || t.id == shown || Some(&t.id) == season.as_ref()).collect()
}

/// The palette of a theme id (a link's theme from its saved JSON).
pub fn palette_for(id: &str, saved_json: &str) -> Palette {
    if id.starts_with(URL_PREFIX) {
        return serde_json::from_str::<Value>(saved_json).ok().and_then(|t| from_link_json(&t)).unwrap_or_default();
    }
    built_in().into_iter().find(|t| t.id == id).and_then(|t| palette(&t.json)).unwrap_or_default()
}

/// A theme from a link (the web fork's format): its colors over its base theme.
pub fn from_link_json(json: &Value) -> Option<Palette> {
    json["name"].as_str().filter(|n| !n.trim().is_empty())?;
    let scheme_light = json["scheme"] == "light";
    let base_id = json["base"].as_str().unwrap_or(if scheme_light { "paper" } else { "night" });
    let base = built_in().into_iter().find(|t| t.id == base_id).map(|t| t.json).unwrap_or(Value::Null);
    let mut variables = base["variables"].as_object().cloned().unwrap_or_default();
    for (key, value) in json["colors"].as_object().into_iter().flatten() {
        // Only colors, and only valid ones.
        parse_color(value.as_str()?)?;
        variables.insert(key.clone(), value.clone());
    }
    let mut theme = serde_json::json!({"scheme": if scheme_light { "light" } else { "dark" }, "variables": variables});
    if let Some(radius) = json["cards"]["radius"].as_str() {
        theme["radius"] = radius.into();
    }
    if json["theater"].is_object() {
        theme["theater"] = json["theater"].clone();
    }
    palette(&theme)
}

/// Fetches a theme from an https link; (name, JSON text).
pub async fn fetch_link(url: &str) -> Result<(String, String), String> {
    if !url.starts_with("https://") {
        return Err("Só links https.".into());
    }
    let response = crate::companion::client(15).get(url).send().await.map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status()));
    }
    let text = response.text().await.map_err(|e| e.to_string())?;
    if text.len() > 64 * 1024 {
        return Err("Tema grande demais.".into());
    }
    let json: Value = serde_json::from_str(&text).map_err(|_| "Não é um tema (JSON inválido).".to_string())?;
    from_link_json(&json).ok_or_else(|| "Tema inválido (nome ou cores).".to_string())?;
    let name = json["name"].as_str().unwrap_or("").trim().chars().take(40).collect();
    Ok((name, text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors() {
        assert_eq!(parse_color("#fff"), Some(rgb(255, 255, 255)));
        assert_eq!(parse_color("rgb(12, 11, 17)"), Some(rgb(12, 11, 17)));
        assert_eq!(parse_color("rgb(2 3 2)"), Some(rgb(2, 3, 2)));
        assert_eq!(parse_color("rgba(0, 0, 0, 0.5)").map(|c| c.alpha()), Some(128));
        assert_eq!(parse_color("url(x)"), None);
    }

    #[test]
    fn every_built_in_theme_has_a_palette() {
        let themes = built_in();
        assert!(themes.len() >= 12);
        for t in themes.iter().skip(1) {
            assert!(palette(&t.json).is_some(), "{}", t.id);
        }
        assert!(palette(&themes.iter().find(|t| t.id == "paper").unwrap().json).unwrap().light);
    }

    #[test]
    fn link_theme_rejects_bad_colors() {
        let good = serde_json::json!({"name": "X", "colors": {"accent-background-color": "#ff0000"}});
        assert_eq!(from_link_json(&good).map(|p| p.accent), Some(rgb(255, 0, 0)));
        let bad = serde_json::json!({"name": "X", "colors": {"accent-background-color": "red; x"}});
        assert!(from_link_json(&bad).is_none());
    }
}
