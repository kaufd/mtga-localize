#!/usr/bin/env python3
"""Pilot installer for the en-US MTGA card database.

The installer works on an explicitly supplied copy named like the official
Raw_CardDatabase_*.mtga file.  Only the Python standard library is used.
"""

from __future__ import annotations

import argparse
import base64
import binascii
import datetime
import hashlib
import json
import os
import re
import shutil
import sqlite3
import stat
import subprocess
import sys
import tempfile
import urllib.parse
from pathlib import Path

SCHEMA_VERSION = 1
STATE_SCHEMA_VERSION = 1
REAL_ARENA_ROOT = Path.home() / "Library" / "Application Support" / "com.wizards.mtga"
ARENA_DOWNLOADS_ROOT = REAL_ARENA_ROOT / "Downloads"
ARENA_STATE_ROOT = Path.home() / "Library" / "Application Support" / "MTGA Localize"
PILOT_PACKAGE_SHA256 = "00a88c52b7b9fb713fa9fab1b09e9a70108d0465df3b26070c75d060e087fbb2"
PILOT_ORIGINAL_SHA256 = "0dada8b6a44c471de6dbee0ae89f627b51cddc031ab4235da6d1e1197d7befd2"
PILOT_RESULT_SHA256 = "0d74c760eee969135fa2407ff501610a4de0d77bee514d8fbf9fd119fc39044a"
# Verified v4 pair: full package + mechanics-3 (docs/qa/v4.md).
PAIR_CARD_ORIGINAL_SHA256 = "0dada8b6a44c471de6dbee0ae89f627b51cddc031ab4235da6d1e1197d7befd2"
PAIR_CLIENT_ORIGINAL_SHA256 = "6dd8fff42c8f2060a5f88f0f1ec3238514694088794cf09e7016e38a56d33d2b"
PAIR_PACKAGE_SHA256 = "e2499fc04d184aea98b9cefed4e5c40174309f86e8fc3ce83b3a480bbdff5209"
PAIR_MECHANICS_SHA256 = "8966088700cd3e1b75f2030a87cebef81422ee5a4d72bfb6aed6177f4aeb90c8"
PAIR_CARD_RESULT_SHA256 = "8fd95bc234c6ed001695ddf2f451d47376cb861ba0b4a7bef25647d3954dd294"
PAIR_CLIENT_RESULT_SHA256 = "7dd75521414f440ce257d919b332e809da07ac0559c555bfff8a7e29fd1a0705"
PAIR_STATE_DIRNAME = "pair-v4"
STATE_FILENAME = "state.json"
PENDING_FILENAME = "pending.json"
BACKUP_FILENAME = "original.db"
CLIENT_BACKUP_FILENAME = "client-original.db"
PAIR_JOURNAL_FILENAME = "pair-journal.json"
MECHANICS_KEY_PREFIX = "AbilityHanger/Keyword/"
SPACE_RESERVE = 16 * 1024 * 1024
HEX64 = re.compile(r"^[0-9a-f]{64}$")
TAG_RE = re.compile(r"<[^<>]*>")
PLACEHOLDER_RE = re.compile(r"\{[^{}]*\}")
SIDECAR_SUFFIXES = ("-journal", "-wal", "-shm")


class PilotError(Exception):
    """Expected refusal or operational failure."""


def _sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        while True:
            chunk = handle.read(1024 * 1024)
            if not chunk:
                break
            digest.update(chunk)
    return digest.hexdigest()


def _file_identity(path: Path) -> tuple[str, int]:
    return _sha256_file(path), path.stat().st_size


def _touches_real_arena(path: Path, root: Path) -> bool:
    candidates = [path]
    try:
        resolved = path.resolve(strict=False)
        if resolved != path:
            candidates.append(resolved)
    except OSError:
        pass
    for candidate in candidates:
        current = candidate
        while True:
            try:
                if current.exists() and os.path.samefile(current, root):
                    return True
            except OSError:
                pass
            parent = current.parent
            if parent == current:
                break
            current = parent
    # Fallback for a not-yet-existing Arena directory or unusual filesystems.
    try:
        root_parts = [part.casefold() for part in root.resolve(strict=False).parts]
        for candidate in candidates:
            parts = [part.casefold() for part in candidate.resolve(strict=False).parts]
            if len(parts) >= len(root_parts) and parts[: len(root_parts)] == root_parts:
                return True
    except OSError:
        pass
    return False


def _check_state_write_paths(state_dir: Path) -> None:
    root = Path(REAL_ARENA_ROOT)
    for path in (
        state_dir,
        state_dir / STATE_FILENAME,
        state_dir / PENDING_FILENAME,
        state_dir / BACKUP_FILENAME,
        state_dir / CLIENT_BACKUP_FILENAME,
        state_dir / PAIR_JOURNAL_FILENAME,
    ):
        if _touches_real_arena(path, root):
            raise PilotError(
                "refusing to write state inside the real Arena installation: " + str(path)
            )


def _check_write_paths(
    database: Path, state_dir: Path, client_database: Path | None = None
) -> None:
    targets = [database]
    if client_database is not None:
        targets.append(client_database)
    state_paths = (
        state_dir,
        state_dir / STATE_FILENAME,
        state_dir / PENDING_FILENAME,
        state_dir / BACKUP_FILENAME,
        state_dir / CLIENT_BACKUP_FILENAME,
        state_dir / PAIR_JOURNAL_FILENAME,
    )
    for root in (Path(REAL_ARENA_ROOT), Path(ARENA_STATE_ROOT)):
        for path in targets + list(state_paths):
            if _touches_real_arena(path, root):
                raise PilotError(
                    "refusing manual operation inside the real Arena installation or state directory: "
                    + str(path)
                )


def _sidecar_paths(path: Path) -> list[Path]:
    result = []
    base = str(path)
    for suffix in SIDECAR_SUFFIXES:
        candidate = Path(base + suffix)
        if candidate.exists() or candidate.is_symlink():
            result.append(candidate)
    return result


def _reject_sidecars(path: Path, label: str = "database") -> None:
    found = _sidecar_paths(path)
    if found:
        names = ", ".join(item.name for item in found)
        raise PilotError(f"refusing to continue: SQLite sidecar present for {label}: {names}")


def _unlink_quietly(path: Path) -> None:
    try:
        path.unlink()
    except FileNotFoundError:
        pass


def _cleanup_temp(path: Path | None) -> None:
    if path is None:
        return
    _unlink_quietly(path)
    for suffix in SIDECAR_SUFFIXES:
        _unlink_quietly(Path(str(path) + suffix))


