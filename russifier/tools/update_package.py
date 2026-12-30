#!/usr/bin/env python3
"""Make the next package.db: the previous package plus a list of corrected card texts."""

from __future__ import annotations

import argparse
import contextlib
import json
import os
import shutil
import sqlite3
import tempfile
from pathlib import Path

TABLE = '"card.Localizations_enUS"'


def update(previous: Path, changes: Path, output: Path) -> int:
    data = json.loads(Path(changes).read_text(encoding="utf-8"))
    output = Path(output)
    if output.exists():
        raise ValueError(f"output already exists: {output}")
    fd, name = tempfile.mkstemp(prefix=output.name + ".", suffix=".tmp", dir=output.parent)
    os.close(fd)
    temp = Path(name)
    try:
        shutil.copyfile(previous, temp)
        with contextlib.closing(sqlite3.connect(temp)) as db:
            with db:
                version = db.execute("SELECT value FROM meta WHERE key = 'version'").fetchone()[0]
                if version != data["from_version"]:
                    raise ValueError(f"package version {version}, expected {data['from_version']}")
                for item in data["updates"]:
                    cursor = db.execute(
                        f"UPDATE {TABLE} SET Loc = ? WHERE LocId = ? AND Formatted = ? AND Loc = ?",
                        (item["new"], item["loc_id"], item["formatted"], item["old"]),
                    )
                    if cursor.rowcount != 1:
                        raise ValueError(f"text differs: {item['loc_id']}/{item['formatted']}")
                db.execute("UPDATE meta SET value = ? WHERE key = 'version'", (data["version"],))
            db.execute("VACUUM")
        os.replace(temp, output)
    finally:
        temp.unlink(missing_ok=True)
    return len(data["updates"])


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("previous", type=Path)
    parser.add_argument("changes", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    print(f"updated {update(args.previous, args.changes, args.output)} texts")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
