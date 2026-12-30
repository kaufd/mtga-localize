#!/usr/bin/env python3
"""Reversible v5 step: Font_Title_RU for translated types and mechanic titles.

Works on top of the exact installed v4 pair and does not rebuild it. Paths follow
HOME, as in install_pilot.py. The pair-v4 state and its original backups are only
read; v5 keeps its own directory with verified v4 copies and its own journal.
Only Formatted=1 type rows get the tag: Arena stores variants 0 and 2 without tags.
"""

from __future__ import annotations

import argparse
import contextlib
import json
import os
import pwd
import re
import sqlite3
import stat
import sys
from pathlib import Path

import install_pilot as ip

STATE_DIRNAME = "pair-v5-font"
RECORD_FILENAME = "v5.json"
FONT_WRAP = '<font="{}">{}</font>'
V4_DIR = Path(__file__).resolve().parent / "pilot-output/expanded/v4"
TYPES_SHA256 = "e6f01e583402db7df2ba4cf891eb24c23fffbbe0dd25383ee8f37b7b9ad56d54"
CYRILLIC_RE = re.compile("[А-Яа-яЁё]")


class Pair:
    """Resolved targets; index 0 is the card database, 1 the client one.

    keys_v6.py subclasses it for the next step, so stage names live here.
    """

    base, step = "v4", "v5"
    dirname, record_name = STATE_DIRNAME, RECORD_FILENAME
    base_hint = "restore an active v5 or font probe to v4 first"

    def __init__(self, action: str):
        allow_missing = action != "apply"
        args = ip._make_arena_pair_args(
            argparse.Namespace(
                action=action, package=None, sha256=None, mechanics=None, mechanics_sha256=None
            ),
            allow_missing,
        )
        self.verify = ip._pair_target_verifier(args, allow_missing)
        self.targets = (Path(args.database), Path(args.client_database))
        self.manifests = (
            ip._load_manifest(args.manifest, self.targets[0].name),
            ip._load_client_manifest(args.manifest, self.targets[1]),
        )
        self.v4_dir = Path(args.state_dir)
        self.originals = (
            self.v4_dir / ip.BACKUP_FILENAME,
            self.v4_dir / ip.CLIENT_BACKUP_FILENAME,
        )
        self.previous_dirs = {"v4": self.v4_dir}
        self.dir = Path(ip.ARENA_STATE_ROOT) / self.dirname
        self.copies = (
            self.dir / f"card-{self.base}.db",
            self.dir / f"client-{self.base}.db",
        )
        self.journal = self.dir / ip.PAIR_JOURNAL_FILENAME
        self.base_hashes = self.load_base_hashes()
        if self.dir.is_symlink():
            raise ip.PilotError(f"{self.step} directory must not be a symlink")

    def load_base_hashes(self) -> tuple[str, str]:
        return ip.PAIR_CARD_RESULT_SHA256, ip.PAIR_CLIENT_RESULT_SHA256

    def plan(self, args):
        """Return the edit of verified temporary copies and its row counts."""
        types = _type_updates(self, args.types)
        headings = _heading_updates(self, args.mechanics)
        if not any(fmt == 1 for _, fmt, _ in types) or not headings:
            raise ip.PilotError("v5 packages contain no texts to change")
        counts = {
            "type_rows": sum(fmt == 1 for _, fmt, _ in types),
            "heading_rows": len(headings),
        }
        return lambda temps: _edit_temps(temps, types, headings), counts

    def identities(self) -> list[tuple]:
        return [
            ip._file_identity(path) if path.exists() else (None, None)
            for path in self.targets
        ]

    def reject_sidecars(self) -> None:
        for path in self.targets:
            ip._reject_sidecars(path)

    def recover(self) -> None:
        ip._recover_pair_journal(self.dir, *self.targets, *self.manifests, self.verify)

    def copy_is_valid(self, index: int) -> bool:
        path = self.copies[index]
        return (
            not path.is_symlink()
            and path.is_file()
            and not ip._sidecar_paths(path)
            and ip._sha256_file(path) == self.base_hashes[index]
        )

    def check_space(self) -> None:
        # Two temporary files and two rollback copies in the worst case.
        for path in self.targets:
            ip._check_space(
                path.parent,
                2 * sum(manifest["length"] for manifest in self.manifests)
                + ip.SPACE_RESERVE,
                "database directory",
            )

    def temp_from_copy(self, index: int) -> Path:
        target, copy = self.targets[index], self.copies[index]
        temp = ip._copy_to_temp(copy, target.parent, f".{target.name}.tmp-")
        try:
            if ip._sha256_file(temp) != self.base_hashes[index]:
                raise ip.PilotError(f"temporary copy does not match verified {self.base}")
            mode_source = target if target.exists() else copy
            os.chmod(temp, stat.S_IMODE(mode_source.stat().st_mode))
        except BaseException:
            ip._cleanup_temp(temp)
            raise
        return temp

    def replace(self, temps: list[Path], previous: list[tuple]) -> list[tuple]:
        new = []
        for temp in temps:
            ip._no_temp_sidecars(temp)
            with open(temp, "rb") as handle:
                os.fsync(handle.fileno())
            new.append(ip._file_identity(temp))
        # "restore" is the journal operation that carries no v4 state record.
        ip._execute_pair_replacement(
            self.dir, *self.targets, *temps, *previous, *new,
            "restore", None, *self.manifests, self.verify,
        )
        return new


