#!/usr/bin/env python3
"""Reversible step above v5: tooltips, rules and separate localization keys.

Works on top of the exact installed v5 pair and applies one changes.json package
(docs/plans/expanded.md, section 12). Later packages use the same v6 state, so an
active older package is restored to v5 first. Replacement, journal and restore are
those of font_v5.py; pair-v4 and pair-v5-font are only read.
"""

from __future__ import annotations

import argparse
import contextlib
import hashlib
import json
import re
import sqlite3
import sys
from pathlib import Path

import font_v5
import install_pilot as ip

FONTS = ("Font_Title_RU", "Font_Default")
# Columns holding a LocId itself and columns holding "ability:LocId" pairs.
ID_COLUMNS = ("Cards.SubtypeTextId", "Abilities.TextId", "Enums.LocId")
PAIR_COLUMNS = ("Cards.AbilityIds", "Cards.HiddenAbilityIds")
TITLE_COLUMNS = ("Cards.TitleId", "Cards.AltTitleId", "Cards.InterchangeableTitleId")
ROW_IDS = {"Cards": ("GrpId",), "Abilities": ("Id",), "Enums": ("Type", "Value")}
TEXT_FIELDS = {"ru_text", "font"}
LIST_FIELDS = {
    "client_updates": TEXT_FIELDS | {"key", "source_sha256"},
    "card_updates": TEXT_FIELDS | {"loc_id", "formatted", "source_sha256"},
    "loc_splits": TEXT_FIELDS | {"old_loc_id", "source_sha256", "columns"},
    "title_splits": TEXT_FIELDS | {"old_loc_id", "source_sha256"},
}
SEARCH_FORMATTED = 3  # The enUS variant that Arena searches but does not show.
FIELD_TYPES = {"loc_id": int, "formatted": int, "old_loc_id": int, "columns": list}
FONT_TAG_RE = re.compile(r"</?font", re.IGNORECASE)
PAIR_LOC_ID_RE = re.compile(r"(?<=:)[0-9]+")
SERVICE_TOKEN_RE = re.compile(r"\b(?:CARDNAME|[A-Z]*LEVEL|o[A-Z0-9])\b")


class KeysPair(font_v5.Pair):
    base, step = "v5", "v6"
    dirname, record_name = "pair-v6-keys", "v6.json"
    base_hint = "apply v5 or restore an active v6 to v5 first"

    def load_base_hashes(self) -> tuple[str, str]:
        v5_dir = Path(ip.ARENA_STATE_ROOT) / font_v5.STATE_DIRNAME
        self.previous_dirs["v5"] = v5_dir
        hashes = font_v5._recorded_hashes(v5_dir / font_v5.RECORD_FILENAME, "v5")
        if hashes is None:
            raise ip.PilotError("v5 record is missing: v6 works only on top of v5")
        return hashes

    def plan(self, args):
        if args.package_sha256 is None and font_v5._is_live():
            raise ip.PilotError("real HOME requires --package-sha256 from QA")
        package = _load_changes(args.package, args.package_sha256)
        updates, inserts, search_rows = _card_edits(self, package)
        edits = ((updates, inserts + search_rows), _client_edits(self, package))

        def edit(temps: list[Path]) -> None:
            for temp, copy, (updates, inserts) in zip(temps, self.copies, edits):
                _verify_result(temp, copy, _write(temp, updates, inserts))

        counts = {name: len(package[name]) for name in LIST_FIELDS}
        return edit, counts | {"search_rows": len(search_rows)}


