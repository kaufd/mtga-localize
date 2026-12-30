import base64
import contextlib
import hashlib
import io
import json
import os
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parent.parent
SCRIPT = ROOT / "install_pilot.py"
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

import install_pilot  # noqa: E402


class PilotInstallTests(unittest.TestCase):
    def setUp(self):
        self._temp = tempfile.TemporaryDirectory()
        self.root = Path(self._temp.name)
        self.db_dir = self.root / "db"
        self.db_dir.mkdir()
        self.state_dir = self.root / "state"
        self.db = self.db_dir / "Raw_CardDatabase_0123456789abcdef.mtga"
        self.manifest = self.root / "Manifest_test.mtga"
        self.package = self.root / "package.json"
        self.locs = {
            (1, 0): "Title zero",
            (1, 1): "Title one",
            (2, 1): "Alt title",
            (3, 1): "Interchangeable title",
            (10, 0): "Flavor ten",
            (10, 1): "Rule ten",
            (10, 2): "Formatted ten",
            (11, 1): "Shared rule",
            (12, 1): "Stable rule",
            (13, 1): "Changed later",
            (14, 1): "Subtype rule",
            (15, 0): "Flavor with {R}",
            (15, 1): "<i>Italic flavor.</i>",
            (16, 1): "Deal {2}{W} damage.",
        }
        self._write_synthetic_db()
        self.original_bytes = self.db.read_bytes()
        self.original_hash = hashlib.sha256(self.original_bytes).hexdigest()
        self._write_manifest_for(self.original_bytes)
        self.manifest_bytes = self.manifest.read_bytes()
        self.original_schema = self._schema_snapshot(self.db)
        self.original_count = self._loc_count(self.db)

        bin_dir = self.root / "bin"
        bin_dir.mkdir()
        fake_pgrep = bin_dir / "pgrep"
        fake_pgrep.write_text("#!/bin/sh\nexit 1\n", encoding="utf-8")
        fake_pgrep.chmod(0o755)
        self.env = os.environ.copy()
        self.env["PATH"] = str(bin_dir) + os.pathsep + self.env.get("PATH", "")

    def tearDown(self):
        self._temp.cleanup()

    def _write_synthetic_db(self):
        con = sqlite3.connect(self.db)
        try:
            con.executescript(
                """
                CREATE TABLE Cards(
                    GrpId INT PRIMARY KEY NOT NULL,
                    TitleId INT NOT NULL,
                    AltTitleId INT NOT NULL,
                    InterchangeableTitleId INT NOT NULL,
                    SubtypeTextId INT NOT NULL
                );
                CREATE TABLE Localizations_enUS(
                    LocId INT NOT NULL,
                    Formatted INT NOT NULL,
                    Loc TEXT,
                    PRIMARY KEY (LocId, Formatted)
                );
                CREATE TABLE Localizations_deDE(
                    LocId INT NOT NULL,
                    Formatted INT NOT NULL,
                    Loc TEXT,
                    PRIMARY KEY (LocId, Formatted)
                );
                """
            )
            con.executemany(
                "INSERT INTO Cards VALUES (?, ?, ?, ?, ?)",
                [
                    (1, 1, 2, 0, 1),
                    (2, 0, 0, 3, 14),
                ],
            )
            con.executemany(
                "INSERT INTO Localizations_enUS VALUES (?, ?, ?)",
                [
                    (loc_id, formatted, text)
                    for (loc_id, formatted), text in sorted(self.locs.items())
                ],
            )
            con.executemany(
                "INSERT INTO Localizations_deDE VALUES (?, ?, ?)",
                [(10, 1, "Zehner"), (11, 1, "Geteilt")],
            )
            con.commit()
        finally:
            con.close()

    def _schema_snapshot(self, path):
        con = sqlite3.connect(path)
        try:
            return con.execute(
                "SELECT type, name, tbl_name, sql FROM sqlite_master "
                "ORDER BY type, name, tbl_name"
            ).fetchall()
        finally:
            con.close()

    def _loc_count(self, path):
        con = sqlite3.connect(path)
        try:
            tables = {
                row[0]
                for row in con.execute("SELECT name FROM sqlite_master WHERE type='table'")
            }
            table = "Localizations_enUS" if "Localizations_enUS" in tables else "Loc"
            return con.execute(f"SELECT COUNT(*) FROM {table}").fetchone()[0]
        finally:
            con.close()

    def _write_manifest_for(self, raw_bytes, name=None):
        digest = hashlib.sha256(raw_bytes).hexdigest()
        assets = [
            {
                "AssetType": "Raw",
                "Length": 1,
                "Name": "Raw_Other_0001.mtga",
                "sha256": base64.b64encode(b"\x00" * 32).decode("ascii"),
            },
            {
                "AssetType": "Raw",
                "Length": len(raw_bytes),
                "Name": name or self.db.name,
                "sha256": base64.b64encode(bytes.fromhex(digest)).decode("ascii"),
            },
        ]
        self.manifest.write_text(
            json.dumps({"Assets": assets}, ensure_ascii=False), encoding="utf-8"
        )

    def _entry(self, loc_id, formatted, ru_text=None, source_text=None, source_sha=None):
        if source_sha is None:
            if source_text is None:
                source_text = self.locs[(loc_id, formatted)]
            source_sha = hashlib.sha256(source_text.encode("utf-8")).hexdigest()
        if ru_text is None:
            ru_text = f"RU {loc_id}:{formatted}"
        return {
            "loc_id": loc_id,
            "formatted": formatted,
            "source_sha256": source_sha,
            "ru_text": ru_text,
        }

    def _valid_entries(self):
        return [
            self._entry(10, 0),
            self._entry(10, 1),
            self._entry(10, 2),
            self._entry(11, 1),
            self._entry(12, 1),
        ]

    def _write_package(self, entries, version="pilot-test-1", source_sha=None, schema_version=1):
        document = {
            "schema_version": schema_version,
            "version": version,
            "source_db_sha256": source_sha or self.original_hash,
            "entries": entries,
        }
        self.package.write_text(
            json.dumps(document, ensure_ascii=False), encoding="utf-8"
        )
        return hashlib.sha256(self.package.read_bytes()).hexdigest()

    def _write_package_bytes(self, raw_bytes):
        self.package.write_bytes(raw_bytes)
        return hashlib.sha256(raw_bytes).hexdigest()

    def _run_cli(self, action, package_sha=None, env=None):
        command = [
            sys.executable,
            str(SCRIPT),
            action,
            "--database",
            str(self.db),
            "--manifest",
            str(self.manifest),
            "--state-dir",
            str(self.state_dir),
        ]
        if package_sha is not None:
            command.extend(["--package", str(self.package), "--sha256", package_sha])
        return subprocess.run(
            command,
            cwd=str(ROOT),
            env=env or self.env,
            text=True,
            capture_output=True,
        )

    def _install_cli(self, package_sha=None):
        if package_sha is None:
            package_sha = self._write_package(self._valid_entries())
        return self._run_cli("install", package_sha)

    def _main_in_process(self, argv):
        stdout = io.StringIO()
        stderr = io.StringIO()
        with contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(stderr):
            code = install_pilot.main(argv)
        return code, stdout.getvalue(), stderr.getvalue()

    def _install_argv(self, package_sha, database=None, state_dir=None):
        return [
            "install",
            "--database",
            str(database or self.db),
            "--manifest",
            str(self.manifest),
            "--state-dir",
            str(state_dir or self.state_dir),
            "--package",
            str(self.package),
            "--sha256",
            package_sha,
        ]

    def _db_rows(self):
        con = sqlite3.connect(self.db)
        try:
            en = {
                (loc_id, formatted): text
                for loc_id, formatted, text in con.execute(
                    "SELECT LocId, Formatted, Loc FROM Localizations_enUS"
                )
            }
            de = {
                (loc_id, formatted): text
                for loc_id, formatted, text in con.execute(
                    "SELECT LocId, Formatted, Loc FROM Localizations_deDE"
                )
            }
            return en, de
        finally:
            con.close()

    def _prepare_pair_fixture(self):
        shutil.rmtree(self.state_dir, ignore_errors=True)
        self.db.write_bytes(self.original_bytes)
        self.manifest.write_bytes(self.manifest_bytes)
        package_sha = self._write_package(self._valid_entries())
        client_dir = self.root / "client_dir"
        shutil.rmtree(client_dir, ignore_errors=True)
        client_dir.mkdir()
        client_db = client_dir / "Raw_ClientLocalization_0123456789abcdef.mtga"
        con = sqlite3.connect(client_db)
        try:
            con.executescript(
                """
                CREATE TABLE Loc(
                    Key TEXT PRIMARY KEY UNIQUE NOT NULL,
                    Bundle TEXT,
                    enUS TEXT,
                    ptBR TEXT,
                    frFR TEXT,
                    itIT TEXT,
                    deDE TEXT,
                    esES TEXT,
                    jaJP TEXT,
                    koKR TEXT
                );
                """
            )
            rows = [
                (
                    "AbilityHanger/Keyword/Alpha_Title",
                    "BundleA",
                    "Alpha",
                    "pt",
                    "fr",
                    "it",
                    "de",
                    "es",
                    "ja",
                    "ko",
                ),
                (
                    "AbilityHanger/Keyword/Alpha_Body",
                    "BundleA",
                    "<i>Look at 3 cards.</i>",
                    "pt",
                    "fr",
                    "it",
                    "de",
                    "es",
                    "ja",
                    "ko",
                ),
                (
                    "AbilityHanger/Keyword/Beta_Body",
                    "BundleB",
                    "Do {X} damage.",
                    "pt",
                    "fr",
                    "it",
                    "de",
                    "es",
                    "ja",
                    "ko",
                ),
                (
                    "Other/UI_String",
                    "BundleC",
                    "Keep me",
                    "pt",
                    "fr",
                    "it",
                    "de",
                    "es",
                    "ja",
                    "ko",
                ),
            ]
            con.executemany(
                "INSERT INTO Loc VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)", rows
            )
            con.commit()
        finally:
            con.close()
        client_bytes = client_db.read_bytes()
        client_manifest = self.root / "Manifest_Localization_test.mtga"
        client_manifest.write_text(
            json.dumps(
                {
                    "Assets": [
                        {
                            "AssetType": "Raw",
                            "Length": len(client_bytes),
                            "Name": client_db.name,
                            "sha256": base64.b64encode(
                                hashlib.sha256(client_bytes).digest()
                            ).decode("ascii"),
                        }
                    ]
                }
            ),
            encoding="utf-8",
        )
        client_hash = hashlib.sha256(client_bytes).hexdigest()

        def markup_meta(text):
            return {
                "tags": install_pilot.TAG_RE.findall(text),
                "braces": install_pilot.PLACEHOLDER_RE.findall(text),
                "newlines": text.count("\n"),
            }

        def mechanics_entry(group, role, key, source, ru):
            return {
                "group": group,
                "role": role,
                "key": key,
                "source_text": source,
                "source_sha256": hashlib.sha256(source.encode("utf-8")).hexdigest(),
                "ru_text": ru,
                "mechanic_term": None,
                "markup": {
                    "source": markup_meta(source),
                    "ru": markup_meta(ru),
                    "preserved": True,
                },
                "checks": {"nonempty": True},
                "glossary": [],
                "raw_card_database": {},
            }

        mechanics_doc = {
            "schema_version": 1,
            "dictionary_version": "mechanics-test-1",
            "glossary_version": "3",
            "scope": {
                "source_prefix": "AbilityHanger/Keyword/",
                "locale": "enUS",
                "table": "Loc",
            },
            "source": {
                "client_localization_basename": client_db.name,
                "client_localization_sha256": client_hash,
                "card_database_sha256": self.original_hash,
                "note": "synthetic",
            },
            "merged_from": ["synthetic"],
            "entry_count": 3,
            "group_count": 2,
            "entries": [
                mechanics_entry(
                    "Alpha", "title", "AbilityHanger/Keyword/Alpha_Title", "Alpha", "Альфа"
                ),
                mechanics_entry(
                    "Alpha",
                    "body",
                    "AbilityHanger/Keyword/Alpha_Body",
                    "<i>Look at 3 cards.</i>",
                    "<i>Посмотрите 3 карты.</i>",
                ),
                mechanics_entry(
                    "Beta",
                    "body",
                    "AbilityHanger/Keyword/Beta_Body",
                    "Do {X} damage.",
                    "Нанесите {X} урона.",
                ),
            ],
        }
        mechanics = self.root / "mechanics.json"
        mechanics.write_text(
            json.dumps(mechanics_doc, ensure_ascii=False), encoding="utf-8"
        )
        mechanics_sha = hashlib.sha256(mechanics.read_bytes()).hexdigest()
        return {
            "client_db": client_db,
            "client_bytes": client_bytes,
            "client_manifest": client_manifest,
            "client_manifest_bytes": client_manifest.read_bytes(),
            "mechanics": mechanics,
            "mechanics_doc": mechanics_doc,
            "mechanics_sha": mechanics_sha,
            "package_sha": package_sha,
        }

    def _run_pair_cli(self, action, fixture, package_sha=None, mechanics_sha=None):
        command = [
            sys.executable,
            str(SCRIPT),
            action,
            "--database",
            str(self.db),
            "--manifest",
            str(self.manifest),
            "--state-dir",
            str(self.state_dir),
            "--client-database",
            str(fixture["client_db"]),
        ]
        if action == "install":
            command.extend(
                [
                    "--package",
                    str(self.package),
                    "--sha256",
                    package_sha or fixture["package_sha"],
                    "--mechanics",
                    str(fixture["mechanics"]),
                    "--mechanics-sha256",
                    mechanics_sha or fixture["mechanics_sha"],
                ]
            )
        return subprocess.run(
            command,
            cwd=str(ROOT),
            env=self.env,
            text=True,
            capture_output=True,
        )

    def _pair_install_argv(self, fixture, package_sha=None, mechanics_sha=None):
        return [
            "install",
            "--database",
            str(self.db),
            "--manifest",
            str(self.manifest),
            "--state-dir",
            str(self.state_dir),
            "--package",
            str(self.package),
            "--sha256",
            package_sha or fixture["package_sha"],
            "--client-database",
            str(fixture["client_db"]),
            "--mechanics",
            str(fixture["mechanics"]),
            "--mechanics-sha256",
            mechanics_sha or fixture["mechanics_sha"],
        ]

    def _pair_restore_argv(self, fixture):
        return [
            "restore",
            "--database",
            str(self.db),
            "--manifest",
            str(self.manifest),
            "--state-dir",
            str(self.state_dir),
            "--client-database",
            str(fixture["client_db"]),
        ]

    def _client_rows(self, client_db):
        con = sqlite3.connect(client_db)
        try:
            return {
                row[0]: row
                for row in con.execute("SELECT Key, Bundle, enUS, deDE FROM Loc")
            }
        finally:
            con.close()

    def _assert_pair_no_artifacts(self, fixture):
        for directory in (self.db_dir, fixture["client_db"].parent, self.state_dir):
            if not directory.exists():
                continue
            for item in directory.iterdir():
                name = item.name
                self.assertNotIn(".tmp-", name)
                self.assertNotIn(".pilot-rollback-", name)
                self.assertFalse(name.endswith(("-journal", "-wal", "-shm")), name)
        self.assertFalse((self.state_dir / install_pilot.PAIR_JOURNAL_FILENAME).exists())

    def _assert_no_temps_or_sidecars(self):
        names = [item.name for item in self.db_dir.iterdir()]
        for name in names:
            self.assertNotIn(".tmp-", name)
            self.assertFalse(name.endswith(("-journal", "-wal", "-shm")), name)

    def _prepare_arena_fixture(self):
        package_sha = self._write_package(self._valid_entries())
        probe = self._install_cli()
        self.assertEqual(probe.returncode, 0, probe.stderr)
        result_hash = json.loads(probe.stdout)["installed_sha256"]
        self.db.write_bytes(self.original_bytes)
        shutil.rmtree(self.state_dir)
        downloads = self.root / "arena_downloads"
        raw_dir = downloads / "Raw"
        raw_dir.mkdir(parents=True)
        arena_db = raw_dir / self.db.name
        arena_db.write_bytes(self.original_bytes)
        arena_manifest = downloads / "Manifest_test.mtga"
        shutil.copy2(self.manifest, arena_manifest)
        return {
            "downloads": downloads,
            "state_root": self.root / "arena_state",
            "db": arena_db,
            "manifest": arena_manifest,
            "package_sha": package_sha,
            "result_hash": result_hash,
        }

    def test_arena_mode_fixed_paths_install_status_restore(self):
        fixture = self._prepare_arena_fixture()
        original_manifest = fixture["manifest"].read_bytes()
        with mock.patch.object(
            install_pilot, "ARENA_DOWNLOADS_ROOT", fixture["downloads"]
        ), mock.patch.object(
            install_pilot, "ARENA_STATE_ROOT", fixture["state_root"]
        ), mock.patch.object(
            install_pilot, "PILOT_ORIGINAL_SHA256", self.original_hash
        ), mock.patch.object(
            install_pilot, "PILOT_PACKAGE_SHA256", fixture["package_sha"]
        ), mock.patch.object(
            install_pilot, "PILOT_RESULT_SHA256", fixture["result_hash"]
        ), mock.patch.object(
            install_pilot, "is_game_running", return_value=False
        ), mock.patch.object(
            install_pilot, "_ensure_english_client_language", return_value=None
        ):
            code, out, err = self._main_in_process(["status", "--arena"])
            self.assertEqual(code, 0, err)
            status = json.loads(out)
            self.assertEqual(status["state"], "original")
            self.assertTrue(status["arena"])
            self.assertFalse(status["game_running"])

            code, out, err = self._main_in_process(
                [
                    "install",
                    "--arena",
                    "--package",
                    str(self.package),
                    "--sha256",
                    fixture["package_sha"],
                ]
            )
            self.assertEqual(code, 0, err)
            result = json.loads(out)
            self.assertEqual(result["result"], "installed")
            self.assertEqual(result["installed_sha256"], fixture["result_hash"])
            self.assertEqual(
                hashlib.sha256(fixture["db"].read_bytes()).hexdigest(),
                fixture["result_hash"],
            )
            state_dir = fixture["state_root"] / self.original_hash
            self.assertTrue((state_dir / install_pilot.STATE_FILENAME).is_file())
            backup = state_dir / install_pilot.BACKUP_FILENAME
            self.assertEqual(backup.read_bytes(), self.original_bytes)
            self.assertEqual(fixture["manifest"].read_bytes(), original_manifest)
            self.assertEqual(self.db.read_bytes(), self.original_bytes)

            code, out, err = self._main_in_process(["status", "--arena"])
            self.assertEqual(code, 0, err)
            self.assertEqual(json.loads(out)["state"], "installed")

            code, out, err = self._main_in_process(["restore", "--arena"])
            self.assertEqual(code, 0, err)
            self.assertEqual(json.loads(out)["result"], "restored")
            self.assertEqual(fixture["db"].read_bytes(), self.original_bytes)
            self.assertFalse((state_dir / install_pilot.STATE_FILENAME).exists())
            self.assertEqual(fixture["manifest"].read_bytes(), original_manifest)

    def test_arena_mode_rejects_bad_package_target_and_process_state(self):
        fixture = self._prepare_arena_fixture()
        original_manifest = fixture["manifest"].read_bytes()
        common = [
            mock.patch.object(install_pilot, "ARENA_DOWNLOADS_ROOT", fixture["downloads"]),
            mock.patch.object(install_pilot, "ARENA_STATE_ROOT", fixture["state_root"]),
            mock.patch.object(install_pilot, "PILOT_ORIGINAL_SHA256", self.original_hash),
            mock.patch.object(install_pilot, "PILOT_PACKAGE_SHA256", fixture["package_sha"]),
            mock.patch.object(install_pilot, "PILOT_RESULT_SHA256", fixture["result_hash"]),
            mock.patch.object(
                install_pilot, "_ensure_english_client_language", return_value=None
            ),
        ]
        with contextlib.ExitStack() as stack:
            for patcher in common:
                stack.enter_context(patcher)
            stack.enter_context(
                mock.patch.object(install_pilot, "is_game_running", return_value=False)
            )
            code, _, stderr = self._main_in_process(
                [
                    "install",
                    "--arena",
                    "--package",
                    str(self.package),
                    "--sha256",
                    "0" * 64,
                ]
            )
            self.assertEqual(code, 1)
            self.assertIn("package", stderr.lower())
            self.assertEqual(fixture["db"].read_bytes(), self.original_bytes)
            self.assertFalse(fixture["state_root"].exists())

            extra = fixture["downloads"] / "Raw" / "Raw_CardDatabase_extra.mtga"
            extra.write_bytes(b"extra")
            code, _, stderr = self._main_in_process(["status", "--arena"])
            self.assertEqual(code, 1)
            self.assertIn("unique", stderr.lower())
            extra.unlink()

            bad_manifest = fixture["downloads"] / "Manifest_test.mtga"
            document = json.loads(bad_manifest.read_text(encoding="utf-8"))
            for asset in document["Assets"]:
                if str(asset.get("Name", "")).startswith("Raw_CardDatabase_"):
                    asset["sha256"] = base64.b64encode(b"\x01" * 32).decode("ascii")
            bad_manifest.write_text(json.dumps(document), encoding="utf-8")
            code, _, stderr = self._main_in_process(["status", "--arena"])
            self.assertEqual(code, 1)
            self.assertIn("pilot original", stderr.lower())
            bad_manifest.write_bytes(original_manifest)

            real_verify = install_pilot._verify_arena_target_before_replace

            def tamper_active(database, manifest_path):
                real_verify(database, manifest_path)
                with open(database, "ab") as handle:
                    handle.write(b"tampered")

            with mock.patch.object(
                install_pilot,
                "_verify_arena_target_before_replace",
                side_effect=tamper_active,
            ):
                code, _, stderr = self._main_in_process(
                    [
                        "install",
                        "--arena",
                        "--package",
                        str(self.package),
                        "--sha256",
                        fixture["package_sha"],
                    ]
                )
            self.assertEqual(code, 1)
            self.assertIn("changed before replacement", stderr.lower())
            self.assertFalse(
                (fixture["state_root"] / self.original_hash / install_pilot.PENDING_FILENAME).exists()
            )
            self.assertFalse(
                (fixture["state_root"] / self.original_hash / install_pilot.STATE_FILENAME).exists()
            )
            fixture["db"].write_bytes(self.original_bytes)

            with mock.patch.object(
                install_pilot, "PILOT_RESULT_SHA256", "f" * 64
            ):
                code, _, stderr = self._main_in_process(
                    [
                        "install",
                        "--arena",
                        "--package",
                        str(self.package),
                        "--sha256",
                        fixture["package_sha"],
                    ]
                )
            self.assertEqual(code, 1)
            self.assertIn("result", stderr.lower())
            self.assertEqual(fixture["db"].read_bytes(), self.original_bytes)
            self.assertFalse(
                (fixture["state_root"] / self.original_hash / install_pilot.STATE_FILENAME).exists()
            )

        with mock.patch.object(
            install_pilot, "ARENA_DOWNLOADS_ROOT", fixture["downloads"]
        ), mock.patch.object(
            install_pilot, "ARENA_STATE_ROOT", fixture["state_root"]
        ), mock.patch.object(
            install_pilot, "PILOT_ORIGINAL_SHA256", self.original_hash
        ), mock.patch.object(
            install_pilot, "PILOT_PACKAGE_SHA256", fixture["package_sha"]
        ), mock.patch.object(
            install_pilot, "PILOT_RESULT_SHA256", fixture["result_hash"]
        ), mock.patch.object(
            install_pilot.subprocess, "run", return_value=type("R", (), {"returncode": 2})()
        ):
            code, _, stderr = self._main_in_process(
                [
                    "install",
                    "--arena",
                    "--package",
                    str(self.package),
                    "--sha256",
                    fixture["package_sha"],
                ]
            )
            self.assertEqual(code, 1)
            self.assertEqual(fixture["db"].read_bytes(), self.original_bytes)

        manual = subprocess.run(
            [
                sys.executable,
                str(SCRIPT),
                "status",
                "--arena",
                "--database",
                str(self.db),
                "--manifest",
                str(self.manifest),
                "--state-dir",
                str(self.state_dir),
            ],
            cwd=str(ROOT),
            env=self.env,
            text=True,
            capture_output=True,
        )
        self.assertNotEqual(manual.returncode, 0)

    def test_arena_client_language_required_for_install_not_restore(self):
        fixture = self._prepare_arena_fixture()
        install_args = [
            "install",
            "--arena",
            "--package",
            str(self.package),
            "--sha256",
            fixture["package_sha"],
        ]
        with mock.patch.object(
            install_pilot, "ARENA_DOWNLOADS_ROOT", fixture["downloads"]
        ), mock.patch.object(
            install_pilot, "ARENA_STATE_ROOT", fixture["state_root"]
        ), mock.patch.object(
            install_pilot, "PILOT_ORIGINAL_SHA256", self.original_hash
        ), mock.patch.object(
            install_pilot, "PILOT_PACKAGE_SHA256", fixture["package_sha"]
        ), mock.patch.object(
            install_pilot, "PILOT_RESULT_SHA256", fixture["result_hash"]
        ), mock.patch.object(
            install_pilot, "is_game_running", return_value=False
        ):
            bad_results = [
                type("R", (), {"returncode": 1, "stdout": "", "stderr": ""})(),
                type("R", (), {"returncode": 0, "stdout": "ru-RU\n", "stderr": ""})(),
                type("R", (), {"returncode": 0, "stdout": "", "stderr": ""})(),
                type("R", (), {"returncode": 0, "stdout": "en-US extra\n", "stderr": ""})(),
            ]
            for result in bad_results:
                with mock.patch.object(
                    install_pilot.subprocess, "run", return_value=result
                ):
                    code, _, _ = self._main_in_process(install_args)
                self.assertEqual(code, 1)
                self.assertEqual(fixture["db"].read_bytes(), self.original_bytes)
                self.assertFalse(fixture["state_root"].exists())
            with mock.patch.object(
                install_pilot.subprocess, "run", side_effect=OSError("defaults missing")
            ):
                code, _, _ = self._main_in_process(install_args)
            self.assertEqual(code, 1)
            self.assertEqual(fixture["db"].read_bytes(), self.original_bytes)

            good = type("R", (), {"returncode": 0, "stdout": "en-US\n", "stderr": ""})()
            with mock.patch.object(install_pilot.subprocess, "run", return_value=good):
                code, out, err = self._main_in_process(install_args)
            self.assertEqual(code, 0, err)
            self.assertEqual(json.loads(out)["result"], "installed")
            self.assertEqual(
                hashlib.sha256(fixture["db"].read_bytes()).hexdigest(),
                fixture["result_hash"],
            )

            unknown = type("R", (), {"returncode": 1, "stdout": "", "stderr": ""})()
            with mock.patch.object(install_pilot.subprocess, "run", return_value=unknown):
                code, out, err = self._main_in_process(["restore", "--arena"])
            self.assertEqual(code, 0, err)
            self.assertEqual(json.loads(out)["result"], "restored")
            self.assertEqual(fixture["db"].read_bytes(), self.original_bytes)

    def test_arena_restore_without_state_and_missing_target(self):
        fixture = self._prepare_arena_fixture()
        patches = (
            mock.patch.object(install_pilot, "ARENA_DOWNLOADS_ROOT", fixture["downloads"]),
            mock.patch.object(install_pilot, "ARENA_STATE_ROOT", fixture["state_root"]),
            mock.patch.object(install_pilot, "PILOT_ORIGINAL_SHA256", self.original_hash),
            mock.patch.object(install_pilot, "PILOT_PACKAGE_SHA256", fixture["package_sha"]),
            mock.patch.object(install_pilot, "PILOT_RESULT_SHA256", fixture["result_hash"]),
            mock.patch.object(install_pilot, "is_game_running", return_value=False),
            mock.patch.object(
                install_pilot, "_ensure_english_client_language", return_value=None
            ),
        )
        with contextlib.ExitStack() as stack:
            for patcher in patches:
                stack.enter_context(patcher)
            code, _, err = self._main_in_process(
                [
                    "install",
                    "--arena",
                    "--package",
                    str(self.package),
                    "--sha256",
                    fixture["package_sha"],
                ]
            )
            self.assertEqual(code, 0, err)
            installed_bytes = fixture["db"].read_bytes()
            state_dir = fixture["state_root"] / self.original_hash
            state_path = state_dir / install_pilot.STATE_FILENAME
            pending_path = state_dir / install_pilot.PENDING_FILENAME

            state_path.unlink()
            if pending_path.exists():
                pending_path.unlink()
            code, out, err = self._main_in_process(["status", "--arena"])
            self.assertEqual(code, 0, err)
            status = json.loads(out)
            self.assertEqual(status["state"], "installed")
            self.assertEqual(status["installed_sha256"], fixture["result_hash"])
            code, out, err = self._main_in_process(["restore", "--arena"])
            self.assertEqual(code, 0, err)
            self.assertEqual(fixture["db"].read_bytes(), self.original_bytes)

            fixture["db"].write_bytes(installed_bytes)
            state_path.write_text("{broken state", encoding="utf-8")
            code, out, err = self._main_in_process(["restore", "--arena"])
            self.assertEqual(code, 0, err)
            self.assertEqual(fixture["db"].read_bytes(), self.original_bytes)
            self.assertFalse(state_path.exists())

            fixture["db"].unlink()
            state_path.write_text("{broken state", encoding="utf-8")
            extra = fixture["downloads"] / "Raw" / "Raw_CardDatabase_other.mtga"
            extra.write_bytes(b"foreign base")
            code, _, err = self._main_in_process(["restore", "--arena"])
            self.assertEqual(code, 1)
            self.assertIn("unique", err.lower())
            self.assertFalse(fixture["db"].exists())
            extra.unlink()

            code, out, err = self._main_in_process(["restore", "--arena"])
            self.assertEqual(code, 0, err)
            self.assertEqual(fixture["db"].read_bytes(), self.original_bytes)
            self.assertFalse(state_path.exists())

            fixture["db"].unlink()
            real_verify = install_pilot._verify_arena_target_before_replace

            def target_appears(database, manifest_path, allow_missing_target=False):
                real_verify(
                    database, manifest_path, allow_missing_target=allow_missing_target
                )
                database.write_bytes(b"appeared")

            with mock.patch.object(
                install_pilot,
                "_verify_arena_target_before_replace",
                side_effect=target_appears,
            ):
                code, _, err = self._main_in_process(["restore", "--arena"])
            self.assertEqual(code, 1)
            self.assertIn("changed before replacement", err.lower())
            self.assertEqual(fixture["db"].read_bytes(), b"appeared")
            fixture["db"].unlink()
            code, out, err = self._main_in_process(["restore", "--arena"])
            self.assertEqual(code, 0, err)
            self.assertEqual(fixture["db"].read_bytes(), self.original_bytes)

    def test_replace_rechecks_sidecars_after_hashing(self):
        package_sha = self._write_package(self._valid_entries())
        real_recheck = install_pilot._verify_target_state
        sidecar = Path(str(self.db) + "-wal")

        def add_sidecar(*args):
            result = real_recheck(*args)
            sidecar.write_bytes(b"late sidecar")
            return result

        with mock.patch.object(install_pilot, "is_game_running", return_value=False), \
             mock.patch.object(
                 install_pilot, "_verify_target_state", side_effect=add_sidecar
             ):
            code, _, stderr = self._main_in_process(self._install_argv(package_sha))
        self.assertEqual(code, 1)
        self.assertIn("sidecar", stderr.lower())
        self.assertEqual(self.db.read_bytes(), self.original_bytes)
        self.assertEqual(sidecar.read_bytes(), b"late sidecar")
        self.assertFalse((self.state_dir / install_pilot.STATE_FILENAME).exists())
        self.assertFalse((self.state_dir / install_pilot.PENDING_FILENAME).exists())
        for item in self.db_dir.iterdir():
            self.assertNotIn(".tmp-", item.name)
        sidecar.unlink()

        self.assertEqual(self._install_cli(package_sha).returncode, 0)
        installed_bytes = self.db.read_bytes()
        restore_argv = [
            "restore",
            "--database",
            str(self.db),
            "--manifest",
            str(self.manifest),
            "--state-dir",
            str(self.state_dir),
        ]
        with mock.patch.object(install_pilot, "is_game_running", return_value=False), \
             mock.patch.object(
                 install_pilot, "_verify_target_state", side_effect=add_sidecar
             ):
            code, _, stderr = self._main_in_process(restore_argv)
        self.assertEqual(code, 1)
        self.assertIn("sidecar", stderr.lower())
        self.assertEqual(self.db.read_bytes(), installed_bytes)
        self.assertTrue(sidecar.exists())
        for item in self.db_dir.iterdir():
            self.assertNotIn(".tmp-", item.name)

    def test_install_reinstall_restore_end_to_end(self):
        status = self._run_cli("status")
        self.assertEqual(status.returncode, 0, status.stderr)
        status_data = json.loads(status.stdout)
        self.assertEqual(status_data["state"], "original")
        self.assertFalse(status_data["game_running"])

        keep = self.db_dir / "keep.txt"
        keep.write_text("do not delete", encoding="utf-8")
        other_raw = self.db_dir / "Raw_ClientLocalization_other.mtga"
        other_raw.write_bytes(b"foreign raw file")

        result = self._install_cli()
        self.assertEqual(result.returncode, 0, result.stderr)
        data = json.loads(result.stdout)
        self.assertEqual(data["result"], "installed")
        self.assertEqual(data["package_version"], "pilot-test-1")
        self.assertEqual(data["report"]["applied_loc_ids"], 3)
        self.assertEqual(data["report"]["applied_entries"], 5)
        self.assertEqual(data["report"]["skipped_loc_ids"], 0)

        installed_bytes = self.db.read_bytes()
        self.assertNotEqual(installed_bytes, self.original_bytes)
        installed_hash = hashlib.sha256(installed_bytes).hexdigest()
        en, de = self._db_rows()
        for formatted in (0, 1, 2):
            self.assertEqual(en[(10, formatted)], f"RU 10:{formatted}")
        self.assertEqual(en[(11, 1)], "RU 11:1")
        self.assertEqual(en[(12, 1)], "RU 12:1")
        self.assertEqual(en[(13, 1)], "Changed later")
        self.assertEqual(en[(1, 1)], "Title one")
        self.assertEqual(de[(10, 1)], "Zehner")
        self.assertEqual(de[(11, 1)], "Geteilt")
        self.assertEqual(self._schema_snapshot(self.db), self.original_schema)
        self.assertEqual(self._loc_count(self.db), self.original_count)
        con = sqlite3.connect(self.db)
        try:
            self.assertEqual(con.execute("PRAGMA integrity_check").fetchone()[0], "ok")
        finally:
            con.close()
        self._assert_no_temps_or_sidecars()
        self.assertEqual(keep.read_text(encoding="utf-8"), "do not delete")
        self.assertEqual(other_raw.read_bytes(), b"foreign raw file")
        self.assertEqual(self.manifest.read_bytes(), self.manifest_bytes)
        backup = self.state_dir / install_pilot.BACKUP_FILENAME
        self.assertEqual(backup.read_bytes(), self.original_bytes)

        status = self._run_cli("status")
        self.assertEqual(status.returncode, 0, status.stderr)
        status_data = json.loads(status.stdout)
        self.assertEqual(status_data["state"], "installed")
        self.assertEqual(status_data["package_version"], "pilot-test-1")
        self.assertTrue(status_data["backup_valid"])
        self.assertFalse(status_data["pending_recovered"])

        second = self._install_cli()
        self.assertEqual(second.returncode, 0, second.stderr)
        self.assertEqual(hashlib.sha256(self.db.read_bytes()).hexdigest(), installed_hash)
        self.assertEqual(backup.read_bytes(), self.original_bytes)
        self._assert_no_temps_or_sidecars()

        restored = self._run_cli("restore")
        self.assertEqual(restored.returncode, 0, restored.stderr)
        self.assertEqual(json.loads(restored.stdout)["result"], "restored")
        self.assertEqual(self.db.read_bytes(), self.original_bytes)
        self.assertFalse((self.state_dir / install_pilot.STATE_FILENAME).exists())
        self.assertEqual(keep.read_text(encoding="utf-8"), "do not delete")
        self.assertEqual(other_raw.read_bytes(), b"foreign raw file")
        self.assertEqual(self.manifest.read_bytes(), self.manifest_bytes)
        self._assert_no_temps_or_sidecars()

        status = self._run_cli("status")
        self.assertEqual(json.loads(status.stdout)["state"], "original")
        again = self._run_cli("restore")
        self.assertEqual(again.returncode, 0, again.stderr)
        self.assertEqual(json.loads(again.stdout)["result"], "already_original")

    def test_locid_atomicity_and_title_exclusion(self):
        entries = [
            self._entry(1, 0),
            self._entry(1, 1),
            self._entry(10, 0),
            self._entry(10, 1),
            self._entry(11, 1, source_sha="0" * 64),
            self._entry(12, 1),
            self._entry(14, 1),
            self._entry(
                14,
                2,
                source_sha=hashlib.sha256(b"not present").hexdigest(),
            ),
            self._entry(999, 1, source_text="missing row"),
        ]
        package_sha = self._write_package(entries)
        result = self._install_cli(package_sha)
        self.assertEqual(result.returncode, 0, result.stderr)
        report = json.loads(result.stdout)["report"]
        self.assertEqual(report["package_entries"], 9)
        self.assertEqual(report["applied_loc_ids"], 1)
        self.assertEqual(report["applied_entries"], 1)
        self.assertEqual(report["skipped_loc_ids"], 5)
        self.assertEqual(report["skipped_entries"], 8)
        self.assertEqual(report["title_entries_skipped"], 2)
        self.assertEqual(report["title_excluded_loc_ids"], 3)
        self.assertEqual(
            report["skip_reasons"],
            {
                "title": 1,
                "missing_formatted": 1,
                "source_mismatch": 1,
                "extra_formatted": 1,
                "missing_loc_id": 1,
            },
        )
        en, _ = self._db_rows()
        self.assertEqual(en[(1, 0)], "Title zero")
        self.assertEqual(en[(1, 1)], "Title one")
        self.assertEqual(en[(10, 0)], "Flavor ten")
        self.assertEqual(en[(10, 1)], "Rule ten")
        self.assertEqual(en[(10, 2)], "Formatted ten")
        self.assertEqual(en[(11, 1)], "Shared rule")
        self.assertEqual(en[(12, 1)], "RU 12:1")
        self.assertEqual(en[(14, 1)], "Subtype rule")
        self.assertNotIn((14, 2), en)
        self.assertNotIn(999, {key[0] for key in en})
        self._assert_no_temps_or_sidecars()

    def test_package_validation_refuses_without_writes(self):
        cases = []
        valid_doc = {
            "schema_version": 1,
            "version": "pilot-test-1",
            "source_db_sha256": self.original_hash,
            "entries": self._valid_entries(),
        }
        cases.append(("wrong_sha", self._write_package(self._valid_entries()), "0" * 64))
        raw_bad = b"{not valid json"
        cases.append(("malformed", self._write_package_bytes(raw_bad), None))
        bad_schema = dict(valid_doc, schema_version=2)
        cases.append(
            (
                "schema_version",
                self._write_package_bytes(json.dumps(bad_schema).encode("utf-8")),
                None,
            )
        )
        bad_source = dict(valid_doc, source_db_sha256="f" * 64)
        cases.append(
            (
                "source_hash",
                self._write_package_bytes(json.dumps(bad_source).encode("utf-8")),
                None,
            )
        )
        duplicate = dict(
            valid_doc,
            entries=[self._entry(12, 1), self._entry(12, 1)],
        )
        cases.append(
            (
                "duplicate",
                self._write_package_bytes(json.dumps(duplicate).encode("utf-8")),
                None,
            )
        )
        empty_text = dict(
            valid_doc,
            entries=[self._entry(12, 1, ru_text="")],
        )
        cases.append(
            (
                "empty_text",
                self._write_package_bytes(json.dumps(empty_text).encode("utf-8")),
                None,
            )
        )
        for label, package_sha, passed_sha in cases:
            with self.subTest(label=label):
                result = self._run_cli(
                    "install", passed_sha if passed_sha is not None else package_sha
                )
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(self.db.read_bytes(), self.original_bytes)
                self.assertFalse((self.state_dir / install_pilot.STATE_FILENAME).exists())
                self.assertFalse((self.state_dir / install_pilot.PENDING_FILENAME).exists())
                self._assert_no_temps_or_sidecars()

    def test_unsupported_schema_and_corrupt_sqlite_refused(self):
        self.db.unlink()
        con = sqlite3.connect(self.db)
        try:
            con.executescript(
                """
                CREATE TABLE Cards(
                    GrpId INT PRIMARY KEY NOT NULL,
                    TitleId INT NOT NULL,
                    AltTitleId INT NOT NULL
                );
                CREATE TABLE Localizations_enUS(
                    LocId INT NOT NULL,
                    Formatted INT NOT NULL,
                    Loc TEXT,
                    PRIMARY KEY (LocId, Formatted)
                );
                """
            )
            con.commit()
        finally:
            con.close()
        bad_bytes = self.db.read_bytes()
        self._write_manifest_for(bad_bytes)
        package_sha = self._write_package(
            [], source_sha=hashlib.sha256(bad_bytes).hexdigest()
        )
        result = self._install_cli(package_sha)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.db.read_bytes(), bad_bytes)
        self.assertFalse(self.state_dir.exists())
        self._assert_no_temps_or_sidecars()

        corrupt = b"this is not a sqlite database"
        self.db.write_bytes(corrupt)
        self._write_manifest_for(corrupt)
        package_sha = self._write_package(
            [], source_sha=hashlib.sha256(corrupt).hexdigest()
        )
        result = self._install_cli(package_sha)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.db.read_bytes(), corrupt)
        self.assertFalse(self.state_dir.exists())
        self._assert_no_temps_or_sidecars()

    def test_foreign_sidecar_blocks_without_deleting(self):
        sidecar = Path(str(self.db) + "-wal")
        sidecar.write_bytes(b"foreign sqlite sidecar")
        package_sha = self._write_package(self._valid_entries())
        result = self._install_cli(package_sha)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.db.read_bytes(), self.original_bytes)
        self.assertEqual(sidecar.read_bytes(), b"foreign sqlite sidecar")
        self.assertFalse(self.state_dir.exists())
        self.assertTrue(sidecar.exists())
        for item in self.db_dir.iterdir():
            self.assertNotIn(".tmp-", item.name)

    def test_low_space_blocks_install_and_restore(self):
        package_sha = self._write_package(self._valid_entries())
        usage_stub = type("Usage", (), {"total": 100, "used": 90, "free": 10})()
        argv = self._install_argv(package_sha)
        with mock.patch.object(install_pilot, "is_game_running", return_value=False), \
             mock.patch.object(install_pilot.shutil, "disk_usage", return_value=usage_stub):
            code, _, stderr = self._main_in_process(argv)
        self.assertEqual(code, 1)
        self.assertIn("space", stderr.lower())
        self.assertEqual(self.db.read_bytes(), self.original_bytes)
        self.assertFalse(self.state_dir.exists())
        self._assert_no_temps_or_sidecars()

        self.assertEqual(self._install_cli(package_sha).returncode, 0)
        installed_bytes = self.db.read_bytes()
        restore_argv = [
            "restore",
            "--database",
            str(self.db),
            "--manifest",
            str(self.manifest),
            "--state-dir",
            str(self.state_dir),
        ]
        with mock.patch.object(install_pilot, "is_game_running", return_value=False), \
             mock.patch.object(install_pilot.shutil, "disk_usage", return_value=usage_stub):
            code, _, stderr = self._main_in_process(restore_argv)
        self.assertEqual(code, 1)
        self.assertIn("space", stderr.lower())
        self.assertEqual(self.db.read_bytes(), installed_bytes)
        self._assert_no_temps_or_sidecars()

    def test_mtga_running_blocks_and_rechecks_before_replace(self):
        package_sha = self._write_package(self._valid_entries())
        argv = self._install_argv(package_sha)
        with mock.patch.object(install_pilot, "is_game_running", return_value=True):
            code, _, stderr = self._main_in_process(argv)
        self.assertEqual(code, 1)
        self.assertIn("running", stderr.lower())
        self.assertEqual(self.db.read_bytes(), self.original_bytes)
        self._assert_no_temps_or_sidecars()

        with mock.patch.object(install_pilot, "is_game_running", side_effect=[False, True]):
            code, _, stderr = self._main_in_process(argv)
        self.assertEqual(code, 1)
        self.assertEqual(self.db.read_bytes(), self.original_bytes)
        self.assertFalse((self.state_dir / install_pilot.PENDING_FILENAME).exists())
        self.assertFalse((self.state_dir / install_pilot.STATE_FILENAME).exists())
        self._assert_no_temps_or_sidecars()

        self.assertEqual(self._install_cli(package_sha).returncode, 0)
        installed_bytes = self.db.read_bytes()
        restore_argv = [
            "restore",
            "--database",
            str(self.db),
            "--manifest",
            str(self.manifest),
            "--state-dir",
            str(self.state_dir),
        ]
        with mock.patch.object(install_pilot, "is_game_running", side_effect=[False, True]):
            code, _, _ = self._main_in_process(restore_argv)
        self.assertEqual(code, 1)
        self.assertEqual(self.db.read_bytes(), installed_bytes)
        self.assertTrue((self.state_dir / install_pilot.STATE_FILENAME).exists())
        self._assert_no_temps_or_sidecars()

    def test_write_into_real_arena_or_symlink_is_refused(self):
        package_sha = self._write_package(self._valid_entries())
        fake_root = self.root / "fake_arena"
        raw = fake_root / "Downloads" / "Raw"
        raw.mkdir(parents=True)
        fake_db = raw / self.db.name
        shutil.copy2(self.db, fake_db)
        fake_root_before = fake_db.read_bytes()

        with mock.patch.object(install_pilot, "REAL_ARENA_ROOT", fake_root), \
             mock.patch.object(install_pilot, "is_game_running", return_value=False):
            code, _, stderr = self._main_in_process(
                self._install_argv(package_sha, database=fake_db)
            )
            self.assertEqual(code, 1)
            self.assertIn("real Arena", stderr)
            self.assertEqual(fake_db.read_bytes(), fake_root_before)

            link_db = self.root / "linked_db.mtga"
            os.symlink(fake_db, link_db)
            code, _, _ = self._main_in_process(
                self._install_argv(package_sha, database=link_db)
            )
            self.assertEqual(code, 1)
            self.assertEqual(fake_db.read_bytes(), fake_root_before)

            linked_state = self.root / "linked_state"
            os.symlink(fake_root, linked_state)
            code, _, _ = self._main_in_process(
                self._install_argv(package_sha, state_dir=linked_state)
            )
            self.assertEqual(code, 1)
            self.assertEqual(self.db.read_bytes(), self.original_bytes)
            self.assertFalse((fake_root / install_pilot.STATE_FILENAME).exists())
            self.assertFalse((fake_root / install_pilot.PENDING_FILENAME).exists())
            self._assert_no_temps_or_sidecars()

            restore_argv = [
                "restore",
                "--database",
                str(fake_db),
                "--manifest",
                str(self.manifest),
                "--state-dir",
                str(self.state_dir),
            ]
            code, _, _ = self._main_in_process(restore_argv)
            self.assertEqual(code, 1)
            self.assertEqual(fake_db.read_bytes(), fake_root_before)

            case_db = raw.with_name(raw.name.upper()) / self.db.name
            if case_db.exists():
                code, _, stderr = self._main_in_process(
                    self._install_argv(package_sha, database=case_db)
                )
                self.assertEqual(code, 1)
                self.assertIn("real Arena", stderr)
                self.assertEqual(fake_db.read_bytes(), fake_root_before)

                state_inside = fake_root / "TestState"
                state_inside.mkdir()
                case_state = state_inside.with_name(state_inside.name.upper())
                code, _, _ = self._main_in_process(
                    self._install_argv(package_sha, state_dir=case_state)
                )
                self.assertEqual(code, 1)
                self.assertEqual(self.db.read_bytes(), self.original_bytes)
                self.assertEqual(list(state_inside.iterdir()), [])

            self.state_dir.mkdir()
            real_state_link = fake_root / install_pilot.STATE_FILENAME
            os.symlink(real_state_link, self.state_dir / install_pilot.STATE_FILENAME)
            code, _, stderr = self._main_in_process(self._install_argv(package_sha))
            self.assertEqual(code, 1)
            self.assertIn("real Arena", stderr)
            self.assertEqual(self.db.read_bytes(), self.original_bytes)
            self.assertFalse(real_state_link.exists())
            self._assert_no_temps_or_sidecars()

    def test_unknown_database_refused_and_restore_without_backup(self):
        mutated = self.original_bytes + b"unknown modification"
        self.db.write_bytes(mutated)
        package_sha = self._write_package(self._valid_entries())
        install = self._install_cli(package_sha)
        self.assertNotEqual(install.returncode, 0)
        self.assertEqual(self.db.read_bytes(), mutated)
        restore = self._run_cli("restore")
        self.assertNotEqual(restore.returncode, 0)
        self.assertEqual(self.db.read_bytes(), mutated)
        self.assertFalse(self.state_dir.exists())
        self._assert_no_temps_or_sidecars()

    def test_corrupt_backup_never_deletes_database(self):
        self.assertEqual(self._install_cli().returncode, 0)
        installed_bytes = self.db.read_bytes()
        backup = self.state_dir / install_pilot.BACKUP_FILENAME
        backup.write_bytes(b"corrupted backup")
        keep = self.db_dir / "keep.txt"
        keep.write_text("stay", encoding="utf-8")

        reinstall = self._install_cli(
            self._write_package(self._valid_entries())
        )
        self.assertNotEqual(reinstall.returncode, 0)
        self.assertEqual(self.db.read_bytes(), installed_bytes)

        restore = self._run_cli("restore")
        self.assertNotEqual(restore.returncode, 0)
        self.assertIn("backup", restore.stderr.lower())
        self.assertTrue(self.db.exists())
        self.assertEqual(self.db.read_bytes(), installed_bytes)
        self.assertEqual(keep.read_text(encoding="utf-8"), "stay")
        self.assertTrue(self.manifest.exists())
        self._assert_no_temps_or_sidecars()

    def test_markup_and_placeholders_preserved_per_variant(self):
        entries = [
            self._entry(15, 0, ru_text="Вкус с {R}"),
            self._entry(15, 1, ru_text="Курсивный вкус."),
            self._entry(16, 1, ru_text="Нанесите {2}{W} урона."),
        ]
        package_sha = self._write_package(entries)
        result = self._install_cli(package_sha)
        self.assertEqual(result.returncode, 0, result.stderr)
        report = json.loads(result.stdout)["report"]
        self.assertEqual(report["applied_loc_ids"], 1)
        self.assertEqual(report["applied_entries"], 1)
        self.assertEqual(report["skip_reasons"], {"markup": 1})
        en, _ = self._db_rows()
        self.assertEqual(en[(15, 0)], "Flavor with {R}")
        self.assertEqual(en[(15, 1)], "<i>Italic flavor.</i>")
        self.assertEqual(en[(16, 1)], "Нанесите {2}{W} урона.")

    def test_zero_applied_rows_refuses_without_writes(self):
        entries = [self._entry(1, 1), self._entry(12, 1, source_sha="0" * 64)]
        package_sha = self._write_package(entries)
        result = self._install_cli(package_sha)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("zero", result.stderr.lower())
        self.assertEqual(self.db.read_bytes(), self.original_bytes)
        self.assertFalse(self.state_dir.exists())
        self._assert_no_temps_or_sidecars()

    def test_damaged_state_does_not_overwrite_unknown_and_reports_backup(self):
        self.assertEqual(self._install_cli().returncode, 0)
        installed_bytes = self.db.read_bytes()
        backup = self.state_dir / install_pilot.BACKUP_FILENAME
        original_backup = backup.read_bytes()
        state_path = self.state_dir / install_pilot.STATE_FILENAME
        state_path.write_text("{broken json", encoding="utf-8")

        status = self._run_cli("status")
        self.assertEqual(status.returncode, 0, status.stderr)
        status_data = json.loads(status.stdout)
        self.assertEqual(status_data["state"], "unknown")
        self.assertIn("state_error", status_data)
        self.assertTrue(status_data["backup_valid"])
        self.assertIn("verified original backup", status_data["diagnostic"])

        package_sha = self._write_package(self._valid_entries())
        install = self._install_cli(package_sha)
        self.assertNotEqual(install.returncode, 0)
        self.assertIn("state", install.stderr.lower())
        self.assertIn("verified original backup", install.stderr.lower())
        self.assertEqual(self.db.read_bytes(), installed_bytes)

        restore = self._run_cli("restore")
        self.assertNotEqual(restore.returncode, 0)
        self.assertIn("verified original backup", restore.stderr.lower())
        self.assertTrue(self.db.exists())
        self.assertEqual(self.db.read_bytes(), installed_bytes)
        self.assertEqual(state_path.read_text(encoding="utf-8"), "{broken json")
        self.assertEqual(backup.read_bytes(), original_backup)
        self._assert_no_temps_or_sidecars()

        moved = self.root / "unknown-moved-aside.mtga"
        self.db.rename(moved)
        restored = self._run_cli("restore")
        self.assertEqual(restored.returncode, 0, restored.stderr)
        self.assertEqual(self.db.read_bytes(), self.original_bytes)
        self.assertEqual(moved.read_bytes(), installed_bytes)
        self.assertFalse(state_path.exists())
        self._assert_no_temps_or_sidecars()

    def test_unknown_active_with_valid_backup_not_overwritten(self):
        self.assertEqual(self._install_cli().returncode, 0)
        backup = self.state_dir / install_pilot.BACKUP_FILENAME
        self.assertTrue(backup.exists())
        unknown = self.original_bytes + b"foreign change"
        self.db.write_bytes(unknown)
        restore = self._run_cli("restore")
        self.assertNotEqual(restore.returncode, 0)
        self.assertIn("verified original backup", restore.stderr.lower())
        self.assertTrue(self.db.exists())
        self.assertEqual(self.db.read_bytes(), unknown)
        self._assert_no_temps_or_sidecars()

    def test_temp_copy_checked_before_edit(self):
        package_sha = self._write_package(self._valid_entries())
        real_copy = install_pilot._copy_to_temp

        def corrupt_copy(source, target_dir, prefix):
            temp_path = real_copy(source, target_dir, prefix)
            with open(temp_path, "r+b") as handle:
                handle.seek(0)
                handle.write(b"X")
            return temp_path

        with mock.patch.object(install_pilot, "is_game_running", return_value=False), \
             mock.patch.object(install_pilot, "_copy_to_temp", side_effect=corrupt_copy):
            code, _, stderr = self._main_in_process(self._install_argv(package_sha))
        self.assertEqual(code, 1)
        self.assertIn("temporary copy", stderr.lower())
        self.assertEqual(self.db.read_bytes(), self.original_bytes)
        self._assert_no_temps_or_sidecars()

    def test_keyboard_interrupt_cleans_temp_and_pending(self):
        package_sha = self._write_package(self._valid_entries())
        with mock.patch.object(
            install_pilot, "_ensure_game_closed", side_effect=[None, KeyboardInterrupt()]
        ):
            code, _, stderr = self._main_in_process(self._install_argv(package_sha))
        self.assertEqual(code, 130)
        self.assertIn("interrupted", stderr.lower())
        self.assertEqual(self.db.read_bytes(), self.original_bytes)
        pending = self.state_dir / install_pilot.PENDING_FILENAME
        self.assertFalse(pending.exists())
        self.assertFalse((self.state_dir / install_pilot.STATE_FILENAME).exists())
        self._assert_no_temps_or_sidecars()

    def test_backup_sidecars_block_before_overwriting_backup(self):
        self.state_dir.mkdir()
        backup = self.state_dir / install_pilot.BACKUP_FILENAME
        backup.write_bytes(b"preexisting backup")
        sidecars = []
        for suffix in ("-wal", "-shm", "-journal"):
            sidecar = Path(str(backup) + suffix)
            sidecar.write_bytes(("foreign " + suffix).encode("ascii"))
            sidecars.append((sidecar, sidecar.read_bytes()))
        package_sha = self._write_package(self._valid_entries())
        result = self._install_cli(package_sha)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("backup", result.stderr.lower())
        self.assertEqual(self.db.read_bytes(), self.original_bytes)
        self.assertEqual(backup.read_bytes(), b"preexisting backup")
        for sidecar, content in sidecars:
            self.assertTrue(sidecar.exists())
            self.assertEqual(sidecar.read_bytes(), content)
        self.assertFalse((self.state_dir / install_pilot.STATE_FILENAME).exists())
        self.assertFalse((self.state_dir / install_pilot.PENDING_FILENAME).exists())
        self._assert_no_temps_or_sidecars()

    def test_backup_verified_after_creation_before_install(self):
        package_sha = self._write_package(self._valid_entries())
        with mock.patch.object(install_pilot, "is_game_running", return_value=False), \
             mock.patch.object(
                 install_pilot, "_backup_is_valid", side_effect=[False, False]
             ) as backup_check:
            code, _, stderr = self._main_in_process(self._install_argv(package_sha))
        self.assertEqual(code, 1)
        self.assertEqual(backup_check.call_count, 2)
        self.assertIn("backup", stderr.lower())
        self.assertEqual(self.db.read_bytes(), self.original_bytes)
        self.assertFalse((self.state_dir / install_pilot.STATE_FILENAME).exists())
        self.assertFalse((self.state_dir / install_pilot.PENDING_FILENAME).exists())
        self._assert_no_temps_or_sidecars()

    def test_restore_cleans_damaged_state_on_official_database(self):
        self.state_dir.mkdir()
        state_path = self.state_dir / install_pilot.STATE_FILENAME
        pending_path = self.state_dir / install_pilot.PENDING_FILENAME
        state_path.write_text("{broken state", encoding="utf-8")
        pending_path.write_text("not json", encoding="utf-8")

        restored = self._run_cli("restore")
        self.assertEqual(restored.returncode, 0, restored.stderr)
        data = json.loads(restored.stdout)
        self.assertEqual(data["result"], "already_original")
        self.assertIn("removed damaged state files", data["warning"])
        self.assertEqual(self.db.read_bytes(), self.original_bytes)
        self.assertFalse(state_path.exists())
        self.assertFalse(pending_path.exists())

        install = self._install_cli()
        self.assertEqual(install.returncode, 0, install.stderr)
        self.assertEqual(json.loads(install.stdout)["result"], "installed")
        self.assertNotEqual(self.db.read_bytes(), self.original_bytes)
        status = self._run_cli("status")
        self.assertEqual(status.returncode, 0, status.stderr)
        self.assertEqual(json.loads(status.stdout)["state"], "installed")

    def test_reusing_state_dir_for_another_original_refuses_and_preserves(self):
        self.assertEqual(self._install_cli().returncode, 0)
        state_path = self.state_dir / install_pilot.STATE_FILENAME
        backup = self.state_dir / install_pilot.BACKUP_FILENAME
        state_a = state_path.read_bytes()
        backup_a = backup.read_bytes()

        def build_alt_db(path, text):
            path.parent.mkdir(parents=True)
            con = sqlite3.connect(path)
            try:
                con.executescript(
                    """
                    CREATE TABLE Cards(
                        GrpId INT PRIMARY KEY NOT NULL,
                        TitleId INT NOT NULL,
                        AltTitleId INT NOT NULL,
                        InterchangeableTitleId INT NOT NULL,
                        SubtypeTextId INT NOT NULL
                    );
                    CREATE TABLE Localizations_enUS(
                        LocId INT NOT NULL,
                        Formatted INT NOT NULL,
                        Loc TEXT,
                        PRIMARY KEY (LocId, Formatted)
                    );
                    """
                )
                con.execute("INSERT INTO Cards VALUES (999, 1, 0, 0, 0)")
                con.execute("INSERT INTO Localizations_enUS VALUES (1, 1, ?)", (text,))
                con.commit()
            finally:
                con.close()
            return path.read_bytes()

        def write_other_manifest(path, name, raw):
            digest = hashlib.sha256(raw).hexdigest()
            document = {
                "Assets": [
                    {
                        "AssetType": "Raw",
                        "Length": len(raw),
                        "Name": name,
                        "sha256": base64.b64encode(bytes.fromhex(digest)).decode("ascii"),
                    }
                ]
            }
            path.write_text(json.dumps(document), encoding="utf-8")
            return digest

        def write_other_package(path, source_hash):
            document = {
                "schema_version": 1,
                "version": "other-base",
                "source_db_sha256": source_hash,
                "entries": [],
            }
            path.write_text(json.dumps(document), encoding="utf-8")
            return hashlib.sha256(path.read_bytes()).hexdigest()

        def run_for(action, database, manifest, package=None, package_sha=None):
            command = [
                sys.executable,
                str(SCRIPT),
                action,
                "--database",
                str(database),
                "--manifest",
                str(manifest),
                "--state-dir",
                str(self.state_dir),
            ]
            if package is not None:
                command.extend(["--package", str(package), "--sha256", package_sha])
            return subprocess.run(
                command,
                cwd=str(ROOT),
                env=self.env,
                text=True,
                capture_output=True,
            )

        b_db = self.root / "base_b" / "Raw_CardDatabase_fedcba9876543210.mtga"
        raw_b = build_alt_db(b_db, "Different original text")
        b_manifest = self.root / "Manifest_b.mtga"
        b_hash = write_other_manifest(b_manifest, b_db.name, raw_b)
        b_package = self.root / "package_b.json"
        b_sha = write_other_package(b_package, b_hash)

        result = run_for("install", b_db, b_manifest, b_package, b_sha)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("separate --state-dir", result.stderr)
        self.assertIn("another database", result.stderr)
        self.assertEqual(b_db.read_bytes(), raw_b)
        self.assertEqual(state_path.read_bytes(), state_a)
        self.assertEqual(backup.read_bytes(), backup_a)

        result = run_for("restore", b_db, b_manifest)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("separate --state-dir", result.stderr)
        self.assertEqual(b_db.read_bytes(), raw_b)
        self.assertEqual(state_path.read_bytes(), state_a)
        self.assertEqual(backup.read_bytes(), backup_a)

        b2_db = self.root / "base_b2" / self.db.name
        raw_b2 = build_alt_db(b2_db, "Same name, different original")
        b2_manifest = self.root / "Manifest_b2.mtga"
        b2_hash = write_other_manifest(b2_manifest, b2_db.name, raw_b2)
        b2_package = self.root / "package_b2.json"
        b2_sha = write_other_package(b2_package, b2_hash)
        result = run_for("install", b2_db, b2_manifest, b2_package, b2_sha)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("separate --state-dir", result.stderr)
        self.assertEqual(b2_db.read_bytes(), raw_b2)
        self.assertEqual(state_path.read_bytes(), state_a)
        self.assertEqual(backup.read_bytes(), backup_a)

        state_path.unlink()
        result = run_for("install", b_db, b_manifest, b_package, b_sha)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("separate --state-dir", result.stderr)
        self.assertIn("backup", result.stderr.lower())
        self.assertEqual(b_db.read_bytes(), raw_b)
        self.assertEqual(backup.read_bytes(), backup_a)
        result = run_for("restore", b_db, b_manifest)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("separate --state-dir", result.stderr)
        self.assertEqual(b_db.read_bytes(), raw_b)
        self.assertEqual(backup.read_bytes(), backup_a)

        state_path.write_text("{broken state", encoding="utf-8")
        result = run_for("install", b_db, b_manifest, b_package, b_sha)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("separate --state-dir", result.stderr)
        self.assertEqual(b_db.read_bytes(), raw_b)
        self.assertEqual(backup.read_bytes(), backup_a)
        self.assertEqual(state_path.read_text(encoding="utf-8"), "{broken state")
        self._assert_no_temps_or_sidecars()

    def test_crash_between_replace_and_state_write_recovers(self):
        package_sha = self._write_package(self._valid_entries())
        argv = self._install_argv(package_sha)
        real_atomic = install_pilot._atomic_write_json

        def crash_on_state(path, data):
            if Path(path).name == install_pilot.STATE_FILENAME:
                raise OSError("simulated crash before state write")
            return real_atomic(path, data)

        with mock.patch.object(install_pilot, "is_game_running", return_value=False), \
             mock.patch.object(install_pilot, "_atomic_write_json", side_effect=crash_on_state):
            code, _, _ = self._main_in_process(argv)
        self.assertEqual(code, 1)
        installed_bytes = self.db.read_bytes()
        self.assertNotEqual(installed_bytes, self.original_bytes)
        self.assertTrue((self.state_dir / install_pilot.PENDING_FILENAME).exists())
        self.assertFalse((self.state_dir / install_pilot.STATE_FILENAME).exists())

        status = self._run_cli("status")
        self.assertEqual(status.returncode, 0, status.stderr)
        status_data = json.loads(status.stdout)
        self.assertEqual(status_data["state"], "installed")
        self.assertTrue(status_data["pending_recovered"])

        second = self._install_cli(package_sha)
        self.assertEqual(second.returncode, 0, second.stderr)
        self.assertEqual(self.db.read_bytes(), installed_bytes)
        self.assertTrue((self.state_dir / install_pilot.STATE_FILENAME).exists())
        self.assertFalse((self.state_dir / install_pilot.PENDING_FILENAME).exists())

        restored = self._run_cli("restore")
        self.assertEqual(restored.returncode, 0, restored.stderr)
        self.assertEqual(self.db.read_bytes(), self.original_bytes)


    def test_pair_install_status_reinstall_restore(self):
        fixture = self._prepare_pair_fixture()
        client_original_rows = self._client_rows(fixture["client_db"])
        client_schema = self._schema_snapshot(fixture["client_db"])

        install = self._run_pair_cli("install", fixture)
        self.assertEqual(install.returncode, 0, install.stderr)
        data = json.loads(install.stdout)
        self.assertEqual(data["result"], "installed")
        card_hash = hashlib.sha256(self.db.read_bytes()).hexdigest()
        client_hash = hashlib.sha256(fixture["client_db"].read_bytes()).hexdigest()
        self.assertEqual(data["installed_sha256"], card_hash)
        self.assertEqual(data["client"]["installed_sha256"], client_hash)
        self.assertNotEqual(self.db.read_bytes(), self.original_bytes)
        self.assertNotEqual(fixture["client_db"].read_bytes(), fixture["client_bytes"])

        rows = self._client_rows(fixture["client_db"])
        self.assertEqual(rows["AbilityHanger/Keyword/Alpha_Title"][2], "Альфа")
        self.assertEqual(
            rows["AbilityHanger/Keyword/Alpha_Body"][2],
            "<i>Посмотрите 3 карты.</i>",
        )
        self.assertEqual(
            rows["AbilityHanger/Keyword/Beta_Body"][2], "Нанесите {X} урона."
        )
        self.assertEqual(rows["Other/UI_String"][2], "Keep me")
        for key in rows:
            self.assertEqual(rows[key][1], client_original_rows[key][1])
            self.assertEqual(rows[key][3], client_original_rows[key][3])
        self.assertEqual(self._schema_snapshot(fixture["client_db"]), client_schema)
        self.assertEqual(
            self._loc_count(fixture["client_db"]),
            len(client_original_rows),
        )

        self.assertEqual(
            (self.state_dir / install_pilot.BACKUP_FILENAME).read_bytes(),
            self.original_bytes,
        )
        self.assertEqual(
            (self.state_dir / install_pilot.CLIENT_BACKUP_FILENAME).read_bytes(),
            fixture["client_bytes"],
        )
        self.assertFalse(
            (self.state_dir / install_pilot.PAIR_JOURNAL_FILENAME).exists()
        )
        self.assertEqual(self.manifest.read_bytes(), self.manifest_bytes)
        self.assertEqual(
            fixture["client_manifest"].read_bytes(),
            fixture["client_manifest_bytes"],
        )
        state_doc = json.loads(
            (self.state_dir / install_pilot.STATE_FILENAME).read_text(encoding="utf-8")
        )
        self.assertIn("client", state_doc)
        self._assert_pair_no_artifacts(fixture)

        status = self._run_pair_cli("status", fixture)
        self.assertEqual(status.returncode, 0, status.stderr)
        status_data = json.loads(status.stdout)
        self.assertEqual(status_data["state"], "installed")
        self.assertEqual(status_data["client_state"], "installed")

        second = self._run_pair_cli("install", fixture)
        self.assertEqual(second.returncode, 0, second.stderr)
        self.assertEqual(
            hashlib.sha256(self.db.read_bytes()).hexdigest(), card_hash
        )
        self.assertEqual(
            hashlib.sha256(fixture["client_db"].read_bytes()).hexdigest(),
            client_hash,
        )
        self._assert_pair_no_artifacts(fixture)

        restored = self._run_pair_cli("restore", fixture)
        self.assertEqual(restored.returncode, 0, restored.stderr)
        self.assertEqual(json.loads(restored.stdout)["result"], "restored")
        self.assertEqual(self.db.read_bytes(), self.original_bytes)
        self.assertEqual(fixture["client_db"].read_bytes(), fixture["client_bytes"])
        self.assertFalse(
            (self.state_dir / install_pilot.STATE_FILENAME).exists()
        )
        self.assertEqual(self.manifest.read_bytes(), self.manifest_bytes)
        self.assertEqual(
            fixture["client_manifest"].read_bytes(),
            fixture["client_manifest_bytes"],
        )
        self._assert_pair_no_artifacts(fixture)
        again = self._run_pair_cli("restore", fixture)
        self.assertEqual(again.returncode, 0, again.stderr)
        self.assertEqual(json.loads(again.stdout)["result"], "already_original")

    def test_pair_validation_refuses_without_partial_changes(self):
        fixture = self._prepare_pair_fixture()

        def write_mechanics(doc):
            fixture["mechanics"].write_text(
                json.dumps(doc, ensure_ascii=False), encoding="utf-8"
            )
            return hashlib.sha256(fixture["mechanics"].read_bytes()).hexdigest()

        def assert_untouched():
            self.assertEqual(self.db.read_bytes(), self.original_bytes)
            self.assertEqual(
                fixture["client_db"].read_bytes(), fixture["client_bytes"]
            )
            self.assertFalse(self.state_dir.exists())

        result = self._run_pair_cli("install", fixture, mechanics_sha="0" * 64)
        self.assertNotEqual(result.returncode, 0)
        assert_untouched()

        doc = json.loads(json.dumps(fixture["mechanics_doc"]))
        doc["entries"][2]["ru_text"] = "Нанесите X урона."
        result = self._run_pair_cli(
            "install", fixture, mechanics_sha=write_mechanics(doc)
        )
        self.assertNotEqual(result.returncode, 0)
        assert_untouched()

        doc = json.loads(json.dumps(fixture["mechanics_doc"]))
        doc["entries"][0]["source_sha256"] = "0" * 64
        result = self._run_pair_cli(
            "install", fixture, mechanics_sha=write_mechanics(doc)
        )
        self.assertNotEqual(result.returncode, 0)
        assert_untouched()

        doc = json.loads(json.dumps(fixture["mechanics_doc"]))
        extra = json.loads(json.dumps(doc["entries"][2]))
        extra["group"] = "Gamma"
        extra["key"] = "AbilityHanger/Keyword/Missing_Body"
        extra["source_text"] = "Missing"
        extra["source_sha256"] = hashlib.sha256(b"Missing").hexdigest()
        extra["ru_text"] = "Пропуск"
        extra.pop("markup", None)
        doc["entries"].append(extra)
        doc["entry_count"] = len(doc["entries"])
        doc["group_count"] = 3
        result = self._run_pair_cli(
            "install", fixture, mechanics_sha=write_mechanics(doc)
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("missing", result.stderr.lower())
        assert_untouched()

        reject = subprocess.run(
            [
                sys.executable,
                str(SCRIPT),
                "restore",
                "--database",
                str(self.db),
                "--manifest",
                str(self.manifest),
                "--state-dir",
                str(self.state_dir),
                "--client-database",
                str(fixture["client_db"]),
                "--mechanics",
                str(fixture["mechanics"]),
                "--mechanics-sha256",
                fixture["mechanics_sha"],
            ],
            cwd=str(ROOT),
            env=self.env,
            text=True,
            capture_output=True,
        )
        self.assertNotEqual(reject.returncode, 0)

        arena = subprocess.run(
            [
                sys.executable,
                str(SCRIPT),
                "status",
                "--arena",
                "--client-database",
                str(fixture["client_db"]),
            ],
            cwd=str(ROOT),
            env=self.env,
            text=True,
            capture_output=True,
        )
        self.assertNotEqual(arena.returncode, 0)

    def test_pair_second_replace_failure_rolls_back(self):
        fixture = self._prepare_pair_fixture()
        real_replace = install_pilot.os.replace

        def fail_second(src, dst):
            if (
                Path(dst).resolve(strict=False)
                == fixture["client_db"].resolve(strict=False)
                and Path(src).name.startswith("." + fixture["client_db"].name + ".tmp-")
            ):
                raise OSError("simulated second replace failure")
            return real_replace(src, dst)

        with mock.patch.object(
            install_pilot, "is_game_running", return_value=False
        ), mock.patch.object(
            install_pilot.os, "replace", side_effect=fail_second
        ):
            code, _, stderr = self._main_in_process(
                self._pair_install_argv(fixture)
            )
        self.assertEqual(code, 1)
        self.assertIn("simulated second replace failure", stderr)
        self.assertEqual(self.db.read_bytes(), self.original_bytes)
        self.assertEqual(fixture["client_db"].read_bytes(), fixture["client_bytes"])
        self.assertFalse((self.state_dir / install_pilot.STATE_FILENAME).exists())
        self._assert_pair_no_artifacts(fixture)

    def test_pair_interrupted_and_crash_recovery(self):
        fixture = self._prepare_pair_fixture()
        real_replace = install_pilot.os.replace
        real_recover = install_pilot._recover_pair_journal
        calls = {"recover": 0}

        def fail_client(src, dst):
            if (
                Path(dst).resolve(strict=False)
                == fixture["client_db"].resolve(strict=False)
                and Path(src).name.startswith("." + fixture["client_db"].name + ".tmp-")
            ):
                raise OSError("simulated second replace failure")
            return real_replace(src, dst)

        def crash_on_second_recovery(*args, **kwargs):
            calls["recover"] += 1
            if calls["recover"] == 1:
                return real_recover(*args, **kwargs)
            raise OSError("simulated process crash")

        with mock.patch.object(
            install_pilot, "is_game_running", return_value=False
        ), mock.patch.object(
            install_pilot.os, "replace", side_effect=fail_client
        ), mock.patch.object(
            install_pilot,
            "_recover_pair_journal",
            side_effect=crash_on_second_recovery,
        ):
            code, _, _ = self._main_in_process(
                self._pair_install_argv(fixture)
            )
        self.assertEqual(code, 1)
        self.assertNotEqual(self.db.read_bytes(), self.original_bytes)
        self.assertEqual(fixture["client_db"].read_bytes(), fixture["client_bytes"])
        self.assertTrue(
            (self.state_dir / install_pilot.PAIR_JOURNAL_FILENAME).exists()
        )
        self.assertFalse((self.state_dir / install_pilot.STATE_FILENAME).exists())

        recovered = self._run_pair_cli("restore", fixture)
        self.assertEqual(recovered.returncode, 0, recovered.stderr)
        self.assertEqual(self.db.read_bytes(), self.original_bytes)
        self.assertEqual(fixture["client_db"].read_bytes(), fixture["client_bytes"])
        self.assertFalse((self.state_dir / install_pilot.STATE_FILENAME).exists())
        self._assert_pair_no_artifacts(fixture)

        fixture = self._prepare_pair_fixture()
        real_atomic = install_pilot._atomic_write_json
        state_path = self.state_dir / install_pilot.STATE_FILENAME

        def crash_on_state(path, data):
            if Path(path) == state_path:
                raise OSError("simulated crash before state write")
            return real_atomic(path, data)

        with mock.patch.object(
            install_pilot, "is_game_running", return_value=False
        ), mock.patch.object(
            install_pilot, "_atomic_write_json", side_effect=crash_on_state
        ):
            code, _, _ = self._main_in_process(
                self._pair_install_argv(fixture)
            )
        self.assertEqual(code, 1)
        self.assertTrue(
            (self.state_dir / install_pilot.PAIR_JOURNAL_FILENAME).exists()
        )
        self.assertFalse(state_path.exists())

        recovered = self._run_pair_cli("restore", fixture)
        self.assertEqual(recovered.returncode, 0, recovered.stderr)
        self.assertEqual(json.loads(recovered.stdout)["result"], "restored")
        self.assertEqual(self.db.read_bytes(), self.original_bytes)
        self.assertEqual(fixture["client_db"].read_bytes(), fixture["client_bytes"])
        self._assert_pair_no_artifacts(fixture)


    def test_pair_restore_damaged_state_original_and_missing(self):
        fixture = self._prepare_pair_fixture()
        install = self._run_pair_cli("install", fixture)
        self.assertEqual(install.returncode, 0, install.stderr)
        state_path = self.state_dir / install_pilot.STATE_FILENAME
        state_path.write_text("{broken state", encoding="utf-8")
        installed_card = self.db.read_bytes()
        installed_client = fixture["client_db"].read_bytes()

        refused = self._run_pair_cli("restore", fixture)
        self.assertNotEqual(refused.returncode, 0)
        self.assertEqual(self.db.read_bytes(), installed_card)
        self.assertEqual(fixture["client_db"].read_bytes(), installed_client)

        self.db.write_bytes(self.original_bytes)
        fixture["client_db"].write_bytes(fixture["client_bytes"])
        restored = self._run_pair_cli("restore", fixture)
        self.assertEqual(restored.returncode, 0, restored.stderr)
        self.assertEqual(json.loads(restored.stdout)["result"], "already_original")
        self.assertEqual(self.db.read_bytes(), self.original_bytes)
        self.assertEqual(fixture["client_db"].read_bytes(), fixture["client_bytes"])
        self.assertFalse(state_path.exists())

        fixture = self._prepare_pair_fixture()
        install = self._run_pair_cli("install", fixture)
        self.assertEqual(install.returncode, 0, install.stderr)
        state_path = self.state_dir / install_pilot.STATE_FILENAME
        state_path.write_text("{broken state", encoding="utf-8")
        self.db.unlink()
        fixture["client_db"].unlink()
        restored = self._run_pair_cli("restore", fixture)
        self.assertEqual(restored.returncode, 0, restored.stderr)
        self.assertEqual(json.loads(restored.stdout)["result"], "restored")
        self.assertEqual(self.db.read_bytes(), self.original_bytes)
        self.assertEqual(fixture["client_db"].read_bytes(), fixture["client_bytes"])
        self.assertFalse(state_path.exists())
        self._assert_pair_no_artifacts(fixture)

    def test_single_operations_refused_when_pair_journal_exists(self):
        fixture = self._prepare_pair_fixture()
        self.state_dir.mkdir()
        journal = self.state_dir / install_pilot.PAIR_JOURNAL_FILENAME
        journal.write_text("{}", encoding="utf-8")
        package_sha = self._write_package(self._valid_entries())
        install = self._install_cli(package_sha)
        self.assertNotEqual(install.returncode, 0)
        self.assertIn("paired transaction journal", install.stderr.lower())
        self.assertEqual(self.db.read_bytes(), self.original_bytes)
        restore = self._run_cli("restore")
        self.assertNotEqual(restore.returncode, 0)
        self.assertIn("paired transaction journal", restore.stderr.lower())
        self.assertEqual(self.db.read_bytes(), self.original_bytes)
        self.assertTrue(journal.exists())
        self.assertEqual(
            fixture["client_db"].read_bytes(), fixture["client_bytes"]
        )

    def test_pair_manifest_duplicates_dedup_and_conflict(self):
        fixture = self._prepare_pair_fixture()
        duplicate = (
            fixture["client_db"].parent / "Manifest_Localization_duplicate.mtga"
        )
        duplicate.write_bytes(fixture["client_manifest_bytes"])
        install = self._run_pair_cli("install", fixture)
        self.assertEqual(install.returncode, 0, install.stderr)
        self._run_pair_cli("restore", fixture)

        fixture = self._prepare_pair_fixture()
        conflict = fixture["client_db"].parent / "Manifest_Localization_conflict.mtga"
        original = json.loads(fixture["client_manifest_bytes"].decode("utf-8"))
        original["Assets"][0]["sha256"] = base64.b64encode(b"\x02" * 32).decode("ascii")
        conflict.write_text(json.dumps(original), encoding="utf-8")
        install = self._run_pair_cli("install", fixture)
        self.assertNotEqual(install.returncode, 0)
        self.assertEqual(self.db.read_bytes(), self.original_bytes)
        self.assertEqual(
            fixture["client_db"].read_bytes(), fixture["client_bytes"]
        )
        self.assertFalse(self.state_dir.exists())

    def test_manual_operations_forbidden_in_arena_state_root(self):
        fixture = self._prepare_pair_fixture()
        fake_state_root = self.root / "fake_arena_state_root"
        fake_state_root.mkdir()
        inside_db = fake_state_root / self.db.name
        inside_db.write_bytes(self.original_bytes)
        package_sha = fixture["package_sha"]
        with mock.patch.object(
            install_pilot, "ARENA_STATE_ROOT", fake_state_root
        ), mock.patch.object(
            install_pilot, "is_game_running", return_value=False
        ):
            code, _, stderr = self._main_in_process(
                self._install_argv(package_sha, database=inside_db)
            )
            self.assertEqual(code, 1)
            self.assertIn("real arena", stderr.lower())
            self.assertEqual(inside_db.read_bytes(), self.original_bytes)
            code, _, stderr = self._main_in_process(
                self._install_argv(
                    package_sha, state_dir=fake_state_root / "manual_state"
                )
            )
            self.assertEqual(code, 1)
            self.assertIn("real arena", stderr.lower())
            self.assertEqual(self.db.read_bytes(), self.original_bytes)
            self.assertFalse((fake_state_root / "manual_state").exists())

    def test_pair_auto_rollback_foreign_target_and_sidecar(self):
        fixture = self._prepare_pair_fixture()
        real_replace = install_pilot.os.replace

        def foreign_second_target(src, dst):
            result = real_replace(src, dst)
            if (
                Path(dst).resolve(strict=False) == self.db.resolve(strict=False)
                and Path(src).name.startswith("." + self.db.name + ".tmp-")
            ):
                fixture["client_db"].write_bytes(b"foreign client replacement")
            return result

        with mock.patch.object(
            install_pilot, "is_game_running", return_value=False
        ), mock.patch.object(
            install_pilot.os, "replace", side_effect=foreign_second_target
        ):
            code, _, _ = self._main_in_process(
                self._pair_install_argv(fixture)
            )
        self.assertEqual(code, 1)
        self.assertEqual(self.db.read_bytes(), self.original_bytes)
        self.assertEqual(
            fixture["client_db"].read_bytes(), b"foreign client replacement"
        )
        self.assertFalse((self.state_dir / install_pilot.STATE_FILENAME).exists())
        self.assertTrue(
            (self.state_dir / install_pilot.PAIR_JOURNAL_FILENAME).exists()
        )

        fixture = self._prepare_pair_fixture()
        sidecar = Path(str(fixture["client_db"]) + "-wal")

        def add_foreign_sidecar(src, dst):
            result = real_replace(src, dst)
            if (
                Path(dst).resolve(strict=False) == self.db.resolve(strict=False)
                and Path(src).name.startswith("." + self.db.name + ".tmp-")
            ):
                sidecar.write_bytes(b"foreign sidecar")
            return result

        with mock.patch.object(
            install_pilot, "is_game_running", return_value=False
        ), mock.patch.object(
            install_pilot.os, "replace", side_effect=add_foreign_sidecar
        ):
            code, _, _ = self._main_in_process(
                self._pair_install_argv(fixture)
            )
        self.assertEqual(code, 1)
        self.assertEqual(sidecar.read_bytes(), b"foreign sidecar")
        self.assertEqual(
            fixture["client_db"].read_bytes(), fixture["client_bytes"]
        )
        self.assertFalse((self.state_dir / install_pilot.STATE_FILENAME).exists())
        self.assertTrue(
            (self.state_dir / install_pilot.PAIR_JOURNAL_FILENAME).exists()
        )

    def _prepare_arena_pair_fixture(self):
        fixture = self._prepare_pair_fixture()
        probe = self._run_pair_cli("install", fixture)
        self.assertEqual(probe.returncode, 0, probe.stderr)
        result = json.loads(probe.stdout)
        downloads = self.root / "arena_pair_downloads"
        state_root = self.root / "arena_pair_state"
        for directory in (downloads, state_root, self.state_dir):
            shutil.rmtree(directory, ignore_errors=True)
        raw_dir = downloads / "Raw"
        raw_dir.mkdir(parents=True)
        card = raw_dir / self.db.name
        client = raw_dir / fixture["client_db"].name
        card.write_bytes(self.original_bytes)
        client.write_bytes(fixture["client_bytes"])
        manifests = {
            downloads / "Manifest_card.mtga": self.manifest_bytes,
            downloads / "Manifest_client.mtga": fixture["client_manifest_bytes"],
        }
        for path, content in manifests.items():
            path.write_bytes(content)
        fixture.update(
            card=card,
            client=client,
            manifests=manifests,
            state=state_root / "pair-v4",
            language=mock.Mock(return_value=None),
            running=mock.Mock(return_value=False),
        )
        fixture["pins"] = {
            "ARENA_DOWNLOADS_ROOT": downloads,
            "ARENA_STATE_ROOT": state_root,
            "PAIR_CARD_ORIGINAL_SHA256": self.original_hash,
            "PAIR_CLIENT_ORIGINAL_SHA256": hashlib.sha256(
                fixture["client_bytes"]
            ).hexdigest(),
            "PAIR_PACKAGE_SHA256": fixture["package_sha"],
            "PAIR_MECHANICS_SHA256": fixture["mechanics_sha"],
            "PAIR_CARD_RESULT_SHA256": result["installed_sha256"],
            "PAIR_CLIENT_RESULT_SHA256": result["client"]["installed_sha256"],
            "_ensure_english_client_language": fixture["language"],
            "is_game_running": fixture["running"],
        }
        return fixture

    def _run_arena_pair(self, action, fixture, package_sha=None, mechanics_sha=None, **pins):
        argv = [action, "--arena-pair"]
        if action == "install":
            argv += ["--package", str(self.package)]
            argv += ["--sha256", package_sha or fixture["package_sha"]]
            argv += ["--mechanics", str(fixture["mechanics"])]
            argv += ["--mechanics-sha256", mechanics_sha or fixture["mechanics_sha"]]
        with mock.patch.multiple(install_pilot, **{**fixture["pins"], **pins}):
            return self._main_in_process(argv)

    def _assert_arena_pair_original(self, fixture):
        self.assertEqual(fixture["card"].read_bytes(), self.original_bytes)
        self.assertEqual(fixture["client"].read_bytes(), fixture["client_bytes"])
        self.assertEqual(
            {item.name for item in fixture["card"].parent.iterdir()},
            {fixture["card"].name, fixture["client"].name},
        )

    def test_arena_pair_install_reinstall_status_restore(self):
        fixture = self._prepare_arena_pair_fixture()
        for expected in ("original", "installed", "installed"):
            code, out, err = self._run_arena_pair("status", fixture)
            self.assertEqual(code, 0, err)
            status = json.loads(out)
            self.assertEqual((status["state"], status["client_state"]), (expected, expected))
            code, _, err = self._run_arena_pair("install", fixture)
            self.assertEqual(code, 0, err)
        self.assertEqual(
            (fixture["state"] / "original.db").read_bytes(), self.original_bytes
        )
        self.assertEqual(
            (fixture["state"] / "client-original.db").read_bytes(),
            fixture["client_bytes"],
        )
        fixture["language"].side_effect = install_pilot.PilotError("language is unknown")
        code, out, err = self._run_arena_pair("restore", fixture)
        self.assertEqual(code, 0, err)
        self.assertEqual(json.loads(out)["result"], "restored")
        self._assert_arena_pair_original(fixture)
        for path, content in fixture["manifests"].items():
            self.assertEqual(path.read_bytes(), content)

    def test_arena_pair_install_refuses_before_any_replacement(self):
        fixture = self._prepare_arena_pair_fixture()
        zero = "0" * 64
        cases = [
            ("package", {"package_sha": zero}, "package"),
            ("mechanics", {"mechanics_sha": zero}, "mechanics"),
            ("card_original", {"PAIR_CARD_ORIGINAL_SHA256": zero}, "original"),
            ("client_original", {"PAIR_CLIENT_ORIGINAL_SHA256": zero}, "original"),
            ("card_result", {"PAIR_CARD_RESULT_SHA256": zero}, "card result"),
            ("client_result", {"PAIR_CLIENT_RESULT_SHA256": zero}, "client result"),
            ("game", {"is_game_running": lambda: True}, "running"),
            (
                "language",
                {
                    "_ensure_english_client_language": mock.Mock(
                        side_effect=install_pilot.PilotError("ClientLanguage")
                    )
                },
                "ClientLanguage",
            ),
        ]
        for name, options, message in cases:
            with self.subTest(name=name):
                code, _, err = self._run_arena_pair("install", fixture, **options)
                self.assertEqual(code, 1)
                self.assertIn(message, err)
                self._assert_arena_pair_original(fixture)

        with self.subTest(name="skipped_entries"):
            package_sha = self._write_package(self._valid_entries() + [self._entry(1, 0)])
            code, _, err = self._run_arena_pair(
                "install", fixture, package_sha=package_sha, PAIR_PACKAGE_SHA256=package_sha
            )
            self.assertEqual(code, 1)
            self.assertIn("without skipped entries", err)
            self._assert_arena_pair_original(fixture)

        with self.subTest(name="second_client_target"):
            extra = fixture["client"].with_name("Raw_ClientLocalization_other.mtga")
            extra.write_bytes(b"other")
            code, _, err = self._run_arena_pair("status", fixture)
            self.assertEqual(code, 1)
            self.assertIn("not unique", err)

    def test_arena_pair_change_between_replacements_recovers(self):
        def start_game(fixture):
            fixture["running"].return_value = True

        def add_manifest(fixture):
            source = next(iter(fixture["manifests"]))
            shutil.copy2(source, source.with_name("Manifest_new.mtga"))

        def add_sidecar(fixture):
            Path(str(fixture["client"]) + "-wal").write_bytes(b"foreign")

        real_replace = os.replace
        for change in (start_game, add_manifest, add_sidecar):
            with self.subTest(change=change.__name__):
                fixture = self._prepare_arena_pair_fixture()

                def replace(source, target):
                    real_replace(source, target)
                    if Path(target) == fixture["card"]:
                        change(fixture)

                with mock.patch.object(install_pilot.os, "replace", side_effect=replace):
                    code, _, err = self._run_arena_pair("install", fixture)
                self.assertEqual(code, 1)
                self.assertIn("automatic rollback failed", err)
                self.assertNotEqual(fixture["card"].read_bytes(), self.original_bytes)
                self.assertEqual(fixture["client"].read_bytes(), fixture["client_bytes"])
                self.assertTrue((fixture["state"] / "pair-journal.json").exists())

                fixture["running"].return_value = False
                (fixture["card"].parent.parent / "Manifest_new.mtga").unlink(missing_ok=True)
                Path(str(fixture["client"]) + "-wal").unlink(missing_ok=True)
                code, _, err = self._run_arena_pair("restore", fixture)
                self.assertEqual(code, 0, err)
                self._assert_arena_pair_original(fixture)
                self.assertFalse((fixture["state"] / "pair-journal.json").exists())

    def test_arena_pair_restore_uses_pinned_hashes(self):
        fixture = self._prepare_arena_pair_fixture()
        for name in ("damaged", "foreign_state", "missing_targets"):
            with self.subTest(name=name):
                code, _, err = self._run_arena_pair("install", fixture)
                self.assertEqual(code, 0, err)
                state = fixture["state"] / "state.json"
                journal = fixture["state"] / "pair-journal.json"
                if name == "foreign_state":
                    document = json.loads(state.read_text(encoding="utf-8"))
                    document["database_name"] = "Raw_CardDatabase_other.mtga"
                    state.write_text(json.dumps(document), encoding="utf-8")
                else:
                    state.write_text("{broken", encoding="utf-8")
                    journal.write_text("{broken", encoding="utf-8")
                if name == "missing_targets":
                    fixture["card"].unlink()
                    fixture["client"].unlink()
                code, _, err = self._run_arena_pair("restore", fixture)
                self.assertEqual(code, 0, err)
                self._assert_arena_pair_original(fixture)
                self.assertFalse(state.exists())
                self.assertFalse(journal.exists())

        journal.write_text("{broken", encoding="utf-8")
        code, _, err = self._run_arena_pair("restore", fixture)
        self.assertEqual(code, 0, err)
        self.assertFalse(journal.exists())

    def test_arena_pair_restore_never_overwrites_unknown_files(self):
        fixture = self._prepare_arena_pair_fixture()
        code, _, err = self._run_arena_pair("install", fixture)
        self.assertEqual(code, 0, err)
        installed_card = fixture["card"].read_bytes()
        fixture["client"].write_bytes(b"unknown")
        for damaged in (False, True):
            with self.subTest(damaged_state=damaged):
                if damaged:
                    (fixture["state"] / "state.json").write_text("{", encoding="utf-8")
                code, _, err = self._run_arena_pair("restore", fixture)
                self.assertEqual(code, 1)
                self.assertIn("refusing to overwrite", err)
                self.assertEqual(fixture["card"].read_bytes(), installed_card)
                self.assertEqual(fixture["client"].read_bytes(), b"unknown")

    def test_arena_pair_rejects_conflicting_options(self):
        cases = [
            ["status", "--arena-pair", "--arena"],
            ["install", "--arena-pair", "--package", str(self.package), "--sha256", "0" * 64],
            ["restore", "--arena-pair", "--package", str(self.package)],
        ]
        for option in ("--database", "--manifest", "--state-dir", "--client-database"):
            cases.append(["status", "--arena-pair", option, str(self.root)])
        for argv in cases:
            with self.subTest(argv=argv[:3]), self.assertRaises(SystemExit) as caught:
                self._main_in_process(argv)
            self.assertEqual(caught.exception.code, 2)


if __name__ == "__main__":
    unittest.main()
