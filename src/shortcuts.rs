//! Player shortcuts: each action's key, changeable in Settings (kept over the
//! defaults). Keys are as Slint reports them (letters, or a special key's
//! private character).

use slint::platform::Key;

/// (action, label)
pub const ACTIONS: [(&str, &str); 19] = [
    ("play_pause", "Pausar / continuar"),
    ("back", "Voltar alguns segundos"),
    ("forward", "Avançar alguns segundos"),
    ("volume_up", "Aumentar o volume"),
    ("volume_down", "Diminuir o volume"),
    ("mute", "Mudo"),
    ("fullscreen", "Tela cheia"),
    ("frame_back", "Quadro anterior"),
    ("frame_forward", "Próximo quadro"),
    ("next", "Próximo episódio"),
    ("skip", "Pular abertura / resumo"),
    ("subtitles", "Menu de legendas"),
    ("audio", "Menu de áudio"),
    ("speed_down", "Mais devagar"),
    ("speed_up", "Mais rápido"),
    ("ab_loop", "Repetir trecho (A, B, limpar)"),
    ("tech", "Informações técnicas"),
    ("channel_up", "Próximo canal"),
    ("channel_down", "Canal anterior"),
];

fn key(k: Key) -> String {
    char::from(k).to_string()
}

pub fn default_key(action: &str) -> String {
    match action {
        "play_pause" => " ".into(),
        "back" => key(Key::LeftArrow),
        "forward" => key(Key::RightArrow),
        "volume_up" => key(Key::UpArrow),
        "volume_down" => key(Key::DownArrow),
        "mute" => "m".into(),
        "fullscreen" => "f".into(),
        "frame_back" => ",".into(),
        "frame_forward" => ".".into(),
        "next" => "n".into(),
        "skip" => "s".into(),
        "subtitles" => "c".into(),
        "audio" => "a".into(),
        "speed_down" => "[".into(),
        "speed_up" => "]".into(),
        "ab_loop" => "l".into(),
        "tech" => "i".into(),
        "channel_up" => key(Key::PageUp),
        "channel_down" => key(Key::PageDown),
        _ => String::new(),
    }
}

pub fn key_for(action: &str) -> String {
    crate::settings::get().keys.get(action).cloned().unwrap_or_else(|| default_key(action))
}

fn same(a: &str, b: &str) -> bool {
    !a.is_empty() && a.to_lowercase() == b.to_lowercase()
}

/// The action of a pressed key.
pub fn action_for(text: &str) -> Option<&'static str> {
    let keys = crate::settings::get().keys;
    ACTIONS.iter().map(|(a, _)| *a).find(|a| same(&keys.get(*a).cloned().unwrap_or_else(|| default_key(a)), text))
}

/// A key's name to show.
pub fn display(text: &str) -> String {
    let named = [
        (Key::LeftArrow, "←"),
        (Key::RightArrow, "→"),
        (Key::UpArrow, "↑"),
        (Key::DownArrow, "↓"),
        (Key::PageUp, "Page Up"),
        (Key::PageDown, "Page Down"),
        (Key::Home, "Home"),
        (Key::End, "End"),
        (Key::Tab, "Tab"),
        (Key::Return, "Enter"),
        (Key::Insert, "Insert"),
        (Key::Delete, "Delete"),
        (Key::F1, "F1"),
        (Key::F2, "F2"),
        (Key::F3, "F3"),
        (Key::F4, "F4"),
        (Key::F5, "F5"),
        (Key::F6, "F6"),
        (Key::F7, "F7"),
        (Key::F8, "F8"),
        (Key::F9, "F9"),
        (Key::F10, "F10"),
        (Key::F11, "F11"),
        (Key::F12, "F12"),
    ];
    if text == " " {
        return crate::i18n::tr("Espaço");
    }
    if text.is_empty() {
        return "—".into();
    }
    named.iter().find(|(k, _)| key(k.clone()) == text).map(|(_, n)| (*n).to_owned()).unwrap_or_else(|| text.to_uppercase())
}

/// Keys that cannot be taken (Esc and Backspace leave the player).
pub fn reserved(text: &str) -> bool {
    text == key(Key::Escape) || text == key(Key::Backspace) || text.is_empty() || ["\u{10}", "\u{11}", "\u{12}"].contains(&text)
}

/// Sets `action`'s key; another action that had it gets nothing.
pub fn set(action: &str, text: &str) {
    if reserved(text) {
        return;
    }
    crate::settings::update(|s| {
        for (other, _) in ACTIONS.iter() {
            let current = s.keys.get(*other).cloned().unwrap_or_else(|| default_key(other));
            if *other != action && same(&current, text) {
                s.keys.insert((*other).to_owned(), String::new());
            }
        }
        s.keys.insert(action.to_owned(), text.to_owned());
    });
}

pub fn reset() {
    crate::settings::update(|s| s.keys.clear());
}

/// The list for Settings.
pub fn list() -> Vec<crate::Shortcut> {
    ACTIONS
        .iter()
        .map(|(action, label)| crate::Shortcut { action: (*action).into(), label: crate::i18n::tr(label).into(), key: display(&key_for(action)).into() })
        .collect()
}
