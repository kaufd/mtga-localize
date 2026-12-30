import hashlib
import sqlite3
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
import build_app_package  # noqa: E402


def make_db(path, script, rows):
    con = sqlite3.connect(path)
    with con:
        con.executescript(script)
        for statement, values in rows:
            con.executemany(statement, values)
    con.close()


class BuildAppPackageTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.card_o = self.root / "card-original.db"
        self.client_o = self.root / "client-original.db"
        self.card_r = self.root / "card-result.db"
        self.client_r = self.root / "client-result.db"
        make_db(self.card_o, """
            CREATE TABLE Cards(GrpId INT PRIMARY KEY, Name TEXT NOT NULL);
            CREATE TABLE Texts(LocId INT, Formatted INT, Loc TEXT, PRIMARY KEY(LocId, Formatted));
            CREATE TABLE Same(Id INT PRIMARY KEY, Value TEXT);
        """, [
            ("INSERT INTO Cards VALUES (?, ?)", [(1, "A"), (2, "B")]),
            ("INSERT INTO Texts VALUES (?, ?, ?)", [(10, 1, "old"), (10, 2, "keep")]),
            ("INSERT INTO Same VALUES (?, ?)", [(99, "same")]),
        ])
        make_db(self.card_r, """
            CREATE TABLE Cards(GrpId INT PRIMARY KEY, Name TEXT NOT NULL);
            CREATE TABLE Texts(LocId INT, Formatted INT, Loc TEXT, PRIMARY KEY(LocId, Formatted));
            CREATE TABLE Same(Id INT PRIMARY KEY, Value TEXT);
        """, [
            ("INSERT INTO Cards VALUES (?, ?)", [(1, "A2"), (2, "B"), (3, "C")]),
            ("INSERT INTO Texts VALUES (?, ?, ?)", [(10, 1, "new"), (10, 2, "keep"), (11, 1, "added")]),
            ("INSERT INTO Same VALUES (?, ?)", [(99, "same")]),
        ])
        make_db(self.client_o, """
            CREATE TABLE Loc(Key TEXT PRIMARY KEY, enUS TEXT);
        """, [("INSERT INTO Loc VALUES (?, ?)", [("one", "Old"), ("two", "Same")])])
        make_db(self.client_r, """
            CREATE TABLE Loc(Key TEXT PRIMARY KEY, enUS TEXT);
        """, [("INSERT INTO Loc VALUES (?, ?)", [("one", "New"), ("two", "Same"), ("three", "More")])])
        self.output = self.root / "package.db"

    def build(self, output=None, card_o=None, card_r=None):
        return build_app_package.build_package(
            card_o or self.card_o, self.client_o, card_r or self.card_r,
            self.client_r, "test-1", output or self.output,
        )

    def test_package_contains_meta_and_only_changed_rows(self):
        counts = self.build()
        self.assertEqual(counts, {"card.Cards": 2, "card.Texts": 2, "client.Loc": 2})
        con = sqlite3.connect(self.output)
        meta = dict(con.execute("SELECT key, value FROM meta"))
        self.assertEqual(meta, {
            "version": "test-1",
            "card_sha256": hashlib.sha256(self.card_o.read_bytes()).hexdigest(),
            "card_length": str(self.card_o.stat().st_size),
            "client_sha256": hashlib.sha256(self.client_o.read_bytes()).hexdigest(),
            "client_length": str(self.client_o.stat().st_size),
        })
        tables = {r[0] for r in con.execute(
            "SELECT name FROM sqlite_master WHERE type='table' AND name != 'meta'"
        )}
        self.assertEqual(tables, {"card.Cards", "card.Texts", "client.Loc"})
        self.assertEqual(set(con.execute('SELECT * FROM "card.Cards"')), {(1, "A2"), (3, "C")})
        self.assertEqual(set(con.execute('SELECT * FROM "card.Texts"')), {(10, 1, "new"), (11, 1, "added")})
        self.assertEqual(set(con.execute('SELECT * FROM "client.Loc"')), {("one", "New"), ("three", "More")})
        self.assertEqual([r[1] for r in con.execute('PRAGMA table_info("card.Texts")')],
                         ["LocId", "Formatted", "Loc"])
        pk = [r[1] for r in con.execute('PRAGMA table_info("card.Texts")') if r[5]]
        self.assertEqual(pk, ["LocId", "Formatted"])
        con.close()

    def test_result_is_deterministic(self):
        self.build()
        second = self.root / "second.db"
        self.build(output=second)
        self.assertEqual(self.output.read_bytes(), second.read_bytes())

    def test_refuses_deleted_row(self):
        deleted = self.root / "deleted.db"
        make_db(deleted, """
            CREATE TABLE Cards(GrpId INT PRIMARY KEY, Name TEXT NOT NULL);
            CREATE TABLE Texts(LocId INT, Formatted INT, Loc TEXT, PRIMARY KEY(LocId, Formatted));
            CREATE TABLE Same(Id INT PRIMARY KEY, Value TEXT);
        """, [
            ("INSERT INTO Cards VALUES (?, ?)", [(1, "A2")]),
            ("INSERT INTO Texts VALUES (?, ?, ?)", [(10, 1, "new"), (10, 2, "keep")]),
            ("INSERT INTO Same VALUES (?, ?)", [(99, "same")]),
        ])
        with self.assertRaisesRegex(ValueError, "row deleted"):
            self.build(card_r=deleted)
        self.assertFalse(self.output.exists())

    def test_refuses_schema_mismatch(self):
        changed = self.root / "schema.db"
        make_db(changed, """
            CREATE TABLE Cards(GrpId INT PRIMARY KEY, Name TEXT);
            CREATE TABLE Texts(LocId INT, Formatted INT, Loc TEXT, PRIMARY KEY(LocId, Formatted));
            CREATE TABLE Same(Id INT PRIMARY KEY, Value TEXT);
        """, [
            ("INSERT INTO Cards VALUES (?, ?)", [(1, "A"), (2, "B")]),
            ("INSERT INTO Texts VALUES (?, ?, ?)", [(10, 1, "old"), (10, 2, "keep")]),
            ("INSERT INTO Same VALUES (?, ?)", [(99, "same")]),
        ])
        with self.assertRaisesRegex(ValueError, "schema differs"):
            self.build(card_r=changed)

    def test_refuses_unknown_table(self):
        extra = self.root / "extra.db"
        make_db(extra, """
            CREATE TABLE Cards(GrpId INT PRIMARY KEY, Name TEXT NOT NULL);
            CREATE TABLE Texts(LocId INT, Formatted INT, Loc TEXT, PRIMARY KEY(LocId, Formatted));
            CREATE TABLE Same(Id INT PRIMARY KEY, Value TEXT);
            CREATE TABLE Extra(Id INT PRIMARY KEY);
        """, [
            ("INSERT INTO Cards VALUES (?, ?)", [(1, "A"), (2, "B")]),
            ("INSERT INTO Texts VALUES (?, ?, ?)", [(10, 1, "old"), (10, 2, "keep")]),
            ("INSERT INTO Same VALUES (?, ?)", [(99, "same")]),
            ("INSERT INTO Extra VALUES (?)", [(1,)]),
        ])
        with self.assertRaisesRegex(ValueError, "unknown table"):
            self.build(card_r=extra)

    def test_refuses_table_without_primary_key(self):
        no_pk_o = self.root / "nopk-o.db"
        no_pk_r = self.root / "nopk-r.db"
        script = "CREATE TABLE Cards(GrpId INT, Name TEXT);"
        make_db(no_pk_o, script, [("INSERT INTO Cards VALUES (?, ?)", [(1, "A")])])
        make_db(no_pk_r, script, [("INSERT INTO Cards VALUES (?, ?)", [(1, "B")])])
        with self.assertRaisesRegex(ValueError, "no primary key"):
            build_app_package.build_package(
                no_pk_o, self.client_o, no_pk_r, self.client_r, "test-1", self.output
            )

    def test_cli_refusal_returns_nonzero(self):
        deleted = self.root / "deleted-cli.db"
        make_db(deleted, """
            CREATE TABLE Cards(GrpId INT PRIMARY KEY, Name TEXT NOT NULL);
            CREATE TABLE Texts(LocId INT, Formatted INT, Loc TEXT, PRIMARY KEY(LocId, Formatted));
            CREATE TABLE Same(Id INT PRIMARY KEY, Value TEXT);
        """, [
            ("INSERT INTO Cards VALUES (?, ?)", [(1, "A2")]),
            ("INSERT INTO Texts VALUES (?, ?, ?)", [(10, 1, "new"), (10, 2, "keep")]),
            ("INSERT INTO Same VALUES (?, ?)", [(99, "same")]),
        ])
        code = build_app_package.main([
            str(self.card_o), str(self.client_o), str(deleted), str(self.client_r),
            "test-1", str(self.output),
        ])
        self.assertEqual(code, 1)


if __name__ == "__main__":
    unittest.main()