def _read_manifest_assets(path: str) -> list:
    try:
        raw = Path(path).read_bytes()
        data = json.loads(raw.decode("utf-8"))
    except (OSError, UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise PilotError(f"cannot read manifest: {exc}") from exc
    if not isinstance(data, dict) or not isinstance(data.get("Assets"), list):
        raise PilotError("invalid manifest: missing Assets list")
    return data["Assets"]


def _parse_manifest_entry(item: dict) -> dict:
    name = item.get("Name")
    if not isinstance(name, str) or not name or Path(name).name != name:
        raise PilotError("invalid database name in manifest")
    length = item.get("Length")
    if type(length) is not int or length <= 0:
        raise PilotError("invalid Length in manifest")
    encoded = item.get("sha256")
    if not isinstance(encoded, str):
        raise PilotError("invalid sha256 in manifest")
    try:
        decoded = base64.b64decode(encoded, validate=True)
    except (binascii.Error, ValueError) as exc:
        raise PilotError("manifest sha256 is not valid base64") from exc
    if len(decoded) != 32:
        raise PilotError("manifest sha256 has wrong digest length")
    return {"name": name, "length": length, "sha256": decoded.hex()}


def _load_manifest(path: str, database_name: str) -> dict:
    candidates = []
    for item in _read_manifest_assets(path):
        if not isinstance(item, dict):
            continue
        name = item.get("Name")
        if (
            isinstance(name, str)
            and name.startswith("Raw_CardDatabase_")
            and name.endswith(".mtga")
            and item.get("AssetType") == "Raw"
        ):
            candidates.append(item)
    if not candidates:
        raise PilotError("manifest has no Raw_CardDatabase entry")
    matching = [
        _parse_manifest_entry(item)
        for item in candidates
        if item.get("Name") == database_name
    ]
    unique = {
        (entry["name"], entry["length"], entry["sha256"]): entry
        for entry in matching
    }
    if len(unique) != 1:
        raise PilotError(
            "database name does not identify one Raw_CardDatabase entry in manifest"
        )
    return next(iter(unique.values()))


def _resolve_arena_target(
    allow_missing_target: bool = False,
    prefix: str = "Raw_CardDatabase_",
    original_sha256: str | None = None,
):
    downloads = Path(ARENA_DOWNLOADS_ROOT)
    if not downloads.is_dir():
        raise PilotError("Arena downloads directory not found")
    manifests = sorted(downloads.glob("Manifest_*.mtga"))
    if not manifests:
        raise PilotError("Arena manifest not found")
    found = []
    for manifest_path in manifests:
        if manifest_path.is_symlink() or not manifest_path.is_file():
            raise PilotError("Arena manifest is not a regular file")
        for item in _read_manifest_assets(str(manifest_path)):
            if not isinstance(item, dict):
                continue
            name = item.get("Name")
            if (
                isinstance(name, str)
                and name.startswith(prefix)
                and name.endswith(".mtga")
                and item.get("AssetType") == "Raw"
            ):
                found.append((manifest_path, _parse_manifest_entry(item)))
    if len(found) != 1:
        raise PilotError(f"manifest must identify exactly one {prefix.rstrip('_')} target")
    manifest_path, entry = found[0]
    if entry["sha256"] != (original_sha256 or PILOT_ORIGINAL_SHA256):
        raise PilotError(
            "official original database hash does not match the verified pilot original"
        )
    raw_dir = downloads / "Raw"
    if raw_dir.is_symlink() or not raw_dir.is_dir():
        raise PilotError("Arena Raw directory not found")
    target = raw_dir / entry["name"]
    if target.is_symlink() or (target.exists() and not target.is_file()):
        raise PilotError("official database target is not a regular file")
    if not allow_missing_target and not target.is_file():
        raise PilotError("official database target is missing or not a regular file")
    raw_targets = [
        item
        for item in raw_dir.iterdir()
        if item.name.startswith(prefix) and item.name.endswith(".mtga")
    ]
    if any(item.name != target.name for item in raw_targets) or len(raw_targets) > 1:
        raise PilotError("official database target is not unique in Raw directory")
    return target, manifest_path, entry


def _verify_arena_target_before_replace(
    database: Path, manifest_path: str, allow_missing_target: bool = False
) -> None:
    target, current_manifest, _ = _resolve_arena_target(allow_missing_target)
    if (
        target.resolve() != database.resolve()
        or current_manifest.resolve() != Path(manifest_path).resolve()
    ):
        raise PilotError("Arena database target or manifest changed before replacement")


def _make_arena_args(args, allow_missing_target: bool = False) -> argparse.Namespace:
    target, manifest_path, entry = _resolve_arena_target(allow_missing_target)
    state_dir = Path(ARENA_STATE_ROOT) / entry["sha256"]
    return argparse.Namespace(
        action=args.action,
        database=str(target),
        manifest=str(manifest_path),
        state_dir=str(state_dir),
        package=getattr(args, "package", None),
        sha256=getattr(args, "sha256", None),
        arena=True,
    )


def _load_package(path: str, expected_sha: str, manifest: dict) -> tuple[str, dict, str]:
    if not isinstance(expected_sha, str):
        raise PilotError("package SHA-256 is required")
    expected = expected_sha.strip().lower()
    if not HEX64.fullmatch(expected):
        raise PilotError("package SHA-256 must be 64 hexadecimal characters")
    try:
        raw = Path(path).read_bytes()
    except OSError as exc:
        raise PilotError(f"cannot read package: {exc}") from exc
    actual = hashlib.sha256(raw).hexdigest()
    if actual != expected:
        raise PilotError("package SHA-256 mismatch")
    try:
        data = json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise PilotError(f"package is not valid UTF-8 JSON: {exc}") from exc
    if not isinstance(data, dict):
        raise PilotError("package top level must be an object")
    if type(data.get("schema_version")) is not int or data["schema_version"] != SCHEMA_VERSION:
        raise PilotError("unsupported package schema_version")
    version = data.get("version")
    if not isinstance(version, str) or not version:
        raise PilotError("package version must be a non-empty string")
    source_hash = data.get("source_db_sha256")
    if not isinstance(source_hash, str) or not HEX64.fullmatch(source_hash):
        raise PilotError("package source_db_sha256 must be lower-case hex")
    if source_hash != manifest["sha256"]:
        raise PilotError("package source_db_sha256 does not match official original")
    entries = data.get("entries")
    if not isinstance(entries, list):
        raise PilotError("package entries must be a list")
    parsed = {}
    for index, entry in enumerate(entries):
        if not isinstance(entry, dict):
            raise PilotError(f"package entry {index} must be an object")
        loc_id = entry.get("loc_id")
        formatted = entry.get("formatted")
        source_sha = entry.get("source_sha256")
        ru_text = entry.get("ru_text")
        if type(loc_id) is not int or loc_id < 0:
            raise PilotError(f"package entry {index} has invalid loc_id")
        if type(formatted) is not int or formatted < 0:
            raise PilotError(f"package entry {index} has invalid formatted")
        if not isinstance(source_sha, str) or not HEX64.fullmatch(source_sha):
            raise PilotError(f"package entry {index} has invalid source_sha256")
        if not isinstance(ru_text, str) or not ru_text.strip():
            raise PilotError(f"package entry {index} has empty ru_text")
        key = (loc_id, formatted)
        if key in parsed:
            raise PilotError(f"package has duplicate entry for {loc_id}/{formatted}")
        parsed[key] = entry
    return version, parsed, actual


def _read_optional_json(path: Path, label: str):
    if not path.exists() and not path.is_symlink():
        return None
    if path.is_symlink() or not path.is_file():
        raise PilotError(f"{label} file is not a regular file")
    try:
        raw = path.read_text(encoding="utf-8")
        return json.loads(raw)
    except (OSError, UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise PilotError(f"cannot read {label} file: {exc}") from exc


def _validate_client_record(client, *, client_context=None):
    if not isinstance(client, dict):
        raise PilotError("state client record must be an object")
    if not isinstance(client.get("database_name"), str) or not client["database_name"]:
        raise PilotError("client state record has invalid database name")
    if client_context is not None:
        client_name, client_manifest = client_context
        if client["database_name"] != client_name:
            raise PilotError("client state record belongs to a different database")
    source_hash = client.get("source_db_sha256")
    if not isinstance(source_hash, str) or not HEX64.fullmatch(source_hash):
        raise PilotError("client state record has invalid source hash")
    if client_context is not None and source_hash != client_manifest["sha256"]:
        raise PilotError("client state record source hash does not match manifest")
    if type(client.get("source_db_length")) is not int or client["source_db_length"] <= 0:
        raise PilotError("client state record has invalid source length")
    installed_hash = client.get("installed_sha256")
    installed_length = client.get("installed_length")
    if not isinstance(installed_hash, str) or not HEX64.fullmatch(installed_hash):
        raise PilotError("client state record has invalid installed hash")
    if type(installed_length) is not int or installed_length <= 0:
        raise PilotError("client state record has invalid installed length")
    if not isinstance(client.get("mechanics_sha256"), str) or not HEX64.fullmatch(
        client["mechanics_sha256"]
    ):
        raise PilotError("client state record has invalid mechanics hash")
    if not isinstance(client.get("dictionary_version"), str) or not client["dictionary_version"]:
        raise PilotError("client state record has invalid dictionary version")
    if client.get("backup_file") != CLIENT_BACKUP_FILENAME:
        raise PilotError("client state record has invalid backup file")
    if client.get("backup_sha256") != source_hash:
        raise PilotError("client state record backup hash mismatch")
    if not isinstance(client.get("report"), dict):
        raise PilotError("client state record has invalid report")
    return client


def _validate_record(
    doc, *, database_name: str, manifest: dict, pending: bool, client_context=None
):
    if doc is None:
        return None
    if not isinstance(doc, dict):
        raise PilotError("state document must be an object")
    if type(doc.get("schema_version")) is not int or doc["schema_version"] != STATE_SCHEMA_VERSION:
        raise PilotError("unsupported state schema_version")
    if doc.get("database_name") != database_name:
        raise PilotError("state belongs to a different database name")
    record = doc.get("record") if pending else doc
    if not isinstance(record, dict):
        raise PilotError("state record is missing")
    if type(record.get("schema_version")) is not int or record["schema_version"] != STATE_SCHEMA_VERSION:
        raise PilotError("unsupported state record schema_version")
    source_hash = record.get("source_db_sha256")
    if not isinstance(source_hash, str) or not HEX64.fullmatch(source_hash):
        raise PilotError("state has invalid source database hash")
    if source_hash != manifest["sha256"]:
        # A record from an older official database is stale, not trusted.
        return None
    if record.get("database_name") != database_name:
        raise PilotError("state record belongs to a different database name")
    if record.get("source_db_length") != manifest["length"]:
        raise PilotError("state record has wrong source length")
    installed_hash = record.get("installed_sha256")
    installed_length = record.get("installed_length")
    if not isinstance(installed_hash, str) or not HEX64.fullmatch(installed_hash):
        raise PilotError("state record has invalid installed hash")
    if type(installed_length) is not int or installed_length <= 0:
        raise PilotError("state record has invalid installed length")
    package_sha = record.get("package_sha256")
    if not isinstance(package_sha, str) or not HEX64.fullmatch(package_sha):
        raise PilotError("state record has invalid package hash")
    if not isinstance(record.get("package_version"), str) or not record["package_version"]:
        raise PilotError("state record has invalid package version")
    if record.get("backup_file") != BACKUP_FILENAME:
        raise PilotError("state record has invalid backup file")
    if record.get("backup_sha256") != manifest["sha256"]:
        raise PilotError("state record backup hash does not match official original")
    if not isinstance(record.get("report"), dict):
        raise PilotError("state record has invalid report")
    if "client" in record:
        _validate_client_record(record["client"], client_context=client_context)
    return record


def _is_regular_plain_file(path: Path) -> bool:
    return not path.is_symlink() and path.is_file()


def _matches_manifest(path: Path, manifest: dict) -> bool:
    try:
        if not _is_regular_plain_file(path):
            return False
        if path.stat().st_size != manifest["length"]:
            return False
        return _sha256_file(path) == manifest["sha256"]
    except OSError:
        return False


def _backup_is_valid(path: Path, manifest: dict) -> bool:
    if _sidecar_paths(path):
        return False
    return _matches_manifest(path, manifest)


def _backup_occupied(path: Path) -> bool:
    return path.exists() or path.is_symlink() or bool(_sidecar_paths(path))


def _disk_free(path: Path) -> int:
    probe = Path(path)
    while not probe.exists():
        parent = probe.parent
        if parent == probe:
            break
        probe = parent
    usage = shutil.disk_usage(probe)
    return usage.free


def _check_space(path: Path, required: int, label: str) -> None:
    free = _disk_free(path)
    if free < required:
        raise PilotError(f"insufficient free space in {label}: need {required}, available {free}")


def is_game_running() -> bool:
    try:
        result = subprocess.run(
            ["pgrep", "-x", "MTGA"],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            check=False,
        )
    except OSError as exc:
        raise PilotError(f"cannot determine whether MTGA is running: {exc}") from exc
    if result.returncode == 0:
        return True
    if result.returncode == 1:
        return False
    raise PilotError("cannot determine whether MTGA is running")


def _ensure_game_closed() -> None:
    if is_game_running():
        raise PilotError("MTG Arena is running; close it before changing files")


def _ensure_english_client_language() -> None:
    try:
        result = subprocess.run(
            ["defaults", "read", "com.wizards.mtga", "ClientLanguage"],
            capture_output=True,
            text=True,
            check=False,
        )
    except OSError as exc:
        raise PilotError(f"cannot read Arena ClientLanguage: {exc}") from exc
    if result.returncode != 0:
        raise PilotError("cannot determine Arena ClientLanguage; refusing to install")
    value = result.stdout.strip()
    if len(value) >= 2 and value[0] == '"' and value[-1] == '"':
        value = value[1:-1]
    if value != "en-US":
        raise PilotError(
            f"Arena ClientLanguage must be en-US; found {value!r}; refusing to install"
        )


def _quote_uri_path(path: Path) -> str:
    return urllib.parse.quote(str(path.resolve()), safe="/")


def _table_columns(con: sqlite3.Connection, table: str) -> set[str]:
    return {row[1] for row in con.execute(f'PRAGMA table_info("{table}")')}


def _inspect_database(path: Path, *, load_content: bool) -> dict:
    uri = "file:" + _quote_uri_path(path) + "?mode=ro&immutable=1"
    try:
        con = sqlite3.connect(uri, uri=True)
    except sqlite3.Error as exc:
        raise PilotError(f"cannot open SQLite database: {exc}") from exc
    try:
        try:
            integrity = con.execute("PRAGMA integrity_check").fetchall()
        except sqlite3.Error as exc:
            raise PilotError(f"SQLite integrity check failed: {exc}") from exc
        if integrity != [("ok",)]:
            raise PilotError("SQLite integrity_check failed")
        tables = {
            row[0]
            for row in con.execute("SELECT name FROM sqlite_master WHERE type='table'")
        }
        for table in ("Cards", "Localizations_enUS"):
            if table not in tables:
                raise PilotError(f"unsupported database schema: missing table {table}")
        card_columns = _table_columns(con, "Cards")
        loc_columns = _table_columns(con, "Localizations_enUS")
        missing_card = {
            "TitleId",
            "AltTitleId",
            "InterchangeableTitleId",
        } - card_columns
        if missing_card:
            raise PilotError(
                "unsupported database schema: Cards lacks " + ", ".join(sorted(missing_card))
            )
        missing_loc = {"LocId", "Formatted", "Loc"} - loc_columns
        if missing_loc:
            raise PilotError(
                "unsupported database schema: Localizations_enUS lacks "
                + ", ".join(sorted(missing_loc))
            )
        duplicate = con.execute(
            "SELECT 1 FROM Localizations_enUS "
            "GROUP BY LocId, Formatted HAVING COUNT(*) > 1 LIMIT 1"
        ).fetchone()
        if duplicate is not None:
            raise PilotError("unsupported database schema: duplicate Localizations_enUS keys")
        schema = con.execute(
            "SELECT type, name, tbl_name, sql FROM sqlite_master "
            "ORDER BY type, name, tbl_name"
        ).fetchall()
        row_count = con.execute("SELECT COUNT(*) FROM Localizations_enUS").fetchone()[0]
        info = {
            "schema": schema,
            "row_count": row_count,
        }
        if load_content:
            title_ids = set()
            for row in con.execute(
                "SELECT TitleId, AltTitleId, InterchangeableTitleId FROM Cards"
            ):
                for value in row:
                    if value is None or value == 0:
                        continue
                    if type(value) is not int:
                        raise PilotError("unsupported database schema: non-integer title id")
                    title_ids.add(value)
            rows = {}
            for loc_id, formatted, loc in con.execute(
                "SELECT LocId, Formatted, Loc FROM Localizations_enUS "
                "ORDER BY LocId, Formatted"
            ):
                if type(loc_id) is not int or type(formatted) is not int:
                    raise PilotError("unsupported database schema: non-integer localization key")
                rows.setdefault(loc_id, {})[formatted] = loc
            info["title_ids"] = title_ids
            info["rows"] = rows
        return info
    except sqlite3.Error as exc:
        raise PilotError(f"SQLite error: {exc}") from exc
    finally:
        con.close()


def _markup_ok(source_text: str, ru_text: str) -> bool:
    source_tags = TAG_RE.findall(source_text)
    if source_tags != TAG_RE.findall(ru_text):
        return False
    source_tokens = PLACEHOLDER_RE.findall(source_text)
    if source_tokens != PLACEHOLDER_RE.findall(ru_text):
        return False
    if ru_text.count("<") != len(source_tags) or ru_text.count(">") != len(source_tags):
        return False
    if ru_text.count("{") != len(source_tokens) or ru_text.count("}") != len(source_tokens):
        return False
    return True


def _plan_updates(entries: dict, source_info: dict) -> tuple[list[tuple[int, int, str]], dict]:
    title_ids = source_info["title_ids"]
    rows = source_info["rows"]
    by_loc: dict[int, dict[int, dict]] = {}
    for (loc_id, formatted), entry in entries.items():
        by_loc.setdefault(loc_id, {})[formatted] = entry
    updates = []
    applied_loc_ids = 0
    skipped_loc_ids = 0
    skipped_entries = 0
    title_entries_skipped = 0
    skip_reasons: dict[str, int] = {}
    for loc_id in sorted(by_loc):
        loc_entries = by_loc[loc_id]
        reason = None
        if loc_id in title_ids:
            reason = "title"
            title_entries_skipped += len(loc_entries)
        elif loc_id not in rows:
            reason = "missing_loc_id"
        else:
            existing = rows[loc_id]
            if any(fmt not in loc_entries for fmt in existing):
                reason = "missing_formatted"
            elif any(fmt not in existing for fmt in loc_entries):
                reason = "extra_formatted"
            else:
                for fmt in sorted(existing):
                    original_loc = existing[fmt]
                    if not isinstance(original_loc, str):
                        reason = "invalid_source"
                        break
                    source_hash = hashlib.sha256(original_loc.encode("utf-8")).hexdigest()
                    if source_hash != loc_entries[fmt]["source_sha256"]:
                        reason = "source_mismatch"
                        break
                    if not _markup_ok(original_loc, loc_entries[fmt]["ru_text"]):
                        reason = "markup"
                        break
                if reason is None:
                    for fmt in sorted(existing):
                        updates.append((loc_id, fmt, loc_entries[fmt]["ru_text"]))
                    applied_loc_ids += 1
        if reason is not None:
            skipped_loc_ids += 1
            skipped_entries += len(loc_entries)
            skip_reasons[reason] = skip_reasons.get(reason, 0) + 1
    report = {
        "package_entries": len(entries),
        "applied_loc_ids": applied_loc_ids,
        "applied_entries": len(updates),
        "skipped_loc_ids": skipped_loc_ids,
        "skipped_entries": skipped_entries,
        "skip_reasons": skip_reasons,
        "title_excluded_loc_ids": len(title_ids),
        "title_entries_skipped": title_entries_skipped,
    }
    return updates, report


def _copy_to_temp(source: Path, target_dir: Path, prefix: str) -> Path:
    fd, name = tempfile.mkstemp(prefix=prefix, dir=str(target_dir))
    os.close(fd)
    temp_path = Path(name)
    try:
        shutil.copy2(source, temp_path)
    except BaseException:
        _cleanup_temp(temp_path)
        raise
    return temp_path


def _apply_updates(temp_path: Path, updates: list[tuple[int, int, str]]) -> None:
    if not updates:
        return
    try:
        con = sqlite3.connect(str(temp_path))
    except sqlite3.Error as exc:
        raise PilotError(f"cannot open temporary database: {exc}") from exc
    try:
        try:
            con.execute("BEGIN IMMEDIATE")
            for loc_id, formatted, ru_text in updates:
                cursor = con.execute(
                    "UPDATE Localizations_enUS SET Loc = ? "
                    "WHERE LocId = ? AND Formatted = ?",
                    (ru_text, loc_id, formatted),
                )
                if cursor.rowcount != 1:
                    raise PilotError(
                        f"localization key {loc_id}/{formatted} did not match exactly one row"
                    )
            con.commit()
        except BaseException:
            con.rollback()
            raise
    except sqlite3.Error as exc:
        raise PilotError(f"SQLite update failed: {exc}") from exc
    finally:
        con.close()


def _no_temp_sidecars(temp_path: Path) -> None:
    found = _sidecar_paths(temp_path)
    if found:
        names = ", ".join(item.name for item in found)
        raise PilotError(f"temporary database left SQLite sidecar files: {names}")


def _atomic_copy_verified(source: Path, destination: Path, expected_sha: str, expected_length: int) -> None:
    temp_path = None
    try:
        fd, name = tempfile.mkstemp(
            prefix="." + destination.name + ".tmp-", dir=str(destination.parent)
        )
        os.close(fd)
        temp_path = Path(name)
        shutil.copy2(source, temp_path)
        if temp_path.stat().st_size != expected_length or _sha256_file(temp_path) != expected_sha:
            raise PilotError("backup copy verification failed")
        with open(temp_path, "rb") as handle:
            os.fsync(handle.fileno())
        os.replace(temp_path, destination)
        temp_path = None
    finally:
        _cleanup_temp(temp_path)


def _atomic_write_json(path: Path, data: dict) -> None:
    fd, name = tempfile.mkstemp(prefix="." + path.name + ".tmp-", dir=str(path.parent))
    temp_path = Path(name)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as handle:
            json.dump(data, handle, ensure_ascii=False, sort_keys=True)
            handle.write("\n")
            handle.flush()
            os.fsync(handle.fileno())
        os.replace(temp_path, path)
        temp_path = None
    finally:
        _cleanup_temp(temp_path)


def _load_state(state_dir: Path, database_name: str, manifest: dict, client_context=None):
    errors = []
    foreign = []
    state_rec = None
    pending_rec = None
    if state_dir.exists() and not state_dir.is_dir():
        return None, None, ["state directory path is not a directory"], []
    if not state_dir.is_dir():
        return None, None, errors, foreign
    for filename, label, pending in (
        (STATE_FILENAME, "state", False),
        (PENDING_FILENAME, "pending", True),
    ):
        path = state_dir / filename
        if not path.exists() and not path.is_symlink():
            continue
        try:
            document = _read_optional_json(path, label)
        except PilotError as exc:
            errors.append(f"{label}: {exc}")
            continue
        if (
            isinstance(document, dict)
            and type(document.get("schema_version")) is int
            and document["schema_version"] == STATE_SCHEMA_VERSION
        ):
            owner_record = document.get("record") if pending else document
            if isinstance(owner_record, dict):
                owner_name = document.get("database_name")
                owner_source = owner_record.get("source_db_sha256")
                if isinstance(owner_name, str) and owner_name != database_name:
                    foreign.append(f"{label} belongs to another database")
                    continue
                if (
                    isinstance(owner_source, str)
                    and HEX64.fullmatch(owner_source)
                    and owner_source != manifest["sha256"]
                ):
                    foreign.append(f"{label} belongs to another source database")
                    continue
                if client_context is not None:
                    client_name, client_manifest = client_context
                    client_owner = owner_record.get("client")
                    if isinstance(client_owner, dict):
                        if (
                            isinstance(client_owner.get("database_name"), str)
                            and client_owner["database_name"] != client_name
                        ):
                            foreign.append(f"{label} belongs to another client database")
                            continue
                        client_source = client_owner.get("source_db_sha256")
                        if (
                            isinstance(client_source, str)
                            and HEX64.fullmatch(client_source)
                            and client_source != client_manifest["sha256"]
                        ):
                            foreign.append(
                                f"{label} belongs to another client source database"
                            )
                            continue
        try:
            record = _validate_record(
                document,
                database_name=database_name,
                manifest=manifest,
                pending=pending,
                client_context=client_context,
            )
            if pending:
                pending_rec = record
            else:
                state_rec = record
        except PilotError as exc:
            errors.append(f"{label}: {exc}")
    if foreign:
        return None, None, errors, foreign
    if errors:
        return None, None, errors, foreign
    return state_rec, pending_rec, errors, foreign


def _unknown_database_error(
    prefix: str, backup_path: Path, manifest: dict, state_errors: list[str]
) -> PilotError:
    parts = [prefix]
    if state_errors:
        parts.append("state is damaged: " + "; ".join(state_errors))
    if _backup_is_valid(backup_path, manifest):
        parts.append(
            "verified original backup is available at "
            + str(backup_path)
            + "; the active database was not changed or overwritten"
            + " (move an unrecognized database aside and run restore explicitly to use the backup)"
        )
    else:
        parts.append("no verified original backup is available")
    return PilotError("; ".join(parts))


def _classify(database: Path, manifest: dict, state_rec, pending_rec) -> tuple[str, object, str | None, int | None]:
    if not database.exists():
        return "missing", None, None, None
    if not database.is_file():
        raise PilotError("database path is not a regular file")
    digest, length = _file_identity(database)
    if digest == manifest["sha256"]:
        if length != manifest["length"]:
            raise PilotError("database size does not match manifest Length")
        return "original", None, digest, length
    if (
        state_rec is not None
        and digest == state_rec["installed_sha256"]
        and length == state_rec["installed_length"]
    ):
        return "installed", state_rec, digest, length
    if (
        pending_rec is not None
        and digest == pending_rec["installed_sha256"]
        and length == pending_rec["installed_length"]
    ):
        return "installed", pending_rec, digest, length
    return "unknown", None, digest, length


def run_status(args) -> dict:
    database = Path(args.database)
    state_dir = Path(args.state_dir)
    manifest = _load_manifest(args.manifest, database.name)
    arena = bool(getattr(args, "arena", False))
    if arena and manifest["sha256"] != PILOT_ORIGINAL_SHA256:
        raise PilotError("manifest does not match the verified pilot original")
    state_rec, pending_rec, state_errors, foreign_errors = _load_state(
        state_dir, database.name, manifest
    )
    classification, active_rec, digest, _ = _classify(
        database, manifest, state_rec, pending_rec
    )
    if arena and classification == "unknown" and digest == PILOT_RESULT_SHA256:
        classification = "installed"
        active_rec = None
    pending_recovered = bool(
        classification == "installed"
        and active_rec is pending_rec
        and (state_rec is None or state_rec is not pending_rec)
    )
    backup_path = state_dir / BACKUP_FILENAME
    backup_valid = _backup_is_valid(backup_path, manifest)
    result = {
        "action": "status",
        "state": classification,
        "database_name": database.name,
        "database_sha256": digest,
        "manifest_sha256": manifest["sha256"],
        "game_running": is_game_running(),
        "sidecars": [item.name for item in _sidecar_paths(database)],
        "backup_valid": backup_valid,
    }
    if foreign_errors:
        result["state_error"] = "; ".join(foreign_errors)
        result["diagnostic"] = (
            "state directory belongs to another database; choose a separate --state-dir"
        )
    elif state_errors:
        result["state_error"] = "; ".join(state_errors)
        if classification == "original":
            result["diagnostic"] = (
                "state files are damaged; active database matches the official original"
            )
        elif arena and classification == "installed" and active_rec is None:
            result["diagnostic"] = (
                "state files are damaged; active database matches the verified pilot result"
            )
        else:
            result["diagnostic"] = str(
                _unknown_database_error(
                    "state files are damaged; active database was not changed",
                    backup_path,
                    manifest,
                    state_errors,
                )
            )
    if classification == "installed" and active_rec is not None:
        result.update(
            {
                "installed_sha256": active_rec["installed_sha256"],
                "package_version": active_rec["package_version"],
                "package_sha256": active_rec["package_sha256"],
                "report": active_rec["report"],
                "pending_recovered": pending_recovered,
            }
        )
    elif classification == "installed":
        result["installed_sha256"] = digest
    return result


def run_install(args) -> dict:
    database = Path(args.database)
    state_dir = Path(args.state_dir)
    manifest = _load_manifest(args.manifest, database.name)
    arena = bool(getattr(args, "arena", False))
    if arena:
        if manifest["sha256"] != PILOT_ORIGINAL_SHA256:
            raise PilotError("manifest does not match the verified pilot original")
        if (args.sha256 or "").strip().lower() != PILOT_PACKAGE_SHA256:
            raise PilotError("package SHA-256 does not match the verified pilot package")
        _ensure_english_client_language()
        _check_state_write_paths(state_dir)
    else:
        _check_write_paths(database, state_dir)
    journal_path = state_dir / PAIR_JOURNAL_FILENAME
    if journal_path.exists() or journal_path.is_symlink():
        raise PilotError(
            "paired transaction journal exists; use paired restore with --client-database"
        )
    if database.is_symlink():
        raise PilotError("database path must not be a symlink")
    if not database.exists() or not database.is_file():
        raise PilotError("database file not found")
    _reject_sidecars(database)
    _ensure_game_closed()
    backup_path = state_dir / BACKUP_FILENAME
    package_version, entries, package_sha = _load_package(
        args.package, args.sha256, manifest
    )

    state_rec, pending_rec, state_errors, foreign_errors = _load_state(
        state_dir, database.name, manifest
    )
    if state_rec is not None and "client" in state_rec and not getattr(
        args, "client_database", None
    ):
        raise PilotError(
            "state contains a paired client localization; pass --client-database"
        )
    if foreign_errors:
        raise PilotError(
            "state directory belongs to another database: "
            + "; ".join(foreign_errors)
            + "; choose a separate --state-dir"
        )
    backup_ok = _backup_is_valid(backup_path, manifest)
    if not backup_ok and _backup_occupied(backup_path):
        raise PilotError(
            "original backup at "
            + str(backup_path)
            + " does not match this manifest or has SQLite sidecars; refusing to overwrite it; choose a separate --state-dir"
        )
    classification, active_rec, active_digest, active_length = _classify(
        database, manifest, state_rec, pending_rec
    )
    if arena and classification == "unknown" and active_digest == PILOT_RESULT_SHA256:
        classification = "installed"
        active_rec = None
    if state_errors and not (
        arena and classification == "installed" and active_digest == PILOT_RESULT_SHA256
    ):
        raise _unknown_database_error(
            "state files are damaged; refusing to modify the database or state",
            backup_path,
            manifest,
            state_errors,
        )
    if classification not in ("original", "installed"):
        raise _unknown_database_error(
            "active database is neither the official original nor a recognized installation",
            backup_path,
            manifest,
            state_errors,
        )
    if arena:
        if classification == "original":
            if active_digest != PILOT_ORIGINAL_SHA256:
                raise PilotError("active database is not the verified pilot original")
        elif active_digest != PILOT_RESULT_SHA256 or (
            active_rec is not None
            and active_rec["installed_sha256"] != PILOT_RESULT_SHA256
        ):
            raise PilotError("active database is not the verified pilot result")
    state_path = state_dir / STATE_FILENAME
    pending_path = state_dir / PENDING_FILENAME
    if state_dir.exists() and not state_dir.is_dir():
        raise PilotError("state directory path is not a directory")

    # Finish or discard an earlier interrupted transaction before starting a new one.
    if pending_rec is not None:
        if (
            classification == "installed"
            and pending_rec is active_rec
            and (state_rec is None or state_rec["installed_sha256"] != pending_rec["installed_sha256"])
        ):
            _atomic_write_json(state_path, pending_rec)
            state_rec = pending_rec
        _unlink_quietly(pending_path)
    elif state_dir.is_dir() and pending_path.exists():
        _unlink_quietly(pending_path)

    source_size = manifest["length"]
    _check_space(
        database.parent,
        2 * source_size + SPACE_RESERVE,
        "database directory",
    )
    if classification == "original":
        source_path = database
    else:
        if not backup_ok:
            raise PilotError(
                "original backup is missing or corrupted; refusing to reinstall; choose a separate --state-dir if it belongs to another database"
            )
        source_path = backup_path

    source_info = _inspect_database(source_path, load_content=True)
    updates, report = _plan_updates(entries, source_info)
    if not updates:
        raise PilotError("package applied zero rows; refusing to install")
    if classification == "original" and not backup_ok:
        _check_space(
            state_dir,
            source_size + SPACE_RESERVE,
            "state directory",
        )
        state_dir.mkdir(parents=True, exist_ok=True)
        _atomic_copy_verified(
            database, backup_path, manifest["sha256"], manifest["length"]
        )
        if not _backup_is_valid(backup_path, manifest):
            raise PilotError("original backup verification failed after creation")
    state_dir.mkdir(parents=True, exist_ok=True)
    active_mode = stat.S_IMODE(database.stat().st_mode)

    temp_path = None
    pending_written = False
    replaced = False
    try:
        temp_path = _copy_to_temp(
            source_path, database.parent, "." + database.name + ".tmp-"
        )
        if (
            temp_path.stat().st_size != manifest["length"]
            or _sha256_file(temp_path) != manifest["sha256"]
        ):
            raise PilotError(
                "temporary copy does not match the verified original; refusing to edit it"
            )
        _apply_updates(temp_path, updates)
        temp_info = _inspect_database(temp_path, load_content=False)
        if temp_info["schema"] != source_info["schema"]:
            raise PilotError("database schema changed during installation")
        if temp_info["row_count"] != source_info["row_count"]:
            raise PilotError("Localizations_enUS row count changed during installation")
        _no_temp_sidecars(temp_path)
        result_hash = _sha256_file(temp_path)
        if arena and result_hash != PILOT_RESULT_SHA256:
            raise PilotError(
                "installation result SHA-256 does not match the verified pilot result; refusing to replace"
            )
        result_length = temp_path.stat().st_size
        os.chmod(temp_path, active_mode)
        with open(temp_path, "rb") as handle:
            os.fsync(handle.fileno())
        record = {
            "schema_version": STATE_SCHEMA_VERSION,
            "database_name": database.name,
            "source_db_sha256": manifest["sha256"],
            "source_db_length": manifest["length"],
            "installed_sha256": result_hash,
            "installed_length": result_length,
            "package_sha256": package_sha,
            "package_version": package_version,
            "backup_file": BACKUP_FILENAME,
            "backup_sha256": manifest["sha256"],
            "installed_at": datetime.datetime.now(datetime.timezone.utc)
            .replace(microsecond=0)
            .isoformat(),
            "report": report,
        }
        pending_doc = {
            "schema_version": STATE_SCHEMA_VERSION,
            "database_name": database.name,
            "backup_file": BACKUP_FILENAME,
            "record": record,
        }
        _atomic_write_json(pending_path, pending_doc)
        pending_written = True
        if arena:
            _verify_arena_target_before_replace(database, args.manifest)
        _verify_target_state(database, (active_digest, active_length))
        _ensure_game_closed()
        _reject_sidecars(database)
        os.replace(temp_path, database)
        temp_path = None
        replaced = True
        _atomic_write_json(state_path, record)
        _unlink_quietly(pending_path)
        pending_written = False
        return {
            "action": "install",
            "result": "installed",
            "installed_sha256": result_hash,
            "package_version": package_version,
            "package_sha256": package_sha,
            "report": report,
        }
    finally:
        _cleanup_temp(temp_path)
        if pending_written and not replaced:
            try:
                _unlink_quietly(pending_path)
            except OSError:
                pass


def run_restore(args) -> dict:
    database = Path(args.database)
    state_dir = Path(args.state_dir)
    manifest = _load_manifest(args.manifest, database.name)
    arena = bool(getattr(args, "arena", False))
    if arena:
        if manifest["sha256"] != PILOT_ORIGINAL_SHA256:
            raise PilotError("manifest does not match the verified pilot original")
        _check_state_write_paths(state_dir)
    else:
        _check_write_paths(database, state_dir)
    journal_path = state_dir / PAIR_JOURNAL_FILENAME
    if journal_path.exists() or journal_path.is_symlink():
        raise PilotError(
            "paired transaction journal exists; use paired restore with --client-database"
        )
    if database.is_symlink():
        raise PilotError("database path must not be a symlink")
    if database.exists() and not database.is_file():
        raise PilotError("database path is not a regular file")
    _reject_sidecars(database)
    _ensure_game_closed()
    backup_path = state_dir / BACKUP_FILENAME

    state_rec, pending_rec, state_errors, foreign_errors = _load_state(
        state_dir, database.name, manifest
    )
    if state_rec is not None and "client" in state_rec and not getattr(
        args, "client_database", None
    ):
        raise PilotError(
            "state contains a paired client localization; pass --client-database"
        )
    if foreign_errors:
        raise PilotError(
            "state directory belongs to another database: "
            + "; ".join(foreign_errors)
            + "; choose a separate --state-dir"
        )
    backup_ok = _backup_is_valid(backup_path, manifest)
    if not backup_ok and _backup_occupied(backup_path):
        raise PilotError(
            "original backup at "
            + str(backup_path)
            + " does not match this manifest or has SQLite sidecars; refusing to overwrite it; choose a separate --state-dir"
        )
    classification, active_rec, active_digest, active_length = _classify(
        database, manifest, state_rec, pending_rec
    )
    if arena and classification == "unknown" and active_digest == PILOT_RESULT_SHA256:
        classification = "installed"
        active_rec = None
    if (
        arena
        and classification == "installed"
        and (
            active_digest != PILOT_RESULT_SHA256
            or (
                active_rec is not None
                and active_rec["installed_sha256"] != PILOT_RESULT_SHA256
            )
        )
    ):
        raise PilotError("active database is not the verified pilot result; refusing to restore")
    state_path = state_dir / STATE_FILENAME
    pending_path = state_dir / PENDING_FILENAME

    if state_errors:
        if classification == "original":
            removed = []
            if state_dir.is_dir():
                for damaged in (pending_path, state_path):
                    if damaged.is_symlink() or damaged.is_file():
                        _unlink_quietly(damaged)
                        removed.append(damaged.name)
            return {
                "action": "restore",
                "result": "already_original",
                "restored_sha256": manifest["sha256"],
                "warning": "removed damaged state files ("
                + "; ".join(state_errors)
                + "): "
                + ", ".join(removed),
            }
        if classification != "missing" and not (
            arena and classification == "installed" and active_digest == PILOT_RESULT_SHA256
        ):
            raise _unknown_database_error(
                "state files are damaged; refusing to overwrite the active database",
                backup_path,
                manifest,
                state_errors,
            )

    if classification == "original":
        if state_dir.is_dir():
            _unlink_quietly(pending_path)
            _unlink_quietly(state_path)
        return {
            "action": "restore",
            "result": "already_original",
            "restored_sha256": manifest["sha256"],
        }

    if classification not in ("installed", "missing"):
        raise _unknown_database_error(
            "active database is not recognized; refusing to overwrite it",
            backup_path,
            manifest,
            [],
        )

    if backup_ok:
        try:
            _inspect_database(backup_path, load_content=False)
        except PilotError:
            backup_ok = False
    if not backup_ok:
        raise PilotError(
            "original backup is missing or corrupted; refusing to change the active database; choose a separate --state-dir if it belongs to another database"
        )

    source_size = manifest["length"]
    _check_space(
        database.parent,
        2 * source_size + SPACE_RESERVE,
        "database directory",
    )
    temp_path = None
    try:
        temp_path = _copy_to_temp(
            backup_path, database.parent, "." + database.name + ".tmp-"
        )
        if (
            temp_path.stat().st_size != manifest["length"]
            or _sha256_file(temp_path) != manifest["sha256"]
        ):
            raise PilotError("restored copy verification failed")
        _no_temp_sidecars(temp_path)
        mode_source = database if database.exists() else backup_path
        os.chmod(temp_path, stat.S_IMODE(mode_source.stat().st_mode))
        with open(temp_path, "rb") as handle:
            os.fsync(handle.fileno())
        if arena:
            _verify_arena_target_before_replace(
                database, args.manifest, allow_missing_target=True
            )
        _verify_target_state(database, (active_digest, active_length))
        _ensure_game_closed()
        _reject_sidecars(database)
        os.replace(temp_path, database)
        temp_path = None
        if state_dir.is_dir():
            _unlink_quietly(pending_path)
            _unlink_quietly(state_path)
        return {
            "action": "restore",
            "result": "restored",
            "restored_sha256": manifest["sha256"],
        }
    finally:
        _cleanup_temp(temp_path)


def run_arena_status(args) -> dict:
    result = run_status(_make_arena_args(args))
    result["arena"] = True
    return result


def run_arena_install(args) -> dict:
    _ensure_game_closed()
    if (args.sha256 or "").strip().lower() != PILOT_PACKAGE_SHA256:
        raise PilotError("package SHA-256 does not match the verified pilot package")
    result = run_install(_make_arena_args(args))
    result["arena"] = True
    return result


def run_arena_restore(args) -> dict:
    _ensure_game_closed()
    result = run_restore(_make_arena_args(args, allow_missing_target=True))
    result["arena"] = True
    return result


def _load_client_manifest(card_manifest_path: str, client_path: Path) -> dict:
    name = client_path.name
    if not (name.startswith("Raw_ClientLocalization_") and name.endswith(".mtga")):
        raise PilotError(
            "client database name must be a Raw_ClientLocalization_*.mtga copy"
        )
    directories = []
    for directory in (Path(card_manifest_path).parent, client_path.parent):
        resolved = directory.resolve(strict=False)
        if resolved not in directories:
            directories.append(resolved)
    seen_manifests = set()
    matches = []
    for directory in directories:
        for manifest_path in sorted(directory.glob("Manifest_*.mtga")):
            key = str(manifest_path.resolve(strict=False))
            if key in seen_manifests:
                continue
            seen_manifests.add(key)
            if manifest_path.is_symlink() or not manifest_path.is_file():
                raise PilotError("manifest is not a regular file")
            for item in _read_manifest_assets(str(manifest_path)):
                if not isinstance(item, dict):
                    continue
                item_name = item.get("Name")
                if (
                    isinstance(item_name, str)
                    and item_name.startswith("Raw_ClientLocalization_")
                    and item_name.endswith(".mtga")
                    and item.get("AssetType") == "Raw"
                ):
                    parsed = _parse_manifest_entry(item)
                    if parsed["name"] == name:
                        matches.append(parsed)
    unique = {
        (entry["name"], entry["length"], entry["sha256"]): entry
        for entry in matches
    }
    if len(unique) != 1:
        raise PilotError(
            "manifest must identify exactly one Raw_ClientLocalization target"
        )
    return next(iter(unique.values()))


def _load_mechanics_dictionary(
    path: str,
    expected_sha: str,
    card_manifest: dict,
    client_manifest: dict,
    client_name: str,
):
    if not isinstance(expected_sha, str):
        raise PilotError("mechanics dictionary SHA-256 is required")
    expected = expected_sha.strip().lower()
    if not HEX64.fullmatch(expected):
        raise PilotError(
            "mechanics dictionary SHA-256 must be 64 hexadecimal characters"
        )
    try:
        raw = Path(path).read_bytes()
    except OSError as exc:
        raise PilotError(f"cannot read mechanics dictionary: {exc}") from exc
    actual = hashlib.sha256(raw).hexdigest()
    if actual != expected:
        raise PilotError("mechanics dictionary SHA-256 mismatch")
    try:
        data = json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise PilotError(f"mechanics dictionary is not valid UTF-8 JSON: {exc}") from exc
    if not isinstance(data, dict):
        raise PilotError("mechanics dictionary top level must be an object")
    if type(data.get("schema_version")) is not int or data["schema_version"] != 1:
        raise PilotError("unsupported mechanics dictionary schema_version")
    version = data.get("dictionary_version")
    if not isinstance(version, str) or not version:
        raise PilotError("mechanics dictionary_version must be a non-empty string")
    scope = data.get("scope")
    if (
        not isinstance(scope, dict)
        or scope.get("source_prefix") != MECHANICS_KEY_PREFIX
        or scope.get("locale") != "enUS"
        or scope.get("table") != "Loc"
    ):
        raise PilotError("unsupported mechanics dictionary scope")
    source = data.get("source")
    if not isinstance(source, dict):
        raise PilotError("mechanics dictionary source must be an object")
    if source.get("card_database_sha256") != card_manifest["sha256"]:
        raise PilotError("mechanics dictionary card source hash mismatch")
    if source.get("client_localization_sha256") != client_manifest["sha256"]:
        raise PilotError("mechanics dictionary client source hash mismatch")
    if source.get("client_localization_basename") != client_name:
        raise PilotError("mechanics dictionary client basename mismatch")
    entries = data.get("entries")
    if not isinstance(entries, list) or not entries:
        raise PilotError("mechanics dictionary entries must be a non-empty list")
    if "entry_count" in data and (
        type(data["entry_count"]) is not int or data["entry_count"] != len(entries)
    ):
        raise PilotError("mechanics dictionary entry_count mismatch")
    parsed = {}
    groups = set()
    for index, entry in enumerate(entries):
        if not isinstance(entry, dict):
            raise PilotError(f"mechanics entry {index} must be an object")
        group = entry.get("group")
        role = entry.get("role")
        key = entry.get("key")
        source_text = entry.get("source_text")
        source_sha = entry.get("source_sha256")
        ru_text = entry.get("ru_text")
        if not isinstance(group, str) or not group:
            raise PilotError(f"mechanics entry {index} has invalid group")
        if role not in ("title", "body"):
            raise PilotError(f"mechanics entry {index} has invalid role")
        if (
            not isinstance(key, str)
            or not key.startswith(MECHANICS_KEY_PREFIX)
            or key in parsed
        ):
            raise PilotError(f"mechanics entry {index} has invalid or duplicate key")
        if not isinstance(source_text, str) or not source_text:
            raise PilotError(f"mechanics entry {index} has invalid source_text")
        if not isinstance(source_sha, str) or not HEX64.fullmatch(source_sha):
            raise PilotError(f"mechanics entry {index} has invalid source_sha256")
        if hashlib.sha256(source_text.encode("utf-8")).hexdigest() != source_sha:
            raise PilotError(f"mechanics entry {index} source hash mismatch")
        if not isinstance(ru_text, str) or not ru_text.strip():
            raise PilotError(f"mechanics entry {index} has empty ru_text")
        if not _markup_ok(source_text, ru_text):
            raise PilotError(f"mechanics entry {index} broke tags or placeholders")
        source_tags = TAG_RE.findall(source_text)
        source_braces = PLACEHOLDER_RE.findall(source_text)
        if ru_text.count("\n") != source_text.count("\n"):
            raise PilotError(f"mechanics entry {index} broke markup preservation")
        if re.findall(r"\d+", source_text) != re.findall(r"\d+", ru_text):
            raise PilotError(f"mechanics entry {index} broke numbers")
        if source_text.count("X") != ru_text.count("X"):
            raise PilotError(f"mechanics entry {index} broke X preservation")
        if "markup" in entry:
            markup = entry["markup"]
            if not isinstance(markup, dict) or markup.get("preserved") is not True:
                raise PilotError(f"mechanics entry {index} has invalid markup metadata")
            for field, text, tags, braces in (
                ("source", source_text, source_tags, source_braces),
                ("ru", ru_text, source_tags, source_braces),
            ):
                meta = markup.get(field)
                if (
                    not isinstance(meta, dict)
                    or meta.get("tags") != tags
                    or meta.get("braces") != braces
                    or type(meta.get("newlines")) is not int
                    or meta.get("newlines") != text.count("\n")
                ):
                    raise PilotError(
                        f"mechanics entry {index} markup metadata mismatch"
                    )
        groups.add(group)
        parsed[key] = {
            "group": group,
            "role": role,
            "key": key,
            "source_text": source_text,
            "source_sha256": source_sha,
            "ru_text": ru_text,
        }
    if "group_count" in data and (
        type(data["group_count"]) is not int or data["group_count"] != len(groups)
    ):
        raise PilotError("mechanics dictionary group_count mismatch")
    return version, parsed, actual


def _inspect_client_database(path: Path, mechanics_entries=None) -> dict:
    uri = "file:" + _quote_uri_path(path) + "?mode=ro&immutable=1"
    try:
        con = sqlite3.connect(uri, uri=True)
    except sqlite3.Error as exc:
        raise PilotError(f"cannot open client SQLite database: {exc}") from exc
    try:
        try:
            integrity = con.execute("PRAGMA integrity_check").fetchall()
        except sqlite3.Error as exc:
            raise PilotError(f"client SQLite integrity check failed: {exc}") from exc
        if integrity != [("ok",)]:
            raise PilotError("client SQLite integrity_check failed")
        tables = {
            row[0]
            for row in con.execute("SELECT name FROM sqlite_master WHERE type='table'")
        }
        if "Loc" not in tables:
            raise PilotError("unsupported client schema: missing table Loc")
        columns = _table_columns(con, "Loc")
        missing = {"Key", "enUS"} - columns
        if missing:
            raise PilotError(
                "unsupported client schema: Loc lacks " + ", ".join(sorted(missing))
            )
        duplicate = con.execute(
            "SELECT 1 FROM Loc GROUP BY Key HAVING COUNT(*) > 1 LIMIT 1"
        ).fetchone()
        if duplicate is not None:
            raise PilotError("unsupported client schema: duplicate Loc keys")
        schema = con.execute(
            "SELECT type, name, tbl_name, sql FROM sqlite_master "
            "ORDER BY type, name, tbl_name"
        ).fetchall()
        row_count = con.execute("SELECT COUNT(*) FROM Loc").fetchone()[0]
        info = {"schema": schema, "row_count": row_count}
        if mechanics_entries is not None:
            updates = []
            for entry in sorted(mechanics_entries.values(), key=lambda item: item["key"]):
                row = con.execute(
                    "SELECT enUS FROM Loc WHERE Key = ?", (entry["key"],)
                ).fetchone()
                if row is None:
                    raise PilotError(
                        "mechanics key is missing from client database: " + entry["key"]
                    )
                value = row[0]
                if not isinstance(value, str):
                    raise PilotError(
                        "mechanics source value is not text: " + entry["key"]
                    )
                if (
                    value != entry["source_text"]
                    or hashlib.sha256(value.encode("utf-8")).hexdigest()
                    != entry["source_sha256"]
                ):
                    raise PilotError(
                        "mechanics source text or hash mismatch: " + entry["key"]
                    )
                updates.append((entry["key"], entry["ru_text"]))
            info["updates"] = updates
        return info
    except sqlite3.Error as exc:
        raise PilotError(f"client SQLite error: {exc}") from exc
    finally:
        con.close()


def _apply_mechanics_updates(temp_path: Path, updates) -> None:
    if not updates:
        return
    try:
        con = sqlite3.connect(str(temp_path))
    except sqlite3.Error as exc:
        raise PilotError(f"cannot open temporary client database: {exc}") from exc
    try:
        try:
            con.execute("BEGIN IMMEDIATE")
            for key, ru_text in updates:
                cursor = con.execute(
                    "UPDATE Loc SET enUS = ? WHERE Key = ?", (ru_text, key)
                )
                if cursor.rowcount != 1:
                    raise PilotError(f"client key {key} did not match exactly one row")
            con.commit()
        except BaseException:
            con.rollback()
            raise
    except sqlite3.Error as exc:
        raise PilotError(f"client SQLite update failed: {exc}") from exc
    finally:
        con.close()


def _classify_client(client_db: Path, manifest: dict, state_rec, pending_rec):
    if not client_db.exists():
        return "missing", None, None, None
    if not client_db.is_file():
        raise PilotError("client database path is not a regular file")
    digest, length = _file_identity(client_db)
    if digest == manifest["sha256"]:
        if length != manifest["length"]:
            raise PilotError("client database size does not match manifest Length")
        return "original", None, digest, length
    for record in (state_rec, pending_rec):
        if not record or not isinstance(record.get("client"), dict):
            continue
        client_record = record["client"]
        if (
            digest == client_record["installed_sha256"]
            and length == client_record["installed_length"]
        ):
            return "installed", client_record, digest, length
    return "unknown", None, digest, length


def _same_target(card_db: Path, client_db: Path) -> bool:
    try:
        if card_db.exists() and client_db.exists():
            return os.path.samefile(card_db, client_db)
    except OSError:
        pass
    return card_db.resolve(strict=False) == client_db.resolve(strict=False)


def _new_hidden_path(target: Path, label: str) -> Path:
    fd, name = tempfile.mkstemp(
        prefix=f".{target.name}.pilot-{label}-", dir=str(target.parent)
    )
    os.close(fd)
    path = Path(name)
    path.unlink()
    return path


def _create_rollback_snapshot(
    target: Path, rollback_path: Path, expected_sha: str, expected_length: int
) -> None:
    try:
        os.link(target, rollback_path)
    except OSError:
        shutil.copy2(target, rollback_path)
    if (
        rollback_path.is_symlink()
        or not rollback_path.is_file()
        or rollback_path.stat().st_size != expected_length
        or _sha256_file(rollback_path) != expected_sha
    ):
        raise PilotError("failed to create verified rollback snapshot")


def _verify_target_state(target: Path, expected) -> None:
    sha, length = expected
    if sha is None:
        if target.exists() or target.is_symlink():
            raise PilotError("target database changed before replacement")
        return
    if target.is_symlink() or not target.is_file():
        raise PilotError("target database changed before replacement")
    digest, current_length = _file_identity(target)
    if digest != sha or current_length != length:
        raise PilotError("target database changed before replacement")


def _journal_artifact_path(target: Path, raw_path, prefix: str) -> Path | None:
    if raw_path is None:
        return None
    if not isinstance(raw_path, str):
        raise PilotError("invalid pair journal artifact path")
    path = Path(raw_path)
    if (
        path.parent.resolve(strict=False) != target.parent.resolve(strict=False)
        or not path.name.startswith(prefix)
    ):
        raise PilotError("pair journal artifact path is outside the target directory")
    return path


def _cleanup_pair_journal_artifacts(doc: dict, card_target: Path, client_target: Path) -> None:
    for key, target in (("card", card_target), ("client", client_target)):
        entry = doc.get(key)
        if not isinstance(entry, dict):
            continue
        rollback = _journal_artifact_path(
            target, entry.get("rollback_path"), f".{target.name}.pilot-rollback-"
        )
        if rollback is not None:
            _unlink_quietly(rollback)
        temp_path = _journal_artifact_path(
            target, entry.get("temp_path"), f".{target.name}.tmp-"
        )
        if temp_path is not None:
            _unlink_quietly(temp_path)


def _validate_pair_journal(
    doc, card_target: Path, client_target: Path, card_manifest: dict, client_manifest: dict
):
    if not isinstance(doc, dict):
        raise PilotError("pair journal must be an object")
    if type(doc.get("schema_version")) is not int or doc["schema_version"] != 1:
        raise PilotError("unsupported pair journal schema_version")
    operation = doc.get("operation")
    if operation not in ("install", "restore"):
        raise PilotError("invalid pair journal operation")
    for key, target, manifest in (
        ("card", card_target, card_manifest),
        ("client", client_target, client_manifest),
    ):
        entry = doc.get(key)
        if not isinstance(entry, dict):
            raise PilotError("invalid pair journal target")
        if not isinstance(entry.get("target"), str):
            raise PilotError("invalid pair journal target path")
        if Path(entry["target"]).resolve(strict=False) != target.resolve(strict=False):
            raise PilotError(
                "pair journal belongs to other database paths; choose a separate --state-dir"
            )
        prev_sha = entry.get("previous_sha256")
        prev_len = entry.get("previous_length")
        new_sha = entry.get("new_sha256")
        new_len = entry.get("new_length")
        if prev_sha is None:
            if prev_len is not None:
                raise PilotError("invalid pair journal previous length")
        elif not isinstance(prev_sha, str) or not HEX64.fullmatch(prev_sha):
            raise PilotError("invalid pair journal previous hash")
        if prev_sha is not None and (type(prev_len) is not int or prev_len <= 0):
            raise PilotError("invalid pair journal previous length")
        if not isinstance(new_sha, str) or not HEX64.fullmatch(new_sha):
            raise PilotError("invalid pair journal new hash")
        if type(new_len) is not int or new_len <= 0:
            raise PilotError("invalid pair journal new length")
        _journal_artifact_path(
            target, entry.get("rollback_path"), f".{target.name}.pilot-rollback-"
        )
        temp_path = _journal_artifact_path(
            target, entry.get("temp_path"), f".{target.name}.tmp-"
        )
        if temp_path is None:
            raise PilotError("invalid pair journal temporary path")
    record = doc.get("state_record")
    if operation == "install":
        validated = _validate_record(
            record,
            database_name=card_target.name,
            manifest=card_manifest,
            pending=False,
            client_context=(client_target.name, client_manifest),
        )
        if validated is None or "client" not in validated:
            raise PilotError("pair journal lacks valid paired state record")
        if (
            validated["installed_sha256"] != doc["card"]["new_sha256"]
            or validated["client"]["installed_sha256"] != doc["client"]["new_sha256"]
        ):
            raise PilotError("pair journal state record hashes mismatch")
    elif record is not None:
        raise PilotError("restore pair journal must not contain a state record")
    return doc


def _recover_pair_journal(
    state_dir: Path,
    card_target: Path,
    client_target: Path,
    card_manifest: dict,
    client_manifest: dict,
    verify_targets=None,
):
    journal_path = state_dir / PAIR_JOURNAL_FILENAME
    if not state_dir.is_dir():
        return None
    if not journal_path.exists() and not journal_path.is_symlink():
        return None
    doc = _validate_pair_journal(
        _read_optional_json(journal_path, "pair journal"),
        card_target,
        client_target,
        card_manifest,
        client_manifest,
    )
    if _sidecar_paths(card_target) or _sidecar_paths(client_target):
        raise PilotError(
            "refusing pair recovery: SQLite sidecar present; journal and files left unchanged"
        )

    def current(target: Path):
        if target.is_symlink() or (target.exists() and not target.is_file()):
            raise PilotError("pair journal target is not a regular file")
        if not target.exists():
            return None, None
        return _file_identity(target)

    def matches_new(state, entry):
        return state[0] == entry["new_sha256"] and state[1] == entry["new_length"]

    def matches_prev(state, entry):
        if entry["previous_sha256"] is None:
            return state[0] is None
        return (
            state[0] == entry["previous_sha256"]
            and state[1] == entry["previous_length"]
        )

    def check_before_rollback(target: Path, state) -> None:
        if verify_targets is None:
            return
        verify_targets()
        _verify_target_state(target, state)
        _ensure_game_closed()
        _reject_sidecars(target)

    card_state = current(card_target)
    client_state = current(client_target)
    card_new = matches_new(card_state, doc["card"])
    client_new = matches_new(client_state, doc["client"])
    card_prev = matches_prev(card_state, doc["card"])
    client_prev = matches_prev(client_state, doc["client"])
    if card_new and client_new:
        if doc["operation"] == "install":
            _atomic_write_json(state_dir / STATE_FILENAME, doc["state_record"])
            _unlink_quietly(state_dir / PENDING_FILENAME)
        else:
            _unlink_quietly(state_dir / PENDING_FILENAME)
            _unlink_quietly(state_dir / STATE_FILENAME)
        _cleanup_pair_journal_artifacts(doc, card_target, client_target)
        _unlink_quietly(journal_path)
        return "completed"
    if card_prev and client_prev:
        _cleanup_pair_journal_artifacts(doc, card_target, client_target)
        _unlink_quietly(journal_path)
        return "rolled_back"
    blocked = False
    for state, entry, target, is_new, is_prev in (
        (card_state, doc["card"], card_target, card_new, card_prev),
        (client_state, doc["client"], client_target, client_new, client_prev),
    ):
        if is_prev:
            continue
        if not is_new:
            blocked = True
            continue
        if entry["previous_sha256"] is None:
            if target.is_symlink() or not target.is_file():
                raise PilotError("cannot roll back missing-target replacement")
            check_before_rollback(target, state)
            target.unlink()
        else:
            rollback_path = _journal_artifact_path(
                target,
                entry.get("rollback_path"),
                f".{target.name}.pilot-rollback-",
            )
            if (
                rollback_path is None
                or rollback_path.is_symlink()
                or not rollback_path.is_file()
                or rollback_path.stat().st_size != entry["previous_length"]
                or _sha256_file(rollback_path) != entry["previous_sha256"]
            ):
                raise PilotError(
                    "cannot roll back pair transaction: rollback snapshot missing or damaged"
                )
            check_before_rollback(target, state)
            os.replace(rollback_path, target)
    if blocked:
        raise PilotError(
            "cannot recover pair transaction: unexpected target content; journal and foreign files left unchanged"
        )
    _cleanup_pair_journal_artifacts(doc, card_target, client_target)
    _unlink_quietly(journal_path)
    return "rolled_back"


def _execute_pair_replacement(
    state_dir: Path,
    card_target: Path,
    client_target: Path,
    card_temp: Path,
    client_temp: Path,
    card_prev,
    client_prev,
    card_new,
    client_new,
    operation: str,
    state_record,
    card_manifest: dict,
    client_manifest: dict,
    verify_targets=None,
) -> None:
    journal_path = state_dir / PAIR_JOURNAL_FILENAME
    card_rollback = (
        _new_hidden_path(card_target, "rollback")
        if card_prev[0] is not None
        else None
    )
    client_rollback = (
        _new_hidden_path(client_target, "rollback")
        if client_prev[0] is not None
        else None
    )
    journal = {
        "schema_version": 1,
        "operation": operation,
        "state_record": state_record,
        "card": {
            "target": str(card_target.resolve(strict=False)),
            "previous_sha256": card_prev[0],
            "previous_length": card_prev[1],
            "new_sha256": card_new[0],
            "new_length": card_new[1],
            "rollback_path": str(card_rollback) if card_rollback else None,
            "temp_path": str(card_temp),
        },
        "client": {
            "target": str(client_target.resolve(strict=False)),
            "previous_sha256": client_prev[0],
            "previous_length": client_prev[1],
            "new_sha256": client_new[0],
            "new_length": client_new[1],
            "rollback_path": str(client_rollback) if client_rollback else None,
            "temp_path": str(client_temp),
        },
    }
    _atomic_write_json(journal_path, journal)
    try:
        if card_rollback is not None:
            _create_rollback_snapshot(
                card_target, card_rollback, card_prev[0], card_prev[1]
            )
        if client_rollback is not None:
            _create_rollback_snapshot(
                client_target, client_rollback, client_prev[0], client_prev[1]
            )
        if verify_targets is not None:
            verify_targets()
        _verify_target_state(card_target, card_prev)
        _verify_target_state(client_target, client_prev)
        _ensure_game_closed()
        _reject_sidecars(card_target)
        _reject_sidecars(client_target)
        os.replace(card_temp, card_target)
        if verify_targets is not None:
            verify_targets()
        _verify_target_state(card_target, card_new)
        _verify_target_state(client_target, client_prev)
        _ensure_game_closed()
        _reject_sidecars(card_target)
        _reject_sidecars(client_target)
        os.replace(client_temp, client_target)
    except BaseException as exc:
        try:
            _recover_pair_journal(
                state_dir,
                card_target,
                client_target,
                card_manifest,
                client_manifest,
                verify_targets,
            )
        except Exception as recover_exc:
            raise PilotError(
                f"pair replacement failed and automatic rollback failed: {recover_exc}"
            ) from exc
        raise
    if operation == "install":
        _atomic_write_json(state_dir / STATE_FILENAME, state_record)
        _unlink_quietly(state_dir / PENDING_FILENAME)
    else:
        _unlink_quietly(state_dir / PENDING_FILENAME)
        _unlink_quietly(state_dir / STATE_FILENAME)
    _cleanup_pair_journal_artifacts(journal, card_target, client_target)
    _unlink_quietly(journal_path)


def _make_arena_pair_args(args, allow_missing_target: bool) -> argparse.Namespace:
    card_db, card_manifest, _ = _resolve_arena_target(
        allow_missing_target, "Raw_CardDatabase_", PAIR_CARD_ORIGINAL_SHA256
    )
    client_db, client_manifest, _ = _resolve_arena_target(
        allow_missing_target, "Raw_ClientLocalization_", PAIR_CLIENT_ORIGINAL_SHA256
    )
    return argparse.Namespace(
        action=args.action,
        database=str(card_db),
        client_database=str(client_db),
        manifest=str(card_manifest),
        client_manifest=str(client_manifest),
        state_dir=str(Path(ARENA_STATE_ROOT) / PAIR_STATE_DIRNAME),
        package=args.package,
        sha256=args.sha256,
        mechanics=args.mechanics,
        mechanics_sha256=args.mechanics_sha256,
        arena_pair=True,
    )


def _pair_target_verifier(args, allow_missing_target: bool):
    """Return the check run right before each replacement in the real client."""
    if not getattr(args, "arena_pair", False):
        return None

    def verify() -> None:
        if _make_arena_pair_args(args, allow_missing_target) != args:
            raise PilotError("Arena pair targets or manifests changed before replacement")

    return verify


def _pinned_class(digest: str | None, original: str, result: str) -> str:
    if digest is None:
        return "missing"
    return {original: "original", result: "installed"}.get(digest, "unknown")


def _check_pinned_hash(label: str, actual: str | None, expected: str) -> None:
    if (actual or "").strip().lower() != expected:
        raise PilotError(f"{label} SHA-256 does not match the verified v4 pair")


def run_pair_install(args) -> dict:
    card_db = Path(args.database)
    client_db = Path(args.client_database)
    state_dir = Path(args.state_dir)
    card_manifest = _load_manifest(args.manifest, card_db.name)
    client_manifest = _load_client_manifest(args.manifest, client_db)
    arena = bool(getattr(args, "arena_pair", False))
    if arena:
        _check_state_write_paths(state_dir)
    else:
        _check_write_paths(card_db, state_dir, client_db)
    if _same_target(card_db, client_db):
        raise PilotError("card and client database paths must be different files")
    for target, label in ((card_db, "card database"), (client_db, "client database")):
        if target.is_symlink():
            raise PilotError(f"{label} path must not be a symlink")
        if not target.exists() or not target.is_file():
            raise PilotError(f"{label} file not found")
        _reject_sidecars(target)
    if state_dir.exists() and not state_dir.is_dir():
        raise PilotError("state directory path is not a directory")
    _ensure_game_closed()
    verify_targets = _pair_target_verifier(args, allow_missing_target=False)
    _recover_pair_journal(
        state_dir, card_db, client_db, card_manifest, client_manifest, verify_targets
    )
    package_version, card_entries, package_sha = _load_package(
        args.package, args.sha256, card_manifest
    )
    mechanics_version, mechanics_entries, mechanics_sha = _load_mechanics_dictionary(
        args.mechanics,
        args.mechanics_sha256,
        card_manifest,
        client_manifest,
        client_db.name,
    )
    client_context = (client_db.name, client_manifest)
    state_rec, pending_rec, state_errors, foreign_errors = _load_state(
        state_dir, card_db.name, card_manifest, client_context=client_context
    )
    if foreign_errors:
        raise PilotError(
            "state directory belongs to another database: "
            + "; ".join(foreign_errors)
            + "; choose a separate --state-dir"
        )
    card_backup = state_dir / BACKUP_FILENAME
    client_backup = state_dir / CLIENT_BACKUP_FILENAME
    card_backup_ok = _backup_is_valid(card_backup, card_manifest)
    client_backup_ok = _backup_is_valid(client_backup, client_manifest)
    if not card_backup_ok and _backup_occupied(card_backup):
        raise PilotError(
            "card original backup does not match its manifest or has sidecars; choose a separate --state-dir"
        )
    if not client_backup_ok and _backup_occupied(client_backup):
        raise PilotError(
            "client original backup does not match its manifest or has sidecars; choose a separate --state-dir"
        )
    card_class, _, card_digest, card_len = _classify(
        card_db, card_manifest, state_rec, pending_rec
    )
    client_class, _, client_digest, client_len = _classify_client(
        client_db, client_manifest, state_rec, pending_rec
    )
    if arena:
        card_class = _pinned_class(
            card_digest, PAIR_CARD_ORIGINAL_SHA256, PAIR_CARD_RESULT_SHA256
        )
        client_class = _pinned_class(
            client_digest, PAIR_CLIENT_ORIGINAL_SHA256, PAIR_CLIENT_RESULT_SHA256
        )
    if state_errors:
        raise _unknown_database_error(
            "state files are damaged; refusing to modify the databases or state",
            card_backup,
            card_manifest,
            state_errors,
        )
    if card_class not in ("original", "installed") or client_class not in (
        "original",
        "installed",
    ):
        raise PilotError(
            "active databases are neither official originals nor a recognized pair installation"
        )
    if card_class == "installed" and not card_backup_ok:
        raise PilotError("card original backup is missing or corrupted; refusing to reinstall")
    if client_class == "installed" and not client_backup_ok:
        raise PilotError("client original backup is missing or corrupted; refusing to reinstall")
    card_source = card_db if card_class == "original" else card_backup
    client_source = client_db if client_class == "original" else client_backup
    _check_space(
        card_db.parent,
        2 * card_manifest["length"] + SPACE_RESERVE,
        "card database directory",
    )
    _check_space(
        client_db.parent,
        2 * client_manifest["length"] + SPACE_RESERVE,
        "client database directory",
    )
    card_info = _inspect_database(card_source, load_content=True)
    card_updates, card_report = _plan_updates(card_entries, card_info)
    if not card_updates:
        raise PilotError("card package applied zero rows; refusing to install")
    client_info = _inspect_client_database(client_source, mechanics_entries)
    client_updates = client_info["updates"]
    if not client_updates:
        raise PilotError("mechanics dictionary applied zero rows; refusing to install")
    if arena and (
        len(card_updates) != len(card_entries)
        or len(client_updates) != len(mechanics_entries)
    ):
        raise PilotError("verified v4 pair must apply without skipped entries")
    if card_class == "original" and not card_backup_ok:
        _check_space(state_dir, card_manifest["length"] + SPACE_RESERVE, "state directory")
        state_dir.mkdir(parents=True, exist_ok=True)
        _atomic_copy_verified(
            card_db, card_backup, card_manifest["sha256"], card_manifest["length"]
        )
        if not _backup_is_valid(card_backup, card_manifest):
            raise PilotError("card original backup verification failed after creation")
    if client_class == "original" and not client_backup_ok:
        _check_space(state_dir, client_manifest["length"] + SPACE_RESERVE, "state directory")
        state_dir.mkdir(parents=True, exist_ok=True)
        _atomic_copy_verified(
            client_db,
            client_backup,
            client_manifest["sha256"],
            client_manifest["length"],
        )
        if not _backup_is_valid(client_backup, client_manifest):
            raise PilotError("client original backup verification failed after creation")
    state_dir.mkdir(parents=True, exist_ok=True)
    card_mode = stat.S_IMODE(card_db.stat().st_mode)
    client_mode = stat.S_IMODE(client_db.stat().st_mode)
    card_temp = None
    client_temp = None
    try:
        card_temp = _copy_to_temp(card_source, card_db.parent, "." + card_db.name + ".tmp-")
        if (
            card_temp.stat().st_size != card_manifest["length"]
            or _sha256_file(card_temp) != card_manifest["sha256"]
        ):
            raise PilotError(
                "temporary card copy does not match the verified original; refusing to edit it"
            )
        _apply_updates(card_temp, card_updates)
        temp_card_info = _inspect_database(card_temp, load_content=False)
        if (
            temp_card_info["schema"] != card_info["schema"]
            or temp_card_info["row_count"] != card_info["row_count"]
        ):
            raise PilotError("card database schema or row count changed during installation")
        _no_temp_sidecars(card_temp)
        card_result_hash = _sha256_file(card_temp)
        card_result_length = card_temp.stat().st_size
        os.chmod(card_temp, card_mode)
        with open(card_temp, "rb") as handle:
            os.fsync(handle.fileno())

        client_temp = _copy_to_temp(
            client_source, client_db.parent, "." + client_db.name + ".tmp-"
        )
        if (
            client_temp.stat().st_size != client_manifest["length"]
            or _sha256_file(client_temp) != client_manifest["sha256"]
        ):
            raise PilotError(
                "temporary client copy does not match the verified original; refusing to edit it"
            )
        _apply_mechanics_updates(client_temp, client_updates)
        temp_client_info = _inspect_client_database(client_temp, None)
        if (
            temp_client_info["schema"] != client_info["schema"]
            or temp_client_info["row_count"] != client_info["row_count"]
        ):
            raise PilotError("client database schema or row count changed during installation")
        _no_temp_sidecars(client_temp)
        client_result_hash = _sha256_file(client_temp)
        client_result_length = client_temp.stat().st_size
        if arena:
            _check_pinned_hash("card result", card_result_hash, PAIR_CARD_RESULT_SHA256)
            _check_pinned_hash(
                "client result", client_result_hash, PAIR_CLIENT_RESULT_SHA256
            )
        os.chmod(client_temp, client_mode)
        with open(client_temp, "rb") as handle:
            os.fsync(handle.fileno())

        installed_at = (
            datetime.datetime.now(datetime.timezone.utc)
            .replace(microsecond=0)
            .isoformat()
        )
        client_report = {
            "dictionary_version": mechanics_version,
            "mechanics_sha256": mechanics_sha,
            "applied_entries": len(client_updates),
            "total_keys": client_info["row_count"],
        }
        record = {
            "schema_version": STATE_SCHEMA_VERSION,
            "database_name": card_db.name,
            "source_db_sha256": card_manifest["sha256"],
            "source_db_length": card_manifest["length"],
            "installed_sha256": card_result_hash,
            "installed_length": card_result_length,
            "package_sha256": package_sha,
            "package_version": package_version,
            "backup_file": BACKUP_FILENAME,
            "backup_sha256": card_manifest["sha256"],
            "installed_at": installed_at,
            "report": card_report,
            "client": {
                "database_name": client_db.name,
                "source_db_sha256": client_manifest["sha256"],
                "source_db_length": client_manifest["length"],
                "installed_sha256": client_result_hash,
                "installed_length": client_result_length,
                "mechanics_sha256": mechanics_sha,
                "dictionary_version": mechanics_version,
                "backup_file": CLIENT_BACKUP_FILENAME,
                "backup_sha256": client_manifest["sha256"],
                "installed_at": installed_at,
                "report": client_report,
            },
        }
        _execute_pair_replacement(
            state_dir,
            card_db,
            client_db,
            card_temp,
            client_temp,
            (card_digest, card_len),
            (client_digest, client_len),
            (card_result_hash, card_result_length),
            (client_result_hash, client_result_length),
            "install",
            record,
            card_manifest,
            client_manifest,
            verify_targets,
        )
        return {
            "action": "install",
            "pair": True,
            "result": "installed",
            "installed_sha256": card_result_hash,
            "package_version": package_version,
            "package_sha256": package_sha,
            "report": card_report,
            "client": {
                "result": "installed",
                "installed_sha256": client_result_hash,
                "dictionary_version": mechanics_version,
                "mechanics_sha256": mechanics_sha,
                "report": client_report,
            },
        }
    finally:
        _cleanup_temp(card_temp)
        _cleanup_temp(client_temp)


def run_pair_restore(args) -> dict:
    card_db = Path(args.database)
    client_db = Path(args.client_database)
    state_dir = Path(args.state_dir)
    card_manifest = _load_manifest(args.manifest, card_db.name)
    client_manifest = _load_client_manifest(args.manifest, client_db)
    arena = bool(getattr(args, "arena_pair", False))
    if arena:
        _check_state_write_paths(state_dir)
    else:
        _check_write_paths(card_db, state_dir, client_db)
    if _same_target(card_db, client_db):
        raise PilotError("card and client database paths must be different files")
    for target, label in ((card_db, "card database"), (client_db, "client database")):
        if target.is_symlink():
            raise PilotError(f"{label} path must not be a symlink")
        if target.exists() and not target.is_file():
            raise PilotError(f"{label} path is not a regular file")
        _reject_sidecars(target)
    _ensure_game_closed()
    verify_targets = _pair_target_verifier(args, allow_missing_target=True)
    journal_damaged = False
    try:
        _recover_pair_journal(
            state_dir, card_db, client_db, card_manifest, client_manifest, verify_targets
        )
    except PilotError as exc:
        if not arena:
            raise
        # Pinned hashes and verified backups still identify a safe restore.
        _reject_sidecars(card_db)
        _reject_sidecars(client_db)
        journal_damaged = True
        print(f"warning: pair journal was not recovered: {exc}", file=sys.stderr)
    client_context = (client_db.name, client_manifest)
    state_rec, pending_rec, state_errors, foreign_errors = _load_state(
        state_dir, card_db.name, card_manifest, client_context=client_context
    )
    if arena:
        state_errors, foreign_errors = state_errors + foreign_errors, []
    if foreign_errors:
        raise PilotError(
            "state directory belongs to another database: "
            + "; ".join(foreign_errors)
            + "; choose a separate --state-dir"
        )
    card_backup = state_dir / BACKUP_FILENAME
    client_backup = state_dir / CLIENT_BACKUP_FILENAME
    card_backup_ok = _backup_is_valid(card_backup, card_manifest)
    client_backup_ok = _backup_is_valid(client_backup, client_manifest)
    if not card_backup_ok and _backup_occupied(card_backup):
        raise PilotError(
            "card original backup does not match its manifest or has sidecars; choose a separate --state-dir"
        )
    if not client_backup_ok and _backup_occupied(client_backup):
        raise PilotError(
            "client original backup does not match its manifest or has sidecars; choose a separate --state-dir"
        )
    card_class, _, card_digest, card_len = _classify(
        card_db, card_manifest, state_rec, pending_rec
    )
    client_class, _, client_digest, client_len = _classify_client(
        client_db, client_manifest, state_rec, pending_rec
    )
    if arena:
        card_class = _pinned_class(
            card_digest, PAIR_CARD_ORIGINAL_SHA256, PAIR_CARD_RESULT_SHA256
        )
        client_class = _pinned_class(
            client_digest, PAIR_CLIENT_ORIGINAL_SHA256, PAIR_CLIENT_RESULT_SHA256
        )
    if journal_damaged and card_class == client_class == "original":
        _unlink_quietly(state_dir / PAIR_JOURNAL_FILENAME)
    if state_errors:
        if card_class in ("original", "missing") and client_class in (
            "original",
            "missing",
        ):
            if card_class == "original" and client_class == "original":
                if state_dir.is_dir():
                    for damaged in (
                        state_dir / PENDING_FILENAME,
                        state_dir / STATE_FILENAME,
                    ):
                        if damaged.is_symlink() or damaged.is_file():
                            _unlink_quietly(damaged)
                return {
                    "action": "restore",
                    "pair": True,
                    "result": "already_original",
                    "restored_sha256": card_manifest["sha256"],
                    "client_restored_sha256": client_manifest["sha256"],
                    "warning": "removed damaged state files: " + "; ".join(state_errors),
                }
        elif not arena:
            raise _unknown_database_error(
                "state files are damaged; refusing to overwrite the active databases",
                card_backup,
                card_manifest,
                state_errors,
            )
    if card_class not in ("original", "installed", "missing") or client_class not in (
        "original",
        "installed",
        "missing",
    ):
        raise PilotError(
            "active databases are not recognized; refusing to overwrite them"
        )
    if card_class == "original" and client_class == "original":
        if state_dir.is_dir():
            _unlink_quietly(state_dir / PENDING_FILENAME)
            _unlink_quietly(state_dir / STATE_FILENAME)
        return {
            "action": "restore",
            "pair": True,
            "result": "already_original",
            "restored_sha256": card_manifest["sha256"],
            "client_restored_sha256": client_manifest["sha256"],
        }
    if card_class != "original":
        if not card_backup_ok:
            raise PilotError(
                "card original backup is missing or corrupted; refusing to change databases"
            )
        try:
            _inspect_database(card_backup, load_content=False)
        except PilotError as exc:
            raise PilotError(f"card original backup is invalid: {exc}") from exc
    if client_class != "original":
        if not client_backup_ok:
            raise PilotError(
                "client original backup is missing or corrupted; refusing to change databases"
            )
        try:
            _inspect_client_database(client_backup, None)
        except PilotError as exc:
            raise PilotError(f"client original backup is invalid: {exc}") from exc
    card_source = card_db if card_class == "original" else card_backup
    client_source = client_db if client_class == "original" else client_backup
    _check_space(
        card_db.parent,
        2 * card_manifest["length"] + SPACE_RESERVE,
        "card database directory",
    )
    _check_space(
        client_db.parent,
        2 * client_manifest["length"] + SPACE_RESERVE,
        "client database directory",
    )
    card_mode = stat.S_IMODE(
        (card_db if card_db.exists() else card_source).stat().st_mode
    )
    client_mode = stat.S_IMODE(
        (client_db if client_db.exists() else client_source).stat().st_mode
    )
    card_temp = None
    client_temp = None
    try:
        card_temp = _copy_to_temp(card_source, card_db.parent, "." + card_db.name + ".tmp-")
        if (
            card_temp.stat().st_size != card_manifest["length"]
            or _sha256_file(card_temp) != card_manifest["sha256"]
        ):
            raise PilotError("restored card copy verification failed")
        _no_temp_sidecars(card_temp)
        os.chmod(card_temp, card_mode)
        with open(card_temp, "rb") as handle:
            os.fsync(handle.fileno())
        client_temp = _copy_to_temp(
            client_source, client_db.parent, "." + client_db.name + ".tmp-"
        )
        if (
            client_temp.stat().st_size != client_manifest["length"]
            or _sha256_file(client_temp) != client_manifest["sha256"]
        ):
            raise PilotError("restored client copy verification failed")
        _no_temp_sidecars(client_temp)
        os.chmod(client_temp, client_mode)
        with open(client_temp, "rb") as handle:
            os.fsync(handle.fileno())
        _execute_pair_replacement(
            state_dir,
            card_db,
            client_db,
            card_temp,
            client_temp,
            (card_digest, card_len),
            (client_digest, client_len),
            (card_manifest["sha256"], card_manifest["length"]),
            (client_manifest["sha256"], client_manifest["length"]),
            "restore",
            None,
            card_manifest,
            client_manifest,
            verify_targets,
        )
        return {
            "action": "restore",
            "pair": True,
            "result": "restored",
            "restored_sha256": card_manifest["sha256"],
            "client_restored_sha256": client_manifest["sha256"],
        }
    finally:
        _cleanup_temp(card_temp)
        _cleanup_temp(client_temp)


def run_pair_status(args) -> dict:
    card_db = Path(args.database)
    client_db = Path(args.client_database)
    state_dir = Path(args.state_dir)
    card_manifest = _load_manifest(args.manifest, card_db.name)
    client_manifest = _load_client_manifest(args.manifest, client_db)
    client_context = (client_db.name, client_manifest)
    state_rec, pending_rec, state_errors, foreign_errors = _load_state(
        state_dir, card_db.name, card_manifest, client_context=client_context
    )
    card_class, card_rec, card_digest, _ = _classify(
        card_db, card_manifest, state_rec, pending_rec
    )
    client_class, client_rec, client_digest, _ = _classify_client(
        client_db, client_manifest, state_rec, pending_rec
    )
    if getattr(args, "arena_pair", False):
        card_class = _pinned_class(
            card_digest, PAIR_CARD_ORIGINAL_SHA256, PAIR_CARD_RESULT_SHA256
        )
        client_class = _pinned_class(
            client_digest, PAIR_CLIENT_ORIGINAL_SHA256, PAIR_CLIENT_RESULT_SHA256
        )
    card_backup = state_dir / BACKUP_FILENAME
    client_backup = state_dir / CLIENT_BACKUP_FILENAME
    journal_path = state_dir / PAIR_JOURNAL_FILENAME
    result = {
        "action": "status",
        "pair": True,
        "state": card_class,
        "client_state": client_class,
        "database_sha256": card_digest,
        "client_database_sha256": client_digest,
        "game_running": is_game_running(),
        "card_backup_valid": _backup_is_valid(card_backup, card_manifest),
        "client_backup_valid": _backup_is_valid(client_backup, client_manifest),
        "interrupted_pair_transaction": bool(
            journal_path.exists() or journal_path.is_symlink()
        ),
    }
    if foreign_errors or state_errors:
        result["state_error"] = "; ".join(foreign_errors or state_errors)
    if card_class == "installed" and card_rec is not None:
        result["installed_sha256"] = card_rec["installed_sha256"]
        result["package_version"] = card_rec["package_version"]
    if client_class == "installed" and client_rec is not None:
        result["client"] = {
            "installed_sha256": client_rec["installed_sha256"],
            "dictionary_version": client_rec["dictionary_version"],
            "mechanics_sha256": client_rec["mechanics_sha256"],
        }
    return result


def run_arena_pair_status(args) -> dict:
    result = run_pair_status(_make_arena_pair_args(args, allow_missing_target=True))
    result["arena"] = True
    return result


def run_arena_pair_install(args) -> dict:
    _ensure_game_closed()
    _check_pinned_hash("package", args.sha256, PAIR_PACKAGE_SHA256)
    _check_pinned_hash("mechanics", args.mechanics_sha256, PAIR_MECHANICS_SHA256)
    _ensure_english_client_language()
    result = run_pair_install(_make_arena_pair_args(args, allow_missing_target=False))
    result["arena"] = True
    return result


def run_arena_pair_restore(args) -> dict:
    _ensure_game_closed()
    result = run_pair_restore(_make_arena_pair_args(args, allow_missing_target=True))
    result["arena"] = True
    return result


def _print_json(data: dict) -> None:
    print(json.dumps(data, ensure_ascii=False, indent=2, sort_keys=True))


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(prog="install_pilot.py")
    parser.add_argument("action", choices=("status", "install", "restore"))
    arena_mode = parser.add_mutually_exclusive_group()
    arena_mode.add_argument("--arena", action="store_true")
    arena_mode.add_argument(
        "--arena-pair",
        action="store_true",
        help="installed Arena: only the verified v4 full + mechanics-3 pair",
    )
    parser.add_argument("--database")
    parser.add_argument("--manifest")
    parser.add_argument("--state-dir")
    parser.add_argument("--package")
    parser.add_argument("--sha256")
    parser.add_argument("--client-database")
    parser.add_argument("--mechanics")
    parser.add_argument("--mechanics-sha256")
    args = parser.parse_args(argv)
    if args.arena_pair:
        if args.database or args.manifest or args.state_dir or args.client_database:
            parser.error(
                "--arena-pair cannot be combined with --database, --manifest, "
                "--state-dir or --client-database"
            )
        inputs = (args.package, args.sha256, args.mechanics, args.mechanics_sha256)
        if args.action == "install":
            if not all(inputs):
                parser.error(
                    "install requires --package, --sha256, --mechanics and --mechanics-sha256"
                )
        elif any(inputs):
            parser.error("package and mechanics options are only valid for install")
    elif args.arena:
        if args.database or args.manifest or args.state_dir:
            parser.error("--arena cannot be combined with --database, --manifest or --state-dir")
        if args.client_database or args.mechanics or args.mechanics_sha256:
            parser.error("--arena cannot be combined with paired client copy options")
        if args.action == "install":
            if not args.package or not args.sha256:
                parser.error("install requires --package and --sha256")
        elif args.package or args.sha256:
            parser.error("--package and --sha256 are only valid for install")
    else:
        if not args.database or not args.manifest or not args.state_dir:
            parser.error("manual mode requires --database, --manifest and --state-dir")
        if args.action == "install":
            if not args.package or not args.sha256:
                parser.error("install requires --package and --sha256")
        if args.client_database:
            if args.action == "install":
                if not args.mechanics or not args.mechanics_sha256:
                    parser.error(
                        "paired install requires --mechanics and --mechanics-sha256"
                    )
            elif args.action == "restore":
                if args.mechanics or args.mechanics_sha256:
                    parser.error(
                        "restore accepts only --client-database, not --mechanics/--mechanics-sha256"
                    )
                if args.package or args.sha256:
                    parser.error(
                        "restore accepts only --client-database, not --package/--sha256"
                    )
            elif args.mechanics or args.mechanics_sha256 or args.package or args.sha256:
                parser.error("paired status accepts only --client-database")
        elif args.mechanics or args.mechanics_sha256:
            parser.error("--mechanics and --mechanics-sha256 require --client-database")
    try:
        if args.arena_pair:
            if args.action == "status":
                result = run_arena_pair_status(args)
            elif args.action == "install":
                result = run_arena_pair_install(args)
            else:
                result = run_arena_pair_restore(args)
        elif args.arena:
            if args.action == "status":
                result = run_arena_status(args)
            elif args.action == "install":
                result = run_arena_install(args)
            else:
                result = run_arena_restore(args)
        elif args.client_database:
            if args.action == "status":
                result = run_pair_status(args)
            elif args.action == "install":
                result = run_pair_install(args)
            else:
                result = run_pair_restore(args)
        elif args.action == "status":
            result = run_status(args)
        elif args.action == "install":
            result = run_install(args)
        else:
            result = run_restore(args)
    except (PilotError, sqlite3.Error, OSError, ValueError) as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        print("error: interrupted", file=sys.stderr)
        return 130
    _print_json(result)
    return 0


if __name__ == "__main__":
    sys.exit(main())
