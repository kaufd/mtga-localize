use engine::Lang;
use std::{fs, io, path::Path};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    pub card: Lang,
    pub ui: Lang,
}
impl Settings {
    pub fn load(path: &Path, locale: &str) -> Self {
        let mut settings = Self {
            card: Lang::Ru,
            ui: if locale.starts_with("ru") {
                Lang::Ru
            } else {
                Lang::En
            },
        };
        if let Ok(data) = fs::read_to_string(path) {
            for line in data.lines() {
                match line {
                    "card=en" => settings.card = Lang::En,
                    "card=ru" => settings.card = Lang::Ru,
                    "ui=en" => settings.ui = Lang::En,
                    "ui=ru" => settings.ui = Lang::Ru,
                    _ => (),
                }
            }
        }
        settings
    }
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?
        }
        fs::write(
            path,
            format!("card={}\nui={}\n", self.card.code(), self.ui.code()),
        )
    }
}
