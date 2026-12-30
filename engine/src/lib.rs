mod log;
pub use log::*;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CardRef {
    pub instance_id: u64,
    pub grp_id: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lang {
    En,
    Ru,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Flavor {
    pub text: String,
    pub attribution: Option<String>,
    pub lang: Lang,
    pub source: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Text {
    pub name: String,
    pub cost: String,
    pub type_line: String,
    pub rules: String,
    pub characteristics: String,
    pub lang: Lang,
    pub source: String,
    pub flavor: Option<Flavor>,
    pub faces: Vec<Text>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub session: u64,
    pub active: bool,
    pub card: Option<CardRef>,
}
mod game;
pub mod hold;
mod tail;
pub use game::Game;
pub use tail::Tail;
impl Lang {
    pub fn code(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Ru => "ru",
        }
    }
}
