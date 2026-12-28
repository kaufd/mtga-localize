const TAGS: [&str; 10] = [
    "<nobr>",
    "</nobr>",
    "<i>",
    "</i>",
    "<indent=4%>",
    "</indent>",
    "<sup>",
    "</sup>",
    "<cspace=.1em>",
    "</cspace>",
];
const SPRITE_A: &str = r#"<sprite="SpriteSheet_MiscIcons" name="arena_a">"#;

/// Converts Arena mana notation such as `o2oU` or `o(W/U)` to `{2}{U}` / `{W/U}`.
pub fn cost(mana: &str) -> Option<String> {
    if mana.is_empty() {
        return Some(String::new());
    }
    let mut out = String::new();
    let mut rest = mana;
    while let Some(after) = rest.strip_prefix('o') {
        let (symbol, next) = if let Some(inner) = after.strip_prefix('(') {
            let close = inner.find(')')?;
            let symbol = &inner[..close];
            if !valid_symbol(symbol) {
                return None;
            }
            (symbol, &inner[close + 1..])
        } else {
            let end = after.find('o').unwrap_or(after.len());
            let symbol = &after[..end];
            if symbol.is_empty() || !symbol.chars().all(|c| c.is_ascii_alphanumeric()) {
                return None;
            }
            (symbol, &after[end..])
        };
        out.push('{');
        out.push_str(symbol);
        out.push('}');
        rest = next;
    }
    rest.is_empty().then_some(out)
}

fn valid_symbol(symbol: &str) -> bool {
    !symbol.is_empty()
        && symbol
            .split('/')
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric()))
}

/// Removes the five known formatting tag pairs and normalizes `{o...}` mana tokens in rules.
pub fn rules(raw: &str) -> String {
    clean(raw, true)
}

/// Normalizes one Arena rules line; `None` drops service lines such as `CLASSLEVEL`.
pub fn rule_line(raw: &str) -> Option<String> {
    let line = rules(raw);
    if line.starts_with("CLASSLEVEL ") {
        return None;
    }
    if let Some(rest) = line.strip_prefix("STATIONLEVEL ") {
        return Some(level_line(rest, &line));
    }
    if let Some(rest) = line.strip_prefix("LEVEL ") {
        return Some(format!("LEVEL {}", level_line(rest, &line)));
    }
    Some(line)
}

fn level_line(rest: &str, original: &str) -> String {
    let mut fields = rest
        .split('[')
        .skip(1)
        .filter_map(|part| part.split_once(']').map(|(value, _)| value));
    match (fields.next(), fields.next()) {
        (Some(range), Some(size)) if !size.is_empty() => format!("{range} — {size}"),
        (Some(range), _) => range.to_owned(),
        (None, _) => original.to_owned(),
    }
}

/// Normalizes a card title, preserving the Arena `A-` marker for rebalanced cards.
pub fn title(raw: &str) -> String {
    clean(raw, false)
}

fn clean(raw: &str, mana: bool) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while !rest.is_empty() {
        if let Some(tag) = TAGS.iter().find(|tag| rest.starts_with(**tag)) {
            rest = &rest[tag.len()..];
            continue;
        }
        if rest.starts_with(SPRITE_A) {
            out.push_str("A-");
            rest = &rest[SPRITE_A.len()..];
            continue;
        }
        if mana
            && rest.starts_with("{o")
            && let Some(close) = rest.find('}')
            && let Some(symbols) = cost(&rest[1..close])
        {
            out.push_str(&symbols);
            rest = &rest[close + 1..];
            continue;
        }
        let ch = rest.chars().next().unwrap();
        out.push(ch);
        rest = &rest[ch.len_utf8()..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_costs() {
        assert_eq!(cost(""), Some(String::new()));
        assert_eq!(cost("o2oU").as_deref(), Some("{2}{U}"));
        assert_eq!(cost("o10oX").as_deref(), Some("{10}{X}"));
        assert_eq!(cost("o(W/U)").as_deref(), Some("{W/U}"));
        assert_eq!(cost("o(G/P)").as_deref(), Some("{G/P}"));
        assert_eq!(cost("o(2/W)").as_deref(), Some("{2/W}"));
        assert_eq!(cost("o(W/U/B)").as_deref(), Some("{W/U/B}"));
        assert_eq!(cost("o1o(W/U)o(W/U)").as_deref(), Some("{1}{W/U}{W/U}"));
        assert_eq!(cost("o2oUo"), None);
        assert_eq!(cost("o(W/U"), None);
        assert_eq!(cost("o(W/)"), None);
        assert_eq!(cost("2oU"), None);
    }

    #[test]
    fn removes_only_known_tags() {
        let raw = "<i>Ability</i> — <b>keep</b>\n•<indent=4%>Flying <nobr>+2/+2</nobr></indent>\n<sup>A</sup><cspace=.1em>B</cspace>";
        assert_eq!(rules(raw), "Ability — <b>keep</b>\n•Flying +2/+2\nAB");
    }

    #[test]
    fn normalizes_titles() {
        assert_eq!(
            title(
                r#"<sprite="SpriteSheet_MiscIcons" name="arena_a"><nobr>Rebalanced</nobr> <i>Card</i>"#
            ),
            "A-Rebalanced Card"
        );
        assert_eq!(
            title("<nobr>Plain</nobr> & <b>keep</b>"),
            "Plain & <b>keep</b>"
        );
    }

    #[test]
    fn normalizes_mana_in_rules() {
        assert_eq!(rules("Add {o2}{oW}."), "Add {2}{W}.");
        assert_eq!(
            rules("Pay {o1o(B/G)} or {o(W/U)o(W/U)}."),
            "Pay {1}{B/G} or {W/U}{W/U}."
        );
        assert_eq!(
            rules("Keep {T}, {o?} and <indent=5%>marker</indent=5%>."),
            "Keep {T}, {o?} and <indent=5%>marker</indent=5%>."
        );
    }
}
