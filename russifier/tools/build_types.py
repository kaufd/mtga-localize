#!/usr/bin/env python3
"""Build a checked Russian package for card types and subtypes.

Only the Python standard library is used. The source database is opened
read-only with SQLite ``immutable=1``; the package is written once as
canonical JSON. Real reports and packages belong outside git.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import sqlite3
import sys
from collections import Counter, defaultdict
from pathlib import Path
from typing import Any, Iterable

import build_pilot as bp

PACKAGE_VERSION = "types-1"
SCHEMA_VERSION = bp.SCHEMA_VERSION
ALLOWED_ENUM_CONTEXTS = {
    "type": frozenset({"CardType"}),
    "subtype": frozenset({"SubType"}),
}
GLOSSARY_CONTEXTS = {
    "type": frozenset({"card type", "card type, printed untranslated"}),
    "subtype": frozenset(
        {"subtype", "token type", "artifact type", "enchantment type", "spell type"}
    ),
}

TAG_RE = re.compile(r"</?[^>]+>")
NOBR_TAG_RE = re.compile(r"</?nobr>")
CASE_TOKEN_RE = re.compile(r"<[^>]+>|[A-Za-zА-Яа-яЁё]+")
COMPACT_THRESHOLD = 26
LAYOUTS = ("full", "compact", "control")


def _valid_piece(text: Any) -> str | None:
    if not isinstance(text, str) or not text:
        return None
    if text != text.strip():
        return None
    if any(char in text for char in "<>\r\n\t"):
        return None
    if "  " in text:
        return None
    return text


def _valid_variant_text(text: Any) -> bool:
    if not isinstance(text, str) or not text:
        return False
    if text != text.strip():
        return False
    if any(char in text for char in "\r\n\t"):
        return False
    if "  " in text:
        return False
    plain = TAG_RE.sub("", text)
    if "<" in plain or ">" in plain:
        return False
    return bp._has_cyrillic(text)


def _glossary_case_phrases(
    glossary: list[dict[str, str]],
) -> list[tuple[tuple[str, ...], frozenset[int]]]:
    allowed = GLOSSARY_CONTEXTS["type"] | GLOSSARY_CONTEXTS["subtype"]
    phrases: dict[tuple[str, ...], frozenset[int]] = {}
    for item in glossary:
        if item["context"] not in allowed:
            continue
        words = re.findall(r"[A-Za-zА-Яа-яЁё]+", item["translation"])
        lowered = frozenset(
            index
            for index, word in enumerate(words)
            if index > 0 and word[:1].islower()
        )
        if lowered:
            phrases[tuple(word.casefold() for word in words)] = lowered
    return sorted(phrases.items())


def _canonical_case(
    text: str,
    phrases: list[tuple[tuple[str, ...], frozenset[int]]],
) -> str:
    matches = list(CASE_TOKEN_RE.finditer(text))
    words: list[str] = []
    spans: list[tuple[int, int]] = []
    for match in matches:
        token = match.group(0)
        if token.startswith("<"):
            continue
        words.append(token)
        spans.append((match.start(), match.end()))
    lowered: set[int] = set()
    folded = [word.casefold() for word in words]
    for phrase, indices in phrases:
        width = len(phrase)
        for start in range(len(words) - width + 1):
            if tuple(folded[start : start + width]) == phrase:
                for offset in indices:
                    lowered.add(start + offset)
    chars = list(text)
    for index, (start, end) in enumerate(spans):
        word = words[index]
        replacement = word[0].lower() if index in lowered else word[0].upper()
        if replacement != word[0]:
            chars[start] = replacement
    return "".join(chars)


def _plain_length(text: str) -> int:
    return len(TAG_RE.sub("", text))


def _read_glossary(path: Path) -> list[dict[str, str]]:
    data = json.loads(Path(path).read_text(encoding="utf-8"))
    if not isinstance(data, dict) or not isinstance(data.get("terms"), list):
        raise ValueError(f"{path}: glossary must contain terms list")
    indexed: list[dict[str, str]] = []
    for item in data["terms"]:
        if not isinstance(item, dict):
            raise ValueError(f"{path}: invalid glossary entry")
        term = item.get("term")
        translation = item.get("translation")
        context = item.get("context")
        if not isinstance(term, str) or not term.strip():
            raise ValueError(f"{path}: invalid glossary term")
        if not isinstance(translation, str) or not translation.strip():
            raise ValueError(f"{path}: invalid glossary translation")
        if not isinstance(context, str) or not context.strip():
            raise ValueError(f"{path}: invalid glossary context")
        indexed.append(
            {"term": term, "translation": translation, "context": context}
        )
    return indexed


def _glossary_values(
    glossary: list[dict[str, str]], kind: str, en_norm: str
) -> list[str]:
    folded = en_norm.casefold()
    allowed = GLOSSARY_CONTEXTS[kind]
    return sorted(
        {
            item["translation"]
            for item in glossary
            if item["term"].casefold() == folded and item["context"] in allowed
        }
    )


def _read_overrides(path: Path) -> dict[tuple[str, str], dict[str, Any]]:
    data = json.loads(Path(path).read_text(encoding="utf-8"))
    if not isinstance(data, dict) or not isinstance(data.get("entries"), list):
        raise ValueError(f"{path}: overrides must contain entries list")
    allowed = {"kind", "en", "ru_text", "loc_id", "rationale", "ru_variants"}
    indexed: dict[tuple[str, str], dict[str, Any]] = {}
    for item in data["entries"]:
        if not isinstance(item, dict):
            raise ValueError(f"{path}: invalid override entry")
        if not {"kind", "en", "ru_text"} <= set(item) or not set(item) <= allowed:
            raise ValueError(f"{path}: invalid override entry shape")
        kind = item["kind"]
        en = item["en"]
        ru_text = item["ru_text"]
        if kind not in ("type", "subtype"):
            raise ValueError(f"{path}: invalid override kind")
        if not isinstance(en, str) or not en.strip() or en != en.strip():
            raise ValueError(f"{path}: invalid override en")
        if _valid_piece(ru_text) is None or not bp._has_cyrillic(ru_text):
            raise ValueError(f"{path}: invalid override ru_text")
        entry: dict[str, Any] = {
            "kind": kind,
            "en": en,
            "ru_text": ru_text,
        }
        if "loc_id" in item:
            loc_id = item["loc_id"]
            if isinstance(loc_id, bool) or not isinstance(loc_id, int) or loc_id <= 0:
                raise ValueError(f"{path}: invalid override loc_id")
            entry["loc_id"] = loc_id
        if "ru_variants" in item:
            raw_variants = item["ru_variants"]
            if not isinstance(raw_variants, dict) or not raw_variants:
                raise ValueError(f"{path}: invalid override ru_variants")
            variants_out: dict[int, str] = {}
            for formatted_key, text in raw_variants.items():
                if not isinstance(formatted_key, str) or not formatted_key.isdigit():
                    raise ValueError(f"{path}: invalid override variant key")
                if not _valid_variant_text(text):
                    raise ValueError(f"{path}: invalid override variant text")
                variants_out[int(formatted_key)] = text
            entry["ru_variants"] = variants_out
        key = (kind, en.casefold())
        if key in indexed:
            raise ValueError(f"{path}: duplicate override for {kind}:{en}")
        indexed[key] = entry
    return indexed


def _read_layout_data(
    path: Path, layout: str
) -> tuple[dict[tuple[str, str], dict[str, Any]], list[int]]:
    data = json.loads(Path(path).read_text(encoding="utf-8"))
    if not isinstance(data, dict):
        raise ValueError(f"{path}: layout data must be a JSON object")
    if data.get("layout") not in (None, layout):
        raise ValueError(f"{path}: layout name mismatch")
    if layout == "compact":
        entries = data.get("entries")
        if not isinstance(entries, list):
            raise ValueError(f"{path}: compact layout requires entries list")
        indexed: dict[tuple[str, str], dict[str, Any]] = {}
        for item in entries:
            if not isinstance(item, dict):
                raise ValueError(f"{path}: invalid compact entry")
            if not {"kind", "en", "ru_text"} <= set(item):
                raise ValueError(f"{path}: invalid compact entry shape")
            kind = item["kind"]
            en = item["en"]
            ru_text = item["ru_text"]
            if kind not in ("type", "subtype"):
                raise ValueError(f"{path}: invalid compact kind")
            if not isinstance(en, str) or not en.strip() or en != en.strip():
                raise ValueError(f"{path}: invalid compact en")
            if _valid_piece(ru_text) is None or not bp._has_cyrillic(ru_text):
                raise ValueError(f"{path}: invalid compact ru_text")
            entry: dict[str, Any] = {"kind": kind, "en": en, "ru_text": ru_text}
            if "loc_id" in item:
                loc_id = item["loc_id"]
                if isinstance(loc_id, bool) or not isinstance(loc_id, int) or loc_id <= 0:
                    raise ValueError(f"{path}: invalid compact loc_id")
                entry["loc_id"] = loc_id
            key = (kind, en.casefold())
            if key in indexed:
                raise ValueError(f"{path}: duplicate compact key {kind}:{en}")
            indexed[key] = entry
        return indexed, []
    if layout == "control":
        omitted = data.get("omit_loc_ids")
        if not isinstance(omitted, list):
            raise ValueError(f"{path}: control layout requires omit_loc_ids list")
        result: list[int] = []
        for loc_id in omitted:
            if isinstance(loc_id, bool) or not isinstance(loc_id, int) or loc_id <= 0:
                raise ValueError(f"{path}: invalid control loc_id")
            if loc_id in result:
                raise ValueError(f"{path}: duplicate control loc_id")
            result.append(loc_id)
        return {}, result
    raise ValueError(f"{path}: layout data is not supported for {layout}")


def _read_enum_exceptions(
    path: Path,
) -> dict[tuple[str, str], dict[str, Any]]:
    data = json.loads(Path(path).read_text(encoding="utf-8"))
    if not isinstance(data, dict) or not isinstance(data.get("entries"), list):
        raise ValueError(f"{path}: enum exceptions must contain entries list")
    allowed = {
        "kind",
        "source_sha256",
        "contexts",
        "loc_id",
        "en",
        "rationale",
    }
    indexed: dict[tuple[str, str], dict[str, Any]] = {}
    for item in data["entries"]:
        if not isinstance(item, dict):
            raise ValueError(f"{path}: invalid enum exception entry")
        if not {"kind", "source_sha256", "contexts"} <= set(item):
            raise ValueError(f"{path}: invalid enum exception entry shape")
        if not set(item) <= allowed:
            raise ValueError(f"{path}: unknown enum exception field")
        kind = item["kind"]
        source_sha256 = item["source_sha256"]
        contexts = item["contexts"]
        if kind not in ("type", "subtype"):
            raise ValueError(f"{path}: invalid enum exception kind")
        if (
            not isinstance(source_sha256, str)
            or len(source_sha256) != 64
            or any(char not in "0123456789abcdef" for char in source_sha256)
        ):
            raise ValueError(f"{path}: invalid enum exception source_sha256")
        if (
            not isinstance(contexts, list)
            or not contexts
            or any(not isinstance(context, str) or not context for context in contexts)
            or len(set(contexts)) != len(contexts)
        ):
            raise ValueError(f"{path}: invalid enum exception contexts")
        entry: dict[str, Any] = {
            "kind": kind,
            "source_sha256": source_sha256,
            "contexts": frozenset(contexts),
        }
        if "loc_id" in item:
            loc_id = item["loc_id"]
            if isinstance(loc_id, bool) or not isinstance(loc_id, int) or loc_id <= 0:
                raise ValueError(f"{path}: invalid enum exception loc_id")
            entry["loc_id"] = loc_id
        if "en" in item:
            en = item["en"]
            if not isinstance(en, str) or not en.strip() or en != en.strip():
                raise ValueError(f"{path}: invalid enum exception en")
            entry["en"] = en
        key = (kind, source_sha256)
        if key in indexed:
            raise ValueError(f"{path}: duplicate enum exception for {kind}:{source_sha256}")
        indexed[key] = entry
    return indexed


def _enum_exception_match(
    exceptions: dict[tuple[str, str], dict[str, Any]],
    kind: str,
    loc_id: int,
    variants: dict[int, dict[int, str | None]],
    enum_types: set[str],
) -> dict[str, Any] | None:
    if not enum_types:
        return None
    rows = variants.get(loc_id, {})
    hashes = {
        bp._sha256_text(raw)
        for raw in rows.values()
        if isinstance(raw, str) and raw
    }
    if len(hashes) != 1:
        return None
    source_sha256 = next(iter(hashes))
    entry = exceptions.get((kind, source_sha256))
    if entry is None:
        return None
    if entry["contexts"] != frozenset(enum_types):
        return None
    expected_loc = entry.get("loc_id")
    if expected_loc is not None and int(expected_loc) != int(loc_id):
        return None
    return entry


def _case_variants(values: Iterable[str]) -> dict[str, list[str]]:
    grouped: dict[str, set[str]] = defaultdict(set)
    for value in values:
        grouped[value.casefold()].add(value)
    return {key: sorted(group) for key, group in grouped.items()}


def _card_revision(
    row: tuple[Any, ...],
    variants: dict[int, dict[int, str | None]],
) -> dict[str, Any] | None:
    (
        grp_raw,
        title_id,
        _alt_title_id,
        _interchangeable_id,
        type_id,
        subtype_id,
        _flavor_id,
        _reminder_id,
        ability_ids,
        _hidden_ids,
        mana,
        power,
        toughness,
    ) = row
    if not isinstance(title_id, int) or title_id == 0:
        return None
    if not isinstance(type_id, int) or type_id == 0:
        return None
    title_raw = variants.get(title_id, {}).get(1)
    type_raw = variants.get(type_id, {}).get(1)
    if not isinstance(title_raw, str) or not title_raw:
        return None
    if not isinstance(type_raw, str) or not type_raw:
        return None
    name = bp.normalize_title(title_raw)
    type_en = bp.normalize_title(type_raw)
    type_line = type_en
    if subtype_id != 0:
        subtype_raw = variants.get(int(subtype_id), {}).get(1)
        if not isinstance(subtype_raw, str) or not subtype_raw:
            return None
        type_line += " — " + bp.normalize_title(subtype_raw)
    if ability_ids in (None, ""):
        ability_locs: list[int] = []
    elif isinstance(ability_ids, str):
        parsed = bp._parse_ability_pairs(ability_ids)
        if parsed is None:
            return None
        ability_locs = parsed
    else:
        return None
    ability_lines: list[str] = []
    for loc_id in ability_locs:
        raw = variants.get(loc_id, {}).get(1)
        if not isinstance(raw, str) or not raw:
            return None
        line = bp.rule_line(raw)
        if line is None:
            # Import treats service lines as absent from the visible rules.
            continue
        ability_lines.append(line)
    rules_en = "\n".join(ability_lines)
    cost = bp.normalize_cost(mana if isinstance(mana, str) else "")
    if cost is None:
        return None
    if (power == "" or power is None) and (toughness == "" or toughness is None):
        characteristics = ""
    else:
        characteristics = f"{power}/{toughness}"
    revision = bp.fnv1a64(
        f"{name}\0{type_line}\0{cost}\0{rules_en}\0{characteristics}"
    )
    return {
        "grp_id": int(grp_raw),
        "type_id": int(type_id),
        "subtype_id": int(subtype_id) if subtype_id else 0,
        "revision": revision,
    }


def _collect_answer_candidates(
    cards: list[tuple[Any, ...]],
    variants: dict[int, dict[int, str | None]],
    answers: dict[str, dict[str, list[dict[str, Any]]]],
    type_candidates: dict[int, dict[str, set[str]]],
    subtype_candidates: dict[int, dict[str, set[str]]],
) -> Counter[str]:
    counts: Counter[str] = Counter()
    for row in cards:
        info = _card_revision(row, variants)
        if info is None:
            continue
        key = f"rules:{info['grp_id']}"
        by_source = answers.get(key, {})
        type_id = info["type_id"]
        subtype_id = info["subtype_id"]
        for source in bp.PRIORITY:
            matching = [
                item
                for item in by_source.get(source, [])
                if isinstance(item.get("revision"), str)
                and item["revision"] == info["revision"]
            ]
            if not matching:
                continue
            payloads = {bp._answer_payload("rules", item) for item in matching}
            if len(payloads) > 1:
                counts["ambiguous_source_payloads"] += 1
                continue
            item = matching[0]
            counts[f"matched_{source}"] += 1
            type_line = item.get("type_line")
            if not isinstance(type_line, str):
                counts["bad_type_line"] += 1
                continue
            if subtype_id == 0:
                if " — " in type_line:
                    counts["type_split"] += 1
                    continue
                piece = _valid_piece(type_line)
                if piece is None:
                    counts["markup_or_space"] += 1
                    continue
                type_candidates[type_id][source].add(piece)
            else:
                if type_line.count(" — ") != 1:
                    counts["type_split"] += 1
                    continue
                left, right = type_line.split(" — ", 1)
                left = _valid_piece(left)
                right = _valid_piece(right)
                if left is None or right is None:
                    counts["markup_or_space"] += 1
                    continue
                type_candidates[type_id][source].add(left)
                subtype_candidates[subtype_id][source].add(right)
    return counts


def _select_translation_auto(
    kind: str,
    loc_id: int,
    en_norm: str,
    candidates: dict[str, set[str]],
    glossary: list[dict[str, str]],
) -> dict[str, Any]:
    answer_values = {
        source: sorted(candidates.get(source, set()))
        for source in bp.PRIORITY
        if candidates.get(source)
    }
    glossary_values = _glossary_values(glossary, kind, en_norm)
    outcome: dict[str, Any] = {
        "kind": kind,
        "loc_id": loc_id,
        "en": en_norm,
        "answer_sources": answer_values,
        "glossary": glossary_values,
        "override": None,
        "chosen": None,
        "source": None,
        "reason": None,
    }
    if not en_norm:
        outcome["reason"] = "empty_source"
        return outcome

    source_groups = {
        source: _case_variants(answer_values.get(source, []))
        for source in bp.PRIORITY
        if answer_values.get(source)
    }
    if any(
        len(forms) > 1
        for groups in source_groups.values()
        for forms in groups.values()
    ):
        outcome["case_collapsed"] = True
    glossary_groups = _case_variants(glossary_values)
    glossary_unique = (
        next(iter(glossary_groups.values()))[0]
        if len(glossary_groups) == 1
        else None
    )

    chosen: str | None = None
    chosen_source: str | None = None
    semantic_conflict = False
    for source in bp.PRIORITY:
        if source not in source_groups:
            continue
        groups = source_groups[source]
        if len(groups) > 1:
            semantic_conflict = True
            outcome["conflict_source"] = source
            break
        chosen = next(iter(groups.values()))[0]
        chosen_source = source
        break

    if chosen is not None:
        chosen_fold = chosen.casefold()
        for source in bp.PRIORITY:
            if source == chosen_source:
                continue
            for fold, forms in source_groups.get(source, {}).items():
                if fold != chosen_fold:
                    outcome["priority_disagreement"] = True
                elif forms and forms[0] != chosen:
                    outcome["case_collapsed"] = True
        if len(glossary_groups) > 1:
            outcome["glossary_conflict_with_answer"] = True
        elif glossary_unique is not None:
            if glossary_unique.casefold() != chosen_fold:
                outcome["glossary_disagreement_ignored"] = True
            elif glossary_unique != chosen:
                outcome["glossary_case_only"] = True
        if not bp._has_cyrillic(chosen):
            outcome["reason"] = "untranslated"
            return outcome
        outcome["chosen"] = chosen
        outcome["source"] = chosen_source
        return outcome

    if semantic_conflict:
        if glossary_unique is not None:
            if not bp._has_cyrillic(glossary_unique):
                outcome["reason"] = "untranslated"
                return outcome
            outcome["chosen"] = glossary_unique
            outcome["source"] = "glossary"
            outcome["conflict_resolved_by_glossary"] = True
            return outcome
        if len(glossary_groups) > 1:
            outcome["reason"] = "glossary_conflict"
            return outcome
        outcome["reason"] = "same_source_conflict"
        return outcome

    if len(glossary_groups) > 1:
        outcome["reason"] = "glossary_conflict"
        return outcome
    if glossary_unique is not None:
        if not bp._has_cyrillic(glossary_unique):
            outcome["reason"] = "untranslated"
            return outcome
        outcome["chosen"] = glossary_unique
        outcome["source"] = "glossary"
        return outcome
    outcome["reason"] = "no_translation"
    return outcome


def _select_translation(
    kind: str,
    loc_id: int,
    en_norm: str,
    candidates: dict[str, set[str]],
    glossary: list[dict[str, str]],
    override_entry: dict[str, Any] | None,
) -> dict[str, Any]:
    outcome = _select_translation_auto(
        kind, loc_id, en_norm, candidates, glossary
    )
    if override_entry is not None:
        outcome["chosen"] = override_entry["ru_text"]
        outcome["source"] = "override"
        outcome["reason"] = None
        outcome["override"] = override_entry["ru_text"]
    return outcome


def _parse_tagged_variant(raw: str) -> tuple[str, list[tuple[int, int, str, str]]] | None:
    if any(tag not in ("<nobr>", "</nobr>") for tag in TAG_RE.findall(raw)):
        return None
    plain_parts: list[str] = []
    spans: list[tuple[int, int, str, str]] = []
    stack: list[int] = []
    position = 0
    length = 0
    for match in NOBR_TAG_RE.finditer(raw):
        chunk = raw[position : match.start()]
        plain_parts.append(chunk)
        length += len(chunk)
        tag = match.group(0)
        if tag == "<nobr>":
            if stack:
                return None
            stack.append(length)
        else:
            if not stack:
                return None
            start = stack.pop()
            spans.append((start, length, "<nobr>", "</nobr>"))
        position = match.end()
    if stack:
        return None
    plain_parts.append(raw[position:])
    plain = "".join(plain_parts)
    if "<" in plain or ">" in plain:
        return None
    spans.sort()
    return plain, spans


def _map_span(
    start: int,
    end: int,
    english: str,
    russian: str,
) -> tuple[int, int] | None:
    if start == 0 and end == len(english):
        return 0, len(russian)
    en_words = [(m.start(), m.end()) for m in re.finditer(r"\S+", english)]
    ru_words = [(m.start(), m.end()) for m in re.finditer(r"\S+", russian)]
    if len(en_words) != len(ru_words):
        return None
    first = next(
        (index for index, (word_start, word_end) in enumerate(en_words)
         if word_start == start),
        None,
    )
    last = next(
        (index for index, (word_start, word_end) in enumerate(en_words)
         if word_end == end),
        None,
    )
    if first is None or last is None or first > last:
        return None
    return ru_words[first][0], ru_words[last][1]


def _build_tagged_variants(
    rows: dict[int, Any],
    canonical_en: str,
    ru_norm: str,
) -> dict[int, str] | None:
    built: dict[int, str] = {}
    for formatted, raw in sorted(rows.items()):
        if not isinstance(formatted, int) or not isinstance(raw, str) or not raw:
            return None
        parsed = _parse_tagged_variant(raw)
        if parsed is None:
            return None
        plain, spans = parsed
        if plain != canonical_en:
            return None
        if not spans:
            built[formatted] = ru_norm
            continue
        mapped_spans: list[tuple[int, int, str, str]] = []
        for start, end, open_tag, close_tag in spans:
            mapped = _map_span(start, end, plain, ru_norm)
            if mapped is None:
                return None
            mapped_spans.append((mapped[0], mapped[1], open_tag, close_tag))
        opens: dict[int, list[str]] = defaultdict(list)
        closes: dict[int, list[str]] = defaultdict(list)
        for start, end, open_tag, close_tag in mapped_spans:
            opens[start].append(open_tag)
            closes[end].append(close_tag)
        parts: list[str] = []
        for index in range(len(ru_norm) + 1):
            parts.extend(closes.get(index, ()))
            parts.extend(opens.get(index, ()))
            if index < len(ru_norm):
                parts.append(ru_norm[index])
        ru_raw = "".join(parts)
        if TAG_RE.findall(ru_raw) != TAG_RE.findall(raw):
            return None
        if bp.normalize_title(ru_raw) != ru_norm:
            return None
        built[formatted] = ru_raw
    return built or None


def _validate_ru_variant(raw: str, ru_text: str) -> bool:
    if not _valid_variant_text(ru_text):
        return False
    if TAG_RE.findall(raw) != TAG_RE.findall(ru_text):
        return False
    en_plain = TAG_RE.sub("", bp.normalize_title(raw))
    ru_plain = TAG_RE.sub("", bp.normalize_title(ru_text))
    if not bp._numbers_by_line(en_plain, ru_plain):
        return False
    if bp.TOKEN_RE.findall(en_plain) != bp.TOKEN_RE.findall(ru_plain):
        return False
    return True


def _build_variants(
    loc_id: int,
    variants: dict[int, dict[int, str | None]],
    canonical_en: str,
    ru_norm: str,
) -> tuple[dict[int, str] | None, str | None]:
    rows = variants.get(loc_id)
    if not rows or not isinstance(ru_norm, str) or not ru_norm:
        return None, "missing_en_variant"
    if _valid_piece(ru_norm) is None:
        return None, "bad_ru_text"
    for formatted, raw in rows.items():
        if not isinstance(formatted, int) or not isinstance(raw, str) or not raw:
            return None, "missing_en_variant"
        if bp.normalize_title(raw) != canonical_en:
            return None, "variant_mismatch"
    if all("<" not in raw and ">" not in raw for raw in rows.values() if isinstance(raw, str)):
        built = bp._build_loc_variants(
            loc_id, variants, canonical_en, ru_norm, bp.normalize_title
        )
        if built is None:
            return None, "variant_mismatch"
    else:
        built = _build_tagged_variants(rows, canonical_en, ru_norm)
        if built is None:
            return None, "markup_unmappable"
    for formatted, raw in rows.items():
        assert isinstance(raw, str)
        if not _validate_ru_variant(raw, built[formatted]):
            return None, "variant_validation"
    return built, None


def _build_override_variants(
    loc_id: int,
    variants: dict[int, dict[int, str | None]],
    ru_variants: dict[int, str],
    phrases: list[tuple[tuple[str, ...], frozenset[int]]],
) -> tuple[dict[int, str] | None, str | None]:
    rows = variants.get(loc_id)
    if not rows or set(rows) != set(ru_variants):
        return None, "variant_mismatch"
    built: dict[int, str] = {}
    for formatted, raw in rows.items():
        if not isinstance(raw, str) or not raw:
            return None, "missing_en_variant"
        ru_text = _canonical_case(ru_variants[formatted], phrases)
        if not _validate_ru_variant(raw, ru_text):
            return None, "variant_validation"
        built[formatted] = ru_text
    return built, None


def _load_contexts(
    conn: sqlite3.Connection,
    cards: list[tuple[Any, ...]],
    title_ids: set[int],
    prompt_ids: set[int],
) -> dict[str, Any]:
    tables = {
        row[0]
        for row in conn.execute(
            "SELECT name FROM sqlite_master WHERE type = 'table'"
        )
    }
    flavor_ids: set[int] = set()
    reminder_ids: set[int] = set()
    active_ability_ids: set[int] = set()
    hidden_ability_ids: set[int] = set()
    cards_by_type: dict[int, list[int]] = defaultdict(list)
    cards_by_subtype: dict[int, list[int]] = defaultdict(list)
    for row in cards:
        grp_id = int(row[0])
        type_id = row[4]
        subtype_id = row[5]
        flavor_id = row[6]
        reminder_id = row[7]
        ability_ids = row[8]
        hidden_ids = row[9]
        if isinstance(type_id, int) and type_id:
            cards_by_type[type_id].append(grp_id)
        if isinstance(subtype_id, int) and subtype_id:
            cards_by_subtype[subtype_id].append(grp_id)
        if isinstance(flavor_id, int) and flavor_id:
            flavor_ids.add(flavor_id)
        if isinstance(reminder_id, int) and reminder_id:
            reminder_ids.add(reminder_id)
        for field, target in (
            (ability_ids, active_ability_ids),
            (hidden_ids, hidden_ability_ids),
        ):
            if isinstance(field, str):
                for loc_id in bp._parse_ability_pairs(field) or ():
                    if loc_id:
                        target.add(loc_id)
    ability_text_ids: set[int] = set()
    if "Abilities" in tables:
        for (text_id,) in conn.execute("SELECT TextId FROM Abilities"):
            if isinstance(text_id, int) and text_id:
                ability_text_ids.add(text_id)
    enum_contexts: dict[int, set[str]] = defaultdict(set)
    if "Enums" in tables:
        for enum_type, loc_id in conn.execute("SELECT Type, LocId FROM Enums"):
            if isinstance(loc_id, int) and loc_id:
                enum_contexts[loc_id].add(str(enum_type))
    return {
        "title": title_ids,
        "prompt": prompt_ids,
        "flavor": flavor_ids,
        "reminder": reminder_ids,
        "ability_active": active_ability_ids,
        "ability_hidden": hidden_ability_ids,
        "ability_text": ability_text_ids,
        "enums": enum_contexts,
        "cards_by_type": cards_by_type,
        "cards_by_subtype": cards_by_subtype,
    }


def _context_reason(
    kind: str,
    loc_id: int,
    contexts: dict[str, Any],
    allow_enum_exception: bool = False,
) -> tuple[str | None, dict[str, Any]]:
    details: dict[str, Any] = {}
    if loc_id in contexts["title"]:
        details["title"] = True
    enum_types = sorted(contexts["enums"].get(loc_id, set()))
    if enum_types:
        details["enums"] = enum_types
    for name in (
        "prompt",
        "flavor",
        "reminder",
        "ability_active",
        "ability_hidden",
        "ability_text",
    ):
        if loc_id in contexts[name]:
            details[name] = True
    issues: list[str] = []
    if details.get("title"):
        issues.append("title_shared")
    if details.get("prompt"):
        issues.append("prompt_shared")
    if enum_types:
        allowed = ALLOWED_ENUM_CONTEXTS[kind]
        if not set(enum_types) <= allowed:
            if allow_enum_exception:
                details["enum_exception"] = True
            else:
                issues.append("enum_ambiguous")
    for name in ("flavor", "reminder", "ability_active", "ability_hidden", "ability_text"):
        if details.get(name):
            issues.append(f"{name}_shared")
    return (issues[0] if issues else None), details


def _unresolved_record(
    outcome: dict[str, Any],
    usage: list[int],
    variants: dict[int, dict[int, str | None]],
    context_details: dict[str, Any] | None = None,
) -> dict[str, Any]:
    loc_id = outcome["loc_id"]
    raw_variants = {
        str(formatted): raw
        for formatted, raw in sorted(variants.get(loc_id, {}).items())
        if isinstance(raw, str)
    }
    return {
        "kind": outcome["kind"],
        "loc_id": loc_id,
        "reason": outcome["reason"],
        "en": outcome["en"],
        "raw_en_variants": raw_variants,
        "answer_sources": outcome["answer_sources"],
        "glossary": outcome["glossary"],
        "override": outcome.get("override"),
        "cards": len(usage),
        "sample_grp_ids": usage[:10],
        "context": context_details or {},
    }


def build_types(
    database: str | Path,
    output: str | Path,
    report: str | Path,
    answer_paths: dict[str, Path] | None = None,
    glossary_path: str | Path | None = None,
    overrides_path: str | Path | None = None,
    version: str = PACKAGE_VERSION,
    layout: str = "full",
    layout_data_path: str | Path | None = None,
    enum_exceptions_path: str | Path | None = None,
) -> dict[str, Any]:
    if layout not in LAYOUTS:
        raise ValueError(f"unsupported layout: {layout}")
    database_path = Path(database)
    output_path = Path(output)
    report_path = Path(report)
    if output_path.exists():
        raise FileExistsError(f"output already exists: {output_path}")
    if report_path.exists():
        raise FileExistsError(f"report already exists: {report_path}")
    if not database_path.is_file():
        raise FileNotFoundError(f"database not found: {database_path}")
    bp._ensure_no_sidecars(database_path)
    data_dir = Path(__file__).resolve().parent / "data"
    if answer_paths is None:
        answer_paths = {
            source: data_dir / filename
            for source, filename in bp.ANSWER_FILES.items()
        }
    if glossary_path is None:
        glossary_path = data_dir / "glossary.json"
    answers = bp.read_answers(answer_paths)
    glossary = _read_glossary(Path(glossary_path))
    case_phrases = _glossary_case_phrases(glossary)
    overrides = (
        _read_overrides(Path(overrides_path))
        if overrides_path is not None
        else {}
    )
    enum_exceptions = (
        _read_enum_exceptions(Path(enum_exceptions_path))
        if enum_exceptions_path is not None
        else {}
    )
    compact_layout: dict[tuple[str, str], dict[str, Any]] = {}
    control_omits: list[int] = []
    if layout == "full":
        if layout_data_path is not None:
            raise ValueError("layout data is only supported for compact/control")
    else:
        if layout_data_path is None:
            raise ValueError(f"layout {layout} requires layout data")
        compact_layout, control_omits = _read_layout_data(
            Path(layout_data_path), layout
        )
    source_db_sha256 = bp._sha256_file(database_path)

    connection = sqlite3.connect(
        database_path.resolve().as_uri() + "?mode=ro&immutable=1", uri=True
    )
    try:
        (
            cards,
            variants,
            title_ids,
            prompt_ids,
            _enum_ids,
            _refs,
            _enum_types,
        ) = bp._load_database(connection)
        contexts = _load_contexts(connection, cards, title_ids, prompt_ids)
    finally:
        connection.close()

    type_ids = {
        int(row[4])
        for row in cards
        if isinstance(row[4], int) and row[4] != 0
    }
    subtype_ids = {
        int(row[5])
        for row in cards
        if isinstance(row[5], int) and row[5] != 0
    }
    type_candidates: dict[int, dict[str, set[str]]] = defaultdict(
        lambda: defaultdict(set)
    )
    subtype_candidates: dict[int, dict[str, set[str]]] = defaultdict(
        lambda: defaultdict(set)
    )
    answer_stats = _collect_answer_candidates(
        cards, variants, answers, type_candidates, subtype_candidates
    )

    selected_entries: dict[int, dict[int, str]] = {}
    selected_sources: Counter[str] = Counter()
    selected_sources_by_loc: dict[int, str] = {}
    selected_kinds: dict[int, str] = {}
    skipped_records: list[dict[str, Any]] = []
    reason_counts: Counter[str] = Counter()
    kind_stats: dict[str, Counter[str]] = {
        "type": Counter(),
        "subtype": Counter(),
    }
    glossary_case_only = 0
    glossary_disagreements_ignored = 0
    glossary_conflict_with_answer = 0
    glossary_resolved_semantic_conflict = 0
    priority_disagreement = 0
    case_collapsed = 0
    overrides_applied: list[dict[str, Any]] = []
    enum_exceptions_applied: list[dict[str, Any]] = []
    usage_by_type = contexts["cards_by_type"]
    usage_by_subtype = contexts["cards_by_subtype"]

    def process_kind(
        kind: str,
        loc_ids: set[int],
        candidates: dict[int, dict[str, set[str]]],
        other_ids: set[int],
        usage_map: dict[int, list[int]],
    ) -> None:
        nonlocal glossary_case_only, glossary_disagreements_ignored
        nonlocal glossary_conflict_with_answer, glossary_resolved_semantic_conflict
        nonlocal priority_disagreement, case_collapsed
        kind_stats[kind]["total_locids"] = len(loc_ids)
        for loc_id in sorted(loc_ids):
            rows = variants.get(loc_id, {})
            raw1 = rows.get(1)
            en_norm = (
                bp.normalize_title(raw1) if isinstance(raw1, str) and raw1 else ""
            )
            override_entry = (
                overrides.get((kind, en_norm.casefold())) if en_norm else None
            )
            if override_entry is not None:
                expected_loc = override_entry.get("loc_id")
                if expected_loc is not None and int(expected_loc) != int(loc_id):
                    raise ValueError(
                        f"override {kind}:{en_norm} loc_id mismatch: "
                        f"{expected_loc} != {loc_id}"
                    )
            outcome = _select_translation(
                kind,
                loc_id,
                en_norm,
                candidates.get(loc_id, {}),
                glossary,
                override_entry,
            )
            enum_types = contexts["enums"].get(loc_id, set())
            enum_exception = _enum_exception_match(
                enum_exceptions,
                kind,
                loc_id,
                variants,
                enum_types,
            )
            context_reason, context_details = _context_reason(
                kind,
                loc_id,
                contexts,
                allow_enum_exception=enum_exception is not None,
            )
            if context_reason is not None:
                outcome["reason"] = context_reason
            elif loc_id in other_ids:
                outcome["reason"] = "type_subtype_shared"
            if outcome["chosen"] is None and outcome["reason"] is None:
                outcome["reason"] = "no_translation"
            if outcome["reason"] is not None:
                kind_stats[kind]["skipped_locids"] += 1
                reason_counts[outcome["reason"]] += 1
                skipped_records.append(
                    _unresolved_record(
                        outcome,
                        usage_map.get(loc_id, []),
                        variants,
                        context_details if context_reason else None,
                    )
                )
                continue
            if override_entry is not None and override_entry.get("ru_variants"):
                built, build_reason = _build_override_variants(
                    loc_id,
                    variants,
                    override_entry["ru_variants"],
                    case_phrases,
                )
            else:
                outcome["chosen"] = _canonical_case(
                    outcome["chosen"], case_phrases
                )
                built, build_reason = _build_variants(
                    loc_id, variants, en_norm, outcome["chosen"]
                )
            if built is None:
                outcome["reason"] = build_reason or "variant_mismatch"
                kind_stats[kind]["skipped_locids"] += 1
                reason_counts[outcome["reason"]] += 1
                skipped_records.append(
                    _unresolved_record(
                        outcome,
                        usage_map.get(loc_id, []),
                        variants,
                        context_details if context_reason else None,
                    )
                )
                continue
            selected_entries[loc_id] = built
            selected_kinds[loc_id] = kind
            selected_sources_by_loc[loc_id] = outcome["source"] or "unknown"
            selected_sources[outcome["source"] or "unknown"] += 1
            kind_stats[kind]["selected_locids"] += 1
            kind_stats[kind]["selected_entries"] += len(built)
            kind_stats[kind][f"source_{outcome['source'] or 'unknown'}"] += 1
            if outcome.get("glossary_case_only"):
                glossary_case_only += 1
            if outcome.get("glossary_disagreement_ignored"):
                glossary_disagreements_ignored += 1
            if outcome.get("glossary_conflict_with_answer"):
                glossary_conflict_with_answer += 1
            if outcome.get("conflict_resolved_by_glossary"):
                glossary_resolved_semantic_conflict += 1
            if outcome.get("priority_disagreement"):
                priority_disagreement += 1
            if outcome.get("case_collapsed"):
                case_collapsed += 1
            if outcome["source"] == "override":
                overrides_applied.append(
                    {"kind": kind, "loc_id": loc_id, "en": en_norm}
                )
            if enum_exception is not None:
                enum_exceptions_applied.append(
                    {
                        "kind": kind,
                        "loc_id": loc_id,
                        "en": en_norm,
                        "source_sha256": enum_exception["source_sha256"],
                        "contexts": sorted(enum_exception["contexts"]),
                    }
                )

    process_kind("type", type_ids, type_candidates, subtype_ids, usage_by_type)
    process_kind("subtype", subtype_ids, subtype_candidates, type_ids, usage_by_subtype)

    full_entries_snapshot = {
        loc_id: dict(values) for loc_id, values in selected_entries.items()
    }
    full_kinds_snapshot = dict(selected_kinds)
    layout_changes: list[dict[str, Any]] = []
    layout_omitted: list[dict[str, Any]] = []

    def _key_for(loc_id: int, kind: str) -> str:
        raw1 = variants.get(loc_id, {}).get(1)
        return (
            bp.normalize_title(raw1) if isinstance(raw1, str) and raw1 else ""
        )

    if layout == "compact":
        base_keys: dict[tuple[str, str], int] = {}
        for loc_id, kind in full_kinds_snapshot.items():
            en_norm = _key_for(loc_id, kind)
            key = (kind, en_norm.casefold())
            if key in base_keys:
                raise ValueError(
                    f"ambiguous compact key {kind}:{en_norm}: "
                    f"{base_keys[key]} and {loc_id}"
                )
            base_keys[key] = loc_id
        for key, entry in compact_layout.items():
            loc_id = base_keys.get(key)
            if loc_id is None:
                raise ValueError(
                    f"compact layout key is not selected: {entry['kind']}:{entry['en']}"
                )
            if "loc_id" in entry and int(entry["loc_id"]) != int(loc_id):
                raise ValueError(
                    f"compact layout loc_id mismatch for {entry['kind']}:{entry['en']}"
                )
            kind = full_kinds_snapshot[loc_id]
            en_norm = _key_for(loc_id, kind)
            full_rows = full_entries_snapshot[loc_id]
            primary_formatted = 1 if 1 in full_rows else min(full_rows)
            full_text = full_rows[primary_formatted]
            full_len = _plain_length(full_text)
            if full_len <= COMPACT_THRESHOLD:
                raise ValueError(
                    f"compact layout key is not a long line: {kind}:{en_norm}"
                )
            compact_text = entry["ru_text"]
            compact_len = _plain_length(compact_text)
            if compact_len >= full_len:
                raise ValueError(
                    f"compact text is not shorter for {kind}:{en_norm}: "
                    f"{compact_len} >= {full_len}"
                )
            built, build_reason = _build_variants(
                loc_id, variants, en_norm, compact_text
            )
            if built is None:
                raise ValueError(
                    f"compact layout invalid for {kind}:{en_norm}: {build_reason}"
                )
            selected_entries[loc_id] = built
            layout_changes.append(
                {
                    "kind": kind,
                    "loc_id": loc_id,
                    "en": en_norm,
                    "full_len": full_len,
                    "compact_len": compact_len,
                    "full_text": full_text,
                    "compact_text": compact_text,
                    "variants": len(built),
                }
            )
        remaining_long = [
            loc_id
            for loc_id, rows in selected_entries.items()
            if _plain_length(rows.get(1, next(iter(rows.values()))))
            > COMPACT_THRESHOLD
        ]
        if remaining_long:
            raise ValueError(
                "compact layout leaves long entries: "
                + ", ".join(str(loc_id) for loc_id in sorted(remaining_long))
            )
        if set(selected_entries) != set(full_entries_snapshot):
            raise AssertionError("compact layout changed the set of LocIds")
    elif layout == "control":
        for loc_id in control_omits:
            if loc_id not in selected_entries:
                raise ValueError(
                    f"control layout LocId is not selected: {loc_id}"
                )
            kind = selected_kinds[loc_id]
            rows = selected_entries.pop(loc_id)
            selected_kinds.pop(loc_id)
            selected_sources_by_loc.pop(loc_id, None)
            layout_omitted.append(
                {
                    "kind": kind,
                    "loc_id": loc_id,
                    "en": _key_for(loc_id, kind),
                    "variants": len(rows),
                    "texts": {
                        str(formatted): text
                        for formatted, text in sorted(rows.items())
                    },
                }
            )
        expected_control = set(full_entries_snapshot) - set(control_omits)
        if set(selected_entries) != expected_control:
            raise AssertionError("control layout removed unexpected LocIds")

    selected_sources = Counter(
        selected_sources_by_loc.get(loc_id, "unknown")
        for loc_id in selected_entries
    )
    kind_stats = {"type": Counter(), "subtype": Counter()}
    for loc_id, built in selected_entries.items():
        kind = selected_kinds[loc_id]
        kind_stats[kind]["selected_locids"] += 1
        kind_stats[kind]["selected_entries"] += len(built)
        kind_stats[kind][
            f"source_{selected_sources_by_loc.get(loc_id, 'unknown')}"
        ] += 1

    entries: list[dict[str, Any]] = []
    for loc_id in sorted(selected_entries):
        for formatted in sorted(selected_entries[loc_id]):
            raw = variants[loc_id][formatted]
            assert isinstance(raw, str)
            ru_text = selected_entries[loc_id][formatted]
            entries.append(
                {
                    "loc_id": loc_id,
                    "formatted": formatted,
                    "source_sha256": bp._sha256_text(raw),
                    "ru_text": ru_text,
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
            package,
            ensure_ascii=False,
            sort_keys=True,
            separators=(",", ":"),
        )
        + "\n"
    ).encode("utf-8")
    package_sha256 = hashlib.sha256(payload).hexdigest()

    intersection_counts: dict[str, Any] = {}
    for kind, loc_ids in (("type", type_ids), ("subtype", subtype_ids)):
        intersection_counts[kind] = {
            "title": len(loc_ids & contexts["title"]),
            "prompt": len(loc_ids & contexts["prompt"]),
            "flavor": len(loc_ids & contexts["flavor"]),
            "reminder": len(loc_ids & contexts["reminder"]),
            "ability_active": len(loc_ids & contexts["ability_active"]),
            "ability_hidden": len(loc_ids & contexts["ability_hidden"]),
            "ability_text": len(loc_ids & contexts["ability_text"]),
            "enums": len(loc_ids & set(contexts["enums"])),
            "enums_by_context": dict(
                sorted(
                    Counter(
                        enum_type
                        for loc_id in loc_ids
                        for enum_type in contexts["enums"].get(loc_id, ())
                    ).items()
                )
            ),
            "other_context_shared": sum(
                1
                for loc_id in loc_ids
                if (
                    loc_id in contexts["prompt"]
                    or loc_id in contexts["flavor"]
                    or loc_id in contexts["reminder"]
                    or loc_id in contexts["ability_active"]
                    or loc_id in contexts["ability_hidden"]
                    or loc_id in contexts["ability_text"]
                )
            ),
        }

    enum_loc_ids = set(contexts["enums"])
    selected_enum_shared_locids: dict[str, int] = {}
    selected_enum_shared_entries: dict[str, int] = {}
    selected_enum_by_context: Counter[str] = Counter()
    for kind in ("type", "subtype"):
        shared = [
            loc_id
            for loc_id, selected_kind in selected_kinds.items()
            if selected_kind == kind and loc_id in enum_loc_ids
        ]
        selected_enum_shared_locids[kind] = len(shared)
        selected_enum_shared_entries[kind] = sum(
            len(selected_entries[loc_id]) for loc_id in shared
        )
        for loc_id in shared:
            selected_enum_by_context.update(contexts["enums"].get(loc_id, ()))

    stats = {
        "version": version,
        "schema_version": SCHEMA_VERSION,
        "source_db_sha256": source_db_sha256,
        "package_sha256": package_sha256,
        "entries": len(entries),
        "loc_ids": len(selected_entries),
        "type_locids_total": len(type_ids),
        "subtype_locids_total": len(subtype_ids),
        "type_locids_selected": kind_stats["type"]["selected_locids"],
        "subtype_locids_selected": kind_stats["subtype"]["selected_locids"],
        "type_entries": kind_stats["type"]["selected_entries"],
        "subtype_entries": kind_stats["subtype"]["selected_entries"],
        "selected_by_source": dict(sorted(selected_sources.items())),
        "skipped_by_reason": dict(sorted(reason_counts.items())),
        "priority_disagreements_resolved": priority_disagreement,
        "case_conflicts_collapsed": case_collapsed,
        "glossary_case_only": glossary_case_only,
        "glossary_disagreements_ignored": glossary_disagreements_ignored,
        "glossary_conflict_with_answer": glossary_conflict_with_answer,
        "glossary_resolved_semantic_conflict": glossary_resolved_semantic_conflict,
        "overrides_file": str(overrides_path) if overrides_path is not None else None,
        "overrides_applied": overrides_applied,
        "enum_exceptions_file": (
            str(enum_exceptions_path) if enum_exceptions_path is not None else None
        ),
        "enum_exceptions_applied": enum_exceptions_applied,
        "layout": layout,
        "layout_data": str(layout_data_path) if layout_data_path is not None else None,
        "compact_threshold": COMPACT_THRESHOLD,
        "layout_changed_locids": len(layout_changes),
        "layout_omitted_locids": len(layout_omitted),
        "intersections": intersection_counts,
        "enums_shared_selected_locids": selected_enum_shared_locids,
        "enums_shared_selected_entries": selected_enum_shared_entries,
        "enums_shared_selected_by_context": dict(
            sorted(selected_enum_by_context.items())
        ),
        "answer_stats": dict(sorted(answer_stats.items())),
    }
    result = {
        "package": package,
        "package_sha256": package_sha256,
        "stats": stats,
        "skipped": skipped_records,
        "layout_changes": layout_changes,
        "layout_omitted": layout_omitted,
        "case_phrases": case_phrases,
    }

    output_path.parent.mkdir(parents=True, exist_ok=True)
    report_path.parent.mkdir(parents=True, exist_ok=True)
    with output_path.open("xb") as handle:
        handle.write(payload)
    with report_path.open("x", encoding="utf-8") as handle:
        handle.write(_format_report(result, database_path, output_path, report_path))
    return result


def _format_report(
    result: dict[str, Any],
    database_path: Path,
    output_path: Path,
    report_path: Path,
) -> str:
    stats = result["stats"]
    lines = [
        f"version: {stats['version']}",
        f"schema_version: {stats['schema_version']}",
        f"source_db_sha256: {stats['source_db_sha256']}",
        f"package_sha256: {stats['package_sha256']}",
        f"database: {database_path}",
        f"output: {output_path}",
        f"report: {report_path}",
        f"entries: {stats['entries']}",
        f"loc_ids: {stats['loc_ids']}",
        f"type_locids_total: {stats['type_locids_total']}",
        f"type_locids_selected: {stats['type_locids_selected']}",
        f"subtype_locids_total: {stats['subtype_locids_total']}",
        f"subtype_locids_selected: {stats['subtype_locids_selected']}",
        f"type_entries: {stats['type_entries']}",
        f"subtype_entries: {stats['subtype_entries']}",
        "selected_by_source: "
        + json.dumps(stats["selected_by_source"], ensure_ascii=False, sort_keys=True),
        "skipped_by_reason: "
        + json.dumps(stats["skipped_by_reason"], ensure_ascii=False, sort_keys=True),
        f"priority_disagreements_resolved: {stats['priority_disagreements_resolved']}",
        f"case_conflicts_collapsed: {stats['case_conflicts_collapsed']}",
        f"glossary_case_only: {stats['glossary_case_only']}",
        f"glossary_disagreements_ignored: {stats['glossary_disagreements_ignored']}",
        f"glossary_conflict_with_answer: {stats['glossary_conflict_with_answer']}",
        f"glossary_resolved_semantic_conflict: {stats['glossary_resolved_semantic_conflict']}",
        f"overrides_file: {stats['overrides_file']}",
        "overrides_applied: "
        + json.dumps(stats["overrides_applied"], ensure_ascii=False, sort_keys=True),
        f"enum_exceptions_file: {stats['enum_exceptions_file']}",
        "enum_exceptions_applied: "
        + json.dumps(
            stats["enum_exceptions_applied"], ensure_ascii=False, sort_keys=True
        ),
        f"layout: {stats['layout']}",
        f"layout_data: {stats['layout_data']}",
        f"compact_threshold: {stats['compact_threshold']}",
        f"layout_changed_locids: {stats['layout_changed_locids']}",
        f"layout_omitted_locids: {stats['layout_omitted_locids']}",
        "answer_stats: "
        + json.dumps(stats["answer_stats"], ensure_ascii=False, sort_keys=True),
        "intersections: "
        + json.dumps(stats["intersections"], ensure_ascii=False, sort_keys=True),
        "enums_shared_selected_locids: "
        + json.dumps(
            stats["enums_shared_selected_locids"],
            ensure_ascii=False,
            sort_keys=True,
        ),
        "enums_shared_selected_entries: "
        + json.dumps(
            stats["enums_shared_selected_entries"],
            ensure_ascii=False,
            sort_keys=True,
        ),
        "enums_shared_selected_by_context: "
        + json.dumps(
            stats["enums_shared_selected_by_context"],
            ensure_ascii=False,
            sort_keys=True,
        ),
        f"skipped_locids: {len(result['skipped'])}",
        "",
        "unresolved_and_skipped_context:",
    ]
    for record in result["skipped"]:
        context = {
            "kind": record["kind"],
            "loc_id": record["loc_id"],
            "reason": record["reason"],
            "en": record["en"],
            "raw_en_variants": record["raw_en_variants"],
            "answer_sources": record["answer_sources"],
            "glossary": record["glossary"],
            "override": record["override"],
            "cards": record["cards"],
            "sample_grp_ids": record["sample_grp_ids"],
            "context": record["context"],
        }
        lines.append(
            "- " + json.dumps(context, ensure_ascii=False, sort_keys=True)
        )
    if result.get("layout_changes") or result.get("layout_omitted"):
        lines.extend(["", "layout_diff:"])
        for change in result.get("layout_changes", []):
            lines.append(
                "- "
                + json.dumps(
                    {"change": "compact", **change},
                    ensure_ascii=False,
                    sort_keys=True,
                )
            )
        for omitted in result.get("layout_omitted", []):
            lines.append(
                "- "
                + json.dumps(
                    {"change": "omit", **omitted},
                    ensure_ascii=False,
                    sort_keys=True,
                )
            )
    return "\n".join(lines) + "\n"


def main(argv: Iterable[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Build a checked MTGA type/subtype translation package."
    )
    parser.add_argument("--database", required=True, help="Raw_CardDatabase read-only path")
    parser.add_argument("--output", required=True, help="new types package JSON path")
    parser.add_argument("--report", required=True, help="new local types report path")
    parser.add_argument(
        "--overrides",
        help="optional local JSON with manual translation overrides outside git",
    )
    parser.add_argument(
        "--enum-exceptions",
        help="optional local JSON with hash/context enum exceptions outside git",
    )
    parser.add_argument(
        "--layout",
        choices=LAYOUTS,
        default="full",
        help="types/subtypes layout variant (default: full)",
    )
    parser.add_argument(
        "--layout-data",
        help="local JSON with compact variants or control omissions",
    )
    args = parser.parse_args(list(argv) if argv is not None else None)
    try:
        result = build_types(
            args.database,
            args.output,
            args.report,
            overrides_path=args.overrides,
            layout=args.layout,
            layout_data_path=args.layout_data,
            enum_exceptions_path=args.enum_exceptions,
        )
    except Exception as error:  # noqa: BLE001 - CLI reports a concise failure
        print(f"error: {error}", file=sys.stderr)
        return 1
    stats = result["stats"]
    print(f"version: {stats['version']}")
    print(f"source_db_sha256: {stats['source_db_sha256']}")
    print(f"package_sha256: {stats['package_sha256']}")
    print(
        f"types: {stats['type_locids_selected']}/{stats['type_locids_total']} "
        f"subtypes: {stats['subtype_locids_selected']}/{stats['subtype_locids_total']} "
        f"entries: {stats['entries']} loc_ids: {stats['loc_ids']}"
    )
    print(
        "skipped_by_reason: "
        + json.dumps(stats["skipped_by_reason"], ensure_ascii=False, sort_keys=True)
    )
    print(f"overrides_applied: {len(stats['overrides_applied'])}")
    print(f"enum_exceptions_applied: {len(stats['enum_exceptions_applied'])}")
    print(f"layout: {stats['layout']}")
    print(
        f"layout_changed_locids: {stats['layout_changed_locids']} "
        f"layout_omitted_locids: {stats['layout_omitted_locids']}"
    )
    print(f"output: {args.output}")
    print(f"report: {args.report}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
