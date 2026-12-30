import json
import sqlite3
import sys
import tempfile
import unittest
from contextlib import closing
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from update_package import update


class UpdatePackageTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        self.previous = self.folder / "old.db"
        with closing(sqlite3.connect(self.previous)) as db, db:
            db.execute("CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT)")
            db.execute("INSERT INTO meta VALUES ('version', '1.1')")
            db.execute('CREATE TABLE "card.Localizations_enUS"(LocId INT, Formatted INT, Loc TEXT)')
            db.executemany(
                'INSERT INTO "card.Localizations_enUS" VALUES (?, ?, ?)',
                [(1, 1, "старый"), (1, 3, "English"), (2, 1, "другой")],
            )

    def run_update(self, **item):
        changes = self.folder / "changes.json"
        update_item = {"loc_id": 1, "formatted": 1, "old": "старый", "new": "новый", **item}
        changes.write_text(
            json.dumps({"from_version": "1.1", "version": "1.2", "updates": [update_item]}),
            encoding="utf-8",
        )
        output = self.folder / "new.db"
        update(self.previous, changes, output)
        with closing(sqlite3.connect(output)) as db:
            rows = db.execute('SELECT * FROM "card.Localizations_enUS" ORDER BY 1, 2').fetchall()
            return rows, db.execute("SELECT value FROM meta").fetchone()[0]

    def test_changes_only_the_listed_text_and_the_version(self):
        self.assertEqual(
            self.run_update(),
            ([(1, 1, "новый"), (1, 3, "English"), (2, 1, "другой")], "1.2"),
        )

    def test_refuses_a_package_with_another_text(self):
        with self.assertRaisesRegex(ValueError, "text differs: 1/1"):
            self.run_update(old="не тот")
        self.assertEqual(sorted(p.name for p in self.folder.iterdir()), ["changes.json", "old.db"])


if __name__ == "__main__":
    unittest.main()