def _load_changes(path: Path, expected_sha: str | None) -> dict:
    raw = path.read_bytes()
    if expected_sha is not None and (
        hashlib.sha256(raw).hexdigest() != expected_sha.strip().lower()
    ):
        raise ip.PilotError("package SHA-256 mismatch")
    package = json.loads(raw.decode("utf-8"))
    if not isinstance(package, dict) or set(package) != {
        "schema_version", "version", "search_formatted", *LIST_FIELDS
    }:
        raise ip.PilotError("package has unexpected or missing fields")
    if type(package["schema_version"]) is not int or package["schema_version"] != 4:
        raise ip.PilotError("unsupported package schema_version")
    if not isinstance(package["version"], str) or not package["version"]:
        raise ip.PilotError("package version must be a non-empty string")
    search_formatted = package["search_formatted"]
    if type(search_formatted) is not int or search_formatted != SEARCH_FORMATTED:
        raise ip.PilotError("invalid search_formatted")
    for name, fields in LIST_FIELDS.items():
        if not isinstance(package[name], list):
            raise ip.PilotError(f"{name} must be a list")
        seen = set()
        for index, entry in enumerate(package[name]):
            label = f"{name} entry {index}"
            if not isinstance(entry, dict) or set(entry) != fields:
                raise ip.PilotError(f"{label} has unexpected or missing fields")
            for field, value in entry.items():
                if field == "font":
                    valid = value is None or value in FONTS
                else:
                    valid = type(value) is FIELD_TYPES.get(field, str)
                if not valid:
                    raise ip.PilotError(f"{label} has invalid {field}")
            if not entry["ru_text"].strip() or FONT_TAG_RE.search(entry["ru_text"]):
                raise ip.PilotError(f"{label} has empty ru_text or a font tag")
            if name == "card_updates" and entry["font"] and entry["formatted"] != 1:
                raise ip.PilotError(f"{label}: font is allowed only for Formatted=1")
            if name == "loc_splits":
                columns = entry["columns"]
                if not columns or any(
                    column not in ID_COLUMNS + PAIR_COLUMNS or columns.count(column) > 1
                    for column in columns
                ):
                    raise ip.PilotError(f"{label} has invalid columns")
            key = tuple(
                (field, entry[field])
                for field in ("key", "loc_id", "formatted", "old_loc_id")
                if field in entry
            )
            if key in seen:
                raise ip.PilotError(f"{label} repeats a key")
            seen.add(key)
    if not any(package[name] for name in LIST_FIELDS):
        raise ip.PilotError("package contains no changes")
    return package


def _markup(text: str) -> tuple:
    # Named placeholders may change order in Russian, tags may not.
    return (
        ip.TAG_RE.findall(text),
        sorted(ip.PLACEHOLDER_RE.findall(text)),
        sorted(SERVICE_TOKEN_RE.findall(text)),
        [text.count(char) for char in "<>{}"],
    )


def _final_text(entry: dict) -> str:
    text, font = entry["ru_text"], entry["font"]
    return font_v5._wrap(text, font) if font else text


def _checked_text(entry: dict, source: str | None, label: str) -> str:
    if (
        not isinstance(source, str)
        or hashlib.sha256(source.encode("utf-8")).hexdigest() != entry["source_sha256"]
    ):
        raise ip.PilotError(f"{label}: source text differs from the official original")
    if _markup(source) != _markup(entry["ru_text"]):
        raise ip.PilotError(f"{label}: tags, placeholders or service tokens differ")
    return _final_text(entry)


def _columns(con, table: str) -> list[str]:
    return [row[1] for row in con.execute(f'PRAGMA table_info("{table}")')]


def _client_edits(pair: KeysPair, package: dict) -> tuple[list, list]:
    """Return updates (table, row key, new values) and inserts (table, row)."""
    sources = font_v5._client_texts(pair.originals[1])
    updates = []
    for entry in package["client_updates"]:
        key = entry["key"]
        text = _checked_text(entry, sources.get(key), key)
        updates.append(("Loc", {"Key": key}, {"enUS": text}))
    return updates, []


