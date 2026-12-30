import contextlib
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
import test_install  # noqa: E402

OPEN, CLOSE = '<font="Font_Title_RU">', "</font>"
LOCS = {
    (1, 1): "Card Name",
    (20, 1): "Creature",
    (21, 0): "Test Kind",
    (21, 1): "<nobr>Test</nobr> Kind",
    (21, 2): "Test Kind",
    (30, 1): "Rule text.",
    (40, 1): "Quote text.",
    (50, 1): "Prompt text.",
}
TYPES = {
    (20, 1): "Существо",
    (21, 0): "Пробный вид",
    (21, 1): "<nobr>Пробный</nobr> вид",
    (21, 2): "Пробный вид",
}
OTHER = {(30, 1): "Текст правила.", (40, 1): "Текст цитаты."}


class FontV5Tests(unittest.TestCase):
    def setUp(self):
        # Reuse the synthetic v4 pair of the installer tests.
        self.base = test_install.PilotInstallTests("_prepare_arena_pair_fixture")
        self.base._write_synthetic_db = self._write_db
        self.base._valid_entries = lambda: self._entries({**TYPES, **OTHER})
        self.addCleanup(lambda: self.base.tearDown())
        self.base.setUp()
        self.fixture = self.base._prepare_arena_pair_fixture()
        code, _, err = self.base._run_arena_pair("install", self.fixture)
        self.assertEqual(code, 0, err)
        self.targets = (self.fixture["card"], self.fixture["client"])
        self.v4 = [path.read_bytes() for path in self.targets]
        self.v4_state = self._files(self.fixture["state"])
        self.state = self.fixture["state"].parent / "pair-v5-font"
        self.types = self.base.root / "types.json"
        self._write_types(self._entries(TYPES))

    def _write_db(self):
        with contextlib.closing(sqlite3.connect(self.base.db)) as con:
            con.executescript(
                """
                CREATE TABLE Cards(GrpId INT, TitleId INT, AltTitleId INT,
                    InterchangeableTitleId INT, TypeTextId INT, SubtypeTextId INT,
                    FlavorTextId INT, ReminderTextId INT, AbilityIds TEXT,
                    HiddenAbilityIds TEXT);
                CREATE TABLE Localizations_enUS(LocId INT, Formatted INT, Loc TEXT);
                CREATE TABLE Prompts(Id INT, LocId INT);
                CREATE TABLE Abilities(Id INT, TextId INT);
                INSERT INTO Cards VALUES (1, 1, 0, 0, 20, 21, 40, 0, '7:30', '');
                INSERT INTO Prompts VALUES (1, 50);
                INSERT INTO Abilities VALUES (7, 30);
                """
            )
            con.executemany(
                "INSERT INTO Localizations_enUS VALUES (?, ?, ?)",
                [(*key, text) for key, text in LOCS.items()],
            )
            con.commit()

    def _entries(self, texts):
        return [
            self.base._entry(*key, ru_text=text, source_text=LOCS[key])
            for key, text in texts.items()
        ]

    def _write_types(self, entries):
        document = {
            "schema_version": 1,
            "version": "types-test",
            "source_db_sha256": self.base.original_hash,
            "entries": entries,
        }
        self.types.write_text(json.dumps(document, ensure_ascii=False), encoding="utf-8")
        self.types_sha = hashlib.sha256(self.types.read_bytes()).hexdigest()

    @staticmethod
    def _files(directory):
        return {path.name: path.read_bytes() for path in directory.iterdir()}

    def _run(self, action, *extra):
        argv = [action, "--types", str(self.types)]
        argv += ["--mechanics", str(self.fixture["mechanics"]), *extra]
        out, err = io.StringIO(), io.StringIO()
        with mock.patch.multiple(install_pilot, **self.fixture["pins"]), mock.patch.object(
            font_v5, "TYPES_SHA256", self.types_sha
        ), contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = font_v5.main(argv)
        return code, json.loads(out.getvalue() or "{}"), err.getvalue()

    def _apply(self):
        code, result, err = self._run("apply")
        self.assertEqual(code, 0, err)
        return result

    def _assert_v4(self):
        self.assertEqual([path.read_bytes() for path in self.targets], self.v4)
        self.assertEqual(
            {path.name for path in self.targets[0].parent.iterdir()},
            {path.name for path in self.targets},
        )
        self.assertEqual(self._files(self.fixture["state"]), self.v4_state)

    @staticmethod
    def _rows(path, query):
        with contextlib.closing(sqlite3.connect(path)) as con:
            return con.execute(query).fetchall()

    def test_apply_wraps_only_formatted_types_and_headings_then_restores_v4(self):
        result = self._apply()
        self.assertEqual((result["type_rows"], result["heading_rows"]), (2, 1))
        rows = self._rows(self.targets[0], "SELECT * FROM Localizations_enUS")
        expected = {**LOCS, **OTHER, **TYPES}
        for key in ((20, 1), (21, 1)):
            expected[key] = OPEN + TYPES[key] + CLOSE
        self.assertEqual({row[:2]: row[2] for row in rows}, expected)
        self.assertEqual(
            dict(self._rows(self.targets[1], "SELECT Key, enUS FROM Loc")),
            {
                "AbilityHanger/Keyword/Alpha_Title": f"{OPEN}Альфа{CLOSE}",
                "AbilityHanger/Keyword/Alpha_Body": "<i>Посмотрите 3 карты.</i>",
                "AbilityHanger/Keyword/Beta_Body": "Нанесите {X} урона.",
                "Other/UI_String": "Keep me",
            },
        )
        code, status, err = self._run("status")
        self.assertEqual((code, status["states"]), (0, ["v5", "v5"]), err)
        code, _, err = self._run("restore")
        self.assertEqual(code, 0, err)
        self._assert_v4()

        code, repeated, err = self._run(
            "apply",
            "--card-result-sha256", result["sha256"][0],
            "--client-result-sha256", result["sha256"][1],
        )
        self.assertEqual(code, 0, err)
        self.assertEqual(repeated["sha256"], result["sha256"])

    def test_heading_selection(self):
        prefix = "AbilityHanger/Keyword/"
        cases = [
            ("title", "Alpha_Title", "Альфа", True),
            ("body", "Alpha_Title_Cast", "Альфа", True),
            ("body", "Alpha_Body", "Альфа", False),
            ("body", "Alpha_Title_Body", "Альфа", False),
            ("title", "X", "X", False),
        ]
        for role, key, text, expected in cases:
            with self.subTest(key=key):
                entry = {"role": role, "key": prefix + key, "ru_text": text}
                self.assertEqual(font_v5._is_heading(entry), expected)

    def test_apply_refuses_unsafe_input_without_changes(self):
        cases = {
            "rule": self._entries({**TYPES, (30, 1): OTHER[(30, 1)]}),
            "quote": self._entries({**TYPES, (40, 1): OTHER[(40, 1)]}),
            "prompt": self._entries({**TYPES, (50, 1): "Запрос."}),
            "name": self._entries({**TYPES, (1, 1): "Имя."}),
            "extra_tag": self._entries({**TYPES, (20, 1): "<b>Существо</b>"}),
            "missing_variant": self._entries({(21, 1): TYPES[(21, 1)]}),
            "other_v4_text": self._entries({**TYPES, (20, 1): "Создание"}),
            "other_v4_plain_text": self._entries({**TYPES, (21, 0): "Иной вид"}),
            "other_v4_third_text": self._entries({**TYPES, (21, 2): "Иной вид"}),
            "no_cyrillic": self._entries({**TYPES, (20, 1): "Creature"}),
        }
        for name, entries in cases.items():
            with self.subTest(name=name):
                self._write_types(entries)
                code, _, err = self._run("apply")
                self.assertEqual(code, 1, err)
                self._assert_v4()
        self._write_types(self._entries(TYPES))

        with self.subTest(name="package_hash"):
            self.types_sha = "0" * 64
            code, _, err = self._run("apply")
            self.assertEqual(code, 1)
            self.assertIn("SHA-256 mismatch", err)
            self._assert_v4()
        self._write_types(self._entries(TYPES))

        with self.subTest(name="result_hash"):
            wrong = "0" * 64
            code, _, err = self._run(
                "apply", "--card-result-sha256", wrong, "--client-result-sha256", wrong
            )
            self.assertEqual(code, 1)
            self.assertIn("differs from the QA value", err)
            self._assert_v4()

        with self.subTest(name="live_without_hashes"), mock.patch.object(
            font_v5, "_is_live", return_value=True
        ):
            code, _, err = self._run("apply")
            self.assertEqual(code, 1)
            self.assertIn("from QA", err)
            self._assert_v4()

        with self.subTest(name="game"):
            self.fixture["running"].return_value = True
            code, _, err = self._run("apply")
            self.assertEqual(code, 1)
            self.assertIn("running", err)
            self._assert_v4()

    def test_restore_from_mixed_missing_and_damaged_states(self):
        self._apply()
        v5 = [path.read_bytes() for path in self.targets]
        for name, contents in {
            "card_only": (v5[0], self.v4[1]),
            "client_only": (self.v4[0], v5[1]),
            "missing": (None, None),
        }.items():
            with self.subTest(name=name):
                for path, content in zip(self.targets, contents):
                    path.unlink(missing_ok=True)
                    if content is not None:
                        path.write_bytes(content)
                journal = self.state / "pair-journal.json"
                journal.write_text("{broken", encoding="utf-8")
                code, _, err = self._run("restore")
                self.assertEqual(code, 0, err)
                self._assert_v4()
                self.assertFalse(journal.exists())

    def test_restore_with_damaged_record_needs_hashes(self):
        result = self._apply()
        v5 = [path.read_bytes() for path in self.targets]
        (self.state / "v5.json").write_text("{broken", encoding="utf-8")
        code, _, err = self._run("restore")
        self.assertEqual(code, 1)
        self.assertIn("refusing to overwrite", err)
        self.assertEqual([path.read_bytes() for path in self.targets], v5)
        code, _, err = self._run(
            "restore",
            "--card-result-sha256", result["sha256"][0],
            "--client-result-sha256", result["sha256"][1],
        )
        self.assertEqual(code, 0, err)
        self._assert_v4()

    def test_unknown_file_is_never_overwritten(self):
        self._apply()
        self.targets[1].write_bytes(b"unknown")
        card = self.targets[0].read_bytes()
        for action in ("apply", "restore"):
            with self.subTest(action=action):
                code, _, _ = self._run(action)
                self.assertEqual(code, 1)
                self.assertEqual(self.targets[0].read_bytes(), card)
                self.assertEqual(self.targets[1].read_bytes(), b"unknown")

    def test_game_start_between_replacements_is_recoverable(self):
        real_replace = os.replace

        def replace(source, target):
            real_replace(source, target)
            if Path(target) == self.targets[0]:
                self.fixture["running"].return_value = True

        with mock.patch.object(install_pilot.os, "replace", side_effect=replace):
            code, _, err = self._run("apply")
        self.assertEqual(code, 1)
        self.assertIn("automatic rollback failed", err)
        self.assertNotEqual(self.targets[0].read_bytes(), self.v4[0])
        self.fixture["running"].return_value = False
        code, _, err = self._run("restore")
        self.assertEqual(code, 0, err)
        self._assert_v4()


if __name__ == "__main__":
    unittest.main()