def _is_live() -> bool:
    library = Path(pwd.getpwuid(os.getuid()).pw_dir) / "Library/Application Support"
    return any(
        ip._touches_real_arena(Path(path), library)
        for path in (ip.ARENA_DOWNLOADS_ROOT, ip.ARENA_STATE_ROOT)
    )


def _expected_hashes(args, step: str) -> tuple[str, str] | None:
    values = (args.card_result_sha256, args.client_result_sha256)
    if values == (None, None):
        return None
    hashes = tuple((value or "").strip().lower() for value in values)
    if not all(ip.HEX64.fullmatch(value) for value in hashes):
        raise ip.PilotError(f"both {step} result SHA-256 values are required")
    return hashes


def _recorded_hashes(path: Path, step: str) -> tuple[str, str] | None:
    record = ip._read_optional_json(path, f"{step} record")
    if record is None:
        return None
    values = record.get("result_sha256") if isinstance(record, dict) else None
    if (
        not isinstance(values, list)
        or len(values) != 2
        or not all(isinstance(v, str) and ip.HEX64.fullmatch(v) for v in values)
    ):
        raise ip.PilotError(f"{step} record is damaged")
    return tuple(values)


def _classify(pair: Pair, identities: list[tuple], results: list[tuple | None]) -> list[str]:
    result = []
    for index, (digest, _) in enumerate(identities):
        if digest is None:
            result.append("missing")
        elif digest == pair.base_hashes[index]:
            result.append(pair.base)
        elif any(known and digest == known[index] for known in results):
            result.append(pair.step)
        else:
            result.append("unknown")
    return result


def _read_only(path: Path):
    uri = "file:" + ip._quote_uri_path(path) + "?mode=ro&immutable=1"
    return contextlib.closing(sqlite3.connect(uri, uri=True))


def _protected_loc_ids(path: Path) -> set[int]:
    """Keys shown as rules, quotes, reminders or prompts (names: _plan_updates)."""
    with _read_only(path) as con:
        columns = {
            table: ip._table_columns(con, table) for table in ("Prompts", "Abilities")
        }
        queries = ["SELECT FlavorTextId FROM Cards", "SELECT ReminderTextId FROM Cards"]
        if "LocId" in columns["Prompts"]:
            queries.append("SELECT LocId FROM Prompts")
        queries += [
            f'SELECT "{column}" FROM Abilities'
            for column in sorted(columns["Abilities"])
            if column.endswith("TextId")
        ]
        protected = {row[0] for query in queries for row in con.execute(query)}
        for row in con.execute("SELECT AbilityIds, HiddenAbilityIds FROM Cards"):
            for value in row:
                protected.update(int(loc) for loc in re.findall(r":(\d+)", value or ""))
    return protected


def _wrap(text: str, font: str = "Font_Title_RU") -> str:
    if not CYRILLIC_RE.search(text) or "<font" in text:
        raise ip.PilotError("text for the font tag is not a plain translation")
    return FONT_WRAP.format(font, text)


def _is_heading(entry: dict) -> bool:
    # A few dictionary headings have the "body" role but a "..._Title_..." key.
    heading = entry["role"] == "title" or (
        "Title" in entry["key"] and "_Body" not in entry["key"]
    )
    return heading and CYRILLIC_RE.search(entry["ru_text"]) is not None


