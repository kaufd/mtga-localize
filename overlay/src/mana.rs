// Inline mana symbols in rules text, drawn with the bundled symbol font.
use gpui::{TextSystem, px};
use std::{ops::Range, sync::OnceLock};

pub const FAMILY: &str = "OverlaySymbols";
const NUMBER: u32 = 0xe8e2d4;
const ENERGY: u32 = 0xf6c453;
const SNOW: u32 = 0xb8e4ff;
const PHYREXIAN: u32 = 0xd77fa8;
const PAW: u32 = 0xd8b48a;
const TOKENS: [&str; 12] = ["W", "U", "B", "R", "G", "C", "T", "X", "E", "H", "Si", "P"];

// Symbols GPUI really shapes with the symbol font. Empty until `register` runs.
static AVAILABLE: OnceLock<Vec<char>> = OnceLock::new();

// Adds the font and keeps only glyphs GPUI can measure in it; missing glyphs stay as text.
pub fn register(text_system: &TextSystem, bytes: &'static [u8]) {
    if let Err(e) = text_system.add_fonts(vec![bytes.into()]) {
        eprintln!("symbol font: {e}");
        let _ = AVAILABLE.set(Vec::new());
        return;
    }
    let id = text_system.resolve_font(&gpui::font(FAMILY));
    let total = candidates().count();
    let found: Vec<char> = candidates()
        .filter(|&symbol| text_system.advance(id, px(16.), symbol).is_ok())
        .collect();
    eprintln!("symbol font {FAMILY:?}: {}/{total} glyphs", found.len());
    let _ = AVAILABLE.set(found);
}

pub fn has(symbol: char) -> bool {
    AVAILABLE.get().is_some_and(|found| found.contains(&symbol))
}

fn candidates() -> impl Iterator<Item = char> {
    let numbers = (0..=20).map(|n: u32| n.to_string());
    TOKENS
        .iter()
        .map(|t| t.to_string())
        .chain(numbers)
        .filter_map(|token| part_symbol(&token).map(|(symbol, _)| symbol))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Glyph {
    pub range: Range<usize>,
    pub color: u32,
}

fn glyph(token: &str) -> Option<(char, u32)> {
    let (code, color) = match token {
        "W" => (0xe600, 0xf8f0c8),
        "U" => (0xe601, 0x6ec3f0),
        "B" => (0xe602, 0xc9b2d9),
        "R" => (0xe603, 0xf3866b),
        "G" => (0xe604, 0x7ccf8a),
        "C" => (0xe904, 0xcbc2bf),
        "T" => (0xe61a, NUMBER),
        "X" => (0xe615, NUMBER),
        "E" => (0xe907, ENERGY),
        "H" => (0xea32, PAW),
        "Si" => (0xe619, SNOW),
        digits if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) => {
            let n: u32 = digits.parse().ok().filter(|&n| n <= 20)?;
            let code = if n <= 15 { 0xe605 + n } else { 0xe62a + n - 16 };
            (code, NUMBER)
        }
        _ => return None,
    };
    Some((char::from_u32(code)?, color))
}

// P is only valid as a part of a hybrid token, not on its own.
fn part_symbol(token: &str) -> Option<(char, u32)> {
    match token {
        "P" => Some(('\u{e618}', PHYREXIAN)),
        _ => glyph(token),
    }
}

