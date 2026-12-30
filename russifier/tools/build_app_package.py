#!/usr/bin/env python3
"""Build the flat package.db for the Rust app from original and result pairs."""

from __future__ import annotations

import argparse
import contextlib
import hashlib
import os
import re
import sqlite3
import sys
import tempfile
from pathlib import Path


def _quote(name: str) -> str:
    return '"' + name.replace('"', '""') + '"'


def _sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def _open(path: Path) -> sqlite3.Connection:
    uri = "file:" + str(path).replace("?", "%3f").replace("#", "%23") + "?mode=ro&immutable=1"
    return sqlite3.connect(uri, uri=True)


def _tables(con: sqlite3.Connection) -> dict[str, str]:
    rows = con.execute(
        "SELECT name, sql FROM sqlite_master "
        "WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name"
    ).fetchall()
    return {name: sql for name, sql in rows}


def _schema(con: sqlite3.Connection) -> list[tuple]:
    return con.execute(
        "SELECT type, name, tbl_name, sql FROM sqlite_master "
        "WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name"
    ).fetchall()


def _columns(con: sqlite3.Connection, table: str) -> list[tuple]:
    return con.execute(f"PRAGMA table_info({_quote(table)})").fetchall()


def _primary_key(columns: list[tuple]) -> list[str]:
    return [name for _, name, _, _, _, pk in sorted(columns, key=lambda row: row[5]) if pk]


def _replace_table_name(sql: str, table: str, new_name: str) -> str:
    pattern = re.compile(
        r"(?is)^\s*CREATE\s+TABLE\s+(?:IF\s+NOT\s+EXISTS\s+)?"
        r'("(?:[^"]|"")*"|\[[^\]]*\]|`[^`]*`|[^\s(]+)'
    )
    match = pattern.match(sql)
    if match is None:
        raise ValueError(f"cannot read CREATE TABLE for {table}")
    return sql[: match.start(1)] + _quote(new_name) + sql[match.end(1) :]


def _rows(con: sqlite3.Connection, table: str, pk: list[str]) -> dict[tuple, tuple]:
    columns = [row[1] for row in _columns(con, table)]
    positions = [columns.index(name) for name in pk]
    result = {}
    for row in con.execute(f"SELECT * FROM {_quote(table)}"):
        key = tuple(row[index] for index in positions)
        if key in result:
            raise ValueError(f"duplicate primary key {key!r} in {table}")
        result[key] = row
    return result


def _differences(
    label: str,
    original: sqlite3.Connection,
    result: sqlite3.Connection,
) -> list[tuple[str, str, list[tuple], list[tuple]]]:
    """Return (package table, CREATE SQL, columns, rows) for one side."""
    original_schema = _schema(original)
    result_schema = _schema(result)
    original_tables = _tables(original)
    result_tables = _tables(result)

    unknown = sorted(set(result_tables) - set(original_tables))
    if unknown:
        raise ValueError(f"{label}: unknown table in result: {unknown[0]}")
    missing = sorted(set(original_tables) - set(result_tables))
    if missing:
        raise ValueError(f"{label}: schema differs: missing table {missing[0]}")
    if original_schema != result_schema:
        raise ValueError(f"{label}: schema differs")

    output = []
    for table in sorted(original_tables):
        columns = _columns(original, table)
        pk = _primary_key(columns)
        if not pk:
            raise ValueError(f"{label}.{table}: table has no primary key")
        old_rows = _rows(original, table, pk)
        new_rows = _rows(result, table, pk)
        for key in old_rows:
            if key not in new_rows:
                raise ValueError(
                    f"{label}.{table}: row deleted for primary key {key!r}"
                )
        changed = [
            new_rows[key]
            for key in sorted(new_rows, key=lambda value: tuple(
                (item is None, str(item)) if isinstance(item, str) else (item is None, item)
                for item in value
            ))
            if key not in old_rows or old_rows[key] != new_rows[key]
        ]
        if not changed:
            continue
        package_table = f"{label}.{table}"
        sql = _replace_table_name(original_tables[table], table, package_table)
        output.append((package_table, sql, columns, changed))
    return output


def build_package(
    card_original: Path,
    client_original: Path,
    card_result: Path,
    client_result: Path,
    version: str,
    output: Path,
) -> dict[str, int]:
    card_original = Path(card_original)
    client_original = Path(client_original)
    card_result = Path(card_result)
    client_result = Path(client_result)
    output = Path(output)

    with contextlib.closing(_open(card_original)) as card_orig_con, \
         contextlib.closing(_open(client_original)) as client_orig_con, \
         contextlib.closing(_open(card_result)) as card_res_con, \
         contextlib.closing(_open(client_result)) as client_res_con:
        card_changes = _differences("card", card_orig_con, card_res_con)
        client_changes = _differences("client", client_orig_con, client_res_con)

    meta = [
        ("version", str(version)),
        ("card_sha256", _sha256(card_original)),
        ("card_length", str(card_original.stat().st_size)),
        ("client_sha256", _sha256(client_original)),
        ("client_length", str(client_original.stat().st_size)),
    ]

    output.parent.mkdir(parents=True, exist_ok=True)
    fd, temp_name = tempfile.mkstemp(prefix=output.name + ".", suffix=".tmp", dir=output.parent)
    os.close(fd)
    temp_path = Path(temp_name)
    counts: dict[str, int] = {}
    try:
        con = sqlite3.connect(temp_path)
        try:
            with con:
                con.execute("CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT)")
                con.executemany("INSERT INTO meta(key, value) VALUES (?, ?)", meta)
                for table, sql, columns, rows in card_changes + client_changes:
                    con.execute(sql)
                    names = ", ".join(_quote(row[1]) for row in columns)
                    marks = ", ".join("?" for _ in columns)
                    con.executemany(
                        f"INSERT INTO {_quote(table)} ({names}) VALUES ({marks})",
                        rows,
                    )
                    counts[table] = len(rows)
        finally:
            con.close()
        os.replace(temp_path, output)
    except Exception:
        try:
            temp_path.unlink()
        except FileNotFoundError:
            pass
        raise
    return counts


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("card_original", type=Path)
    parser.add_argument("client_original", type=Path)
    parser.add_argument("card_result", type=Path)
    parser.add_argument("client_result", type=Path)
    parser.add_argument("version")
    parser.add_argument("output", type=Path)
    args = parser.parse_args(argv)
    try:
        counts = build_package(
            args.card_original,
            args.client_original,
            args.card_result,
            args.client_result,
            args.version,
            args.output,
        )
    except (ValueError, sqlite3.Error, OSError) as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1
    print(f"written {args.output}: {len(counts)} tables, {sum(counts.values())} rows")
    for table in sorted(counts):
        print(f"  {table}: {counts[table]}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
