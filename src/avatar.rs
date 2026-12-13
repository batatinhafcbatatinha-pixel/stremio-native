//! The watch party avatar's "look code": one base-36 digit per part, in the
//! web and TV apps' order (avatarModel.js), so a figure made here looks the
//! same there. This app draws a simpler figure from the same code.

const SKIN: [&str; 12] = ["#f9e0cc", "#f5d2b8", "#eec09c", "#e8b48f", "#d9a077", "#cf9670", "#b47b55", "#a8704d", "#8a5a3c", "#7c4f35", "#5a3726", "#3e261a"];
const HAIR: [&str; 15] = ["#161616", "#2a1c13", "#3c2414", "#4a2e1b", "#7b4a26", "#93401f", "#b8803f", "#e0c07e", "#f1e3c2", "#8d9196", "#d9d9d9", "#d0457f", "#3f6fd8", "#2fa66a", "#7a4fd0"];
const CLOTH: [&str; 16] = ["#1f1f22", "#3d4147", "#8d9196", "#e6e2da", "#20304f", "#3a5f9e", "#2f7f8c", "#3b7d58", "#6c7a2c", "#c08a2a", "#d4682a", "#a33b3b", "#7a1f2e", "#d46a8c", "#5d4a8f", "#6b4a33"];

/// (part, number of choices), in order.
const PARTS: [(&str, u32); 19] = [
    ("face", 5),
    ("skin", 12),
    ("build", 3),
    ("neck", 3),
    ("hairStyle", 15),
    ("hair", 15),
    ("eyeShape", 3),
    ("eyes", 7),
    ("brows", 4),
    ("nose", 4),
    ("mouth", 3),
    ("facialHair", 5),
    ("top", 13),
    ("pattern", 4),
    ("shirt", 16),
    ("accent", 16),
    ("glasses", 4),
    ("hat", 6),
    ("earrings", 3),
];

fn digits(code: &str) -> Vec<u32> {
    let mut d: Vec<u32> = code.chars().map(|c| c.to_digit(36).unwrap_or(0)).collect();
    d.resize(PARTS.len(), 0);
    d.iter().zip(PARTS.iter()).map(|(v, (_, n))| v % n).collect()
}

fn encode(d: &[u32]) -> String {
    d.iter().map(|v| std::char::from_digit(*v, 36).unwrap_or('0')).collect()
}

fn index(part: &str) -> Option<usize> {
    PARTS.iter().position(|(p, _)| *p == part)
}

/// A random figure (different every call).
pub fn random() -> String {
    let mut seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(7);
    let d: Vec<u32> = PARTS
        .iter()
        .map(|(part, n)| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            // Glasses and hats now and then, like the web's weights.
            let v = (seed % *n as u64) as u32;
            if matches!(*part, "glasses" | "hat" | "facialHair" | "earrings") && seed % 3 != 0 {
                0
            } else {
                v
            }
        })
        .collect();
    encode(&d)
}

/// The code with `part` moved to its next choice (glasses and hat: on/off).
pub fn cycle(code: &str, part: &str) -> String {
    let mut d = digits(code);
    if let Some(i) = index(part) {
        d[i] = (d[i] + 1) % PARTS[i].1;
    }
    encode(&d)
}

pub fn valid(code: &str) -> bool {
    !code.is_empty() && code.len() <= 40 && code.chars().all(|c| c.is_ascii_digit() || c.is_ascii_lowercase())
}

pub struct Look {
    pub skin: slint::Color,
    pub hair: slint::Color,
    /// 0 bald, 1 short, 2 long, 3 tall.
    pub hair_kind: i32,
    pub shirt: slint::Color,
    pub glasses: bool,
    pub hat: bool,
}

fn color(hex: &str) -> slint::Color {
    crate::themes::parse_color(hex).unwrap_or(slint::Color::from_rgb_u8(128, 128, 128))
}

pub fn look(code: &str) -> Look {
    let d = digits(code);
    let get = |part: &str| index(part).map(|i| d[i]).unwrap_or(0) as usize;
    let hair_kind = match get("hairStyle") {
        6 => 0,
        0 | 1 | 2 | 3 | 5 => 1,
        4 | 7 | 13 => 3,
        _ => 2,
    };
    Look {
        skin: color(SKIN[get("skin") % SKIN.len()]),
        hair: color(HAIR[get("hair") % HAIR.len()]),
        hair_kind,
        shirt: color(CLOTH[get("shirt") % CLOTH.len()]),
        glasses: get("glasses") != 0,
        hat: get("hat") != 0,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn codes_round_trip() {
        let code = super::random();
        assert_eq!(code.len(), 19);
        assert!(super::valid(&code));
        let next = super::cycle(&code, "hair");
        assert_ne!(code, next);
        assert_eq!(super::cycle(&"0".repeat(19), "glasses").chars().nth(16), Some('1'));
    }
}
