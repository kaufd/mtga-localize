import contextlib
import copy
import hashlib
import io
import json
import os
import sqlite3
import sys
import unittest
from pathlib import Path
from unittest import mock

sys.path[:0] = [str(Path(__file__).resolve().parent), str(Path(__file__).resolve().parent.parent)]

import font_v5  # noqa: E402
import install_pilot  # noqa: E402
import keys_v6  # noqa: E402
import test_font_v5  # noqa: E402

KEYWORD = "AbilityHanger/Keyword/"
KIND = 21  # Three enUS variants, wrapped by v5 at Formatted=1.
MONK, FLYING, WARD, COUNTER = 60, 61, 62, 63
# Contains FLYING as a substring and is the largest key, so new keys follow it.
LONG = 611
NEW_MONK, NEW_FLYING, NEW_FLYING_TITLE = 612, 613, 614
TITLE_FONT, DEFAULT_FONT = "Font_Title_RU", "Font_Default"


def wrapped(text):
    return test_font_v5.OPEN + text + test_font_v5.CLOSE


def sha(text):
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


def package():
    return {
        "schema_version": 4,
        "version": "v9-test",
        "search_formatted": 3,
        "client_updates": [
            {"key": KEYWORD + "Alpha_Title", "source_sha256": sha("Alpha"),
             "ru_text": "Новая альфа", "font": TITLE_FONT},
            {"key": KEYWORD + "Beta_Body", "source_sha256": sha("Do {X} damage."),
             "ru_text": "{X} — столько урона.", "font": None},
        ],
        "card_updates": [
            {"loc_id": WARD, "formatted": 1, "source_sha256": sha("CARDNAME has ward {o2}."),
             "ru_text": "У CARDNAME есть защита {o2}.", "font": DEFAULT_FONT},
            {"loc_id": KIND, "formatted": 0, "source_sha256": sha("Test Kind"),
             "ru_text": "Новый вид", "font": None},
            {"loc_id": KIND, "formatted": 1, "source_sha256": sha("<nobr>Test</nobr> Kind"),
             "ru_text": "<nobr>Новый</nobr> вид", "font": TITLE_FONT},
            # The same text as in v5: listed, but not changed.
            {"loc_id": KIND, "formatted": 2, "source_sha256": sha("Test Kind"),
             "ru_text": "Пробный вид", "font": None},
            {"loc_id": COUNTER, "formatted": 1, "source_sha256": sha("<nobr>+1/+1</nobr> counter"),
             "ru_text": "<nobr>+1/+1</nobr> Жетон", "font": None},
            {"loc_id": COUNTER, "formatted": 2, "source_sha256": sha("+1/+1 Counters"),
             "ru_text": "+1/+1 Жетоны", "font": None},
        ],
        "loc_splits": [
            {"old_loc_id": MONK, "source_sha256": sha("Monk"), "ru_text": "Монах",
             "font": TITLE_FONT, "columns": ["Cards.SubtypeTextId", "Enums.LocId"]},
            {"old_loc_id": FLYING, "source_sha256": sha("Flying"), "ru_text": "Полёт",
             "font": None,
             "columns": ["Abilities.TextId", "Cards.AbilityIds", "Cards.HiddenAbilityIds"]},
        ],
        "title_splits": [
            {"old_loc_id": FLYING, "source_sha256": sha("Flying"), "ru_text": "Полёт",
             "font": DEFAULT_FONT},
        ],
    }


