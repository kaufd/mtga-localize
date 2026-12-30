#!/usr/bin/env python3
"""Build a small, checked translation pilot package from Arena card data.

Only the Python standard library is used. The source database is opened
read-only; the resulting package is a canonical JSON file written once.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import sqlite3
import sys
import unicodedata
from pathlib import Path
from typing import Any, Callable, Iterable

PACKAGE_VERSION = "pilot-1"
SCHEMA_VERSION = 1
PRIORITY = ("manual", "community", "ai")
ANSWER_FILES = {
    "manual": "answers-manual.json",
    "community": "answers-community.json",
    "ai": "answers-ai.json",
}

TAGS = (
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
)
SPRITE_A = '<sprite="SpriteSheet_MiscIcons" name="arena_a">'
TOKEN_RE = re.compile(r"\{[^{}]*\}")


def fnv1a64(text: str) -> str:
    value = 0xCBF29CE484222325
    for byte in text.encode("utf-8"):
        value ^= byte
        value = (value * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return f"{value:016x}"


def _valid_symbol(symbol: str) -> bool:
    if not symbol:
        return False
    return all(
        part and all(ch.isascii() and ch.isalnum() for ch in part)
        for part in symbol.split("/")
    )


def normalize_cost(mana: str) -> str | None:
    if mana == "":
        return ""
    out: list[str] = []
    rest = mana
    while rest.startswith("o"):
        after = rest[1:]
        if after.startswith("("):
            close = after.find(")")
            if close < 0:
                return None
            symbol = after[1:close]
            if not _valid_symbol(symbol):
                return None
            next_rest = after[close + 1 :]
        else:
            end = after.find("o")
            if end < 0:
                end = len(after)
            symbol = after[:end]
            if not symbol or not all(ch.isascii() and ch.isalnum() for ch in symbol):
                return None
            next_rest = after[end:]
        out.append("{" + symbol + "}")
        rest = next_rest
    return "".join(out) if rest == "" else None


def _clean(raw: str, mana: bool) -> str:
    out: list[str] = []
    rest = raw
    while rest:
        tag = next((candidate for candidate in TAGS if rest.startswith(candidate)), None)
        if tag is not None:
            rest = rest[len(tag) :]
            continue
        if rest.startswith(SPRITE_A):
            out.append("A-")
            rest = rest[len(SPRITE_A) :]
            continue
        if mana and rest.startswith("{o"):
            close = rest.find("}")
            if close >= 0:
                symbols = normalize_cost(rest[1:close])
                if symbols is not None:
                    out.append(symbols)
                    rest = rest[close + 1 :]
                    continue
        out.append(rest[0])
        rest = rest[1:]
    return "".join(out)


def normalize_title(raw: str) -> str:
    return _clean(raw, False)


def normalize_rules(raw: str) -> str:
    return _clean(raw, True)


def _level_line(rest: str, original: str) -> str:
    fields: list[str] = []
    for part in rest.split("[")[1:]:
        if "]" in part:
            fields.append(part.split("]", 1)[0])
    if len(fields) >= 2 and fields[1] != "":
        return f"{fields[0]} — {fields[1]}"
    if fields:
        return fields[0]
    return original


def rule_line(raw: str) -> str | None:
    line = normalize_rules(raw)
    if line.startswith("CLASSLEVEL "):
        return None
    if line.startswith("STATIONLEVEL "):
        return _level_line(line[len("STATIONLEVEL ") :], line)
    if line.startswith("LEVEL "):
        return "LEVEL " + _level_line(line[len("LEVEL ") :], line)
    return line


def _sha256_text(text: str) -> str:
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


def _sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        while True:
            chunk = handle.read(1024 * 1024)
            if not chunk:
                break
            digest.update(chunk)
    return digest.hexdigest()


def read_answers(paths: dict[str, Path]) -> dict[str, dict[str, list[dict[str, Any]]]]:
    indexed: dict[str, dict[str, list[dict[str, Any]]]] = {}
    for source, path in paths.items():
        if source not in PRIORITY:
            raise ValueError(f"unsupported answer source: {source}")
        data = json.loads(Path(path).read_text(encoding="utf-8"))
        if not isinstance(data, list):
            raise ValueError(f"{path}: answer file must be a JSON array")
        for item in data:
            if not isinstance(item, dict) or not isinstance(item.get("key"), str):
                raise ValueError(f"{path}: invalid answer entry")
            key = item["key"]
            indexed.setdefault(key, {}).setdefault(source, []).append(item)
    return indexed


def _answer_payload(kind: str, answer: dict[str, Any]) -> tuple[Any, ...]:
    if kind == "rules":
        return (answer.get("type_line"), answer.get("rules"))
    return (answer.get("text"), answer.get("attribution"))


def resolve_answer(
    answers: dict[str, dict[str, list[dict[str, Any]]]],
    key: str,
    kind: str,
    revision: str,
) -> tuple[dict[str, Any] | None, str | None, int, str | None]:
    """Return (chosen answer, error reason, priority conflicts, source)."""
    by_source = answers.get(key, {})
    if not by_source:
        return None, "no_answer", 0, None
    matches: list[tuple[str, dict[str, Any]]] = []
    for source in PRIORITY:
        records = by_source.get(source, [])
        matching = [
            item
            for item in records
            if isinstance(item.get("revision"), str) and item["revision"] == revision
        ]
        if not matching:
            continue
        payloads = {_answer_payload(kind, item) for item in matching}
        if len(payloads) > 1:
            return None, "ambiguous_answer", 0, None
        matches.append((source, matching[0]))
    if not matches:
        return None, "revision_mismatch", 0, None
    chosen_source, chosen = matches[0]
    chosen_payload = _answer_payload(kind, chosen)
    conflicts = sum(
        1
        for _, item in matches[1:]
        if _answer_payload(kind, item) != chosen_payload
    )
    return chosen, None, conflicts, chosen_source


def _has_cyrillic(text: str) -> bool:
    return any(
        "\u0400" <= ch <= "\u04ff" or ch in "Ёё" for ch in text
    )


def _build_variant_raw(
    raw: str,
    en_norm: str,
    ru_norm: str,
    normalize: Callable[[str], str | None],
) -> str | None:
    """Recover the Arena variant spelling while preserving tags and tokens."""
    if not raw or not en_norm or not ru_norm:
        return None
    if "<" in en_norm or ">" in en_norm:
        return None
    if "<" in ru_norm or ">" in ru_norm:
        return None
    if normalize(raw) != en_norm:
        return None

    if raw.startswith("<i>") and raw.endswith("</i>") and len(raw) >= 7:
        prefix, core, suffix = "<i>", raw[3:-4], "</i>"
    else:
        prefix, core, suffix = "", raw, ""
    if "<" in core or ">" in core:
        return None

    raw_tokens = TOKEN_RE.findall(core)
    en_tokens = TOKEN_RE.findall(en_norm)
    if len(raw_tokens) != len(en_tokens):
        return None
    # The raw variant must be the normalized text with only variant token
    # spellings (and an optional outer italic wrapper) around it.
    parts: list[str] = []
    position = 0
    for match, raw_token in zip(TOKEN_RE.finditer(en_norm), raw_tokens):
        parts.append(en_norm[position : match.start()])
        parts.append(raw_token)
        position = match.end()
    parts.append(en_norm[position:])
    if core != "".join(parts):
        return None

    ru_tokens = TOKEN_RE.findall(ru_norm)
    if ru_tokens != en_tokens:
        return None
    ru_parts: list[str] = []
    position = 0
    for match, raw_token in zip(TOKEN_RE.finditer(ru_norm), raw_tokens):
        ru_parts.append(ru_norm[position : match.start()])
        ru_parts.append(raw_token)
        position = match.end()
    ru_parts.append(ru_norm[position:])
    ru_core = "".join(ru_parts)
    if "<" in ru_core or ">" in ru_core:
        return None
    ru_raw = prefix + ru_core + suffix
    if normalize(ru_raw) != ru_norm:
        return None
    return ru_raw


def _tag_base(tag: str) -> str:
    inner = tag[2:-1] if tag.startswith("</") else tag[1:-1]
    return inner.split("=", 1)[0]


def _find_phrase_positions(haystack: str, needle: str) -> list[tuple[int, int]]:
    if not needle:
        return []
    pattern = re.escape(needle)
    if needle[0].isalnum() or needle[0] == "_":
        pattern = r"(?<!\w)" + pattern
    if needle[-1].isalnum() or needle[-1] == "_":
        pattern = pattern + r"(?!\w)"
    return [(match.start(), match.end()) for match in re.finditer(pattern, haystack)]


def _parse_markup_raw(
    raw: str,
) -> tuple[str, list[dict[str, Any]], list[tuple[str, int, int, list[str]]]] | None:
    pieces = re.split(r"(<[^>]+>|\{[^{}]*\})", raw)
    normalized = ""
    spans: list[dict[str, Any]] = []
    token_groups: list[tuple[str, int, int, list[str]]] = []
    stack: list[dict[str, Any]] = []
    order = 0
    for piece in pieces:
        if not piece:
            continue
        if piece.startswith("<") and piece.endswith(">"):
            if piece not in TAGS:
                return None
            order += 1
            base = _tag_base(piece)
            if piece.startswith("</"):
                if not stack or stack[-1]["base"] != base:
                    return None
                opened = stack.pop()
                spans.append(
                    {
                        "base": base,
                        "open": opened["tag"],
                        "close": piece,
                        "start": opened["pos"],
                        "end": len(normalized),
                        "open_order": opened["order"],
                        "close_order": order,
                    }
                )
            else:
                stack.append(
                    {"base": base, "tag": piece, "pos": len(normalized), "order": order}
                )
        elif piece.startswith("{") and piece.endswith("}"):
            expanded = normalize_rules(piece)
            token_groups.append(
                (
                    piece,
                    len(normalized),
                    len(normalized) + len(expanded),
                    TOKEN_RE.findall(expanded),
                )
            )
            normalized += expanded
        else:
            normalized += normalize_rules(piece)
    if stack:
        return None
    return normalized, spans, token_groups


def _build_variant_raw_extended(
    raw: str,
    en_norm: str,
    ru_norm: str,
    normalize: Callable[[str], str | None],
) -> str | None:
    if not raw or not en_norm or not ru_norm:
        return None
    if "<" in en_norm or ">" in en_norm:
        return None
    if "<" in ru_norm or ">" in ru_norm:
        return None
    if normalize(raw) != en_norm:
        return None
    parsed = _parse_markup_raw(raw)
    if parsed is None:
        return None
    parsed_norm, spans, token_groups = parsed
    if parsed_norm != en_norm:
        return None
    en_tokens = TOKEN_RE.findall(en_norm)
    ru_tokens = TOKEN_RE.findall(ru_norm)
    if en_tokens != ru_tokens:
        return None
    flattened: list[str] = []
    for _raw_token, start, end, expanded_tokens in token_groups:
        if en_norm[start:end] != normalize_rules(_raw_token):
            return None
        if "".join(expanded_tokens) != en_norm[start:end]:
            return None
        flattened.extend(expanded_tokens)
    if flattened != en_tokens:
        return None

    # Map normalized Russian tokens back to their original raw spellings.
    ru_matches = list(TOKEN_RE.finditer(ru_norm))
    replacements: list[tuple[int, int, str]] = []
    token_index = 0
    for raw_token, _start, _end, expanded_tokens in token_groups:
        count = len(expanded_tokens)
        group = ru_matches[token_index : token_index + count]
        if len(group) != count:
            return None
        token_index += count
        span_start, span_end = group[0].start(), group[-1].end()
        if ru_norm[span_start:span_end] != "".join(m.group(0) for m in group):
            return None
        if replacements and replacements[-1][1] > span_start:
            return None
        replacements.append((span_start, span_end, raw_token))
    if token_index != len(ru_matches):
        return None
    ru_with_tokens_parts: list[str] = []
    pos_map: dict[int, int | None] = {0: 0}
    out_len = 0
    cursor = 0
    for start, end, raw_token in replacements:
        for index in range(cursor, start):
            ru_with_tokens_parts.append(ru_norm[index])
            out_len += 1
            pos_map[index + 1] = out_len
        pos_map[start] = out_len
        ru_with_tokens_parts.append(raw_token)
        out_len += len(raw_token)
        pos_map[end] = out_len
        for index in range(start + 1, end):
            pos_map[index] = None
        cursor = end
    for index in range(cursor, len(ru_norm)):
        ru_with_tokens_parts.append(ru_norm[index])
        out_len += 1
        pos_map[index + 1] = out_len
    ru_with_tokens = "".join(ru_with_tokens_parts)

    boundary_map: dict[int, int] = {0: 0, len(en_norm): len(ru_norm)}

    def set_boundary(en_pos: int, ru_pos: int) -> bool:
        existing = boundary_map.get(en_pos)
        if existing is not None and existing != ru_pos:
            return False
        boundary_map[en_pos] = ru_pos
        return True

    for span in spans:
        span["mapped"] = None
        content = en_norm[span["start"] : span["end"]]
        if not content:
            continue
        en_occ = _find_phrase_positions(en_norm, content)
        ru_occ = _find_phrase_positions(ru_norm, content)
        if not en_occ or len(en_occ) != len(ru_occ):
            continue
        for index, (en_start, en_end) in enumerate(en_occ):
            if en_start == span["start"] and en_end == span["end"]:
                ru_start, ru_end = ru_occ[index]
                if not set_boundary(en_start, ru_start) or not set_boundary(
                    en_end, ru_end
                ):
                    return None
                span["mapped"] = (ru_start, ru_end)
                break
    for span in spans:
        if span["mapped"] is not None:
            continue
        start, end = span["start"], span["end"]
        if start in boundary_map and end in boundary_map:
            ru_start, ru_end = boundary_map[start], boundary_map[end]
            if ru_start <= ru_end:
                span["mapped"] = (ru_start, ru_end)
        if span["mapped"] is None:
            return None
    ordered = sorted(boundary_map.items())
    for index in range(1, len(ordered)):
        if ordered[index][1] < ordered[index - 1][1]:
            return None
    events: list[tuple[int, int, str]] = []
    for span in spans:
        ru_start, ru_end = span["mapped"]
        if ru_start not in pos_map or ru_end not in pos_map:
            return None
        raw_start, raw_end = pos_map[ru_start], pos_map[ru_end]
        if raw_start is None or raw_end is None or raw_start > raw_end:
            return None
        events.append((raw_start, span["open_order"], span["open"]))
        events.append((raw_end, span["close_order"], span["close"]))
    def event_key(item: tuple[int, int, str]) -> tuple[int, int]:
        return item[0], item[1]

    events.sort(key=event_key)
    parts: list[str] = []
    cursor = 0
    for position, _order, tag in events:
        if position < cursor:
            return None
        parts.append(ru_with_tokens[cursor:position])
        parts.append(tag)
        cursor = position
    parts.append(ru_with_tokens[cursor:])
    ru_raw = "".join(parts)
    if normalize(ru_raw) != ru_norm:
        return None
    if TAG_RE.findall(ru_raw) != TAG_RE.findall(raw):
        return None
    return ru_raw


def _build_loc_variants(
    loc_id: int,
    variants: dict[int, dict[int, str | None]],
    canonical_en: str,
    ru_norm: str,
    normalize: Callable[[str], str | None],
    extended: bool = False,
) -> dict[int, str] | None:
    rows = variants.get(loc_id)
    if not rows or "<" in ru_norm or ">" in ru_norm:
        return None
    builder = _build_variant_raw_extended if extended else _build_variant_raw
    built: dict[int, str] = {}
    for formatted, raw in sorted(rows.items()):
        if not isinstance(formatted, int) or not isinstance(raw, str) or raw == "":
            return None
        en_norm = normalize(raw)
        if en_norm != canonical_en or not en_norm:
            return None
        ru_raw = builder(raw, en_norm, ru_norm, normalize)
        if ru_raw is None or ru_raw == "":
            return None
        built[formatted] = ru_raw
    return built or None


def _parse_ability_pairs(value: str) -> list[int] | None:
    pairs: list[int] = []
    for entry in value.split(","):
        if entry == "":
            continue
        if entry.count(":") != 1:
            return None
        _, right = entry.split(":", 1)
        try:
            pairs.append(int(right))
        except ValueError:
            return None
    return pairs


def _resolve_proposals(
    proposals: dict[int, dict[str, set[tuple[tuple[int, str], ...]]]],
) -> tuple[dict[int, dict[int, str]], set[int], int]:
    resolved_entries: dict[int, dict[int, str]] = {}
    conflict_loc_ids: set[int] = set()
    priority_conflicts = 0
    for loc_id, by_source in proposals.items():
        for source_index, source in enumerate(PRIORITY):
            outputs = by_source.get(source)
            if not outputs:
                continue
            if len(outputs) > 1:
                conflict_loc_ids.add(loc_id)
                break
            signature = next(iter(outputs))
            resolved_entries[loc_id] = dict(signature)
            for lower in PRIORITY[source_index + 1 :]:
                for lower_output in by_source.get(lower, ()):
                    if lower_output != signature:
                        priority_conflicts += 1
            break
    return resolved_entries, conflict_loc_ids, priority_conflicts


def _ensure_no_sidecars(database_path: Path) -> None:
    bases = [database_path]
    resolved = database_path.resolve()
    if resolved != database_path:
        bases.append(resolved)
    for base in bases:
        for suffix in ("-wal", "-shm", "-journal"):
            sidecar = Path(str(base) + suffix)
            if sidecar.exists():
                raise RuntimeError(f"SQLite sidecar file present: {sidecar}")


def _load_database(
    conn: sqlite3.Connection,
) -> tuple[
    list[tuple[Any, ...]],
    dict[int, dict[int, str | None]],
    set[int],
    set[int],
    set[int],
    dict[int, set[int]],
    dict[int, set[str]],
]:
    tables = {
        row[0]
        for row in conn.execute(
            "SELECT name FROM sqlite_master WHERE type = 'table'"
        )
    }
    required = {"Cards", "Localizations_enUS"}
    if not required <= tables:
        missing = ", ".join(sorted(required - tables))
        raise ValueError(f"unsupported database schema: missing {missing}")

    cards = list(
        conn.execute(
            "SELECT GrpId, TitleId, AltTitleId, InterchangeableTitleId, "
            "TypeTextId, SubtypeTextId, FlavorTextId, ReminderTextId, "
            "AbilityIds, HiddenAbilityIds, OldSchoolManaText, Power, Toughness "
            "FROM Cards ORDER BY GrpId"
        )
    )
    variants: dict[int, dict[int, str | None]] = {}
    for loc_id, formatted, loc in conn.execute(
        "SELECT LocId, Formatted, Loc FROM Localizations_enUS ORDER BY LocId, Formatted"
    ):
        variants.setdefault(int(loc_id), {})[int(formatted)] = loc

    title_ids: set[int] = set()
    prompt_ids: set[int] = set()
    enum_ids: set[int] = set()
    enum_types: dict[int, set[str]] = {}
    if "Prompts" in tables:
        prompt_ids = {
            int(row[0]) for row in conn.execute("SELECT LocId FROM Prompts") if row[0]
        }
    if "Enums" in tables:
        for enum_type, loc_id in conn.execute("SELECT Type, LocId FROM Enums"):
            if loc_id:
                enum_ids.add(int(loc_id))
                enum_types.setdefault(int(loc_id), set()).add(str(enum_type))
    refs: dict[int, set[int]] = {}

    def reference(loc_id: Any, grp_id: int) -> None:
        if isinstance(loc_id, int) and loc_id != 0:
            refs.setdefault(loc_id, set()).add(grp_id)

    for row in cards:
        (
            grp_id,
            title_id,
            alt_title_id,
            interchangeable_id,
            type_id,
            subtype_id,
            flavor_id,
            reminder_id,
            ability_ids,
            hidden_ids,
        ) = row[:10]
        grp_id = int(grp_id)
        for loc_id in (title_id, alt_title_id, interchangeable_id):
            if isinstance(loc_id, int) and loc_id != 0:
                title_ids.add(loc_id)
                reference(loc_id, grp_id)
        for loc_id in (type_id, subtype_id, flavor_id, reminder_id):
            reference(loc_id, grp_id)
        for field in (ability_ids, hidden_ids):
            if not isinstance(field, str):
                continue
            for entry in field.split(","):
                if entry.count(":") == 1:
                    _, right = entry.split(":", 1)
                    try:
                        reference(int(right), grp_id)
                    except ValueError:
                        pass
    return cards, variants, title_ids, prompt_ids, enum_ids, refs, enum_types


NUMBER_RE = re.compile(r"[+\-−]?\d+")
WORD_RE = re.compile(r"[^\W_]+", re.UNICODE)
TAG_RE = re.compile(r"<[^>]+>")


def _contains_words(haystack: str, needle: str) -> bool:
    needle_words = WORD_RE.findall(needle.casefold())
    if not needle_words:
        return False
    haystack_words = WORD_RE.findall(haystack.casefold())
    width = len(needle_words)
    return any(
        haystack_words[index : index + width] == needle_words
        for index in range(len(haystack_words) - width + 1)
    )


def _has_self_reference(
    english_name: str,
    english_rules: str,
    russian_name: str,
    russian_rules: str,
    include_first_word: bool = True,
    ignore_first_word_articles: bool = False,
) -> bool:
    ru_name = russian_name.strip().casefold()
    if ru_name and ru_name in russian_rules.casefold():
        return True
    english_candidates = [english_name, english_name.split(",", 1)[0]]
    without_prefix = english_name[2:] if english_name.startswith("A-") else english_name
    if without_prefix != english_name:
        english_candidates.extend(
            [without_prefix, without_prefix.split(",", 1)[0]]
        )
    if include_first_word:
        first_word = WORD_RE.search(without_prefix)
        if first_word and not (
            ignore_first_word_articles
            and first_word.group(0).casefold() in {"the", "a", "an"}
        ):
            english_candidates.append(first_word.group(0))
    return any(
        _contains_words(english_rules, candidate)
        for candidate in english_candidates
        if candidate.strip()
    )


def _numbers(text: str) -> list[str]:
    without_tokens = TOKEN_RE.sub("", text)
    return sorted(
        match.group(0).replace("−", "-") for match in NUMBER_RE.finditer(without_tokens)
    )


def _numbers_by_line(en_text: str, ru_text: str) -> bool:
    en_lines = en_text.split("\n")
    ru_lines = ru_text.split("\n")
    if len(en_lines) != len(ru_lines):
        return False
    return all(
        _numbers(en_line) == _numbers(ru_line)
        for en_line, ru_line in zip(en_lines, ru_lines)
    )


def _card_english_block(
    row: tuple[Any, ...],
    variants: dict[int, dict[int, str | None]],
    reserved_ids: set[int] | None = None,
    reject_reminder: bool = False,
    allow_service_lines: bool = False,
) -> tuple[dict[str, Any] | None, str | None]:
    (
        grp_raw,
        title_id,
        _alt_title_id,
        _interchangeable_id,
        type_id,
        subtype_id,
        _flavor_id,
        reminder_id,
        ability_ids,
        _hidden_ids,
        mana,
        power,
        toughness,
    ) = row
    grp_id = int(grp_raw)
    if title_id == 0 or type_id == 0:
        return None, "missing_title_or_type"
    if reject_reminder and reminder_id != 0:
        return None, "reminder_present"
    title_raw = variants.get(int(title_id), {}).get(1)
    if not isinstance(title_raw, str) or title_raw == "":
        return None, "missing_title_en"
    name = normalize_title(title_raw)
    type_raw = variants.get(int(type_id), {}).get(1)
    if not isinstance(type_raw, str) or type_raw == "":
        return None, "missing_type_en"
    type_en = normalize_title(type_raw)
    type_line_en = type_en
    subtype_en: str | None = None
    if subtype_id != 0:
        subtype_raw = variants.get(int(subtype_id), {}).get(1)
        if not isinstance(subtype_raw, str) or subtype_raw == "":
            return None, "missing_subtype_en"
        subtype_en = normalize_title(subtype_raw)
        type_line_en = f"{type_en} — {subtype_en}"
    if not isinstance(ability_ids, str):
        return None, "ability_format"
    ability_locs = _parse_ability_pairs(ability_ids)
    if ability_locs is None:
        return None, "ability_format"
    if not ability_locs:
        return None, "no_rules"
    ability_lines: list[str] = []
    ability_entries: list[tuple[int, str]] = []
    service_dropped = 0
    filtered_locs: list[int] = []
    for loc_id in ability_locs:
        if reserved_ids is not None and loc_id in reserved_ids:
            return None, "ability_reserved"
        raw = variants.get(loc_id, {}).get(1)
        if not isinstance(raw, str) or raw == "":
            return None, "missing_ability_en"
        line = rule_line(raw)
        if line is None:
            if not allow_service_lines:
                return None, "service_line"
            service_dropped += 1
            continue
        filtered_locs.append(loc_id)
        ability_lines.append(line)
        ability_entries.append((loc_id, raw))
    ability_locs = filtered_locs
    service_locs = [
        loc_id
        for loc_id in _parse_ability_pairs(ability_ids) or []
        if variants.get(loc_id, {}).get(1) is not None
        and rule_line(variants[loc_id][1]) is None
    ]
    cost = normalize_cost(mana if isinstance(mana, str) else "")
    if cost is None:
        return None, "complex_cost"
    if (power == "" or power is None) and (toughness == "" or toughness is None):
        characteristics = ""
    else:
        characteristics = f"{power}/{toughness}"
    rules_en = "\n".join(ability_lines)
    if not rules_en:
        return None, "empty_rules"
    revision = fnv1a64(
        f"{name}\0{type_line_en}\0{cost}\0{rules_en}\0{characteristics}"
    )
    return {
        "grp_id": grp_id,
        "title_id": title_id,
        "type_id": type_id,
        "subtype_id": subtype_id,
        "flavor_id": _flavor_id,
        "ability_locs": ability_locs,
        "ability_lines": ability_lines,
        "ability_entries": ability_entries,
        "service_dropped": service_dropped,
        "service_locs": service_locs,
        "name": name,
        "type_en": type_en,
        "subtype_en": subtype_en,
        "type_line_en": type_line_en,
        "rules_en": rules_en,
        "revision": revision,
    }, None


def _card_candidate(
    row: tuple[Any, ...],
    variants: dict[int, dict[int, str | None]],
    reserved_ids: set[int],
    refs: dict[int, set[int]],
    max_affected: int,
    answers: dict[str, dict[str, list[dict[str, Any]]]],
    conflicts: list[int],
) -> tuple[dict[str, Any] | None, str | None]:
    block, error = _card_english_block(
        row, variants, reserved_ids=reserved_ids, reject_reminder=True
    )
    if block is None:
        return None, error
    grp_id = block["grp_id"]
    name = block["name"]
    type_en = block["type_en"]
    subtype_en = block["subtype_en"]
    type_id = block["type_id"]
    subtype_id = block["subtype_id"]
    flavor_id = block["flavor_id"]
    ability_locs = block["ability_locs"]
    ability_lines = block["ability_lines"]
    ability_entries = block["ability_entries"]
    type_line_en = block["type_line_en"]
    rules_en = block["rules_en"]
    revision = block["revision"]

    answer, reason, resolved, answer_source = resolve_answer(
        answers, f"rules:{grp_id}", "rules", revision
    )
    if answer is None:
        return None, reason
    conflicts.append(resolved)
    ru_name = answer.get("name")
    ru_type_line = answer.get("type_line")
    ru_rules = answer.get("rules")
    if (
        not isinstance(ru_name, str)
        or not isinstance(ru_type_line, str)
        or not isinstance(ru_rules, str)
    ):
        return None, "bad_rules_answer"
    if not _has_cyrillic(ru_type_line) or not _has_cyrillic(ru_rules):
        return None, "untranslated"
    if _has_self_reference(name, rules_en, ru_name, ru_rules):
        return None, "own_name_in_rules"
    if not _numbers_by_line(type_line_en, ru_type_line):
        return None, "numbers_mismatch"

    if subtype_id != 0:
        if ru_type_line.count(" — ") != 1:
            return None, "type_split"
        ru_type, ru_subtype = ru_type_line.split(" — ", 1)
        if not ru_type.strip() or not ru_subtype.strip():
            return None, "type_split"
        if not _has_cyrillic(ru_type) or not _has_cyrillic(ru_subtype):
            return None, "untranslated"
    else:
        if " — " in ru_type_line or not ru_type_line.strip():
            return None, "type_split"
        ru_type, ru_subtype = ru_type_line, None

    en_line_counts = [len(line.split("\n")) for line in ability_lines]
    ru_segments = ru_rules.split("\n")
    if sum(en_line_counts) != len(ru_segments):
        return None, "rules_lines"
    ru_abilities: list[str] = []
    index = 0
    for en_line, count in zip(ability_lines, en_line_counts):
        segment = "\n".join(ru_segments[index : index + count])
        index += count
        if not segment.strip() or not _has_cyrillic(segment):
            return None, "untranslated_segment"
        if not _numbers_by_line(en_line, segment):
            return None, "numbers_mismatch"
        ru_abilities.append(segment)

    entries: dict[int, dict[int, str]] = {}
    entry_sources: dict[int, str] = {}
    omissions: dict[str, str] = {}

    def add_loc(
        loc_id: int,
        canonical_en: str,
        ru_norm: str,
        normalize: Callable[[str], str | None],
        reason_name: str,
        source: str,
    ) -> str | None:
        if loc_id in reserved_ids:
            return "reserved_key"
        built = _build_loc_variants(loc_id, variants, canonical_en, ru_norm, normalize)
        if built is None:
            return reason_name
        if loc_id in entries and entries[loc_id] != built:
            return "same_card_conflict"
        entries[loc_id] = built
        entry_sources[loc_id] = source
        return None

    rules_source = answer_source or "unknown"

    def too_common(loc_id: int) -> bool:
        return len(refs.get(loc_id, ())) > max_affected

    type_key = int(type_id)
    if type_key in reserved_ids or too_common(type_key):
        omissions["type"] = "reserved" if type_key in reserved_ids else "common"
    else:
        error = add_loc(
            type_key,
            type_en,
            ru_type,
            normalize_title,
            "type_markup",
            rules_source,
        )
        if error:
            return None, error

    has_subtype = False
    if subtype_id != 0:
        assert subtype_en is not None and ru_subtype is not None
        subtype_key = int(subtype_id)
        if subtype_key in reserved_ids or too_common(subtype_key):
            omissions["subtype"] = (
                "reserved" if subtype_key in reserved_ids else "common"
            )
        else:
            error = add_loc(
                subtype_key,
                subtype_en,
                ru_subtype,
                normalize_title,
                "subtype_markup",
                rules_source,
            )
            if error:
                return None, error
            has_subtype = True

    for (loc_id, raw), ru_piece, en_line in zip(
        ability_entries, ru_abilities, ability_lines
    ):
        error = add_loc(
            loc_id, en_line, ru_piece, rule_line, "ability_markup", rules_source
        )
        if error:
            return None, error

    has_flavor = False
    if flavor_id != 0:
        flavor_key = int(flavor_id)
        flavor_rows = variants.get(flavor_key, {})
        flavor_raw0 = flavor_rows.get(0)
        if isinstance(flavor_raw0, str) and flavor_raw0 != "":
            if flavor_key in reserved_ids or too_common(flavor_key):
                omissions["flavor"] = (
                    "reserved" if flavor_key in reserved_ids else "common"
                )
            else:
                flavor_revision = fnv1a64(flavor_raw0)
                flavor_answer, flavor_reason, flavor_resolved, flavor_source = (
                    resolve_answer(
                        answers, f"flavor:{grp_id}", "flavor", flavor_revision
                    )
                )
                conflicts.append(flavor_resolved)
                if flavor_answer is None:
                    return None, f"flavor_{flavor_reason}"
                ru_flavor = flavor_answer.get("text")
                if not isinstance(ru_flavor, str) or not ru_flavor.strip():
                    return None, "bad_flavor_answer"
                if flavor_answer.get("attribution") not in (None, ""):
                    return None, "flavor_attribution"
                if not _has_cyrillic(ru_flavor):
                    return None, "untranslated_flavor"
                canonical_flavor = normalize_rules(flavor_raw0)
                if not _numbers_by_line(canonical_flavor, ru_flavor):
                    return None, "numbers_mismatch"
                error = add_loc(
                    flavor_key,
                    canonical_flavor,
                    ru_flavor,
                    normalize_rules,
                    "flavor_markup",
                    flavor_source or "unknown",
                )
                if error:
                    return None, error
                has_flavor = True

    candidate = {
        "grp_id": grp_id,
        "entries": entries,
        "entry_sources": entry_sources,
        "has_subtype": has_subtype,
        "has_flavor": has_flavor,
        "omissions": omissions,
        "complete": not omissions,
        "ability_count": len(ability_locs),
        "type_id": int(type_id),
        "source": answer_source or "unknown",
    }
    return candidate, None


def _select_candidates(
    candidates: list[dict[str, Any]],
    min_cards: int,
    max_cards: int,
    max_affected: int,
) -> list[dict[str, Any]]:
    if not 0 <= min_cards <= max_cards:
        raise ValueError("invalid card limits")
    target = max(min_cards, min(max_cards, 60))
    selected: list[dict[str, Any]] = []
    selected_ids: set[int] = set()
    affected_union: set[int] = set()

    def matches(candidate: dict[str, Any], flag: str) -> bool:
        if flag == "has_subtype":
            return bool(candidate["has_subtype"])
        if flag == "has_flavor":
            return bool(candidate["has_flavor"])
        if flag == "has_shared_key":
            return candidate["shared_key_count"] > 0
        if flag == "multiple_abilities":
            return candidate["ability_count"] > 1
        if flag == "complete_card":
            return bool(candidate["complete"])
        if flag == "omitted_type":
            return "type" in candidate["omissions"]
        if flag == "source_manual":
            return candidate["source"] == "manual"
        if flag == "source_community":
            return candidate["source"] == "community"
        return False

    def add_candidate(candidate: dict[str, Any]) -> None:
        selected.append(candidate)
        selected_ids.add(candidate["grp_id"])
        affected_union.update(candidate["single_affected"])

    def feature_score(candidate: dict[str, Any]) -> int:
        return (
            int(candidate["has_subtype"])
            + int(candidate["has_flavor"])
            + int(candidate["ability_count"] > 1)
            + int(candidate["complete"])
            + int(candidate["shared_key_count"] > 0)
        )

    flags = [
        "has_subtype",
        "has_flavor",
        "has_shared_key",
        "multiple_abilities",
        "complete_card",
        "omitted_type",
        "source_manual",
        "source_community",
    ]
    for flag in flags:
        if len(selected) >= target:
            break
        covered = False
        for chosen in selected:
            if matches(chosen, flag):
                covered = True
                break
        if covered:
            continue
        best: dict[str, Any] | None = None
        best_key: tuple[int, int, int, int] | None = None
        for candidate in candidates:
            if candidate["grp_id"] in selected_ids or not matches(candidate, flag):
                continue
            added = len(candidate["single_affected"] - affected_union)
            if len(affected_union) + added > max_affected:
                continue
            missing = 0
            for other in flags:
                if matches(candidate, other):
                    already = False
                    for chosen in selected:
                        if matches(chosen, other):
                            already = True
                            break
                    if not already:
                        missing += 1
            key = (added, -missing, -len(candidate["entries"]), candidate["grp_id"])
            if best_key is None or key < best_key:
                best_key = key
                best = candidate
        if best is not None:
            add_candidate(best)

    while len(selected) < target:
        best = None
        best_key = None
        for candidate in candidates:
            if candidate["grp_id"] in selected_ids:
                continue
            added = len(candidate["single_affected"] - affected_union)
            if len(affected_union) + added > max_affected:
                continue
            key = (
                added,
                -feature_score(candidate),
                -len(candidate["entries"]),
                candidate["grp_id"],
            )
            if best_key is None or key < best_key:
                best_key = key
                best = candidate
        if best is None:
            break
        add_candidate(best)

    if len(selected) < min_cards:
        raise ValueError(
            f"cannot select {min_cards} cards under {max_affected} affected cards "
            f"(selected {len(selected)})"
        )
    return selected


def _phrase_pattern(phrase: str) -> str:
    pattern = re.escape(phrase)
    if phrase[0].isalnum() or phrase[0] == "_":
        pattern = r"(?<!\w)" + pattern
    if phrase[-1].isalnum() or phrase[-1] == "_":
        pattern = pattern + r"(?!\w)"
    return pattern


def _phrase_occurs(text: str, phrase: str) -> bool:
    if not phrase:
        return False
    return re.search(_phrase_pattern(phrase), text, re.I | re.UNICODE) is not None


def _replace_phrase(text: str, phrase: str, replacement: str) -> tuple[str, int]:
    escaped = replacement.replace("\\", "\\\\")
    return re.subn(
        _phrase_pattern(phrase), escaped, text, flags=re.I | re.UNICODE
    )


def _english_name_forms(english_name: str) -> list[tuple[str, str]]:
    forms: list[tuple[str, str]] = [
        ("full", english_name),
        ("pre", english_name.split(",", 1)[0]),
    ]
    bare = english_name[2:] if english_name.startswith("A-") else english_name
    if bare != english_name:
        forms.append(("stripped_full", bare))
        bare_pre = bare.split(",", 1)[0]
        if bare_pre != bare:
            forms.append(("stripped_pre", bare_pre))
    first_word = WORD_RE.search(bare)
    if first_word and first_word.group(0).casefold() not in {"the", "a", "an"}:
        forms.append(("first", first_word.group(0)))
    return forms


def _count_self_reference_mentions(english_name: str, english_line: str) -> int:
    words = [word.casefold() for word in WORD_RE.findall(english_line)]
    if not words:
        return 0
    phrases: list[tuple[str, ...]] = []
    for _kind, phrase in _english_name_forms(english_name):
        phrase_words = tuple(
            word.casefold() for word in WORD_RE.findall(phrase)
        )
        if phrase_words and phrase_words not in phrases:
            phrases.append(phrase_words)
    phrases.sort(key=len, reverse=True)
    covered = [False] * len(words)
    count = 0
    for phrase in phrases:
        width = len(phrase)
        for index in range(len(words) - width + 1):
            if any(covered[index : index + width]):
                continue
            if tuple(words[index : index + width]) == phrase:
                for offset in range(width):
                    covered[index + offset] = True
                count += 1
    return count


def _restore_self_reference(
    english_name: str,
    english_line: str,
    russian_name: str,
    segment: str,
    shared_with_other_title: bool = False,
) -> tuple[str, bool] | None:
    ru_full = russian_name.strip()
    ru_pre = russian_name.split(",", 1)[0].strip()
    forms_en = _english_name_forms(english_name)
    form_map = dict(forms_en)
    matched = {
        kind
        for kind, phrase in forms_en
        if phrase.strip() and _contains_words(english_line, phrase)
    }
    reliable_labels = {"full", "pre", "stripped_full", "stripped_pre"}
    if shared_with_other_title and not (matched & reliable_labels):
        return None
    english_mentions = _count_self_reference_mentions(english_name, english_line)

    def english_for(kind: str) -> str:
        preference = (
            ("full", "stripped_full", "pre", "stripped_pre", "first")
            if kind == "full"
            else ("pre", "stripped_pre", "full", "stripped_full", "first")
        )
        for label in preference:
            if label in matched:
                return form_map[label]
        return form_map["full"] if kind == "full" else form_map["pre"]

    restored = segment
    replaced = 0
    if ru_full and _phrase_occurs(restored, ru_full):
        restored, count = _replace_phrase(
            restored, ru_full, english_for("full")
        )
        replaced += count
    if ru_pre and ru_pre != ru_full and _phrase_occurs(restored, ru_pre):
        restored, count = _replace_phrase(
            restored, ru_pre, english_for("pre")
        )
        replaced += count
    if replaced == 0:
        return None
    if english_mentions == 0 and shared_with_other_title:
        return None
    if english_mentions > replaced:
        return None
    restored_cf = restored.casefold()
    for phrase in {ru_full, ru_pre}:
        if phrase and phrase.casefold() in restored_cf:
            return None
    return restored, english_mentions > 0


def _expanded_rules_changes(
    row: tuple[Any, ...],
    variants: dict[int, dict[int, str | None]],
    reserved_ids: set[int],
    answers: dict[str, dict[str, list[dict[str, Any]]]],
    conflicts: list[int],
    skipped: dict[str, int],
    residual_keys: dict[str, set[int]],
    ability_loc_names: dict[int, set[str]],
    restored_info: dict[str, Any],
) -> tuple[list[tuple[int, dict[int, str], str]] | None, str | None]:
    block, error = _card_english_block(
        row, variants, allow_service_lines=True
    )
    if block is None:
        return None, error
    grp_id = block["grp_id"]
    name = block["name"]
    ability_locs = block["ability_locs"]
    ability_lines = block["ability_lines"]
    service_locs = block["service_locs"]
    if service_locs:
        skipped["service_line"] = skipped.get("service_line", 0) + len(service_locs)
        residual_keys.setdefault("service_line", set()).update(service_locs)
    answer, reason, resolved, source = resolve_answer(
        answers, f"rules:{grp_id}", "rules", block["revision"]
    )
    if answer is None:
        return None, reason
    conflicts.append(resolved)
    ru_name = answer.get("name")
    ru_rules = answer.get("rules")
    if not isinstance(ru_name, str) or not isinstance(ru_rules, str):
        return None, "bad_rules_answer"
    en_line_counts = [len(line.split("\n")) for line in ability_lines]
    ru_segments = ru_rules.split("\n")
    if sum(en_line_counts) != len(ru_segments):
        return None, "rules_lines"
    ru_abilities: list[str] = []
    index = 0
    for count in en_line_counts:
        ru_abilities.append("\n".join(ru_segments[index : index + count]))
        index += count
    if any(
        not _numbers_by_line(en_line, segment)
        for en_line, segment in zip(ability_lines, ru_abilities)
    ):
        return None, "numbers_mismatch"

    answer_source = source or "unknown"
    changes: list[tuple[int, dict[int, str], str]] = []
    entry_by_loc: dict[int, dict[int, str]] = {}
    conflicting_locs: set[int] = set()
    for loc_id, en_line, segment in zip(ability_locs, ability_lines, ru_abilities):
        if loc_id in reserved_ids:
            skipped["ability_reserved"] = skipped.get("ability_reserved", 0) + 1
            residual_keys.setdefault("ability_reserved", set()).add(loc_id)
            continue
        if not segment.strip() or not _has_cyrillic(segment):
            skipped["untranslated_segment"] = (
                skipped.get("untranslated_segment", 0) + 1
            )
            residual_keys.setdefault("untranslated_segment", set()).add(loc_id)
            continue
        restored_had_english_name = False
        was_restored = False
        if _has_self_reference(
            name,
            en_line,
            ru_name,
            segment,
            include_first_word=True,
            ignore_first_word_articles=True,
        ):
            shared_with_other_title = bool(
                ability_loc_names.get(loc_id, set()) - {name}
            )
            restored = _restore_self_reference(
                name,
                en_line,
                ru_name,
                segment,
                shared_with_other_title=shared_with_other_title,
            )
            if restored is None:
                skipped["own_name_in_rules"] = (
                    skipped.get("own_name_in_rules", 0) + 1
                )
                residual_keys.setdefault("own_name_in_rules", set()).add(loc_id)
                continue
            segment, restored_had_english_name = restored
            was_restored = True
        built = _build_loc_variants(
            loc_id, variants, en_line, segment, rule_line, extended=True
        )
        if built is None:
            skipped["ability_markup"] = skipped.get("ability_markup", 0) + 1
            residual_keys.setdefault("ability_markup", set()).add(loc_id)
            continue
        if was_restored:
            restored_info["keys"].add(loc_id)
            restored_info["events"] += 1
            if not restored_had_english_name:
                restored_info["no_english_name_keys"].add(loc_id)
                restored_info["no_english_name_events"] += 1
        if loc_id in entry_by_loc and entry_by_loc[loc_id] != built:
            conflicting_locs.add(loc_id)
            skipped["same_card_conflict"] = (
                skipped.get("same_card_conflict", 0) + 1
            )
            continue
        if loc_id in conflicting_locs:
            continue
        entry_by_loc[loc_id] = built
        changes.append((loc_id, built, answer_source))
    if conflicting_locs:
        changes = [item for item in changes if item[0] not in conflicting_locs]
        residual_keys.setdefault("same_card_conflict", set()).update(
            conflicting_locs
        )
    if not changes:
        return None, None
    return changes, None


def _expanded_flavor_changes(
    row: tuple[Any, ...],
    variants: dict[int, dict[int, str | None]],
    reserved_ids: set[int],
    answers: dict[str, dict[str, list[dict[str, Any]]]],
    conflicts: list[int],
) -> tuple[list[tuple[int, dict[int, str], str]] | None, str | None]:
    grp_id = int(row[0])
    flavor_id = int(row[6]) if isinstance(row[6], int) else 0
    if flavor_id == 0:
        return None, None
    flavor_rows = variants.get(flavor_id, {})
    flavor_raw0 = flavor_rows.get(0)
    if not isinstance(flavor_raw0, str) or flavor_raw0 == "":
        return None, None
    if flavor_id in reserved_ids:
        return None, "flavor_reserved"
    revision = fnv1a64(flavor_raw0)
    answer, reason, resolved, source = resolve_answer(
        answers, f"flavor:{grp_id}", "flavor", revision
    )
    if answer is None:
        return None, f"flavor_{reason}"
    conflicts.append(resolved)
    ru_flavor = answer.get("text")
    if not isinstance(ru_flavor, str) or not ru_flavor.strip():
        return None, "bad_flavor_answer"
    if answer.get("attribution") not in (None, ""):
        return None, "flavor_attribution"
    if not _has_cyrillic(ru_flavor):
        return None, "untranslated_flavor"
    canonical = normalize_rules(flavor_raw0)
    if not _numbers_by_line(canonical, ru_flavor):
        return None, "numbers_mismatch"
    built = _build_loc_variants(
        flavor_id, variants, canonical, ru_flavor, normalize_rules, extended=True
    )
    if built is None:
        return None, "flavor_markup"
    return [(flavor_id, built, source or "unknown")], None


def _load_expanded_types(
    path: str | Path,
    source_db_sha256: str,
    variants: dict[int, dict[int, str | None]],
    protected_ids: set[int],
    cards: list[tuple[Any, ...]],
) -> dict[int, dict[int, str]]:
    data = json.loads(Path(path).read_text(encoding="utf-8"))
    if not isinstance(data, dict):
        raise ValueError("types package must be a JSON object")
    schema = data.get("schema_version")
    if isinstance(schema, bool) or schema != SCHEMA_VERSION:
        raise ValueError("types package schema_version mismatch")
    if not isinstance(data.get("version"), str) or not data["version"]:
        raise ValueError("types package version missing")
    if data.get("source_db_sha256") != source_db_sha256:
        raise ValueError("types package source_db_sha256 mismatch")
    entries = data.get("entries")
    if not isinstance(entries, list):
        raise ValueError("types package entries missing")
    allowed_keys: set[int] = set()
    for row in cards:
        for value in (row[4], row[5]):
            if isinstance(value, int) and value != 0:
                allowed_keys.add(value)
    built: dict[int, dict[int, str]] = {}
    seen: set[tuple[int, int]] = set()
    entry_keys = {"loc_id", "formatted", "source_sha256", "ru_text"}
    for item in entries:
        if not isinstance(item, dict) or set(item) != entry_keys:
            raise ValueError("types package invalid entry shape")
        loc_id = item["loc_id"]
        formatted = item["formatted"]
        source_sha = item["source_sha256"]
        ru_text = item["ru_text"]
        if (
            isinstance(loc_id, bool)
            or not isinstance(loc_id, int)
            or isinstance(formatted, bool)
            or not isinstance(formatted, int)
            or not isinstance(source_sha, str)
            or not isinstance(ru_text, str)
            or ru_text == ""
        ):
            raise ValueError("types package invalid entry value")
        if loc_id in protected_ids:
            raise ValueError("types package uses protected name/prompt key")
        if loc_id not in allowed_keys:
            raise ValueError("types package key is not a type/subtype key")
        key = (loc_id, formatted)
        if key in seen:
            raise ValueError("types package duplicate key")
        seen.add(key)
        rows = variants.get(loc_id)
        if not rows or formatted not in rows:
            raise ValueError("types package key missing from enUS")
        raw = rows[formatted]
        if not isinstance(raw, str) or raw == "":
            raise ValueError("types package source variant is empty")
        if _sha256_text(raw) != source_sha:
            raise ValueError("types package source_sha256 mismatch")
        if not _has_cyrillic(ru_text):
            raise ValueError("types package ru_text has no Cyrillic")
        if TAG_RE.findall(raw) != TAG_RE.findall(ru_text):
            raise ValueError("types package tags mismatch")
        en_plain = TAG_RE.sub("", normalize_title(raw))
        ru_plain = TAG_RE.sub("", normalize_title(ru_text))
        if not _numbers_by_line(en_plain, ru_plain):
            raise ValueError("types package numbers mismatch")
        if TOKEN_RE.findall(en_plain) != TOKEN_RE.findall(ru_plain):
            raise ValueError("types package substitutions mismatch")
        built.setdefault(loc_id, {})[formatted] = ru_text
    for loc_id, loc_built in built.items():
        existing = set(variants[loc_id].keys())
        if set(loc_built.keys()) != existing:
            raise ValueError("types package LocId variants incomplete")
        if any(
            not isinstance(variants[loc_id][fmt], str) or variants[loc_id][fmt] == ""
            for fmt in existing
        ):
            raise ValueError("types package source variant is empty")
    return built


VARIABLE_RE = re.compile(r"(?<![A-Za-z])[XYZ](?![A-Za-z])")
LEVEL_RE = re.compile(r"(?:CLASSLEVEL|STATIONLEVEL|LEVEL)\b")
VARIANT_TYPOGRAPHY = str.maketrans(
    {
        **dict.fromkeys("\u2018\u2019\u201a\u201b\u2032", "'"),
        **dict.fromkeys("\u201c\u201d\u201e\u2033", '"'),
        **dict.fromkeys("\u2013\u2014", "-"),
        **dict.fromkeys("\u00a0\u2009\u202f", " "),
        "\u2026": "...",
        "ё": "е",
        "Ё": "Е",
    }
)


def _variant_key(text: str) -> str:
    """Fold only typography, Latin diacritics and trailing line spaces."""
    out: list[str] = []
    for ch in unicodedata.normalize("NFD", text.translate(VARIANT_TYPOGRAPHY)):
        # Cyrillic marks stay: "й" and "и" are different letters.
        if unicodedata.combining(ch) and out and out[-1].isascii():
            continue
        out.append(ch)
    return "\n".join(line.rstrip() for line in "".join(out).split("\n"))


def _has_english_words(text: str) -> bool:
    return re.search(r"[A-Za-z]{2,}", TOKEN_RE.sub("", text)) is not None


def _level_structure_matches(en_norm: str, ru_norm: str) -> bool:
    """Compare brackets in order; only bracket fields with words may change."""
    en_parts = re.split(r"([\[\]])", en_norm)
    ru_parts = re.split(r"([\[\]])", ru_norm)
    return len(en_parts) == len(ru_parts) and all(
        en.strip() == ru.strip() or (index > 0 and _has_english_words(en))
        for index, (en, ru) in enumerate(zip(en_parts, ru_parts))
    )


def _rules_variant_errors(raw: str, ru_raw: str) -> list[str]:
    errors: list[str] = []
    en_norm, ru_norm = normalize_rules(raw), normalize_rules(ru_raw)
    en_lines, ru_lines = raw.split("\n"), ru_raw.split("\n")
    if len(en_lines) != len(ru_lines):
        errors.append("newlines mismatch")

    en_markup, ru_markup = _parse_markup_raw(raw), _parse_markup_raw(ru_raw)
    if en_markup is None or re.search(r"[<>{}]", TOKEN_RE.sub("", en_norm)):
        errors.append("unsupported source markup")
    elif (
        ru_markup is None
        or re.search(r"[<>{}]", TOKEN_RE.sub("", ru_norm))
        or [TAG_RE.findall(line) for line in en_lines]
        != [TAG_RE.findall(line) for line in ru_lines]
        # A tag pair around text must not become empty.
        or [span["start"] < span["end"] for span in en_markup[1]]
        != [span["start"] < span["end"] for span in ru_markup[1]]
    ):
        errors.append("markup mismatch")
    if [TOKEN_RE.findall(line) for line in en_lines] != [
        TOKEN_RE.findall(line) for line in ru_lines
    ]:
        errors.append("substitutions mismatch")
    if [
        VARIABLE_RE.findall(TOKEN_RE.sub("", line)) for line in en_norm.split("\n")
    ] != [VARIABLE_RE.findall(TOKEN_RE.sub("", line)) for line in ru_norm.split("\n")]:
        errors.append("X/Y/Z mismatch")
    if not _numbers_by_line(en_norm, ru_norm):
        errors.append("numbers mismatch")

    level = LEVEL_RE.match(en_norm)
    if (level or LEVEL_RE.match(ru_norm)) and not _level_structure_matches(
        en_norm, ru_norm
    ):
        errors.append("level structure mismatch")
    marker_only = level and not _has_english_words(en_norm[level.end() :])
    if not marker_only and not _has_cyrillic(ru_norm):
        errors.append("ru_text has no Cyrillic")
    return errors


def rules_translation_errors(
    source: dict[Any, str | None], translated: dict[Any, str]
) -> list[str]:
    """Check supplied translations of every Formatted variant of one LocId."""
    if set(source) != set(translated):
        return [
            f"LocId variants incomplete: expected {sorted(source)}, "
            f"got {sorted(translated)}"
        ]
    errors: list[str] = []
    en_keys: set[str] = set()
    ru_keys: set[str] = set()
    for formatted, raw in sorted(source.items()):
        if not raw:
            errors.append(f"Formatted {formatted}: source variant is empty")
            continue
        ru_raw = translated[formatted]
        errors.extend(
            f"Formatted {formatted}: {message}"
            for message in _rules_variant_errors(raw, ru_raw)
        )
        en_keys.add(_variant_key(normalize_rules(raw)))
        ru_keys.add(_variant_key(normalize_rules(ru_raw)))
    if len(en_keys) > 1:
        errors.append("source variant mismatch")
    if len(ru_keys) > 1:
        errors.append("translation variant mismatch")
    return errors


def _load_rules_extra(
    path: str | Path,
    source_db_sha256: str,
    variants: dict[int, dict[int, str | None]],
    cards: list[tuple[Any, ...]],
    title_ids: set[int],
    prompt_ids: set[int],
    enum_ids: set[int],
    enum_types: dict[int, set[str]],
) -> dict[int, dict[int, str]]:
    data = json.loads(Path(path).read_text(encoding="utf-8"))
    if not isinstance(data, dict):
        raise ValueError("rules extra package must be a JSON object")
    schema = data.get("schema_version")
    if isinstance(schema, bool) or schema != SCHEMA_VERSION:
        raise ValueError("rules extra package schema_version mismatch")
    if not isinstance(data.get("version"), str) or not data["version"]:
        raise ValueError("rules extra package version missing")
    if data.get("source_db_sha256") != source_db_sha256:
        raise ValueError("rules extra package source_db_sha256 mismatch")
    entries = data.get("entries")
    if not isinstance(entries, list):
        raise ValueError("rules extra package entries missing")
    active_locs: set[int] = set()
    for row in cards:
        if isinstance(row[8], str):
            active_locs.update(_parse_ability_pairs(row[8]) or [])
    built: dict[int, dict[int, str]] = {}
    seen: set[tuple[int, int]] = set()
    entry_keys = {"loc_id", "formatted", "source_sha256", "ru_text"}
    for item in entries:
        if not isinstance(item, dict) or set(item) != entry_keys:
            raise ValueError("rules extra package invalid entry shape")
        loc_id = item["loc_id"]
        formatted = item["formatted"]
        source_sha = item["source_sha256"]
        ru_text = item["ru_text"]
        if (
            isinstance(loc_id, bool)
            or not isinstance(loc_id, int)
            or isinstance(formatted, bool)
            or not isinstance(formatted, int)
            or not isinstance(source_sha, str)
            or not isinstance(ru_text, str)
            or ru_text == ""
        ):
            raise ValueError("rules extra package invalid entry value")
        if loc_id in title_ids:
            raise ValueError("rules extra package uses protected name key")
        if loc_id in prompt_ids:
            raise ValueError("rules extra package uses protected prompt key")
        if loc_id in enum_ids and enum_types.get(loc_id) != {"CounterType"}:
            raise ValueError("rules extra package uses disallowed enum key")
        if loc_id not in active_locs:
            raise ValueError("rules extra package key is not an active right AbilityId")
        key = (loc_id, formatted)
        if key in seen:
            raise ValueError("rules extra package duplicate key")
        seen.add(key)
        rows = variants.get(loc_id)
        if not rows or formatted not in rows:
            raise ValueError("rules extra package key missing from enUS")
        raw = rows[formatted]
        if not isinstance(raw, str) or raw == "":
            raise ValueError("rules extra package source variant is empty")
        if _sha256_text(raw) != source_sha:
            raise ValueError("rules extra package source_sha256 mismatch")
        built.setdefault(loc_id, {})[formatted] = ru_text
    for loc_id, loc_built in built.items():
        errors = rules_translation_errors(variants[loc_id], loc_built)
        if errors:
            raise ValueError(
                f"rules extra package LocId {loc_id}: " + "; ".join(errors)
            )
    return built


def _build_expanded(
    output_path: Path,
    cards: list[tuple[Any, ...]],
    variants: dict[int, dict[int, str | None]],
    title_ids: set[int],
    prompt_ids: set[int],
    enum_ids: set[int],
    enum_types: dict[int, set[str]],
    refs: dict[int, set[int]],
    answers: dict[str, dict[str, list[dict[str, Any]]]],
    source_db_sha256: str,
    types_path: str | Path | None,
    rules_extra_path: str | Path | None,
    version: str,
) -> dict[str, Any]:
    reserved_ids = title_ids | prompt_ids | enum_ids
    ability_loc_names: dict[int, set[str]] = {}
    for row in cards:
        if not isinstance(row[8], str):
            continue
        title_raw = variants.get(int(row[1]), {}).get(1) if row[1] else None
        card_name = (
            normalize_title(title_raw)
            if isinstance(title_raw, str)
            else f"#{int(row[0])}"
        )
        for loc_id in _parse_ability_pairs(row[8]) or []:
            ability_loc_names.setdefault(loc_id, set()).add(card_name)
    rules_skipped: dict[str, int] = {}
    flavor_skipped: dict[str, int] = {}
    residual_keys: dict[str, set[int]] = {}
    restored_info: dict[str, Any] = {
        "keys": set(),
        "events": 0,
        "no_english_name_keys": set(),
        "no_english_name_events": 0,
    }
    conflicts: list[int] = []
    proposals: dict[int, dict[str, set[tuple[tuple[int, str], ...]]]] = {}
    rules_locs: set[int] = set()
    flavor_locs: set[int] = set()
    direct_locs: dict[int, set[int]] = {}
    rules_blocks = 0
    flavor_blocks = 0
    proposal_cards: set[int] = set()

    def record(bucket: dict[str, int], reason: str) -> None:
        bucket[reason] = bucket.get(reason, 0) + 1

    def propose(
        changes: list[tuple[int, dict[int, str], str]],
        locs: set[int],
        grp_id: int,
    ) -> None:
        for loc_id, built, source in changes:
            signature = tuple(sorted(built.items()))
            proposals.setdefault(loc_id, {}).setdefault(source, set()).add(signature)
            locs.add(loc_id)
            direct_locs.setdefault(grp_id, set()).add(loc_id)
        proposal_cards.add(grp_id)

    for row in cards:
        grp_id = int(row[0])
        changes, reason = _expanded_rules_changes(
            row,
            variants,
            reserved_ids,
            answers,
            conflicts,
            rules_skipped,
            residual_keys,
            ability_loc_names,
            restored_info,
        )
        if changes is None:
            if reason is not None:
                record(rules_skipped, reason)
                if isinstance(row[8], str):
                    residual_keys.setdefault(reason, set()).update(
                        _parse_ability_pairs(row[8]) or []
                    )
        else:
            rules_blocks += 1
            propose(changes, rules_locs, grp_id)
        fchanges, freason = _expanded_flavor_changes(
            row, variants, reserved_ids, answers, conflicts
        )
        if fchanges is None:
            if freason is not None:
                record(flavor_skipped, freason)
        else:
            flavor_blocks += 1
            propose(fchanges, flavor_locs, grp_id)

    resolved_entries, conflict_loc_ids, proposal_priority_conflicts = (
        _resolve_proposals(proposals)
    )
    for loc_id in conflict_loc_ids:
        residual_keys.setdefault("conflict", set()).add(loc_id)
    types_entries: dict[int, dict[int, str]] = {}
    if types_path is not None:
        types_entries = _load_expanded_types(
            types_path,
            source_db_sha256,
            variants,
            title_ids | prompt_ids,
            cards,
        )
        collisions = set(types_entries) & set(proposals)
        if collisions:
            raise ValueError("types package keys collide with rules/flavor keys")
    extra_entries: dict[int, dict[int, str]] = {}
    extra_overlaps: list[int] = []
    extra_overridden_ai: list[int] = []
    extra_applied: list[int] = []
    if rules_extra_path is not None:
        extra_entries = _load_rules_extra(
            rules_extra_path,
            source_db_sha256,
            variants,
            cards,
            title_ids,
            prompt_ids,
            enum_ids,
            enum_types,
        )
        if types_entries and (set(types_entries) & set(extra_entries)):
            raise ValueError("types package keys collide with rules extra keys")
    package_entries: dict[int, dict[int, str]] = dict(resolved_entries)

    def winning_source(loc_id: int) -> str | None:
        for source in PRIORITY:
            if proposals.get(loc_id, {}).get(source):
                return source
        return None

    for loc_id in sorted(extra_entries):
        if loc_id in package_entries:
            if winning_source(loc_id) == "ai":
                package_entries[loc_id] = extra_entries[loc_id]
                extra_applied.append(loc_id)
                extra_overridden_ai.append(loc_id)
            else:
                extra_overlaps.append(loc_id)
        else:
            package_entries[loc_id] = extra_entries[loc_id]
            extra_applied.append(loc_id)
    package_entries.update(types_entries)

    entries, package, package_sha256 = _write_package(
        output_path,
        variants,
        package_entries,
        version,
        source_db_sha256,
    )

    package_locs = set(package_entries)
    active_freq: dict[int, int] = {}
    for row in cards:
        if isinstance(row[8], str):
            for loc_id in _parse_ability_pairs(row[8]) or []:
                active_freq[loc_id] = active_freq.get(loc_id, 0) + 1
    residual_reasons: dict[str, dict[str, int]] = {}
    covered_residual: set[int] = set()
    for reason, locs in residual_keys.items():
        remaining = {
            loc_id
            for loc_id in locs
            if loc_id not in package_locs and loc_id in active_freq
        }
        if not remaining:
            continue
        residual_reasons[reason] = {
            "unique_keys": len(remaining),
            "occurrences": sum(active_freq.get(loc_id, 0) for loc_id in remaining),
        }
        covered_residual.update(remaining)
    other_residual = {
        loc_id
        for loc_id in active_freq
        if loc_id not in package_locs and loc_id not in covered_residual
    }
    if other_residual:
        residual_reasons["other"] = {
            "unique_keys": len(other_residual),
            "occurrences": sum(active_freq[loc_id] for loc_id in other_residual),
        }
    residual_reasons = dict(sorted(residual_reasons.items()))
    affected_cards: set[int] = set()
    for loc_id in package_locs:
        affected_cards.update(refs.get(loc_id, ()))
    selected_ids = {
        grp_id
        for grp_id, locs in direct_locs.items()
        if locs & package_locs
    }
    selected_ids &= affected_cards
    cascade_ids = affected_cards - selected_ids
    referenced_keys = _referenced_card_loc_ids(cards)
    cards_with_rules = 0
    cards_with_type = 0
    cards_with_subtype = 0
    cards_with_flavor = 0
    cards_with_shared = 0
    cards_with_multi = 0
    complete_cards = 0
    for row in cards:
        grp_id = int(row[0])
        if grp_id not in affected_cards:
            continue
        type_id = int(row[4]) if isinstance(row[4], int) else 0
        subtype_id = int(row[5]) if isinstance(row[5], int) else 0
        flavor_id = int(row[6]) if isinstance(row[6], int) else 0
        reminder_id = int(row[7]) if isinstance(row[7], int) else 0
        ablocs = _parse_ability_pairs(row[8]) if isinstance(row[8], str) else None
        ablocs = ablocs or []
        hidlocs = _parse_ability_pairs(row[9]) if isinstance(row[9], str) else None
        hidlocs = hidlocs or []
        if any(loc in package_locs for loc in ablocs):
            cards_with_rules += 1
        if type_id in package_locs:
            cards_with_type += 1
        if subtype_id and subtype_id in package_locs:
            cards_with_subtype += 1
        if flavor_id and flavor_id in package_locs:
            cards_with_flavor += 1
        present = [
            loc
            for loc in [type_id, subtype_id, flavor_id, reminder_id]
            + ablocs
            + hidlocs
            if loc and loc in package_locs
        ]
        if any(len(refs.get(loc, ())) > 1 for loc in present):
            cards_with_shared += 1
        if len(ablocs) > 1 and any(loc in package_locs for loc in ablocs):
            cards_with_multi += 1
        flavor_ok = True
        if flavor_id:
            raw0 = variants.get(flavor_id, {}).get(0)
            if isinstance(raw0, str) and raw0 != "":
                flavor_ok = flavor_id in package_locs
        if (
            type_id in package_locs
            and (not subtype_id or subtype_id in package_locs)
            and (not reminder_id or reminder_id in package_locs)
            and flavor_ok
            and all(loc in package_locs for loc in ablocs)
        ):
            complete_cards += 1

    skipped: dict[str, int] = {}
    for bucket in (rules_skipped, flavor_skipped):
        for reason, count in bucket.items():
            skipped[reason] = skipped.get(reason, 0) + count
    formatted_counts: dict[str, int] = {}
    for entry in entries:
        key = str(entry["formatted"])
        formatted_counts[key] = formatted_counts.get(key, 0) + 1
    by_source: dict[str, int] = {}
    extra_applied_set = set(extra_applied)
    for loc_id in package_locs:
        if loc_id in extra_applied_set:
            by_source["extra"] = by_source.get("extra", 0) + 1
            continue
        if loc_id not in proposals:
            continue
        for source in PRIORITY:
            if proposals[loc_id].get(source):
                by_source[source] = by_source.get(source, 0) + 1
                break

    def conflict_order(loc_id: int) -> tuple[int, int]:
        return (-len(refs.get(loc_id, ())), loc_id)

    conflict_by_cards = [
        {"loc_id": loc_id, "cards": len(refs.get(loc_id, ()))}
        for loc_id in sorted(conflict_loc_ids, key=conflict_order)
    ]
    restored_ids = sorted(restored_info["keys"] & package_locs)
    restored_no_name_ids = sorted(
        restored_info["no_english_name_keys"] & package_locs
    )
    stats = {
        "version": version,
        "schema_version": SCHEMA_VERSION,
        "source_db_sha256": source_db_sha256,
        "package_sha256": package_sha256,
        "entries": len(entries),
        "loc_ids": len(package_entries),
        "selected_cards": len(selected_ids),
        "complete_cards": complete_cards,
        "affected_cards": len(affected_cards),
        "cascade_cards": len(cascade_ids),
        "candidate_cards": len(proposal_cards),
        "conflict_loc_ids": len(conflict_loc_ids),
        "conflict_loc_ids_by_cards": conflict_by_cards,
        "title_keys_excluded": len(title_ids),
        "prompt_keys_excluded": len(prompt_ids),
        "enum_keys_excluded": len(enum_ids),
        "title_intersections": len(referenced_keys & title_ids),
        "prompt_intersections": len(referenced_keys & prompt_ids),
        "enum_intersections": len(referenced_keys & enum_ids),
        "with_rules": cards_with_rules,
        "with_type": cards_with_type,
        "with_subtype": cards_with_subtype,
        "with_flavor": cards_with_flavor,
        "with_shared_keys": cards_with_shared,
        "with_multiple_abilities": cards_with_multi,
        "omitted_shared_fields": {},
        "by_source": by_source,
        "by_source_units": "loc_ids",
        "formatted_counts": formatted_counts,
        "skipped": dict(sorted(skipped.items())),
        "priority_conflicts_resolved": sum(conflicts)
        + proposal_priority_conflicts,
        "selected_grp_ids": sorted(selected_ids),
        "affected_grp_ids": sorted(affected_cards),
        "cascade_grp_ids": sorted(cascade_ids),
        "mode": "expanded",
        "types_file": str(types_path) if types_path is not None else None,
        "types_loc_ids": len(types_entries),
        "types_entries": sum(len(built) for built in types_entries.values()),
        "rules_extra_path": (
            str(rules_extra_path) if rules_extra_path is not None else None
        ),
        "rules_extra_loc_ids": len(extra_entries),
        "rules_extra_applied_count": len(extra_applied),
        "rules_extra_applied_loc_ids": extra_applied,
        "rules_extra_overridden_ai_count": len(extra_overridden_ai),
        "rules_extra_overridden_ai_loc_ids": extra_overridden_ai,
        "rules_extra_overlap_count": len(extra_overlaps),
        "rules_extra_overlap_loc_ids": extra_overlaps,
        "restored_self_ref_unique_keys": len(restored_ids),
        "restored_self_ref_events": restored_info["events"],
        "restored_self_ref_loc_ids": restored_ids,
        "restored_self_ref_no_english_name_unique_keys": len(
            restored_no_name_ids
        ),
        "restored_self_ref_no_english_name_events": restored_info[
            "no_english_name_events"
        ],
        "restored_self_ref_no_english_name_loc_ids": restored_no_name_ids,
        "rules_blocks": rules_blocks,
        "flavor_blocks": flavor_blocks,
        "rules_loc_ids": len(rules_locs & package_locs),
        "flavor_loc_ids": len(flavor_locs & package_locs),
        "rules_skipped": dict(sorted(rules_skipped.items())),
        "flavor_skipped": dict(sorted(flavor_skipped.items())),
        "residual_reasons": residual_reasons,
    }
    return {"package": package, "package_sha256": package_sha256, "stats": stats}


def _write_package(
    output_path: Path,
    variants: dict[int, dict[int, str | None]],
    package_entries: dict[int, dict[int, str]],
    version: str,
    source_db_sha256: str,
) -> tuple[list[dict[str, Any]], dict[str, Any], str]:
    entries: list[dict[str, Any]] = []
    for loc_id in sorted(package_entries):
        rows = variants[loc_id]
        for formatted in sorted(package_entries[loc_id]):
            raw = rows[formatted]
            assert isinstance(raw, str)
            entries.append(
                {
                    "loc_id": loc_id,
                    "formatted": formatted,
                    "source_sha256": _sha256_text(raw),
                    "ru_text": package_entries[loc_id][formatted],
                }
            )
    package = {
        "schema_version": SCHEMA_VERSION,
        "version": version,
        "source_db_sha256": source_db_sha256,
        "entries": entries,
    }
    payload = (
        json.dumps(
            package, ensure_ascii=False, sort_keys=True, separators=(",", ":")
        )
        + "\n"
    ).encode("utf-8")
    package_sha256 = hashlib.sha256(payload).hexdigest()
    with output_path.open("xb") as handle:
        handle.write(payload)
    return entries, package, package_sha256


def _format_report(result: dict[str, Any]) -> str:
    stats = result["stats"]
    lines = [
        f"version: {stats['version']}",
        f"schema_version: {stats['schema_version']}",
        f"source_db_sha256: {stats['source_db_sha256']}",
        f"package_sha256: {stats['package_sha256']}",
        f"entries: {stats['entries']}",
        f"loc_ids: {stats['loc_ids']}",
        f"selected_cards: {stats['selected_cards']}",
        f"complete_cards: {stats['complete_cards']}",
        f"affected_cards: {stats['affected_cards']}",
        f"cascade_cards: {stats['cascade_cards']}",
        f"candidate_cards: {stats['candidate_cards']}",
        f"conflict_loc_ids: {stats['conflict_loc_ids']}",
        f"title_keys_excluded: {stats['title_keys_excluded']}",
        f"prompt_keys_excluded: {stats['prompt_keys_excluded']}",
        f"enum_keys_excluded: {stats['enum_keys_excluded']}",
        f"title_intersections: {stats['title_intersections']}",
        f"prompt_intersections: {stats['prompt_intersections']}",
        f"enum_intersections: {stats['enum_intersections']}",
        f"priority_conflicts_resolved: {stats['priority_conflicts_resolved']}",
        f"selected_grp_ids: {json.dumps(stats['selected_grp_ids'])}",
        f"cascade_grp_ids: {json.dumps(stats['cascade_grp_ids'])}",
    ]
    for name in (
        "with_rules",
        "with_type",
        "with_subtype",
        "with_flavor",
        "with_shared_keys",
        "with_multiple_abilities",
    ):
        lines.append(f"{name}: {stats[name]}")
    lines.append(
        f"omitted_shared_fields: {json.dumps(stats['omitted_shared_fields'], ensure_ascii=False, sort_keys=True)}"
    )
    by_source = stats["by_source"]
    by_source_parts = [
        f"{source}={by_source.get(source, 0)}" for source in PRIORITY
    ]
    if by_source.get("extra"):
        by_source_parts.append(f"extra={by_source['extra']}")
    lines.append("by_source: " + ", ".join(by_source_parts))
    formatted = stats["formatted_counts"]
    lines.append(
        "formatted: "
        + ", ".join(f"{key}={formatted[key]}" for key in sorted(formatted))
    )
    lines.append(
        f"skipped: {json.dumps(stats['skipped'], ensure_ascii=False, sort_keys=True)}"
    )
    if stats.get("mode") == "expanded":
        lines.append(f"by_source_units: {stats.get('by_source_units')}")
        lines.append(f"types_file: {stats.get('types_file')}")
        lines.append(f"types_loc_ids: {stats.get('types_loc_ids')}")
        lines.append(f"types_entries: {stats.get('types_entries')}")
        lines.append(f"rules_blocks: {stats.get('rules_blocks')}")
        lines.append(f"flavor_blocks: {stats.get('flavor_blocks')}")
        lines.append(f"rules_loc_ids: {stats.get('rules_loc_ids')}")
        lines.append(f"flavor_loc_ids: {stats.get('flavor_loc_ids')}")
        lines.append(f"rules_extra_path: {stats.get('rules_extra_path')}")
        lines.append(f"rules_extra_loc_ids: {stats.get('rules_extra_loc_ids')}")
        lines.append(
            f"rules_extra_applied_count: {stats.get('rules_extra_applied_count')}"
        )
        lines.append(
            "rules_extra_applied_loc_ids: "
            + json.dumps(
                stats.get("rules_extra_applied_loc_ids", []), ensure_ascii=False
            )
        )
        lines.append(
            f"rules_extra_overridden_ai_count: {stats.get('rules_extra_overridden_ai_count')}"
        )
        lines.append(
            "rules_extra_overridden_ai_loc_ids: "
            + json.dumps(
                stats.get("rules_extra_overridden_ai_loc_ids", []),
                ensure_ascii=False,
            )
        )
        lines.append(
            f"rules_extra_overlap_count: {stats.get('rules_extra_overlap_count')}"
        )
        lines.append(
            "rules_extra_overlap_loc_ids: "
            + json.dumps(
                stats.get("rules_extra_overlap_loc_ids", []), ensure_ascii=False
            )
        )
        lines.append(
            f"restored_self_ref_unique_keys: {stats.get('restored_self_ref_unique_keys')}"
        )
        lines.append(
            f"restored_self_ref_events: {stats.get('restored_self_ref_events')}"
        )
        lines.append(
            "restored_self_ref_loc_ids: "
            + json.dumps(
                stats.get("restored_self_ref_loc_ids", []), ensure_ascii=False
            )
        )
        lines.append(
            "restored_self_ref_no_english_name_unique_keys: "
            + str(stats.get("restored_self_ref_no_english_name_unique_keys"))
        )
        lines.append(
            "restored_self_ref_no_english_name_events: "
            + str(stats.get("restored_self_ref_no_english_name_events"))
        )
        lines.append(
            "restored_self_ref_no_english_name_loc_ids: "
            + json.dumps(
                stats.get("restored_self_ref_no_english_name_loc_ids", []),
                ensure_ascii=False,
            )
        )
        lines.append(
            "conflict_loc_ids_by_cards: "
            + json.dumps(
                stats.get("conflict_loc_ids_by_cards", []),
                ensure_ascii=False,
            )
        )
        lines.append(
            "rules_skipped: "
            + json.dumps(stats.get("rules_skipped", {}), ensure_ascii=False, sort_keys=True)
        )
        lines.append(
            "flavor_skipped: "
            + json.dumps(stats.get("flavor_skipped", {}), ensure_ascii=False, sort_keys=True)
        )
        lines.append(
            "residual_reasons: "
            + json.dumps(
                stats.get("residual_reasons", {}), ensure_ascii=False, sort_keys=True
            )
        )
    return "\n".join(lines)


def _referenced_card_loc_ids(cards: list[tuple[Any, ...]]) -> set[int]:
    result: set[int] = set()
    for row in cards:
        for loc_id in row[4:8]:
            if isinstance(loc_id, int) and loc_id:
                result.add(loc_id)
        for field in (row[8], row[9]):
            if isinstance(field, str):
                for entry in field.split(","):
                    if entry.count(":") == 1:
                        _, right = entry.split(":", 1)
                        try:
                            result.add(int(right))
                        except ValueError:
                            pass
    return result


def build_pilot(
    database: str | Path,
    output: str | Path,
    answer_paths: dict[str, Path] | None = None,
    min_cards: int = 50,
    max_cards: int = 100,
    max_affected: int | None = None,
    version: str = PACKAGE_VERSION,
    expanded: bool = False,
    types_path: str | Path | None = None,
    rules_extra_path: str | Path | None = None,
) -> dict[str, Any]:
    database_path = Path(database)
    output_path = Path(output)
    if output_path.exists():
        raise FileExistsError(f"output already exists: {output_path}")
    if not database_path.is_file():
        raise FileNotFoundError(f"database not found: {database_path}")
    _ensure_no_sidecars(database_path)
    if types_path is not None and not expanded:
        raise ValueError("--types requires --expanded")
    if rules_extra_path is not None and not expanded:
        raise ValueError("--rules-extra requires --expanded")
    if max_affected is None:
        max_affected = max_cards
    if answer_paths is None:
        data_dir = Path(__file__).resolve().parent / "data"
        answer_paths = {
            source: data_dir / filename for source, filename in ANSWER_FILES.items()
        }
    answers = read_answers(answer_paths)
    source_db_sha256 = _sha256_file(database_path)

    connection = sqlite3.connect(
        database_path.resolve().as_uri() + "?mode=ro&immutable=1", uri=True
    )
    try:
        cards, variants, title_ids, prompt_ids, enum_ids, refs, enum_types = (
            _load_database(connection)
        )
    finally:
        connection.close()
    reserved_ids = title_ids | prompt_ids | enum_ids
    if expanded:
        expanded_version = (
            "expanded-3" if version == PACKAGE_VERSION else version
        )
        return _build_expanded(
            output_path,
            cards,
            variants,
            title_ids,
            prompt_ids,
            enum_ids,
            enum_types,
            refs,
            answers,
            source_db_sha256,
            types_path,
            rules_extra_path,
            expanded_version,
        )

    skipped: dict[str, int] = {}
    conflicts: list[int] = []
    raw_candidates: list[dict[str, Any]] = []

    def skip(reason: str) -> None:
        skipped[reason] = skipped.get(reason, 0) + 1

    for row in cards:
        candidate, reason = _card_candidate(
            row,
            variants,
            reserved_ids,
            refs,
            max_affected,
            answers,
            conflicts,
        )
        if candidate is None:
            skip(reason or "unknown")
            continue
        raw_candidates.append(candidate)

    proposals: dict[int, dict[str, set[tuple[tuple[int, str], ...]]]] = {}
    for candidate in raw_candidates:
        for loc_id, built in candidate["entries"].items():
            source = candidate["entry_sources"][loc_id]
            signature = tuple(sorted(built.items()))
            proposals.setdefault(loc_id, {}).setdefault(source, set()).add(signature)

    resolved_entries, conflict_loc_ids, proposal_priority_conflicts = (
        _resolve_proposals(proposals)
    )

    candidates: list[dict[str, Any]] = []
    for candidate in raw_candidates:
        if any(loc_id in conflict_loc_ids for loc_id in candidate["entries"]):
            skip("shared_conflict")
            continue
        candidates.append(candidate)

    def by_grp_id(item: dict[str, Any]) -> int:
        return item["grp_id"]

    candidates.sort(key=by_grp_id)
    eligible: list[dict[str, Any]] = []
    for candidate in candidates:
        affected: set[int] = set()
        for loc_id in candidate["entries"]:
            affected.update(refs.get(loc_id, ()))
        if len(affected) > max_affected:
            skip("over_affected_limit")
            continue
        prepared = dict(candidate)
        prepared["single_affected"] = frozenset(affected)
        prepared["shared_key_count"] = sum(
            1
            for loc_id in candidate["entries"]
            if len(refs.get(loc_id, ())) > 1
        )
        eligible.append(prepared)

    selected = _select_candidates(eligible, min_cards, max_cards, max_affected)
    selected_ids = {candidate["grp_id"] for candidate in selected}
    package_entries: dict[int, dict[int, str]] = {}
    for candidate in selected:
        for loc_id in candidate["entries"]:
            if loc_id not in package_entries:
                package_entries[loc_id] = resolved_entries[loc_id]

    affected_cards: set[int] = set()
    for loc_id in package_entries:
        affected_cards.update(refs.get(loc_id, ()))

    entries, package, package_sha256 = _write_package(
        output_path,
        variants,
        package_entries,
        version,
        source_db_sha256,
    )

    referenced_keys = _referenced_card_loc_ids(cards)
    formatted_counts: dict[str, int] = {}
    for entry in entries:
        key = str(entry["formatted"])
        formatted_counts[key] = formatted_counts.get(key, 0) + 1
    by_source: dict[str, int] = {}
    omitted_counts: dict[str, int] = {}
    for candidate in selected:
        source = candidate.get("source", "unknown")
        by_source[source] = by_source.get(source, 0) + 1
        for field, kind in candidate["omissions"].items():
            key = f"{field}_{kind}"
            omitted_counts[key] = omitted_counts.get(key, 0) + 1

    stats = {
        "version": version,
        "schema_version": SCHEMA_VERSION,
        "source_db_sha256": source_db_sha256,
        "package_sha256": package_sha256,
        "entries": len(entries),
        "loc_ids": len(package_entries),
        "selected_cards": len(selected),
        "complete_cards": sum(1 for c in selected if c["complete"]),
        "affected_cards": len(affected_cards),
        "cascade_cards": len(affected_cards - selected_ids),
        "candidate_cards": len(candidates),
        "conflict_loc_ids": len(conflict_loc_ids),
        "title_keys_excluded": len(title_ids),
        "prompt_keys_excluded": len(prompt_ids),
        "enum_keys_excluded": len(enum_ids),
        "title_intersections": len(referenced_keys & title_ids),
        "prompt_intersections": len(referenced_keys & prompt_ids),
        "enum_intersections": len(referenced_keys & enum_ids),
        "with_rules": len(selected),
        "with_type": sum(1 for c in selected if "type" not in c["omissions"]),
        "with_subtype": sum(1 for c in selected if c["has_subtype"]),
        "with_flavor": sum(1 for c in selected if c["has_flavor"]),
        "with_shared_keys": sum(1 for c in selected if c["shared_key_count"] > 0),
        "with_multiple_abilities": sum(
            1 for c in selected if c["ability_count"] > 1
        ),
        "omitted_shared_fields": dict(sorted(omitted_counts.items())),
        "by_source": by_source,
        "formatted_counts": formatted_counts,
        "skipped": dict(sorted(skipped.items())),
        "priority_conflicts_resolved": sum(conflicts) + proposal_priority_conflicts,
        "selected_grp_ids": sorted(selected_ids),
        "affected_grp_ids": sorted(affected_cards),
        "cascade_grp_ids": sorted(affected_cards - selected_ids),
    }
    return {"package": package, "package_sha256": package_sha256, "stats": stats}


def main(argv: Iterable[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Build a checked MTGA card translation package."
    )
    parser.add_argument("--database", required=True, help="Raw_CardDatabase read-only path")
    parser.add_argument("--output", required=True, help="new package JSON path")
    parser.add_argument(
        "--expanded", action="store_true", help="build the expanded package without pilot limits"
    )
    parser.add_argument("--types", help="types/subtypes package JSON for --expanded")
    parser.add_argument(
        "--rules-extra",
        help="verified rules supplement package JSON for --expanded",
    )
    args = parser.parse_args(list(argv) if argv is not None else None)
    if args.types is not None and not args.expanded:
        parser.error("--types requires --expanded")
    if args.rules_extra is not None and not args.expanded:
        parser.error("--rules-extra requires --expanded")
    try:
        result = build_pilot(
            args.database,
            args.output,
            expanded=args.expanded,
            types_path=args.types,
            rules_extra_path=args.rules_extra,
        )
    except Exception as error:  # noqa: BLE001 - CLI reports a concise failure
        print(f"error: {error}", file=sys.stderr)
        return 1
    print(_format_report(result))
    print(f"output: {args.output}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