def _card_edits(pair: KeysPair, package: dict) -> tuple[list, list, list]:
    """Return updates (table, row key, new values), inserts (table, row) and search rows."""
    original = ip._inspect_database(pair.originals[0], load_content=True)
    sources, titles = original["rows"], original["title_ids"]
    for entry in package["card_updates"]:
        if entry["loc_id"] in titles:
            raise ip.PilotError(f"LocId {entry['loc_id']} is a card name")
    for entry in package["title_splits"]:
        if entry["old_loc_id"] not in titles:
            raise ip.PilotError(f"LocId {entry['old_loc_id']} is not a card name")
    with font_v5._read_only(pair.targets[0]) as con:
        updates = _text_updates(con, package["card_updates"], sources)
        # New keys are numbered in this order: loc_splits, then title_splits.
        splits = package["loc_splits"] + package["title_splits"]
        split_updates, inserts, first = _splits(con, splits, sources)
        updates += split_updates
        english = dict(sources)
        for new_id, entry in enumerate(package["loc_splits"], first):
            english[new_id] = english[entry["old_loc_id"]]
        search_rows = _search_rows(
            con, package["search_formatted"], updates, inserts, english
        )
    return updates, inserts, search_rows


def _text_updates(con, entries: list[dict], sources: dict) -> list:
    by_loc: dict[int, dict[int, dict]] = {}
    for entry in entries:
        by_loc.setdefault(entry["loc_id"], {})[entry["formatted"]] = entry
    updates = []
    for loc_id, variants in by_loc.items():
        source = sources.get(loc_id, {})
        if set(variants) != set(source):
            raise ip.PilotError(f"LocId {loc_id}: package must cover all enUS variants")
        key = {"LocId": loc_id}
        current = dict(_select(con, "Localizations_enUS", key, "Formatted", "Loc"))
        changed = []
        for formatted, entry in variants.items():
            text = _checked_text(entry, source[formatted], f"LocId {loc_id}/{formatted}")
            # One variant may stay as in v5, because the package must list them all.
            if text != current[formatted]:
                row_key = key | {"Formatted": formatted}
                changed.append(("Localizations_enUS", row_key, {"Loc": text}))
        if not changed:
            raise ip.PilotError(f"LocId {loc_id} already has the planned text")
        updates += changed
    return updates


def _search_rows(con, formatted: int, updates: list, inserts: list, english: dict) -> list:
    """Return enUS rows with official English text for every translated card key.

    Texts and references are those of the base after all planned edits, so translations
    of v4 and v5 are included too. english is {LocId: official enUS variants}.
    Tags are removed because they split phrases that players search for.
    """
    table = "Localizations_enUS"
    texts = {
        row[0]: row[1]
        for row in con.execute(f"SELECT LocId, Loc FROM {table} WHERE Formatted = 1")
    }
    occupied = {
        row[0]
        for row in con.execute(f"SELECT LocId FROM {table} WHERE Formatted = ?", (formatted,))
    }
    titles = [name.split(".")[1] for name in TITLE_COLUMNS]
    fields = ["GrpId", "TypeTextId", "SubtypeTextId", "AbilityIds", *titles]
    cards = {
        row[0]: dict(zip(fields, row))
        for row in con.execute(f"SELECT {', '.join(fields)} FROM Cards")
    }
    for name, key, values in updates:
        if name == "Cards":
            cards[key["GrpId"]].update(values)
        elif name == table and key["Formatted"] == 1:
            texts[key["LocId"]] = values["Loc"]
    for name, row in inserts:
        if name == table and row["Formatted"] == 1:
            texts[row["LocId"]] = row["Loc"]

    used, names = set(), set()
    for card in cards.values():
        used |= {card["TypeTextId"], card["SubtypeTextId"]}
        used.update(map(int, PAIR_LOC_ID_RE.findall(card["AbilityIds"])))
        names.update(card[title] for title in titles)
    columns = _columns(con, table)
    rows = []
    for loc_id in sorted((used - names) & texts.keys()):
        variants, text = english[loc_id], texts[loc_id]
        if text == variants[1]:
            continue
        if loc_id in occupied:
            raise ip.PilotError(f"LocId {loc_id} already has Formatted={formatted} in enUS")
        search = " ".join(
            dict.fromkeys(ip.TAG_RE.sub("", variant) for variant in variants.values())
        )
        new = {"LocId": loc_id, "Formatted": formatted, "Loc": search}
        rows.append((table, dict.fromkeys(columns) | new))
    return rows