// Replaces supported `{…}` tokens whose glyph `has` confirms and returns their byte ranges in
// the result. Other tokens stay as written.
pub fn convert(text: &str, has: impl Fn(char) -> bool) -> (String, Vec<Glyph>) {
    let mut out = String::with_capacity(text.len());
    let mut glyphs = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        rest = &rest[open..];
        let Some(close) = rest.find('}') else {
            break;
        };
        let token = &rest[1..close];
        let push = |out: &mut String, glyphs: &mut Vec<Glyph>, symbol: char, color: u32| {
            let start = out.len();
            out.push(symbol);
            glyphs.push(Glyph {
                range: start..out.len(),
                color,
            });
        };
        if token.contains('/') {
            let parts: Option<Vec<(char, u32)>> = token
                .split('/')
                .map(|part| part_symbol(part).filter(|&(symbol, _)| has(symbol)))
                .collect();
            match parts {
                Some(parts) => {
                    out.push('(');
                    for (i, (symbol, color)) in parts.into_iter().enumerate() {
                        if i > 0 {
                            out.push('/');
                        }
                        push(&mut out, &mut glyphs, symbol, color);
                    }
                    out.push(')');
                }
                None => out.push_str(&rest[..=close]),
            }
        } else {
            match glyph(token).filter(|&(symbol, _)| has(symbol)) {
                Some((symbol, color)) => push(&mut out, &mut glyphs, symbol, color),
                None => out.push_str(&rest[..=close]),
            }
        }
        rest = &rest[close + 1..];
    }
    out.push_str(rest);
    (out, glyphs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn symbols(text: &str, glyphs: &[Glyph]) -> Vec<String> {
        glyphs
            .iter()
            .map(|g| text[g.range.clone()].to_string())
            .collect()
    }

    #[test]
    fn cyrillic_and_adjacent_tokens() {
        let (text, glyphs) = convert("{2}{W}{U}, {T}: цель получает +1/+1.", |_| true);
        assert_eq!(glyphs.len(), 4);
        assert_eq!(
            symbols(&text, &glyphs),
            ["\u{e607}", "\u{e600}", "\u{e601}", "\u{e61a}"]
        );
        assert!(text.ends_with(", \u{e61a}: цель получает +1/+1."));
    }

    #[test]
    fn numbers_10_to_20_match_mana_css() {
        let expected = [
            (10, 0xe60f),
            (11, 0xe610),
            (12, 0xe611),
            (13, 0xe612),
            (14, 0xe613),
            (15, 0xe614),
            (16, 0xe62a),
            (17, 0xe62b),
            (18, 0xe62c),
            (19, 0xe62d),
            (20, 0xe62e),
        ];
        for (number, code) in expected {
            let token = format!("{{{number}}}");
            let (text, glyphs) = convert(&token, |_| true);
            assert_eq!(
                symbols(&text, &glyphs),
                [char::from_u32(code).unwrap().to_string()],
                "{token}"
            );
        }
    }

    #[test]
    fn number_range_boundaries() {
        let (text, glyphs) = convert("{9}{10}{15}{16}{20}{21}", |_| true);
        assert_eq!(
            symbols(&text, &glyphs),
            ["\u{e60e}", "\u{e60f}", "\u{e614}", "\u{e62a}", "\u{e62e}"]
        );
        assert_eq!(glyphs.len(), 5);
        assert!(text.ends_with("{21}"));
    }

    #[test]
    fn single_new_symbols() {
        let (text, glyphs) = convert("{E}{H}{Si}", |_| true);
        assert_eq!(
            symbols(&text, &glyphs),
            ["\u{e907}", "\u{ea32}", "\u{e619}"]
        );
        assert_eq!(glyphs.len(), 3);
        assert_eq!(text, "\u{e907}\u{ea32}\u{e619}");
    }

    #[test]
    fn hybrid_tokens() {
        let (text, glyphs) = convert("{U/B}{U/B}", |_| true);
        assert_eq!(text, "(\u{e601}/\u{e602})(\u{e601}/\u{e602})");
        assert_eq!(
            symbols(&text, &glyphs),
            ["\u{e601}", "\u{e602}", "\u{e601}", "\u{e602}"]
        );
        let ranges: Vec<Range<usize>> = glyphs.iter().map(|g| g.range.clone()).collect();
        assert_eq!(ranges, [1..4, 5..8, 10..13, 14..17]);
        let colors: Vec<u32> = glyphs.iter().map(|g| g.color).collect();
        assert_eq!(colors, [0x6ec3f0, 0xc9b2d9, 0x6ec3f0, 0xc9b2d9]);
    }

    #[test]
    fn phyrexian_and_digit_hybrid() {
        let (text, glyphs) = convert("{W/P}{2/U}", |_| true);
        assert_eq!(text, "(\u{e600}/\u{e618})(\u{e607}/\u{e601})");
        assert_eq!(
            symbols(&text, &glyphs),
            ["\u{e600}", "\u{e618}", "\u{e607}", "\u{e601}"]
        );
        let ranges: Vec<Range<usize>> = glyphs.iter().map(|g| g.range.clone()).collect();
        assert_eq!(ranges, [1..4, 5..8, 10..13, 14..17]);
        let colors: Vec<u32> = glyphs.iter().map(|g| g.color).collect();
        assert_eq!(colors, [0xf8f0c8, PHYREXIAN, NUMBER, 0x6ec3f0]);
    }

    #[test]
    fn unsupported_tokens_stay_whole() {
        let source = "Заплатите {W/Q}, {P}, {W/}, {Q}, {Т} или {21}. Без {закрытия";
        let (text, glyphs) = convert(source, |_| true);
        assert!(glyphs.is_empty());
        assert_eq!(text, source);
    }

    #[test]
    fn mixed_supported_and_unsupported() {
        let (text, glyphs) = convert("{G/Q}{G}{X}", |_| true);
        assert_eq!(text, "{G/Q}\u{e604}\u{e615}");
        assert_eq!(glyphs[0].range, 5..8);
    }

    #[test]
    fn missing_part_keeps_hybrid_token() {
        let (text, glyphs) = convert("{G/P}{G}{W/U}", |symbol| symbol != '\u{e618}');
        assert_eq!(text, "{G/P}\u{e604}(\u{e600}/\u{e601})");
        assert_eq!(
            symbols(&text, &glyphs),
            ["\u{e604}", "\u{e600}", "\u{e601}"]
        );
    }

    #[test]
    fn missing_glyph_keeps_token() {
        let (text, glyphs) = convert("{W}{U}", |symbol| symbol == '\u{e600}');
        assert_eq!(text, "\u{e600}{U}");
        assert_eq!(glyphs.len(), 1);
    }
}