def _type_updates(pair: Pair, path: Path) -> list[tuple[int, int, str]]:
    """Return verified v4 type texts by comparing the package with the original."""
    _, entries, _ = ip._load_package(str(path), TYPES_SHA256, pair.manifests[0])
    original = pair.originals[0]
    updates, _ = ip._plan_updates(entries, ip._inspect_database(original, load_content=True))
    if len(updates) != len(entries):
        raise ip.PilotError("types package does not fully match the original database")
    with _read_only(original) as con:
        type_ids = {
            value
            for row in con.execute("SELECT TypeTextId, SubtypeTextId FROM Cards")
            for value in row
        }
    loc_ids = {loc_id for loc_id, _, _ in updates}
    if not loc_ids <= type_ids or loc_ids & _protected_loc_ids(original):
        raise ip.PilotError("types package uses a key outside types and subtypes")
    return updates


def _heading_updates(pair: Pair, path: Path) -> list[tuple[str, str]]:
    _, entries, _ = ip._load_mechanics_dictionary(
        str(path), ip.PAIR_MECHANICS_SHA256, *pair.manifests, pair.targets[1].name
    )
    headings = {key: entry for key, entry in entries.items() if _is_heading(entry)}
    return ip._inspect_client_database(pair.originals[1], headings)["updates"]


def _client_texts(path: Path) -> dict[str, str]:
    with _read_only(path) as con:
        return dict(con.execute("SELECT Key, enUS FROM Loc"))


def _edit_temps(temps: list[Path], types, headings) -> None:
    card_temp, client_temp = temps
    card = ip._inspect_database(card_temp, load_content=True)
    client = ip._inspect_client_database(client_temp)
    client_texts = _client_texts(client_temp)
    if any(card["rows"][loc_id][fmt] != text for loc_id, fmt, text in types) or any(
        client_texts[key] != text for key, text in headings
    ):
        raise ip.PilotError("v4 text differs from the verified packages")

    types = [(loc_id, fmt, _wrap(text)) for loc_id, fmt, text in types if fmt == 1]
    headings = [(key, _wrap(text)) for key, text in headings]
    ip._apply_updates(card_temp, types)
    ip._apply_mechanics_updates(client_temp, headings)

    # The result must equal v4 except for the planned rows.
    for loc_id, fmt, text in types:
        card["rows"][loc_id][fmt] = text
    client_texts.update(headings)
    if (
        ip._inspect_database(card_temp, load_content=True) != card
        or ip._inspect_client_database(client_temp) != client
        or _client_texts(client_temp) != client_texts
    ):
        raise ip.PilotError("database changed outside the planned rows")


def run_status(args, pair_class=Pair) -> dict:
    pair = pair_class("status")
    results, damaged = [_expected_hashes(args, pair.step)], False
    try:
        results.append(_recorded_hashes(pair.dir / pair.record_name, pair.step))
    except ip.PilotError:
        damaged = True
    identities = pair.identities()
    return {
        "action": "status",
        "live": _is_live(),
        "states": _classify(pair, identities, results),
        "sha256": [digest for digest, _ in identities],
        f"{pair.base}_copies_valid": [pair.copy_is_valid(index) for index in (0, 1)],
        "original_backups_valid": [
            ip._backup_is_valid(path, manifest)
            for path, manifest in zip(pair.originals, pair.manifests)
        ],
        "interrupted": os.path.lexists(pair.journal),
        "record_damaged": damaged,
        "sidecars": any(ip._sidecar_paths(path) for path in pair.targets),
        "game_running": ip.is_game_running(),
    }