def _splits(con, entries: list[dict], sources: dict) -> tuple[list, list, int]:
    """Return updates, inserts and the first new LocId.

    A loc_splits entry gives the translation to the new key. A title_splits entry (no
    columns) moves the unchanged name to the new key and translates the old one.
    """
    tables = [
        name
        for (name,) in con.execute(
            "SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name"
        )
        if name == "Localizations" or name.startswith("Localizations_")
    ]
    columns = {table: _columns(con, table) for table in tables}
    first = 1 + max(
        con.execute(f'SELECT MAX(LocId) FROM "{table}"').fetchone()[0] for table in tables
    )
    updates, inserts = [], []
    new_ids: dict[str, dict[int, int]] = {}
    for new_id, entry in enumerate(entries, first):
        old_id = entry["old_loc_id"]
        source = sources.get(old_id, {})
        if set(source) != {1}:
            raise ip.PilotError(f"LocId {old_id}: only Formatted=1 must exist in enUS")
        text = _checked_text(entry, source[1], f"LocId {old_id}")
        is_title = "columns" not in entry
        if is_title:
            key = {"LocId": old_id, "Formatted": 1}
            updates.append(("Localizations_enUS", key, {"Loc": text}))
        for column in TITLE_COLUMNS if is_title else entry["columns"]:
            new_ids.setdefault(column, {})[old_id] = new_id
        for table in tables:
            copied = _select(con, table, {"LocId": old_id})
            if not copied:
                raise ip.PilotError(f"LocId {old_id} is missing in {table}")
            for values in copied:
                row = dict(zip(columns[table], values)) | {"LocId": new_id}
                if table == "Localizations_enUS" and not is_title:
                    row["Loc"] = text
                inserts.append((table, row))
    return updates + _redirects(con, new_ids), inserts, first


def _redirects(con, new_ids: dict[str, dict[int, int]]) -> list:
    """Move every reference in one pass per table; new_ids is {column: {old: new}}."""
    # A name need not be used in every title column.
    unused = {
        (column, old_id)
        for column, ids in new_ids.items()
        if column not in TITLE_COLUMNS
        for old_id in ids
    }
    updates = []
    for table, row_ids in ROW_IDS.items():
        names = [name for name in new_ids if name.startswith(table + ".")]
        if not names:
            continue
        fields = [name.split(".")[1] for name in names]
        selected = ", ".join(f'"{field}"' for field in (*row_ids, *fields))
        # Subtype labels share these keys and feed the type filter, so they stay.
        where = "WHERE Type = 'CounterType'" if table == "Enums" else ""
        for row in con.execute(f'SELECT {selected} FROM "{table}" {where} ORDER BY rowid'):
            key, values = row[: len(row_ids)], row[len(row_ids) :]
            changed = {}
            for name, field, value in zip(names, fields, values):
                ids = new_ids[name]

                def move(old_id: int) -> int:
                    unused.discard((name, old_id))
                    return ids.get(old_id, old_id)

                if name in PAIR_COLUMNS:
                    new = PAIR_LOC_ID_RE.sub(lambda match: str(move(int(match[0]))), value)
                else:
                    new = move(value)
                if new != value:
                    changed[field] = new
            if changed:
                updates.append((table, dict(zip(row_ids, key)), changed))
    if unused:
        column, old_id = min(unused)
        raise ip.PilotError(f"{column} has no reference to LocId {old_id}")
    return updates


def _select(con, table: str, key: dict, *columns: str) -> list[tuple]:
    where = " AND ".join(f'"{name}" = ?' for name in key)
    fields = ", ".join(f'"{name}"' for name in columns) or "*"
    return con.execute(
        f'SELECT {fields} FROM "{table}" WHERE {where}', tuple(key.values())
    ).fetchall()