class KeysV6Tests(unittest.TestCase):
    def setUp(self):
        # Reuse the synthetic installed v5 pair of the previous step.
        self.v5_step = test_font_v5.FontV5Tests("_apply")
        write_db = self.v5_step._write_db

        def write_extended_db():
            write_db()
            self._extend_db(self.v5_step.base.db)

        self.v5_step._write_db = write_extended_db
        self.addCleanup(self.v5_step.doCleanups)
        self.v5_step.setUp()
        self.v5_step._apply()
        self.fixture = self.v5_step.fixture
        self.targets = self.v5_step.targets
        self.v5 = [path.read_bytes() for path in self.targets]
        self.previous_dirs = (self.fixture["state"], self.v5_step.state)
        self.previous = [self._files(path) for path in self.previous_dirs]
        self.state = self.fixture["state"].parent / "pair-v6-keys"
        self.package = self.v5_step.base.root / "changes.json"
        self._write_package(package())

    @staticmethod
    def _extend_db(path):
        with contextlib.closing(sqlite3.connect(path)) as con, con:
            con.executescript(
                f"""
                INSERT INTO Cards VALUES
                    (2, {MONK}, {FLYING}, 0, 20, 21, 0, 0, '61:{LONG}', ''),
                    (3, {MONK}, 0, 0, 20, {MONK}, 0, 0,
                     '61:{LONG},8:{FLYING},9:{FLYING}', '8:{FLYING}'),
                    (4, {MONK}, 0, {FLYING}, 20, {MONK}, 0, 0, '10:{COUNTER}', ''),
                    (5, {FLYING}, 0, 0, 20, 21, 0, 0, '8:{FLYING}', '');
                INSERT INTO Abilities VALUES (8, {FLYING}), (9, {FLYING}), (61, {LONG});
                INSERT INTO Prompts VALUES (2, {FLYING});
                CREATE TABLE Enums(Type TEXT, Value INT, LocId INT);
                INSERT INTO Enums VALUES ('SubType', 1, {MONK}), ('CounterType', 1, {MONK});
                INSERT INTO Localizations_enUS VALUES ({LONG}, 1, 'Long rule.');
                INSERT INTO Localizations_enUS VALUES ({MONK}, 1, 'Monk');
                INSERT INTO Localizations_enUS VALUES ({FLYING}, 1, 'Flying');
                INSERT INTO Localizations_enUS VALUES ({WARD}, 1, 'CARDNAME has ward {{o2}}.');
                INSERT INTO Localizations_enUS VALUES
                    ({COUNTER}, 1, '<nobr>+1/+1</nobr> counter'),
                    ({COUNTER}, 2, '+1/+1 Counters');
                CREATE TABLE Localizations(LocId INT PRIMARY KEY);
                INSERT INTO Localizations SELECT DISTINCT LocId FROM Localizations_enUS;
                CREATE TABLE Localizations_deDE(LocId INT, Formatted INT, Loc TEXT, Note TEXT);
                INSERT INTO Localizations_deDE VALUES ({MONK}, 0, 'Moench', 'a');
                INSERT INTO Localizations_deDE VALUES ({MONK}, 1, '<b>Moench</b>', 'b');
                INSERT INTO Localizations_deDE VALUES ({FLYING}, 1, NULL, 'c');
                """
            )

    @staticmethod
    def _files(directory):
        return {path.name: path.read_bytes() for path in directory.iterdir()}

    def _write_package(self, document):
        self.package.write_text(json.dumps(document, ensure_ascii=False), encoding="utf-8")

    def _run(self, action, *extra):
        out, err = io.StringIO(), io.StringIO()
        with mock.patch.multiple(
            install_pilot, **self.fixture["pins"]
        ), contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = keys_v6.main([action, "--package", str(self.package), *extra])
        return code, json.loads(out.getvalue() or "{}"), err.getvalue()

    def _apply(self, *extra):
        code, result, err = self._run("apply", *extra)
        self.assertEqual(code, 0, err)
        return result

    def _assert_v5(self):
        self.assertEqual([path.read_bytes() for path in self.targets], self.v5)
        self.assertEqual(
            {path.name for path in self.targets[0].parent.iterdir()},
            {path.name for path in self.targets},
        )
        self.assertEqual([self._files(path) for path in self.previous_dirs], self.previous)

    def _assert_refused(self, message, *extra):
        code, _, err = self._run("apply", *extra)
        self.assertEqual(code, 1)
        self.assertIn(message, err)
        self._assert_v5()

    @staticmethod
    def _tables(path):
        with contextlib.closing(sqlite3.connect(path)) as con:
            names = con.execute("SELECT name FROM sqlite_master WHERE type = 'table'").fetchall()
            return {name: set(con.execute(f'SELECT * FROM "{name}"')) for (name,) in names}

    def test_apply_changes_only_planned_rows_then_restores_v5(self):
        card, client = (self._tables(path) for path in self.targets)
        result = self._apply()
        self.assertEqual(result["search_rows"], 6)

        card["Cards"] -= {
            (2, MONK, FLYING, 0, 20, 21, 0, 0, "61:611", ""),
            (3, MONK, 0, 0, 20, MONK, 0, 0, "61:611,8:61,9:61", "8:61"),
            (4, MONK, 0, FLYING, 20, MONK, 0, 0, "10:63", ""),
            (5, FLYING, 0, 0, 20, 21, 0, 0, "8:61", ""),
        }
        card["Cards"] |= {
            (2, MONK, NEW_FLYING_TITLE, 0, 20, 21, 0, 0, "61:611", ""),
            (3, MONK, 0, 0, 20, NEW_MONK, 0, 0, "61:611,8:613,9:613", "8:613"),
            (4, MONK, 0, NEW_FLYING_TITLE, 20, NEW_MONK, 0, 0, "10:63", ""),
            (5, NEW_FLYING_TITLE, 0, 0, 20, 21, 0, 0, "8:613", ""),
        }
        card["Abilities"] -= {(8, FLYING), (9, FLYING)}
        card["Abilities"] |= {(8, NEW_FLYING), (9, NEW_FLYING)}
        # The type filter keeps the old key: ("SubType", 1, MONK) does not change.
        card["Enums"] -= {("CounterType", 1, MONK)}
        card["Enums"] |= {("CounterType", 1, NEW_MONK)}
        card["Localizations"] |= {(NEW_MONK,), (NEW_FLYING,), (NEW_FLYING_TITLE,)}
        card["Localizations_enUS"] -= {
            (WARD, 1, "CARDNAME has ward {o2}."),
            (FLYING, 1, "Flying"),
            (COUNTER, 1, "<nobr>+1/+1</nobr> counter"),
            (COUNTER, 2, "+1/+1 Counters"),
            (KIND, 0, "Пробный вид"),
            (KIND, 1, wrapped("<nobr>Пробный</nobr> вид")),
        }
        card["Localizations_enUS"] |= {
            (WARD, 1, '<font="Font_Default">У CARDNAME есть защита {o2}.</font>'),
            (FLYING, 1, '<font="Font_Default">Полёт</font>'),
            (KIND, 0, "Новый вид"),
            (KIND, 1, wrapped("<nobr>Новый</nobr> вид")),
            (NEW_MONK, 1, wrapped("Монах")),
            (NEW_FLYING, 1, "Полёт"),
            (NEW_FLYING_TITLE, 1, "Flying"),
            # Search rows: v5 type, package subtype, v4 rule and both new keys. The
            # untranslated rule, unused keys, the quote and names get none.
            (20, 3, "Creature"),
            (KIND, 3, "Test Kind"),
            (COUNTER, 1, "<nobr>+1/+1</nobr> Жетон"),
            (COUNTER, 2, "+1/+1 Жетоны"),
            (COUNTER, 3, "+1/+1 counter +1/+1 Counters"),
            (30, 3, "Rule text."),
            (NEW_MONK, 3, "Monk"),
            (NEW_FLYING, 3, "Flying"),
        }
        card["Localizations_deDE"] |= {
            (NEW_MONK, 0, "Moench", "a"),
            (NEW_MONK, 1, "<b>Moench</b>", "b"),
            (NEW_FLYING, 1, None, "c"),
            (NEW_FLYING_TITLE, 1, None, "c"),
        }
        self.assertEqual(self._tables(self.targets[0]), card)
        with contextlib.closing(sqlite3.connect(self.targets[0])) as con:
            found = con.execute(
                "SELECT LocId FROM Localizations_enUS WHERE Loc LIKE '%+1/+1 counter%'"
            ).fetchall()
        self.assertEqual(found, [(COUNTER,)])

        languages = ("pt", "fr", "it", "de", "es", "ja", "ko")
        client["Loc"] -= {
            (KEYWORD + "Alpha_Title", "BundleA", wrapped("Альфа"), *languages),
            (KEYWORD + "Beta_Body", "BundleB", "Нанесите {X} урона.", *languages),
        }
        client["Loc"] |= {
            (KEYWORD + "Alpha_Title", "BundleA", wrapped("Новая альфа"), *languages),
            (KEYWORD + "Beta_Body", "BundleB", "{X} — столько урона.", *languages),
        }
        self.assertEqual(self._tables(self.targets[1]), client)

        code, status, err = self._run("status")
        self.assertEqual((code, status["states"]), (0, ["v6", "v6"]), err)
        code, _, err = self._run("restore")
        self.assertEqual(code, 0, err)
        self._assert_v5()

        repeated = self._apply(
            "--package-sha256", hashlib.sha256(self.package.read_bytes()).hexdigest(),
            "--card-result-sha256", result["sha256"][0],
            "--client-result-sha256", result["sha256"][1],
        )
        self.assertEqual(repeated["sha256"], result["sha256"])

    def test_apply_refuses_invalid_package(self):
        cases = [
            ("extra_field", "client_updates", {"note": "x"}, "unexpected or missing fields"),
            ("field_type", "card_updates", {"loc_id": True}, "invalid loc_id"),
            ("empty_text", "client_updates", {"ru_text": " "}, "empty ru_text"),
            ("font_tag", "client_updates", {"ru_text": wrapped("Альфа")}, "font tag"),
            ("font_name", "client_updates", {"font": "Font_Title"}, "invalid font"),
            ("font_without_cyrillic", "client_updates", {"ru_text": "Alpha"}, "plain translation"),
            ("source", "client_updates", {"source_sha256": sha("Альфа")}, "official original"),
            ("tag", "client_updates", {"ru_text": "<b>Альфа</b>"}, "tags, placeholders"),
            ("placeholder", "card_updates", {"ru_text": "У CARDNAME защита."}, "placeholders"),
            ("service_token", "card_updates", {"ru_text": "Защита {o2}."}, "service tokens"),
            ("title", "card_updates", {"loc_id": MONK}, "card name"),
            ("font_on_other_variant", "card_updates", {"formatted": 5}, "only for Formatted=1"),
            ("same_client_text", "client_updates", {"ru_text": "Альфа"}, "already has"),
            ("title_split_of_other_key", "title_splits", {"old_loc_id": WARD}, "not a card name"),
            ("title_split_source", "title_splits", {"source_sha256": sha("x")}, "original"),
            ("missing_update", "client_updates", {"key": KEYWORD + "None"}, "original"),
            ("split_column", "loc_splits", {"columns": ["Cards.TitleId"]}, "invalid columns"),
            ("split_without_reference", "loc_splits",
             {"columns": ["Cards.SubtypeTextId", "Cards.AbilityIds"]}, "has no reference"),
            ("split_formatted", "loc_splits", {"old_loc_id": KIND}, "only Formatted=1"),
        ]
        for name, section, change, message in cases:
            with self.subTest(name=name):
                document = package()
                document[section][0].update(change)
                self._write_package(document)
                self._assert_refused(message)
        with self.subTest(name="duplicate"):
            document = package()
            document["loc_splits"].append(copy.deepcopy(document["loc_splits"][0]))
            self._write_package(document)
            self._assert_refused("repeats a key")
        with self.subTest(name="missing_variant"):
            document = package()
            del document["card_updates"][1]
            self._write_package(document)
            self._assert_refused("cover all enUS variants")
        with self.subTest(name="same_card_text"):
            document = package()
            document["card_updates"] = [
                {"loc_id": 20, "formatted": 1, "source_sha256": sha("Creature"),
                 "ru_text": "Существо", "font": TITLE_FONT},
            ]
            self._write_package(document)
            self._assert_refused("already has the planned text")
        with self.subTest(name="old_schema"):
            self._write_package(package() | {"schema_version": 3})
            self._assert_refused("unsupported package schema_version")
        with self.subTest(name="search_formatted"):
            self._write_package(package() | {"search_formatted": 0})
            self._assert_refused("invalid search_formatted")
        with self.subTest(name="occupied_search_variant"), mock.patch.object(
            keys_v6, "SEARCH_FORMATTED", 2
        ):
            self._write_package(package() | {"search_formatted": 2})
            self._assert_refused(f"LocId {KIND} already has Formatted=2")

    def test_apply_refuses_unsafe_environment(self):
        zero = "0" * 64
        results = ("--card-result-sha256", zero, "--client-result-sha256", zero)
        with self.subTest(name="package_hash"):
            self._assert_refused("SHA-256 mismatch", "--package-sha256", zero)
        with self.subTest(name="result_hash"):
            self._assert_refused("differs from the QA value", *results)
        with mock.patch.object(font_v5, "_is_live", return_value=True):
            with self.subTest(name="live_without_results"):
                self._assert_refused("--card-result-sha256")
            with self.subTest(name="live_without_package_hash"):
                self._assert_refused("--package-sha256", *results)
        with self.subTest(name="game"):
            self.fixture["running"].return_value = True
            self._assert_refused("running")
            self.fixture["running"].return_value = False
        for directory in self.previous_dirs:
            with self.subTest(name="unfinished", directory=directory.name):
                journal = directory / "pair-journal.json"
                journal.write_text("{}", encoding="utf-8")
                code, _, err = self._run("apply")
                journal.unlink()
                self.assertEqual(code, 1)
                self.assertIn("unfinished", err)
                self._assert_v5()
        with self.subTest(name="sidecar"):
            sidecar = Path(str(self.targets[1]) + "-wal")
            sidecar.write_bytes(b"foreign")
            code, _, err = self._run("apply")
            sidecar.unlink()
            self.assertEqual(code, 1)
            self.assertIn("sidecar", err)
            self._assert_v5()
        with self.subTest(name="base_is_v4"):
            code, _, err = self.v5_step._run("restore")
            self.assertEqual(code, 0, err)
            code, _, err = self._run("apply")
            self.assertEqual(code, 1)
            self.assertIn("must be the verified v5 pair", err)
            self.v5_step._assert_v4()

    def test_unplanned_change_is_detected(self):
        real_write = keys_v6._write

        def write(temp, updates, inserts):
            planned = real_write(temp, updates, inserts)
            if "Cards" in planned:
                with contextlib.closing(sqlite3.connect(temp)) as con, con:
                    con.execute("UPDATE Cards SET AbilityIds = '' WHERE GrpId = 1")
            return planned

        with mock.patch.object(keys_v6, "_write", side_effect=write):
            self._assert_refused("Cards changed outside the planned rows")

    def test_changed_card_name_is_detected_even_if_planned(self):
        real_write = keys_v6._write

        def write(temp, updates, inserts):
            if inserts:
                key = {"LocId": MONK, "Formatted": 1}
                updates = [*updates, ("Localizations_enUS", key, {"Loc": "Монах"})]
            return real_write(temp, updates, inserts)

        with mock.patch.object(keys_v6, "_write", side_effect=write):
            self._assert_refused("card names changed in Localizations_enUS")

    def test_title_split_refuses_name_with_other_variants(self):
        con_rows = {KIND: {0: "a", 1: "b"}}
        entry = package()["title_splits"][0] | {"old_loc_id": KIND}
        with font_v5._read_only(self.targets[0]) as con:
            with self.assertRaisesRegex(install_pilot.PilotError, "only Formatted=1"):
                keys_v6._splits(con, [entry], con_rows)

    def _assert_older_restores_refuse(self):
        files = self._files(self.targets[0].parent)
        code, _, err = self.v5_step._run("restore")
        self.assertEqual(code, 1)
        self.assertIn("refusing to overwrite", err)
        code, _, err = self.v5_step.base._run_arena_pair("restore", self.fixture)
        self.assertEqual(code, 1)
        self.assertIn("refusing to overwrite", err)
        self.assertEqual(self._files(self.targets[0].parent), files)
        self.assertEqual([self._files(path) for path in self.previous_dirs], self.previous)

    def test_result_of_old_package_is_restored_before_new_apply(self):
        # State left by an older package: verified v5 copies and the result record.
        self.state.mkdir()
        for name, content in zip(("card-v5.db", "client-v5.db"), self.v5):
            (self.state / name).write_bytes(content)
        for path, query in zip(
            self.targets,
            (
                f"INSERT INTO Localizations_enUS VALUES ({WARD}, 0, 'Прежний пакет')",
                f"UPDATE Loc SET enUS = 'Прежний пакет' WHERE Key = '{KEYWORD}Beta_Body'",
            ),
        ):
            with contextlib.closing(sqlite3.connect(path)) as con, con:
                con.execute(query)
        old = [path.read_bytes() for path in self.targets]
        hashes = [hashlib.sha256(content).hexdigest() for content in old]
        record = {"result_sha256": hashes}
        (self.state / "v6.json").write_text(json.dumps(record), encoding="utf-8")

        code, status, err = self._run("status")
        self.assertEqual((code, status["states"]), (0, ["v6", "v6"]), err)
        code, _, err = self._run("apply")
        self.assertEqual(code, 1)
        self.assertIn("restore an active v6 to v5 first", err)
        self.assertEqual([path.read_bytes() for path in self.targets], old)

        code, _, err = self._run("restore")
        self.assertEqual(code, 0, err)
        self._assert_v5()
        self._apply()
        code, status, err = self._run("status")
        self.assertEqual((code, status["states"]), (0, ["v6", "v6"]), err)
        code, _, err = self._run("restore")
        self.assertEqual(code, 0, err)
        self._assert_v5()

    def test_older_restores_refuse_active_v6(self):
        self._apply()
        self._assert_older_restores_refuse()

    def test_interrupted_replacement_is_recoverable(self):
        real_replace = os.replace

        def replace(source, target):
            real_replace(source, target)
            if Path(target) == self.targets[0]:
                self.fixture["running"].return_value = True

        with mock.patch.object(install_pilot.os, "replace", side_effect=replace):
            code, _, err = self._run("apply")
        self.assertEqual(code, 1)
        self.assertIn("automatic rollback failed", err)
        self.assertNotEqual(self.targets[0].read_bytes(), self.v5[0])
        self.fixture["running"].return_value = False
        self._assert_older_restores_refuse()
        code, _, err = self._run("restore")
        self.assertEqual(code, 0, err)
        self._assert_v5()
        self.assertFalse((self.state / "pair-journal.json").exists())


if __name__ == "__main__":
    unittest.main()