def run_apply(args, pair_class=Pair) -> dict:
    ip._ensure_game_closed()
    expected = _expected_hashes(args, pair_class.step)
    if expected is None and _is_live():
        raise ip.PilotError(
            "real HOME requires --card-result-sha256 and --client-result-sha256 from QA"
        )
    pair = pair_class("apply")
    ip._check_state_write_paths(pair.dir)
    pair.reject_sidecars()
    for name, directory in pair.previous_dirs.items():
        if os.path.lexists(directory / ip.PAIR_JOURNAL_FILENAME):
            raise ip.PilotError(f"{name} pair transaction is unfinished")
    if not all(
        ip._backup_is_valid(path, manifest)
        for path, manifest in zip(pair.originals, pair.manifests)
    ):
        raise ip.PilotError("verified original backups are required")
    pair.recover()
    identities = pair.identities()
    if _classify(pair, identities, []) != [pair.base] * 2:
        raise ip.PilotError(
            f"both active databases must be the verified {pair.base} pair; {pair.base_hint}"
        )
    edit, counts = pair.plan(args)

    pair.check_space()
    pair.dir.mkdir(parents=True, exist_ok=True)
    for index, (copy, (digest, length)) in enumerate(zip(pair.copies, identities)):
        if pair.copy_is_valid(index):
            continue
        if ip._backup_occupied(copy):
            raise ip.PilotError(f"existing {pair.base} copy is damaged; refusing to overwrite it")
        ip._check_space(pair.dir, length + ip.SPACE_RESERVE, f"{pair.step} directory")
        ip._atomic_copy_verified(pair.targets[index], copy, digest, length)

    temps: list[Path] = []
    try:
        for index in (0, 1):
            temps.append(pair.temp_from_copy(index))
        edit(temps)
        result = tuple(ip._sha256_file(temp) for temp in temps)
        if expected is not None and result != expected:
            raise ip.PilotError(f"{pair.step} result SHA-256 differs from the QA value")
        # Written before the replacement, so restore can recognise the result.
        ip._atomic_write_json(pair.dir / pair.record_name, {"result_sha256": list(result)})
        pair.replace(temps, identities)
    finally:
        for temp in temps:
            ip._cleanup_temp(temp)
    return {
        "action": "apply",
        "result": "applied",
        **counts,
        "sha256": list(result),
    }


def run_restore(args, pair_class=Pair) -> dict:
    ip._ensure_game_closed()
    expected = _expected_hashes(args, pair_class.step)
    pair = pair_class("restore")
    ip._check_state_write_paths(pair.dir)
    pair.reject_sidecars()
    results = [expected]
    try:
        results.append(_recorded_hashes(pair.dir / pair.record_name, pair.step))
    except ip.PilotError as exc:
        print(f"warning: {exc}", file=sys.stderr)
    try:
        pair.recover()
    except ip.PilotError as exc:
        # Known hashes and verified base copies still identify a safe restore.
        print(f"warning: {pair.step} journal was not recovered: {exc}", file=sys.stderr)
        pair.reject_sidecars()
    identities = pair.identities()
    states = _classify(pair, identities, results)
    if "unknown" in states:
        raise ip.PilotError(
            f"active database is not {pair.base} or a known {pair.step} result; "
            "refusing to overwrite"
        )
    if states == [pair.base] * 2:
        ip._unlink_quietly(pair.journal)
        return {
            "action": "restore",
            "result": f"already_{pair.base}",
            "sha256": list(pair.base_hashes),
        }
    if not all(pair.copy_is_valid(index) for index in (0, 1)):
        raise ip.PilotError(f"verified {pair.base} copies are missing or damaged")

    pair.check_space()
    temps: list[Path] = []
    try:
        for index in (0, 1):
            temps.append(pair.temp_from_copy(index))
        new = pair.replace(temps, identities)
    finally:
        for temp in temps:
            ip._cleanup_temp(temp)
    return {
        "action": "restore",
        "result": f"restored_{pair.base}",
        "sha256": [item[0] for item in new],
    }


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(prog="font_v5.py")
    parser.add_argument("action", choices=("status", "apply", "restore"))
    parser.add_argument("--card-result-sha256")
    parser.add_argument("--client-result-sha256")
    parser.add_argument("--types", type=Path, default=V4_DIR / "types/full.json")
    parser.add_argument(
        "--mechanics", type=Path, default=V4_DIR / "mechanics/ru-dictionary.json"
    )
    return run(parser.parse_args(argv), Pair)


def run(args, pair_class) -> int:
    try:
        result = {"status": run_status, "apply": run_apply, "restore": run_restore}[
            args.action
        ](args, pair_class)
    except (ip.PilotError, sqlite3.Error, OSError, ValueError) as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        print("error: interrupted", file=sys.stderr)
        return 130
    print(json.dumps(result, indent=2, sort_keys=True))
    return 0


if __name__ == "__main__":
    sys.exit(main())