def _write(temp: Path, updates: list, inserts: list) -> dict[str, tuple[set, set]]:
    """Change the temporary copy; return planned (removed, added) rows by table."""
    planned: dict[str, tuple[set, set]] = {}
    with contextlib.closing(sqlite3.connect(temp)) as con, con:
        for table, key, values in updates:
            rows = _select(con, table, key)
            if len(rows) != 1:
                raise ip.PilotError(f"{table} {key} did not match exactly one row")
            new = tuple((dict(zip(_columns(con, table), rows[0])) | values).values())
            if new == rows[0]:
                raise ip.PilotError(f"{table} {key} already has the planned value")
            removed, added = planned.setdefault(table, (set(), set()))
            removed.add(rows[0])
            added.add(new)
            where = " AND ".join(f'"{name}" = ?' for name in key)
            assigned = ", ".join(f'"{name}" = ?' for name in values)
            con.execute(
                f'UPDATE "{table}" SET {assigned} WHERE {where}',
                (*values.values(), *key.values()),
            )
        for table, row in inserts:
            values = tuple(row.values())
            planned.setdefault(table, (set(), set()))[1].add(values)
            marks = ", ".join("?" * len(values))
            con.execute(f'INSERT INTO "{table}" VALUES ({marks})', values)
    return planned


def _verify_result(temp: Path, base: Path, planned: dict[str, tuple[set, set]]) -> None:
    """The result must equal the verified base except for the planned rows."""
    ip._no_temp_sidecars(temp)
    with font_v5._read_only(temp) as con:
        con.execute(
            "ATTACH ? AS base",
            ("file:" + ip._quote_uri_path(base) + "?mode=ro&immutable=1",),
        )
        if con.execute("PRAGMA main.integrity_check").fetchall() != [("ok",)]:
            raise ip.PilotError("SQLite integrity_check failed")
        schema, base_schema = (
            con.execute(
                f"SELECT type, name, tbl_name, sql FROM {name}.sqlite_master ORDER BY rowid"
            ).fetchall()
            for name in ("main", "base")
        )
        if schema != base_schema:
            raise ip.PilotError("database schema changed")
        for table in (name for kind, name, _, _ in schema if kind == "table"):
            removed, added = planned.get(table, (set(), set()))
            difference = 'SELECT * FROM {}."{}" EXCEPT SELECT * FROM {}."{}"'
            counts = [
                con.execute(f'SELECT COUNT(*) FROM {name}."{table}"').fetchone()[0]
                for name in ("main", "base")
            ]
            if (
                set(con.execute(difference.format("base", table, "main", table))) != removed
                or set(con.execute(difference.format("main", table, "base", table))) != added
                or counts[0] - counts[1] != len(added) - len(removed)
            ):
                raise ip.PilotError(f"{table} changed outside the planned rows")
        _verify_titles(con, [name for kind, name, _, _ in schema if kind == "table"])


def _verify_titles(con, tables: list[str]) -> None:
    """Every card must show the same names in every language as in the base."""
    if "Cards" not in tables:
        return
    pairs = " UNION ".join(
        f"SELECT old.{column} AS old_id, new.{column} AS new_id "
        "FROM base.Cards AS old JOIN main.Cards AS new USING (GrpId)"
        for column in (name.split(".")[1] for name in TITLE_COLUMNS)
    )
    for table in tables:
        if not table.startswith("Localizations_"):
            continue
        before, after = (
            f'SELECT old_id, Formatted, Loc FROM pairs JOIN {name}."{table}" ON LocId = {key}'
            for name, key in (("base", "old_id"), ("main", "new_id"))
        )
        for first, second in ((before, after), (after, before)):
            query = f"WITH pairs AS ({pairs}) {first} EXCEPT {second} LIMIT 1"
            if con.execute(query).fetchone():
                raise ip.PilotError(f"card names changed in {table}")


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(prog="keys_v6.py")
    parser.add_argument("action", choices=("status", "apply", "restore"))
    parser.add_argument("--card-result-sha256")
    parser.add_argument("--client-result-sha256")
    parser.add_argument(
        "--package",
        type=Path,
        default=Path(__file__).resolve().parent / "pilot-output/expanded/v9/changes.json",
    )
    parser.add_argument("--package-sha256")
    return font_v5.run(parser.parse_args(argv), KeysPair)


if __name__ == "__main__":
    sys.exit(main())
