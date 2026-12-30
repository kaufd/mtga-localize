import hashlib
import json
import sqlite3
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import build_pilot as bp

SCHEMA = """
CREATE TABLE Cards(
    GrpId INT PRIMARY KEY, TitleId INT, AltTitleId INT, InterchangeableTitleId INT,
    TypeTextId INT, SubtypeTextId INT, FlavorTextId INT, ReminderTextId INT,
    AbilityIds TEXT, HiddenAbilityIds TEXT, OldSchoolManaText TEXT,
    Power TEXT, Toughness TEXT
);
CREATE TABLE Localizations_enUS(LocId INT, Formatted INT, Loc TEXT);
CREATE TABLE Prompts(Id INT PRIMARY KEY, LocId INT);
CREATE TABLE Enums(Type TEXT, Value INT, LocId INT);
"""


class Fixture:
    def __init__(self, root: Path):
        self.root = root
        self.db = root / "card.mtga"
        self.conn = sqlite3.connect(self.db)
        self.conn.executescript(SCHEMA)
        self.next_loc = 1000

    def loc(self, variants: dict[int, str | None]) -> int:
        loc_id = self.next_loc
        self.next_loc += 1
        for formatted, text in variants.items():
            self.conn.execute(
                "INSERT INTO Localizations_enUS VALUES (?, ?, ?)",
                (loc_id, formatted, text),
            )
        return loc_id

    def loc1(self, text: str) -> int:
        return self.loc({1: text})

    def card(
        self,
        grp: int,
        *,
        title: int,
        type_id: int,
        subtype: int = 0,
        flavor: int = 0,
        abilities: list[tuple[int, int]] | None = None,
        hidden: list[tuple[int, int]] | None = None,
        mana: str = "",
        power: str = "",
        toughness: str = "",
        alt: int = 0,
        inter: int = 0,
        reminder: int = 0,
    ) -> None:
        ability_text = ",".join(f"{left}:{right}" for left, right in (abilities or []))
        hidden_text = ",".join(f"{left}:{right}" for left, right in (hidden or []))
        self.conn.execute(
            "INSERT INTO Cards VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?)",
            (
                grp,
                title,
                alt,
                inter,
                type_id,
                subtype,
                flavor,
                reminder,
                ability_text,
                hidden_text,
                mana,
                power,
                toughness,
            ),
        )

    def revision(self, grp: int) -> str:
        row = self.conn.execute(
            "SELECT TitleId, TypeTextId, SubtypeTextId, AbilityIds, "
            "OldSchoolManaText, Power, Toughness FROM Cards WHERE GrpId=?",
            (grp,),
        ).fetchone()

        def text(loc_id: int, formatted: int = 1) -> str:
            value = self.conn.execute(
                "SELECT Loc FROM Localizations_enUS WHERE LocId=? AND Formatted=?",
                (loc_id, formatted),
            ).fetchone()[0]
            return value

        title = bp.normalize_title(text(row[0]))
        type_line = bp.normalize_title(text(row[1]))
        if row[2]:
            type_line += " — " + bp.normalize_title(text(row[2]))
        lines = []
        for entry in row[3].split(","):
            if entry:
                _, right = entry.split(":")
                lines.append(bp.rule_line(text(int(right))))
        rules = "\n".join(line for line in lines if line is not None)
        cost = bp.normalize_cost(row[4])
        if row[5] == "" and row[6] == "":
            chars = ""
        else:
            chars = f"{row[5]}/{row[6]}"
        return bp.fnv1a64(f"{title}\0{type_line}\0{cost}\0{rules}\0{chars}")

    def multi_card(
        self,
        grp: int,
        *,
        title_en: str,
        type_en: str,
        subtype_en: str | None = None,
        flavor_en: str | None = None,
        abilities_en: list[str] | None = None,
        mana: str = "",
        power: str = "",
        toughness: str = "",
        ability_variants: list[dict[int, str | None]] | None = None,
        flavor_variants: dict[int, str | None] | None = None,
        type_variants: dict[int, str | None] | None = None,
        subtype_variants: dict[int, str | None] | None = None,
    ) -> tuple[int, list[int], int, int]:
        title = self.loc1(title_en)
        type_id = self.loc(type_variants or {1: type_en})
        subtype = self.loc(subtype_variants or {1: subtype_en}) if subtype_en else 0
        flavor = self.loc(flavor_variants or {0: flavor_en, 1: f"<i>{flavor_en}</i>"}) if flavor_en else 0
        ability_locs = []
        pairs = []
        for index, ability_en in enumerate(abilities_en or ["Do a thing."]):
            variants = (ability_variants or [])[index] if ability_variants else {1: ability_en}
            loc_id = self.loc(variants)
            ability_locs.append(loc_id)
            pairs.append((index + 1, loc_id))
        self.card(
            grp,
            title=title,
            type_id=type_id,
            subtype=subtype,
            flavor=flavor,
            abilities=pairs,
            mana=mana,
            power=power,
            toughness=toughness,
        )
        return title, ability_locs, type_id, subtype

    def close(self) -> None:
        self.conn.commit()
        self.conn.close()


class BuilderTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.fixture = Fixture(self.root)

    def tearDown(self) -> None:
        try:
            self.fixture.close()
        except sqlite3.ProgrammingError:
            pass
        self.tmp.cleanup()

    def answers(self, records: dict[str, list[dict]]) -> dict[str, Path]:
        paths = {}
        for source in bp.PRIORITY:
            path = self.root / f"answers-{source}.json"
            path.write_text(
                json.dumps(records.get(source, []), ensure_ascii=False),
                encoding="utf-8",
            )
            paths[source] = path
        return paths

    def build(self, output: str = "pilot.json", **kwargs):
        self.fixture.close()
        options = {"min_cards": 1, "max_cards": 10}
        options.update(kwargs)
        return bp.build_pilot(
            self.fixture.db,
            self.root / output,
            answer_paths=options.pop("answer_paths", None),
            **options,
        )

    def rules_answer(
        self,
        grp: int,
        *,
        revision: str | None = None,
        name: str = "Синтетическое имя",
        type_line: str = "Существо — Тестер",
        rules: str = "Сделайте действие.",
        source: str = "ai",
    ) -> dict:
        if revision is None:
            revision = self.fixture.revision(grp)
        return {
            "key": f"rules:{grp}",
            "revision": revision,
            "provenance": "synthetic",
            "name": name,
            "type_line": type_line,
            "rules": rules,
        }

    def flavor_answer(
        self,
        grp: int,
        *,
        revision: str | None = None,
        text: str = "Синтетическая цитата.",
        source: str = "ai",
    ) -> dict:
        if revision is None:
            revision = bp.fnv1a64(
                self.fixture.conn.execute(
                    "SELECT Loc FROM Localizations_enUS WHERE LocId="
                    "(SELECT FlavorTextId FROM Cards WHERE GrpId=?) AND Formatted=0",
                    (grp,),
                ).fetchone()[0]
            )
        return {
            "key": f"flavor:{grp}",
            "revision": revision,
            "provenance": "synthetic",
            "text": text,
            "attribution": None,
        }

    def entry_map(self, result: dict) -> dict[tuple[int, int], dict]:
        package = result["package"]
        return {(e["loc_id"], e["formatted"]): e for e in package["entries"]}

    def test_normalization_and_fnv(self) -> None:
        self.assertEqual(bp.fnv1a64("hello"), "a430d84680aabd0b")
        self.assertEqual(bp.normalize_cost("o2oU"), "{2}{U}")
        self.assertEqual(bp.normalize_cost("o(W/U)"), "{W/U}")
        self.assertIsNone(bp.normalize_cost("o2o"))
        self.assertEqual(bp.normalize_title("<i>Card</i> <nobr>Name</nobr>"), "Card Name")
        self.assertEqual(
            bp.normalize_title(
                '<sprite="SpriteSheet_MiscIcons" name="arena_a">Card'
            ),
            "A-Card",
        )
        self.assertEqual(bp.normalize_rules("Add {o2}{oW}."), "Add {2}{W}.")
        self.assertIsNone(bp.rule_line("CLASSLEVEL 1 [1] [1]"))
        self.assertEqual(bp.rule_line("LEVEL 2 [2] [2]"), "LEVEL 2 — 2")
        self.assertEqual(bp.rule_line("STATIONLEVEL 3 [3] [3]"), "3 — 3")

    def test_package_schema_determinism_no_overwrite_and_immutable(self) -> None:
        self.fixture.multi_card(
            10,
            title_en="Alpha",
            type_en="Creature",
            subtype_en="Tester",
            flavor_en="A synthetic quote.",
            abilities_en=["Add {o2}{oW}."],
        )
        answers = self.answers(
            {
                "ai": [
                    self.rules_answer(
                        10,
                        type_line="Существо — Тестер",
                        rules="Добавьте {2}{W}.",
                    ),
                    self.flavor_answer(10, text="Синтетическая цитата."),
                ]
            }
        )
        self.fixture.close()
        before = hashlib.sha256(self.fixture.db.read_bytes()).hexdigest()
        captured = []
        original_connect = sqlite3.connect

        def connect(dsn, *args, **kwargs):
            captured.append(dsn)
            return original_connect(dsn, *args, **kwargs)

        with mock.patch.object(bp.sqlite3, "connect", side_effect=connect):
            first = bp.build_pilot(
                self.fixture.db,
                self.root / "one.json",
                answer_paths=answers,
                min_cards=1,
                max_cards=1,
            )
        self.assertTrue(captured and "mode=ro" in captured[0] and "immutable=1" in captured[0])
        self.assertEqual(
            before, hashlib.sha256(self.fixture.db.read_bytes()).hexdigest()
        )
        second = bp.build_pilot(
            self.fixture.db,
            self.root / "two.json",
            answer_paths=answers,
            min_cards=1,
            max_cards=1,
        )
        self.assertEqual(first["package_sha256"], second["package_sha256"])
        self.assertEqual(
            (self.root / "one.json").read_bytes(),
            (self.root / "two.json").read_bytes(),
        )
        package = first["package"]
        self.assertEqual(
            set(package), {"schema_version", "version", "source_db_sha256", "entries"}
        )
        self.assertIsInstance(package["schema_version"], int)
        self.assertEqual(package["schema_version"], 1)
        self.assertIsInstance(package["version"], str)
        self.assertEqual(
            package["source_db_sha256"],
            hashlib.sha256(self.fixture.db.read_bytes()).hexdigest(),
        )
        entries = package["entries"]
        self.assertEqual(
            entries,
            sorted(entries, key=lambda e: (e["loc_id"], e["formatted"])),
        )
        # Reopen read-only source just to inspect the exact original for the hash check.
        source = sqlite3.connect(
            self.fixture.db.resolve().as_uri() + "?mode=ro", uri=True
        )
        try:
            for entry in entries:
                self.assertEqual(
                    set(entry), {"loc_id", "formatted", "source_sha256", "ru_text"}
                )
                self.assertIsInstance(entry["loc_id"], int)
                self.assertIsInstance(entry["formatted"], int)
                self.assertRegex(entry["source_sha256"], r"^[0-9a-f]{64}$")
                self.assertTrue(entry["ru_text"])
                original = source.execute(
                    "SELECT Loc FROM Localizations_enUS WHERE LocId=? AND Formatted=?",
                    (entry["loc_id"], entry["formatted"]),
                ).fetchone()[0]
                self.assertEqual(
                    entry["source_sha256"],
                    hashlib.sha256(original.encode("utf-8")).hexdigest(),
                )
        finally:
            source.close()
        existing = self.root / "one.json"
        old_bytes = existing.read_bytes()
        with self.assertRaises(FileExistsError):
            bp.build_pilot(
                self.fixture.db,
                existing,
                answer_paths=answers,
                min_cards=1,
                max_cards=1,
            )
        self.assertEqual(existing.read_bytes(), old_bytes)
        report = bp._format_report(first)
        self.assertIn("selected_grp_ids:", report)
        self.assertIn("cascade_grp_ids:", report)
        self.assertIn("priority_conflicts_resolved:", report)
        self.assertIn("skipped:", report)

    def test_tags_tokens_and_all_formatted_variants_preserved(self) -> None:
        title, ability_locs, type_id, subtype = self.fixture.multi_card(
            20,
            title_en="Beta",
            type_en="Instant",
            subtype_en=None,
            flavor_en="Quote.",
            abilities_en=["Flying", "Add {o2}{oW}."],
            ability_variants=[
                {0: "Flying", 1: "<i>Flying</i>", 2: "Flying"},
                {0: "Add {o2}{oW}.", 1: "Add {o2}{oW}.", 2: "Add {o2}{oW}."},
            ],
            flavor_variants={0: "Quote.", 1: "<i>Quote.</i>", 2: "Quote."},
        )
        answers = self.answers(
            {
                "ai": [
                    self.rules_answer(
                        20,
                        type_line="Мгновенное заклинание",
                        rules="Полет\nДобавьте {2}{W}.",
                    ),
                    self.flavor_answer(20, text="Цитата."),
                ]
            }
        )
        flavor_id = self.fixture.conn.execute(
            "SELECT FlavorTextId FROM Cards WHERE GrpId=20"
        ).fetchone()[0]
        result = self.build(
            answer_paths=answers,
            min_cards=1,
            max_cards=1,
            max_affected=20,
        )
        entries = self.entry_map(result)
        self.assertEqual(entries[(ability_locs[0], 0)]["ru_text"], "Полет")
        self.assertEqual(entries[(ability_locs[0], 1)]["ru_text"], "<i>Полет</i>")
        self.assertEqual(entries[(ability_locs[0], 2)]["ru_text"], "Полет")
        self.assertEqual(
            entries[(ability_locs[1], 1)]["ru_text"], "Добавьте {o2}{oW}."
        )
        self.assertEqual(entries[(flavor_id, 0)]["ru_text"], "Цитата.")
        self.assertEqual(entries[(flavor_id, 1)]["ru_text"], "<i>Цитата.</i>")
        self.assertEqual(entries[(flavor_id, 2)]["ru_text"], "Цитата.")
        self.assertEqual(result["stats"]["selected_cards"], 1)
        self.assertEqual(result["stats"]["complete_cards"], 1)

    def test_atomic_loc_markup_and_variant_mismatch_are_skipped(self) -> None:
        # One ability has inline markup that cannot be mapped safely; a card must not
        # leak partial LocIds into the package.
        self.fixture.multi_card(
            30,
            title_en="Gamma",
            type_en="Sorcery",
            abilities_en=["Keyword — Rest."],
            ability_variants=[{1: "<i>Keyword</i><nobr> —</nobr> Rest."}],
        )
        # Another ability has Formatted=2 with different normalized English text.
        self.fixture.multi_card(
            31,
            title_en="Delta",
            type_en="Sorcery",
            abilities_en=["Plain."],
            ability_variants=[{0: "Plain.", 1: "Plain.", 2: "Other."}],
        )
        self.fixture.multi_card(
            32,
            title_en="Epsilon",
            type_en="Sorcery",
            abilities_en=["Good."],
        )
        answers = self.answers(
            {
                "ai": [
                    self.rules_answer(30, type_line="Волшебство", rules="Ключ — Отдых."),
                    self.rules_answer(31, type_line="Волшебство", rules="Простое."),
                    self.rules_answer(32, type_line="Волшебство", rules="Хорошее."),
                ]
            }
        )
        result = self.build(answer_paths=answers, min_cards=1, max_cards=1)
        locs = {entry["loc_id"] for entry in result["package"]["entries"]}
        skipped = result["stats"]["skipped"]
        self.assertEqual(skipped.get("ability_markup"), 2)
        self.assertEqual(result["stats"]["selected_cards"], 1)
        self.assertEqual(result["stats"]["selected_grp_ids"], [32])
        self.assertNotIn(31, result["stats"]["affected_grp_ids"])
        self.assertTrue(locs)

    def test_revision_priority_conflict_and_own_name_rules(self) -> None:
        self.fixture.multi_card(40, title_en="Zeta", type_en="Instant")
        self.fixture.multi_card(41, title_en="Eta", type_en="Instant")
        self.fixture.multi_card(
            42, title_en="Theta", type_en="Instant", abilities_en=["Pay 2."]
        )
        answers = self.answers(
            {
                "ai": [
                    self.rules_answer(40, type_line="Мгновенное заклинание", rules="Плохое.", revision="0" * 16),
                    self.rules_answer(41, type_line="Мгновенное заклинание", rules="ИИ.", name="Эта"),
                    self.rules_answer(
                        42,
                        type_line="Мгновенное заклинание",
                        rules="Тета платит 2.",
                        name="Тета",
                    ),
                ],
                "community": [
                    self.rules_answer(41, type_line="Мгновенное заклинание", rules="Печатное.", name="Эта", source="community")
                ],
                "manual": [
                    self.rules_answer(41, type_line="Мгновенное заклинание", rules="Ручное.", name="Эта", source="manual")
                ],
            }
        )
        result = self.build(
            answer_paths=answers,
            min_cards=1,
            max_cards=1,
            max_affected=10,
        )
        self.assertEqual(result["stats"]["selected_grp_ids"], [41])
        rules_locs = {
            entry["loc_id"] for entry in result["package"]["entries"]
            if entry["ru_text"] in ("Ручное.", "Печатное.", "ИИ.")
        }
        self.assertEqual(len(rules_locs), 1)
        texts = {entry["ru_text"] for entry in result["package"]["entries"]}
        self.assertIn("Ручное.", texts)
        self.assertNotIn("ИИ.", texts)
        self.assertNotIn("Печатное.", texts)
        skipped = result["stats"]["skipped"]
        self.assertGreaterEqual(skipped.get("revision_mismatch", 0), 1)
        self.assertGreaterEqual(skipped.get("own_name_in_rules", 0), 1)
        self.assertGreaterEqual(result["stats"]["priority_conflicts_resolved"], 2)
        self.assertEqual(result["stats"]["by_source"].get("manual"), 1)

    def test_self_reference_short_inflected_and_precomma_names(self) -> None:
        self.fixture.multi_card(
            130,
            title_en="Te",
            type_en="Instant",
            abilities_en=["Te gets +1/+1."],
        )
        self.fixture.multi_card(
            131,
            title_en="Lia",
            type_en="Instant",
            abilities_en=["Lia gets +2/+2."],
        )
        self.fixture.multi_card(
            132,
            title_en="Ardyn, the Usurper",
            type_en="Instant",
            abilities_en=["Ardyn attacks."],
        )
        self.fixture.multi_card(
            134,
            title_en="Be",
            type_en="Instant",
            abilities_en=["Better text."],
        )
        self.fixture.multi_card(
            135,
            title_en="Ardyn, the Usurper",
            type_en="Instant",
            abilities_en=["The Usurper attacks."],
        )
        answers = self.answers(
            {
                "ai": [
                    self.rules_answer(
                        130,
                        type_line="Мгновенное заклинание",
                        name="Тэ",
                        rules="Получает +1/+1.",
                    ),
                    self.rules_answer(
                        131,
                        type_line="Мгновенное заклинание",
                        name="Лия",
                        rules="Лии даётся +2/+2.",
                    ),
                    self.rules_answer(
                        132,
                        type_line="Мгновенное заклинание",
                        name="Ардин, Узурпатор",
                        rules="Ардин атакует.",
                    ),
                    self.rules_answer(
                        134,
                        type_line="Мгновенное заклинание",
                        name="Бэ",
                        rules="Лучше.",
                    ),
                    self.rules_answer(
                        135,
                        type_line="Мгновенное заклинание",
                        name="Ардин",
                        rules="Узурпатор атакует.",
                    ),
                ]
            }
        )
        result = self.build(
            answer_paths=answers,
            min_cards=1,
            max_cards=2,
            max_affected=2,
        )
        self.assertEqual(result["stats"]["selected_grp_ids"], [134, 135])
        self.assertEqual(result["stats"]["skipped"].get("own_name_in_rules"), 3)

    def test_self_reference_rebalanced_a_prefix(self) -> None:
        self.fixture.multi_card(
            136,
            title_en="A-Ardyn, the Usurper",
            type_en="Instant",
            abilities_en=["Ardyn attacks."],
        )
        self.fixture.multi_card(
            137,
            title_en="A-Be",
            type_en="Instant",
            abilities_en=["Better text."],
        )
        answers = self.answers(
            {
                "ai": [
                    self.rules_answer(
                        136,
                        type_line="Мгновенное заклинание",
                        name="Ардин",
                        rules="Атакует.",
                    ),
                    self.rules_answer(
                        137,
                        type_line="Мгновенное заклинание",
                        name="Бэ",
                        rules="Лучше.",
                    ),
                ]
            }
        )
        result = self.build(
            answer_paths=answers,
            min_cards=1,
            max_cards=1,
            max_affected=2,
        )
        self.assertEqual(result["stats"]["selected_grp_ids"], [137])
        self.assertEqual(result["stats"]["skipped"].get("own_name_in_rules"), 1)

    def test_self_reference_first_name_word_abbreviation(self) -> None:
        self.fixture.multi_card(
            140,
            title_en="Twin Tellers",
            type_en="Instant",
            abilities_en=["Twin gets +1/+1."],
        )
        self.fixture.multi_card(
            141,
            title_en="A-Twin Tellers",
            type_en="Instant",
            abilities_en=["Twin gets +2/+2."],
        )
        self.fixture.multi_card(
            142,
            title_en="Twin Tellers",
            type_en="Instant",
            abilities_en=["Twinkling text."],
        )
        answers = self.answers(
            {
                "ai": [
                    self.rules_answer(
                        140,
                        type_line="Мгновенное заклинание",
                        name="Двойные Сказители",
                        rules="Получает +1/+1.",
                    ),
                    self.rules_answer(
                        141,
                        type_line="Мгновенное заклинание",
                        name="Двойные Сказители",
                        rules="Получает +2/+2.",
                    ),
                    self.rules_answer(
                        142,
                        type_line="Мгновенное заклинание",
                        name="Двойные Сказители",
                        rules="Мерцающий текст.",
                    ),
                ]
            }
        )
        result = self.build(
            answer_paths=answers,
            min_cards=1,
            max_cards=1,
            max_affected=1,
        )
        self.assertEqual(result["stats"]["selected_grp_ids"], [142])
        self.assertEqual(result["stats"]["skipped"].get("own_name_in_rules"), 2)

    def _types_path(self, entries: list[dict], *, source_sha: str | None = None,
                    schema_version: int = 1, version: str = "types-1",
                    filename: str = "types.json") -> Path:
        try:
            self.fixture.conn.commit()
        except sqlite3.ProgrammingError:
            pass
        if source_sha is None:
            source_sha = hashlib.sha256(self.fixture.db.read_bytes()).hexdigest()
        payload = {
            "schema_version": schema_version,
            "version": version,
            "source_db_sha256": source_sha,
            "entries": entries,
        }
        path = self.root / filename
        path.write_text(json.dumps(payload, ensure_ascii=False), encoding="utf-8")
        return path

    def _type_entry(self, loc_id: int, formatted: int, raw: str, ru: str) -> dict:
        return {
            "loc_id": loc_id,
            "formatted": formatted,
            "source_sha256": hashlib.sha256(raw.encode("utf-8")).hexdigest(),
            "ru_text": ru,
        }

    def test_expanded_rules_flavor_independent_and_no_first_word_filter(self) -> None:
        _, ability_200, type_200, _ = self.fixture.multi_card(
            200,
            title_en="The Test",
            type_en="Instant",
            flavor_en="Quote.",
            abilities_en=["The ability works."],
        )
        _, _, _, _ = self.fixture.multi_card(201, title_en="Only Flavor", type_en="Instant",
                                              flavor_en="Flavor only.", abilities_en=["Do a thing."])
        _, ability_202, _, _ = self.fixture.multi_card(
            202, title_en="Solo Rules", type_en="Instant",
            flavor_en="Rules only quote.", abilities_en=["Only rule."]
        )
        _, ability_203, _, _ = self.fixture.multi_card(
            203, title_en="Lia", type_en="Instant", abilities_en=["Something."]
        )
        _, ability_204, _, _ = self.fixture.multi_card(
            204, title_en="Ardyn, the Usurper", type_en="Instant",
            abilities_en=["Ardyn attacks."]
        )
        flavor_by_grp = {
            grp: self.fixture.conn.execute(
                "SELECT FlavorTextId FROM Cards WHERE GrpId=?", (grp,)
            ).fetchone()[0]
            for grp in (200, 201, 202)
        }
        answers = self.answers(
            {
                "ai": [
                    self.rules_answer(200, name="Тест", type_line="Мгновенное заклинание",
                                      rules="Способность работает."),
                    self.flavor_answer(200, text="Цитата."),
                    self.flavor_answer(201, text="Только цитата."),
                    self.rules_answer(202, name="Карта", type_line="Мгновенное заклинание",
                                      rules="Так работает."),
                    self.rules_answer(203, name="Лия", type_line="Мгновенное заклинание",
                                      rules="Лия атакует."),
                    self.rules_answer(204, name="Ардин", type_line="Мгновенное заклинание",
                                      rules="Атакует."),
                ]
            }
        )
        result = self.build(answer_paths=answers, expanded=True, max_cards=1)
        package = result["package"]
        self.assertEqual(package["version"], "expanded-3")
        self.assertEqual(package["schema_version"], 1)
        entries = self.entry_map(result)
        locs = {e["loc_id"] for e in package["entries"]}
        ability_200_loc = ability_200[0]
        ability_202_loc = ability_202[0]
        ability_203_loc = ability_203[0]
        ability_204_loc = ability_204[0]
        self.assertNotIn(type_200, locs)
        self.assertIn(ability_200_loc, locs)
        self.assertEqual(entries[(ability_200_loc, 1)]["ru_text"], "Способность работает.")
        self.assertIn(flavor_by_grp[200], locs)
        self.assertEqual(entries[(flavor_by_grp[200], 1)]["ru_text"], "<i>Цитата.</i>")
        self.assertIn(flavor_by_grp[201], locs)
        self.assertEqual(entries[(flavor_by_grp[201], 0)]["ru_text"], "Только цитата.")
        self.assertEqual(result["stats"]["types_loc_ids"], 0)
        # Flavor and rules were accepted independently.
        self.assertNotIn(flavor_by_grp[202], locs)
        self.assertIn(ability_202_loc, locs)
        self.assertIn(ability_203_loc, locs)
        self.assertEqual(entries[(ability_203_loc, 1)]["ru_text"], "Lia атакует.")
        self.assertEqual(result["stats"]["rules_blocks"], 3)
        self.assertEqual(result["stats"]["flavor_blocks"], 2)
        self.assertEqual(result["stats"]["affected_cards"], 4)
        self.assertGreaterEqual(result["stats"]["rules_skipped"].get("no_answer", 0), 1)
        self.assertGreaterEqual(result["stats"]["flavor_skipped"].get("flavor_no_answer", 0), 1)
        self.assertGreaterEqual(result["stats"]["skipped"].get("own_name_in_rules", 0), 1)
        self.assertNotIn(ability_204_loc, locs)

    def test_expanded_conflicts_and_priority(self) -> None:
        shared_ability = self.fixture.loc1("Shared ability.")
        for grp, title in ((210, "Alpha"), (211, "Beta")):
            title_loc = self.fixture.loc1(title)
            type_loc = self.fixture.loc1("Instant")
            self.fixture.card(grp, title=title_loc, type_id=type_loc,
                              abilities=[(1, shared_ability)])
        self.fixture.multi_card(212, title_en="Gamma", type_en="Instant",
                                abilities_en=["Unique ability."])
        shared_flavor = self.fixture.loc({0: "Shared quote.", 1: "<i>Shared quote.</i>"})
        for grp, title in ((214, "Delta"), (215, "Epsilon")):
            title_loc = self.fixture.loc1(title)
            type_loc = self.fixture.loc1("Instant")
            self.fixture.card(grp, title=title_loc, type_id=type_loc,
                              flavor=shared_flavor, abilities=[(1, self.fixture.loc1("No rules."))])
        answers = self.answers(
            {
                "ai": [
                    self.rules_answer(210, name="Альфа", type_line="Мгновенное заклинание",
                                      rules="Первый."),
                    self.rules_answer(211, name="Бета", type_line="Мгновенное заклинание",
                                      rules="Второй."),
                    self.rules_answer(212, name="Гамма", type_line="Мгновенное заклинание",
                                      rules="Уникально."),
                    self.flavor_answer(214, text="ИИ цитата."),
                ],
                "manual": [
                    self.flavor_answer(215, text="Ручная цитата."),
                ],
            }
        )
        result = self.build(answer_paths=answers, expanded=True, max_cards=1)
        entries = self.entry_map(result)
        locs = {e["loc_id"] for e in result["package"]["entries"]}
        self.assertNotIn(shared_ability, locs)
        self.assertGreaterEqual(result["stats"]["conflict_loc_ids"], 1)
        self.assertIn(shared_flavor, locs)
        self.assertEqual(entries[(shared_flavor, 0)]["ru_text"], "Ручная цитата.")
        self.assertEqual(entries[(shared_flavor, 1)]["ru_text"], "<i>Ручная цитата.</i>")
        self.assertGreaterEqual(result["stats"]["priority_conflicts_resolved"], 1)

    def test_expanded_types_validation_and_merge(self) -> None:
        type_loc = self.fixture.loc1("Instant")
        subtype_loc = self.fixture.loc1("Human")
        title_loc = self.fixture.loc1("Type Card")
        ability_loc = self.fixture.loc1("Do a thing.")
        self.fixture.card(300, title=title_loc, type_id=type_loc, subtype=subtype_loc,
                          abilities=[(1, ability_loc)])
        answers = self.answers({})
        valid_entries = [
            self._type_entry(type_loc, 1, "Instant", "Мгновенное заклинание"),
            self._type_entry(subtype_loc, 1, "Human", "Человек"),
        ]
        types_path = self._types_path(valid_entries)
        result = self.build(answer_paths=answers, expanded=True, max_cards=1,
                            types_path=types_path)
        entries = self.entry_map(result)
        self.assertEqual(entries[(type_loc, 1)]["ru_text"], "Мгновенное заклинание")
        self.assertEqual(entries[(subtype_loc, 1)]["ru_text"], "Человек")
        self.assertEqual(result["stats"]["types_loc_ids"], 2)
        self.assertEqual(result["stats"]["types_entries"], 2)
        self.assertEqual(result["package"]["version"], "expanded-3")

        cases = [
            ("wrong_source", self._types_path(
                valid_entries, source_sha="0" * 64, filename="types-wrong-source.json"
            ), "source_db_sha256"),
            ("protected", self._types_path([
                 self._type_entry(title_loc, 1, "Type Card", "Карта")
             ], filename="types-protected.json"), "protected"),
            ("not_type_key", self._types_path([
                 self._type_entry(ability_loc, 1, "Do a thing.", "Действие")
             ], filename="types-not-key.json"), "type/subtype"),
            ("bad_entry_sha", self._types_path([
                 {**self._type_entry(type_loc, 1, "Instant", "Мгновенное заклинание"),
                  "source_sha256": "0" * 64}
             ], filename="types-bad-sha.json"), "source_sha256"),
            ("duplicate", self._types_path([
                 self._type_entry(type_loc, 1, "Instant", "Мгновенное заклинание"),
                 self._type_entry(type_loc, 1, "Instant", "Мгновенное заклинание"),
             ], filename="types-duplicate.json"), "duplicate"),
        ]
        for name, path, message in cases:
            with self.subTest(name=name):
                out = self.root / f"expanded-{name}.json"
                with self.assertRaises(ValueError) as caught:
                    bp.build_pilot(self.fixture.db, out, answer_paths=answers,
                                   expanded=True, types_path=path)
                self.assertIn(message, str(caught.exception))
                self.assertFalse(out.exists())

    def test_expanded_types_incomplete_variants_and_collision(self) -> None:
        type_loc = self.fixture.loc({0: "Instant", 1: "Instant"})
        title_loc = self.fixture.loc1("Variants")
        self.fixture.card(310, title=title_loc, type_id=type_loc,
                          abilities=[(1, self.fixture.loc1("Do a thing."))])
        answers = self.answers({})
        incomplete = self._types_path([
            self._type_entry(type_loc, 1, "Instant", "Мгновенное заклинание")
        ])
        out = self.root / "incomplete.json"
        with self.assertRaises(ValueError) as caught:
            bp.build_pilot(self.fixture.db, out, answer_paths=answers,
                           expanded=True, types_path=incomplete)
        self.assertIn("incomplete", str(caught.exception))
        self.assertFalse(out.exists())

    def test_expanded_types_collision_with_rules_rejected(self) -> None:
        shared_loc = self.fixture.loc1("Instant")
        title_a = self.fixture.loc1("Collision A")
        title_b = self.fixture.loc1("Collision B")
        type_b = self.fixture.loc1("Instant")
        self.fixture.card(320, title=title_a, type_id=shared_loc)
        self.fixture.card(321, title=title_b, type_id=type_b,
                          abilities=[(1, shared_loc)])
        answers = self.answers({
            "ai": [
                self.rules_answer(321, name="Коллизия", type_line="Мгновенное заклинание",
                                  rules="Мгновенное заклинание.")
            ]
        })
        types_path = self._types_path([
            self._type_entry(shared_loc, 1, "Instant", "Мгновенное заклинание")
        ])
        out = self.root / "collision.json"
        with self.assertRaises(ValueError) as caught:
            bp.build_pilot(self.fixture.db, out, answer_paths=answers,
                           expanded=True, types_path=types_path)
        self.assertIn("collide", str(caught.exception))
        self.assertFalse(out.exists())

    def test_expanded_ability_line_skips_and_short_name_articles(self) -> None:
        _, ability_400, _, _ = self.fixture.multi_card(
            400,
            title_en="Lia",
            type_en="Instant",
            abilities_en=[
                "Good one.",
                "Reserved.",
                "Keyword — Rest.",
                "English stays.",
                "Something.",
                "Good two.",
            ],
            ability_variants=[
                {1: "Good one."},
                {1: "Reserved."},
                {1: "<nobr>Keyword</nobr> — Rest."},
                {1: "English stays."},
                {1: "Something."},
                {1: "Good two."},
            ],
        )
        self.fixture.conn.execute(
            "INSERT INTO Enums VALUES ('Test', 1, ?)", (ability_400[1],)
        )
        _, ability_401, _, _ = self.fixture.multi_card(
            401,
            title_en="Te",
            type_en="Instant",
            abilities_en=["Te gets +1/+1.", "Draw 2 cards."],
        )
        _, ability_402, _, _ = self.fixture.multi_card(
            402,
            title_en="The Test",
            type_en="Instant",
            abilities_en=["The ability works."],
        )
        _, ability_403, _, _ = self.fixture.multi_card(
            403,
            title_en="Lines",
            type_en="Instant",
            abilities_en=["First.", "Second."],
        )
        _, ability_404, _, _ = self.fixture.multi_card(
            404,
            title_en="Numbers",
            type_en="Instant",
            abilities_en=["First.", "Draw 2."],
        )
        answers = self.answers(
            {
                "ai": [
                    self.rules_answer(
                        400,
                        name="Лия",
                        type_line="Мгновенное заклинание",
                        rules="Хорошая.\nЗарезервировано.\nКлюч — Отдых.\nEnglish stays.\nЛия атакует.\nВторая.",
                    ),
                    self.rules_answer(
                        401,
                        name="Тэ",
                        type_line="Мгновенное заклинание",
                        rules="Получает +1/+1.\nВозьмите 2 карты.",
                    ),
                    self.rules_answer(
                        402,
                        name="Тест",
                        type_line="Мгновенное заклинание",
                        rules="Способность работает.",
                    ),
                    self.rules_answer(
                        403,
                        name="Линии",
                        type_line="Мгновенное заклинание",
                        rules="Одно.",
                    ),
                    self.rules_answer(
                        404,
                        name="Числа",
                        type_line="Мгновенное заклинание",
                        rules="Первое.\nВозьмите 3.",
                    ),
                ]
            }
        )
        result = self.build(answer_paths=answers, expanded=True, max_cards=1)
        locs = {e["loc_id"] for e in result["package"]["entries"]}
        entries = self.entry_map(result)
        self.assertIn(ability_400[0], locs)
        self.assertIn(ability_400[4], locs)
        self.assertIn(ability_400[5], locs)
        self.assertNotIn(ability_400[1], locs)
        self.assertNotIn(ability_400[2], locs)
        self.assertNotIn(ability_400[3], locs)
        self.assertEqual(entries[(ability_400[4], 1)]["ru_text"], "Lia атакует.")
        self.assertNotIn(ability_401[0], locs)
        self.assertIn(ability_401[1], locs)
        self.assertIn(ability_402[0], locs)
        self.assertNotIn(ability_403[0], locs)
        self.assertNotIn(ability_403[1], locs)
        self.assertNotIn(ability_404[0], locs)
        self.assertNotIn(ability_404[1], locs)
        skipped = result["stats"]["rules_skipped"]
        self.assertEqual(skipped.get("ability_reserved"), 1)
        self.assertEqual(skipped.get("ability_markup"), 1)
        self.assertEqual(skipped.get("untranslated_segment"), 1)
        self.assertEqual(skipped.get("own_name_in_rules"), 1)
        self.assertEqual(skipped.get("rules_lines"), 1)
        self.assertEqual(skipped.get("numbers_mismatch"), 1)

    def test_expanded_types_allow_enums_and_validate_text(self) -> None:
        type_enum = self.fixture.loc1("Instant")
        title_enum = self.fixture.loc1("Enum Type")
        self.fixture.card(410, title=title_enum, type_id=type_enum, abilities=[])
        self.fixture.conn.execute(
            "INSERT INTO Enums VALUES ('Test', 1, ?)", (type_enum,)
        )
        prompt_type = self.fixture.loc1("Sorcery")
        title_prompt = self.fixture.loc1("Prompt Type")
        self.fixture.card(411, title=title_prompt, type_id=prompt_type, abilities=[])
        self.fixture.conn.execute("INSERT INTO Prompts VALUES (1, ?)", (prompt_type,))
        noncyr_type = self.fixture.loc1("Instant")
        self.fixture.card(412, title=self.fixture.loc1("Non Cyr"), type_id=noncyr_type,
                          abilities=[])
        num_type = self.fixture.loc1("Creature 2")
        self.fixture.card(413, title=self.fixture.loc1("Numbers"), type_id=num_type,
                          abilities=[])
        tag_type = self.fixture.loc1("<i>Instant</i>")
        self.fixture.card(414, title=self.fixture.loc1("Tags"), type_id=tag_type,
                          abilities=[])
        sub_type = self.fixture.loc1("Creature {W}")
        self.fixture.card(415, title=self.fixture.loc1("Subs"), type_id=sub_type,
                          abilities=[])
        answers = self.answers({})
        valid = self._types_path([
            self._type_entry(type_enum, 1, "Instant", "Мгновенное заклинание"),
            self._type_entry(tag_type, 1, "<i>Instant</i>", "<i>Мгновенное заклинание</i>"),
        ], filename="types-enum.json")
        result = self.build(answer_paths=answers, expanded=True, max_cards=1,
                            types_path=valid)
        entries = self.entry_map(result)
        self.assertEqual(entries[(type_enum, 1)]["ru_text"], "Мгновенное заклинание")
        self.assertEqual(entries[(tag_type, 1)]["ru_text"], "<i>Мгновенное заклинание</i>")
        self.assertEqual(result["stats"]["types_loc_ids"], 2)

        cases = [
            ("prompt", self._type_entry(prompt_type, 1, "Sorcery", "Волшебство"),
             "types-prompt.json", "protected"),
            ("noncyr", self._type_entry(noncyr_type, 1, "Instant", "Instant"),
             "types-noncyr.json", "Cyrillic"),
            ("numbers", self._type_entry(num_type, 1, "Creature 2", "Существо 3"),
             "types-numbers.json", "numbers"),
            ("tags", self._type_entry(tag_type, 1, "<i>Instant</i>", "Мгновенное заклинание"),
             "types-tags.json", "tags"),
            ("subs", self._type_entry(sub_type, 1, "Creature {W}", "Существо {U}"),
             "types-subs.json", "substitutions"),
        ]
        for name, entry, filename, message in cases:
            with self.subTest(name=name):
                path = self._types_path([entry], filename=filename)
                out = self.root / f"types-bad-{name}.json"
                with self.assertRaises(ValueError) as caught:
                    bp.build_pilot(self.fixture.db, out, answer_paths=answers,
                                   expanded=True, types_path=path)
                self.assertIn(message, str(caught.exception))
                self.assertFalse(out.exists())

    def test_expanded_metrics_selected_cascade_conflicts_and_by_source(self) -> None:
        shared_rule_conflict = self.fixture.loc1("Conflict rule.")
        for grp, title, ru_name, ru_rule in (
            (510, "Alpha", "Альфа", "Вариант один."),
            (511, "Beta", "Бета", "Вариант два."),
            (512, "Gamma", "Гамма", "Вариант три."),
        ):
            title_loc = self.fixture.loc1(title)
            type_loc = self.fixture.loc1("Instant")
            self.fixture.card(grp, title=title_loc, type_id=type_loc,
                              abilities=[(1, shared_rule_conflict)])
        shared_flavor_conflict = self.fixture.loc(
            {0: "Conflict flavor.", 1: "<i>Conflict flavor.</i>"}
        )
        for grp, title in ((520, "Delta"), (521, "Epsilon")):
            title_loc = self.fixture.loc1(title)
            type_loc = self.fixture.loc1("Instant")
            self.fixture.card(
                grp, title=title_loc, type_id=type_loc, flavor=shared_flavor_conflict,
                abilities=[(1, self.fixture.loc1("Nothing."))]
            )
        unique_rule = self.fixture.loc1("Unique ability.")
        self.fixture.card(
            530, title=self.fixture.loc1("Solo"), type_id=self.fixture.loc1("Instant"),
            abilities=[(1, unique_rule)]
        )
        self.fixture.card(
            531, title=self.fixture.loc1("Cascade"), type_id=self.fixture.loc1("Instant"),
            abilities=[(1, unique_rule)]
        )
        shared_flavor_ok = self.fixture.loc(
            {0: "Shared flavor.", 1: "<i>Shared flavor.</i>"}
        )
        for grp, title in ((540, "Flavor A"), (541, "Flavor B")):
            title_loc = self.fixture.loc1(title)
            type_loc = self.fixture.loc1("Instant")
            self.fixture.card(
                grp, title=title_loc, type_id=type_loc, flavor=shared_flavor_ok,
                abilities=[(1, self.fixture.loc1("No rules."))]
            )
        answers = self.answers(
            {
                "ai": [
                    self.rules_answer(510, name="Альфа", type_line="Мгновенное заклинание",
                                      rules="Вариант один."),
                    self.rules_answer(511, name="Бета", type_line="Мгновенное заклинание",
                                      rules="Вариант два."),
                    self.rules_answer(512, name="Гамма", type_line="Мгновенное заклинание",
                                      rules="Вариант три."),
                    self.rules_answer(530, name="Карта", type_line="Мгновенное заклинание",
                                      rules="Уникальная способность."),
                    self.flavor_answer(520, text="Первый вариант."),
                    self.flavor_answer(521, text="Второй вариант."),
                    self.flavor_answer(540, text="ИИ цитата."),
                    self.flavor_answer(541, text="ИИ цитата."),
                ],
                "manual": [
                    self.flavor_answer(540, text="Общая цитата."),
                ],
            }
        )
        result = self.build(answer_paths=answers, expanded=True, max_cards=1)
        stats = result["stats"]
        self.assertEqual(stats["selected_grp_ids"], [530, 540, 541])
        self.assertEqual(stats["cascade_grp_ids"], [531])
        self.assertEqual(stats["selected_cards"], 3)
        self.assertEqual(stats["affected_cards"], 4)
        self.assertEqual(stats["cascade_cards"], 1)
        self.assertEqual(stats["rules_loc_ids"], 1)
        self.assertEqual(stats["flavor_loc_ids"], 1)
        self.assertEqual(stats["by_source_units"], "loc_ids")
        self.assertEqual(stats["by_source"], {"manual": 1, "ai": 1})
        self.assertEqual(stats["conflict_loc_ids"], 2)
        self.assertEqual(
            [item["cards"] for item in stats["conflict_loc_ids_by_cards"]],
            [3, 2],
        )
        self.assertEqual(
            stats["conflict_loc_ids_by_cards"][0]["loc_id"], shared_rule_conflict
        )
        self.assertEqual(
            stats["conflict_loc_ids_by_cards"][1]["loc_id"], shared_flavor_conflict
        )
        self.assertNotIn(shared_rule_conflict, {e["loc_id"] for e in result["package"]["entries"]})
        self.assertNotIn(shared_flavor_conflict, {e["loc_id"] for e in result["package"]["entries"]})
        self.assertIn(shared_flavor_ok, {e["loc_id"] for e in result["package"]["entries"]})
        self.assertGreaterEqual(stats["priority_conflicts_resolved"], 1)
        self.assertEqual(
            stats["residual_reasons"]["conflict"],
            {"unique_keys": 1, "occurrences": 3},
        )

    def test_expanded_provable_markup_tokens_and_variants(self) -> None:
        _, ability_600, _, _ = self.fixture.multi_card(
            600,
            title_en="Markup",
            type_en="Instant",
            abilities_en=[
                "Target gets +1/+1 until end of turn.",
                "Keyword — Rest.",
                "Add {o2oW}.",
            ],
            ability_variants=[
                {
                    0: "Target gets +1/+1 until end of turn.",
                    1: "Target gets <nobr>+1/+1</nobr> until end of turn.",
                    2: "Target gets +1/+1 until end of turn.",
                },
                {
                    0: "Keyword — Rest.",
                    1: "<i>Keyword</i><nobr> —</nobr> Rest.",
                    2: "Keyword — Rest.",
                },
                {0: "Add {o2oW}.", 1: "Add {o2oW}.", 2: "Add {o2oW}."},
            ],
        )
        answers = self.answers(
            {
                "ai": [
                    self.rules_answer(
                        600,
                        name="Разметка",
                        type_line="Мгновенное заклинание",
                        rules="Целевое существо получает +1/+1 до конца хода.\n"
                        "Ключ — Отдых.\nДобавьте {2}{W}.",
                    )
                ]
            }
        )
        result = self.build(answer_paths=answers, expanded=True, max_cards=1)
        entries = self.entry_map(result)
        loc_a, loc_b, loc_c = ability_600
        self.assertEqual(
            entries[(loc_a, 0)]["ru_text"],
            "Целевое существо получает +1/+1 до конца хода.",
        )
        self.assertEqual(
            entries[(loc_a, 1)]["ru_text"],
            "Целевое существо получает <nobr>+1/+1</nobr> до конца хода.",
        )
        self.assertEqual(
            entries[(loc_b, 1)]["ru_text"],
            "<i>Ключ</i><nobr> —</nobr> Отдых.",
        )
        self.assertEqual(entries[(loc_c, 1)]["ru_text"], "Добавьте {o2oW}.")
        self.assertEqual(result["stats"]["rules_blocks"], 1)
        self.assertNotIn("ability_markup", result["stats"]["rules_skipped"])

    def test_expanded_self_reference_restoration_to_english(self) -> None:
        _, ability_610, _, _ = self.fixture.multi_card(
            610, title_en="Ardyn, the Usurper", type_en="Instant",
            abilities_en=["Ardyn attacks."]
        )
        _, ability_611, _, _ = self.fixture.multi_card(
            611, title_en="Lia", type_en="Instant", abilities_en=["Lia attacks."]
        )
        _, ability_612, _, _ = self.fixture.multi_card(
            612, title_en="Lia", type_en="Instant", abilities_en=["Something."]
        )
        _, ability_613, _, _ = self.fixture.multi_card(
            613, title_en="The Tester", type_en="Instant",
            abilities_en=["The Tester works."]
        )
        answers = self.answers(
            {
                "ai": [
                    self.rules_answer(610, name="Ардин, Узурпатор",
                                      type_line="Мгновенное заклинание",
                                      rules="Ардин атакует."),
                    self.rules_answer(611, name="Лия",
                                      type_line="Мгновенное заклинание",
                                      rules="Лии атакует."),
                    self.rules_answer(612, name="Лия",
                                      type_line="Мгновенное заклинание",
                                      rules="Лия делает."),
                    self.rules_answer(613, name="Тестер",
                                      type_line="Мгновенное заклинание",
                                      rules="Тестер работает."),
                ]
            }
        )
        result = self.build(answer_paths=answers, expanded=True, max_cards=1)
        entries = self.entry_map(result)
        locs = {e["loc_id"] for e in result["package"]["entries"]}
        self.assertEqual(entries[(ability_610[0], 1)]["ru_text"], "Ardyn атакует.")
        self.assertEqual(entries[(ability_612[0], 1)]["ru_text"], "Lia делает.")
        self.assertEqual(
            entries[(ability_613[0], 1)]["ru_text"], "The Tester работает."
        )
        self.assertNotIn(ability_611[0], locs)
        self.assertEqual(result["stats"]["rules_skipped"].get("own_name_in_rules"), 1)
        self.assertGreaterEqual(
            result["stats"]["residual_reasons"]["own_name_in_rules"]["unique_keys"], 1
        )
        self.assertGreaterEqual(
            result["stats"]["restored_self_ref_unique_keys"], 3
        )
        self.assertGreaterEqual(
            result["stats"]["restored_self_ref_no_english_name_unique_keys"], 1
        )

    def test_expanded_classlevel_skips_only_that_line(self) -> None:
        _, ability_620, _, _ = self.fixture.multi_card(
            620,
            title_en="Classic",
            type_en="Instant",
            abilities_en=["CLASSLEVEL 1 [1] [1]", "Do a thing."],
            ability_variants=[
                {1: "CLASSLEVEL 1 [1] [1]"},
                {1: "Do a thing."},
            ],
        )
        answers = self.answers(
            {
                "ai": [
                    self.rules_answer(
                        620,
                        name="Карта",
                        type_line="Мгновенное заклинание",
                        rules="Сделайте действие.",
                    )
                ]
            }
        )
        result = self.build(answer_paths=answers, expanded=True, max_cards=1)
        locs = {e["loc_id"] for e in result["package"]["entries"]}
        self.assertNotIn(ability_620[0], locs)
        self.assertIn(ability_620[1], locs)
        self.assertEqual(result["stats"]["rules_skipped"].get("service_line"), 1)
        residual = result["stats"]["residual_reasons"]["service_line"]
        self.assertEqual(residual["unique_keys"], 1)
        self.assertEqual(residual["occurrences"], 1)

    def test_expanded_rules_extra_validation_and_overlap(self) -> None:
        title_700 = self.fixture.loc1("Main Card")
        primary_loc = self.fixture.loc1("Primary ability.")
        type_700 = self.fixture.loc1("Instant")
        self.fixture.card(700, title=title_700, type_id=type_700,
                          abilities=[(1, primary_loc)])
        _, enum_locs, _, _ = self.fixture.multi_card(
            701,
            title_en="Counter Card",
            type_en="Instant",
            abilities_en=["Add a counter."],
            ability_variants=[
                {
                    0: "Add a counter.",
                    1: "<i>Add a counter.</i>",
                    2: "Add a counter.",
                }
            ],
        )
        enum_loc = enum_locs[0]
        self.fixture.conn.execute(
            "INSERT INTO Enums VALUES ('CounterType', 1, ?)", (enum_loc,)
        )
        _, prompt_locs, _, _ = self.fixture.multi_card(
            702, title_en="Prompt Card", type_en="Instant",
            abilities_en=["Prompt ability."]
        )
        prompt_loc = prompt_locs[0]
        self.fixture.conn.execute("INSERT INTO Prompts VALUES (99, ?)", (prompt_loc,))
        _, bad_enum_locs, _, _ = self.fixture.multi_card(
            703, title_en="Enum Card", type_en="Instant",
            abilities_en=["Bad enum."]
        )
        bad_enum_loc = bad_enum_locs[0]
        self.fixture.conn.execute(
            "INSERT INTO Enums VALUES ('CardColor', 1, ?)", (bad_enum_loc,)
        )
        unused_loc = self.fixture.loc1("Unused ability.")
        num_loc = self.fixture.loc1("Draw 2 cards.")
        title_704 = self.fixture.loc1("Numbers Card")
        type_704 = self.fixture.loc1("Instant")
        self.fixture.card(704, title=title_704, type_id=type_704,
                          abilities=[(1, num_loc)])
        noncyr_loc = self.fixture.loc1("Do things.")
        title_705 = self.fixture.loc1("Non Cyr")
        type_705 = self.fixture.loc1("Instant")
        self.fixture.card(705, title=title_705, type_id=type_705,
                          abilities=[(1, noncyr_loc)])
        community_loc = self.fixture.loc1("Community ability.")
        title_706 = self.fixture.loc1("Group Card")
        type_706 = self.fixture.loc1("Instant")
        self.fixture.card(706, title=title_706, type_id=type_706,
                          abilities=[(1, community_loc)])
        manual_loc = self.fixture.loc1("Manual ability.")
        title_707 = self.fixture.loc1("Hand Book")
        type_707 = self.fixture.loc1("Instant")
        self.fixture.card(707, title=title_707, type_id=type_707,
                          abilities=[(1, manual_loc)])
        answers = self.answers(
            {
                "ai": [
                    self.rules_answer(
                        700,
                        name="Карта",
                        type_line="Мгновенное заклинание",
                        rules="Основная способность.",
                    )
                ],
                "community": [
                    self.rules_answer(
                        706,
                        name="Карта",
                        type_line="Мгновенное заклинание",
                        rules="Перевод сообщества.",
                        source="community",
                    )
                ],
                "manual": [
                    self.rules_answer(
                        707,
                        name="Карта",
                        type_line="Мгновенное заклинание",
                        rules="Ручной перевод.",
                        source="manual",
                    )
                ],
            }
        )
        enum_entries = [
            self._type_entry(enum_loc, 0, "Add a counter.", "Добавьте жетон."),
            self._type_entry(enum_loc, 1, "<i>Add a counter.</i>", "<i>Добавьте жетон.</i>"),
            self._type_entry(enum_loc, 2, "Add a counter.", "Добавьте жетон."),
        ]
        primary_entry = self._type_entry(
            primary_loc, 1, "Primary ability.", "Другая способность."
        )
        community_entry = self._type_entry(
            community_loc, 1, "Community ability.", "Лишний перевод."
        )
        manual_entry = self._type_entry(
            manual_loc, 1, "Manual ability.", "Лишний ручной."
        )
        valid_path = self._types_path(
            [primary_entry, community_entry, manual_entry] + enum_entries,
            filename="extra-valid.json",
        )
        result = self.build(
            answer_paths=answers,
            expanded=True,
            max_cards=1,
            rules_extra_path=valid_path,
        )
        entries = self.entry_map(result)
        self.assertEqual(entries[(primary_loc, 1)]["ru_text"], "Другая способность.")
        self.assertEqual(entries[(community_loc, 1)]["ru_text"], "Перевод сообщества.")
        self.assertEqual(entries[(manual_loc, 1)]["ru_text"], "Ручной перевод.")
        self.assertEqual(entries[(enum_loc, 0)]["ru_text"], "Добавьте жетон.")
        self.assertEqual(entries[(enum_loc, 1)]["ru_text"], "<i>Добавьте жетон.</i>")
        self.assertEqual(result["stats"]["rules_extra_loc_ids"], 4)
        self.assertEqual(result["stats"]["rules_extra_applied_count"], 2)
        self.assertEqual(result["stats"]["rules_extra_overridden_ai_count"], 1)
        self.assertEqual(
            result["stats"]["rules_extra_overridden_ai_loc_ids"], [primary_loc]
        )
        self.assertEqual(result["stats"]["rules_extra_overlap_count"], 2)
        self.assertEqual(
            sorted(result["stats"]["rules_extra_overlap_loc_ids"]),
            sorted([community_loc, manual_loc]),
        )
        self.assertEqual(
            result["stats"]["by_source"],
            {"extra": 2, "community": 1, "manual": 1},
        )

        invalid_cases = [
            ("wrong_source", [
                 self._type_entry(primary_loc, 1, "Primary ability.", "Другая способность.")
             ], "extra-wrong-source.json", "source_db_sha256", {"source_sha": "0" * 64}),
            ("title", [
                 self._type_entry(title_700, 1, "Main Card", "Основная карта")
             ], "extra-title.json", "protected name", {}),
            ("prompt", [
                 self._type_entry(prompt_loc, 1, "Prompt ability.", "Способность запроса.")
             ], "extra-prompt.json", "protected prompt", {}),
            ("enum", [
                 self._type_entry(bad_enum_loc, 1, "Bad enum.", "Плохое перечисление.")
             ], "extra-enum.json", "disallowed enum", {}),
            ("not_active", [
                 self._type_entry(unused_loc, 1, "Unused ability.", "Неиспользуемая способность.")
             ], "extra-not-active.json", "active right AbilityId", {}),
            ("incomplete", [
                 self._type_entry(enum_loc, 1, "<i>Add a counter.</i>", "<i>Добавьте жетон.</i>")
             ], "extra-incomplete.json", "variants incomplete", {}),
            ("markup", [
                 self._type_entry(enum_loc, 0, "Add a counter.", "Добавьте жетон."),
                 self._type_entry(enum_loc, 1, "<i>Add a counter.</i>", "Добавьте жетон."),
                 self._type_entry(enum_loc, 2, "Add a counter.", "Добавьте жетон."),
             ], "extra-markup.json", "markup mismatch", {}),
            ("numbers", [
                 self._type_entry(num_loc, 1, "Draw 2 cards.", "Возьмите 3 карты.")
             ], "extra-numbers.json", "numbers mismatch", {}),
            ("cyrillic", [
                 self._type_entry(noncyr_loc, 1, "Do things.", "Do things.")
             ], "extra-cyrillic.json", "no Cyrillic", {}),
            ("entry_sha", [
                 {**self._type_entry(primary_loc, 1, "Primary ability.", "Другая способность."),
                  "source_sha256": "0" * 64}
             ], "extra-entry-sha.json", "source_sha256", {}),
            ("duplicate", [
                 self._type_entry(primary_loc, 1, "Primary ability.", "Другая способность."),
                 self._type_entry(primary_loc, 1, "Primary ability.", "Другая способность."),
             ], "extra-duplicate.json", "duplicate", {}),
        ]
        for name, entries, filename, message, options in invalid_cases:
            with self.subTest(name=name):
                path = self._types_path(entries, filename=filename, **options)
                out = self.root / f"extra-bad-{name}.json"
                with self.assertRaises(ValueError) as caught:
                    bp.build_pilot(
                        self.fixture.db,
                        out,
                        answer_paths=answers,
                        expanded=True,
                        rules_extra_path=path,
                    )
                self.assertIn(message, str(caught.exception))
                self.assertFalse(out.exists())

    def test_rules_translation_accepts_supported_differences(self) -> None:
        cases = {
            "tag_around_translated_words": (
                {
                    0: "Ward {o2} (Pay {o2}.)",
                    1: "Ward {o2} <i>(Pay {o2}.)</i>",
                },
                {
                    0: "Защита {o2} (Заплатите {o2}.)",
                    1: "Защита {o2} <i>(Заплатите {o2}.)</i>",
                },
            ),
            "typography": (
                {0: "Séance \u2014 it\u2019s \u201cbig\u201d. ", 1: "Seance - it's \"big\"."},
                {0: "Séance \u2014 \u201cбольшой\u201d. ", 1: "Seance - \"большой\"."},
            ),
            "station_level": (
                {1: "STATIONLEVEL [7+] [4/5] [Flying] [Draw 2 cards.]"},
                {1: "STATIONLEVEL [7+] [4/5] [Полёт] [Возьмите 2 карты.]"},
            ),
            "class_level": (
                {1: "CLASSLEVEL [2+] [] [{oT}: Add {oG}.]"},
                {1: "CLASSLEVEL [2+] [] [{oT}: Добавьте {oG}.]"},
            ),
            "marker_without_words": (
                {1: "LEVEL [1-4] [2/3] []"},
                {1: "LEVEL [1-4] [2/3] []"},
            ),
        }
        for name, (source, translated) in cases.items():
            with self.subTest(name=name):
                self.assertEqual(bp.rules_translation_errors(source, translated), [])

    def test_rules_translation_rejects_changed_structure(self) -> None:
        level = "STATIONLEVEL [7+] [4/5] [Flying]"
        cases = [
            ("tag_order", "<i>One</i> <nobr>two</nobr>", "<nobr>Один</nobr> <i>два</i>", "markup"),
            ("tag_nesting", "<i>One <nobr>two</nobr></i>", "<i>Один <nobr>два</i></nobr>", "markup"),
            ("tag_emptied", "<i>One</i> two", "<i></i>Один два", "markup"),
            ("tag_moved_to_other_line", "<i>One</i>\ntwo", "Один\n<i>два</i>", "markup"),
            ("tag_unknown", "<b>One</b>", "<b>Один</b>", "unsupported source markup"),
            ("tag_stray", "One", "Один >", "markup"),
            ("substitution", "Add {oG}.", "Добавьте {oR}.", "substitutions"),
            ("variable", "Draw X cards.", "Возьмите Y карт.", "X/Y/Z"),
            ("number", "Draw 2 cards.", "Возьмите 3 карты.", "numbers"),
            ("number_sign", "Gets +1/+1.", "Получает -1/-1.", "numbers"),
            ("number_line", "Draw 1.\nLose 2.", "Возьмите 2.\nПотеряйте 1.", "numbers"),
            ("newline", "One\ntwo", "Один два", "newlines"),
            ("no_cyrillic", "Flying", "Flying", "no Cyrillic"),
            ("level_untranslated", level, level, "no Cyrillic"),
            ("level_prefix", level, "УРОВЕНЬ [7+] [4/5] [Полёт]", "level structure"),
            ("level_stats_order", level, "STATIONLEVEL [7+] [5/4] [Полёт]", "level structure"),
            ("level_sign", level, "STATIONLEVEL [7] [4/5] [Полёт]", "level structure"),
            ("level_bracket_order", level, "STATIONLEVEL [7+] ]4/5[ [Полёт]", "level structure"),
            ("level_marker_text", "LEVEL [1-4] [2/3] []", "LEVEL [1-4] [2/3] [Текст]", "level structure"),
        ]
        for name, source, translated, message in cases:
            with self.subTest(name=name):
                errors = bp.rules_translation_errors({1: source}, {1: translated})
                self.assertIn(message, "; ".join(errors))

    def test_rules_translation_rejects_inconsistent_variants(self) -> None:
        same = {0: "Do it.", 1: "Do it."}
        cases = [
            ("source", {0: "Do it.", 1: "Do that."}, {0: "Да.", 1: "Да."}, "source variant"),
            ("translation", same, {0: "Мой.", 1: "Мои."}, "translation variant"),
            ("missing", same, {1: "Да."}, "variants incomplete"),
            ("empty_source", {0: "", 1: "Do it."}, {0: "Да.", 1: "Да."}, "is empty"),
        ]
        for name, source, translated, message in cases:
            with self.subTest(name=name):
                errors = bp.rules_translation_errors(source, translated)
                self.assertIn(message, "; ".join(errors))

    def test_rules_extra_loads_level_line_unchanged(self) -> None:
        raw = "CLASSLEVEL [2+] [] [<i>Whenever</i> you attack, draw 1 card.]"
        translated = "CLASSLEVEL [2+] [] [<i>Когда</i> вы атакуете, возьмите 1 карту.]"
        _, locs, _, _ = self.fixture.multi_card(
            710, title_en="Synthetic Class", type_en="Enchantment", abilities_en=[raw]
        )
        path = self._types_path([self._type_entry(locs[0], 1, raw, translated)])
        result = self.build(
            answer_paths=self.answers({}), expanded=True, rules_extra_path=path
        )
        self.assertEqual(self.entry_map(result)[(locs[0], 1)]["ru_text"], translated)

    def test_expanded_self_ref_shared_title_and_partial_mentions(self) -> None:
        shared_loc = self.fixture.loc1("Something.")
        shared_title_loc = self.fixture.loc1("Something else.")
        title_a = self.fixture.loc1("Lia")
        type_a = self.fixture.loc1("Instant")
        title_b = self.fixture.loc1("Other Card")
        type_b = self.fixture.loc1("Instant")
        self.fixture.card(630, title=title_a, type_id=type_a,
                          abilities=[(1, shared_loc)])
        self.fixture.card(631, title=title_b, type_id=type_b,
                          abilities=[(1, shared_loc)])
        title_c = self.fixture.loc1("Lia")
        type_c = self.fixture.loc1("Instant")
        title_d = self.fixture.loc1("Lia")
        type_d = self.fixture.loc1("Instant")
        self.fixture.card(632, title=title_c, type_id=type_c,
                          abilities=[(1, shared_title_loc)])
        self.fixture.card(633, title=title_d, type_id=type_d,
                          abilities=[(1, shared_title_loc)])
        _, ability_640, _, _ = self.fixture.multi_card(
            640, title_en="Lia", type_en="Instant",
            abilities_en=["Lia attacks and Lia blocks."]
        )
        _, ability_641, _, _ = self.fixture.multi_card(
            641, title_en="Lia", type_en="Instant",
            abilities_en=["Lia attacks and Lia blocks."]
        )
        answers = self.answers(
            {
                "ai": [
                    self.rules_answer(630, name="Лия",
                                      type_line="Мгновенное заклинание",
                                      rules="Лия делает."),
                    self.rules_answer(632, name="Лия",
                                      type_line="Мгновенное заклинание",
                                      rules="Лия делает."),
                    self.rules_answer(640, name="Лия",
                                      type_line="Мгновенное заклинание",
                                      rules="Лия атакует и блокирует."),
                    self.rules_answer(641, name="Лия",
                                      type_line="Мгновенное заклинание",
                                      rules="Лия атакует и Лия блокирует."),
                ]
            }
        )
        result = self.build(answer_paths=answers, expanded=True, max_cards=1)
        entries = self.entry_map(result)
        locs = {e["loc_id"] for e in result["package"]["entries"]}
        self.assertNotIn(shared_loc, locs)
        self.assertIn(shared_title_loc, locs)
        self.assertEqual(
            entries[(shared_title_loc, 1)]["ru_text"], "Lia делает."
        )
        self.assertNotIn(ability_640[0], locs)
        self.assertIn(ability_641[0], locs)
        self.assertEqual(
            entries[(ability_641[0], 1)]["ru_text"],
            "Lia атакует и Lia блокирует.",
        )
        self.assertEqual(result["stats"]["rules_skipped"].get("own_name_in_rules"), 2)
        self.assertEqual(
            result["stats"]["restored_self_ref_no_english_name_unique_keys"], 1
        )
        self.assertIn(
            shared_title_loc,
            result["stats"]["restored_self_ref_no_english_name_loc_ids"],
        )

    def test_expanded_shared_first_word_only_is_not_reliable(self) -> None:
        token_loc = self.fixture.loc1("Token gets +1/+1.")
        title_a = self.fixture.loc1("Token Master")
        title_b = self.fixture.loc1("Other Maker")
        type_loc = self.fixture.loc1("Instant")
        self.fixture.card(650, title=title_a, type_id=type_loc,
                          abilities=[(1, token_loc)])
        self.fixture.card(651, title=title_b, type_id=type_loc,
                          abilities=[(1, token_loc)])
        seal_loc = self.fixture.loc1("Seal gets +1/+1.")
        title_c = self.fixture.loc1("Seal, Bearer")
        title_d = self.fixture.loc1("Other Title")
        self.fixture.card(652, title=title_c, type_id=type_loc,
                          abilities=[(1, seal_loc)])
        self.fixture.card(653, title=title_d, type_id=type_loc,
                          abilities=[(1, seal_loc)])
        answers = self.answers(
            {
                "ai": [
                    self.rules_answer(
                        650,
                        name="Мастер Токенов",
                        type_line="Мгновенное заклинание",
                        rules="Мастер Токенов получает +1/+1.",
                    ),
                    self.rules_answer(
                        652,
                        name="Печать, Носитель",
                        type_line="Мгновенное заклинание",
                        rules="Печать получает +1/+1.",
                    ),
                ]
            }
        )
        result = self.build(answer_paths=answers, expanded=True, max_cards=1)
        entries = self.entry_map(result)
        locs = {e["loc_id"] for e in result["package"]["entries"]}
        self.assertNotIn(token_loc, locs)
        self.assertIn(seal_loc, locs)
        self.assertEqual(entries[(seal_loc, 1)]["ru_text"], "Seal получает +1/+1.")
        self.assertEqual(result["stats"]["rules_skipped"].get("own_name_in_rules"), 1)
        self.assertEqual(
            result["stats"]["residual_reasons"]["own_name_in_rules"]["unique_keys"], 1
        )

    def test_line_by_line_numbers_and_ability_split(self) -> None:
        self.fixture.multi_card(
            50,
            title_en="Iota",
            type_en="Sorcery",
            abilities_en=["First line.\nSecond line.", "Third line."],
        )
        self.fixture.multi_card(
            51,
            title_en="Kappa",
            type_en="Sorcery",
            abilities_en=["Draw 2.\nGain 3."],
        )
        self.fixture.multi_card(
            52,
            title_en="Lambda",
            type_en="Sorcery",
            abilities_en=["Draw 2.\nGain 3."],
        )
        answers = self.answers(
            {
                "ai": [
                    self.rules_answer(
                        50,
                        type_line="Волшебство",
                        rules="Первая.\nВторая.\nТретья.",
                    ),
                    self.rules_answer(
                        51,
                        type_line="Волшебство",
                        rules="Возьмите 2.\nПолучите 4.",
                    ),
                    # Same numbers as English but swapped across lines: must skip.
                    self.rules_answer(
                        52,
                        type_line="Волшебство",
                        rules="Получите 3.\nВозьмите 2.",
                    ),
                ]
            }
        )
        result = self.build(
            answer_paths=answers,
            min_cards=1,
            max_cards=1,
            max_affected=10,
        )
        self.assertEqual(result["stats"]["selected_grp_ids"], [50])
        texts = [entry["ru_text"] for entry in result["package"]["entries"]]
        self.assertIn("Первая.\nВторая.", texts)
        self.assertIn("Третья.", texts)
        self.assertEqual(result["stats"]["skipped"].get("numbers_mismatch"), 2)

    def test_shared_conflict_and_cascade_are_reported(self) -> None:
        shared_loc = self.fixture.loc1("Shared ability.")
        title_a = self.fixture.loc1("Mu")
        title_b = self.fixture.loc1("Nu")
        type_a = self.fixture.loc1("Instant")
        type_b = self.fixture.loc1("Instant")
        self.fixture.card(60, title=title_a, type_id=type_a, abilities=[(1, shared_loc)])
        self.fixture.card(61, title=title_b, type_id=type_b, abilities=[(1, shared_loc)])
        answers = self.answers(
            {
                "ai": [
                    self.rules_answer(60, type_line="Мгновенное заклинание", rules="Общая способность."),
                    self.rules_answer(61, type_line="Мгновенное заклинание", rules="Общая способность."),
                ]
            }
        )
        result = self.build(
            answer_paths=answers,
            min_cards=1,
            max_cards=1,
            max_affected=2,
        )
        stats = result["stats"]
        self.assertEqual(stats["selected_cards"], 1)
        self.assertEqual(stats["affected_cards"], 2)
        self.assertEqual(stats["cascade_cards"], 1)
        self.assertEqual(len(stats["cascade_grp_ids"]), 1)
        self.assertEqual(stats["with_shared_keys"], 1)
        self.assertIn(shared_loc, {e["loc_id"] for e in result["package"]["entries"]})

    def test_shared_loc_conflict_excludes_loc_id(self) -> None:
        shared_loc = self.fixture.loc1("Shared ability.")
        for grp, title in ((70, "Xi"), (71, "Omicron")):
            title_loc = self.fixture.loc1(title)
            type_loc = self.fixture.loc1("Instant")
            self.fixture.card(grp, title=title_loc, type_id=type_loc, abilities=[(1, shared_loc)])
        self.fixture.multi_card(72, title_en="Pi", type_en="Instant")
        answers = self.answers(
            {
                "ai": [
                    self.rules_answer(70, type_line="Мгновенное заклинание", rules="Первый вариант."),
                    self.rules_answer(71, type_line="Мгновенное заклинание", rules="Второй вариант."),
                    self.rules_answer(72, type_line="Мгновенное заклинание", rules="Уникальное."),
                ]
            }
        )
        result = self.build(answer_paths=answers, min_cards=1, max_cards=1)
        stats = result["stats"]
        self.assertEqual(stats["selected_grp_ids"], [72])
        self.assertGreaterEqual(stats["conflict_loc_ids"], 1)
        self.assertGreaterEqual(stats["skipped"].get("shared_conflict", 0), 2)
        self.assertNotIn(shared_loc, {e["loc_id"] for e in result["package"]["entries"]})

    def test_priority_resolves_shared_loc_conflict(self) -> None:
        shared_loc = self.fixture.loc1("Shared ability.")
        for grp, title in ((80, "Rho"), (81, "Sigma")):
            title_loc = self.fixture.loc1(title)
            type_loc = self.fixture.loc1("Instant")
            self.fixture.card(grp, title=title_loc, type_id=type_loc, abilities=[(1, shared_loc)])
        answers = self.answers(
            {
                "ai": [
                    self.rules_answer(80, type_line="Мгновенное заклинание", rules="ИИ вариант."),
                ],
                "community": [
                    self.rules_answer(
                        81,
                        type_line="Мгновенное заклинание",
                        rules="Печатный вариант.",
                        source="community",
                    )
                ],
            }
        )
        result = self.build(
            answer_paths=answers, min_cards=1, max_cards=1, max_affected=5
        )
        shared_entries = [
            e for e in result["package"]["entries"] if e["loc_id"] == shared_loc
        ]
        self.assertEqual([e["ru_text"] for e in shared_entries], ["Печатный вариант."])
        self.assertGreaterEqual(result["stats"]["priority_conflicts_resolved"], 1)

    def test_common_type_subtype_omitted_separately_and_rules_kept(self) -> None:
        type_loc = self.fixture.loc1("Creature")
        for grp, title in ((90, "Tau"), (91, "Upsilon"), (92, "Phi")):
            title_loc = self.fixture.loc1(title)
            self.fixture.card(
                grp,
                title=title_loc,
                type_id=type_loc,
                abilities=[(1, self.fixture.loc1(f"Ability {grp}."))],
            )
        self.fixture.multi_card(
            93,
            title_en="Chi",
            type_en="Creature",
            subtype_en="Human",
            abilities_en=["Ability 93."],
        )
        # Reuse the common type LocId for card 93.
        self.fixture.conn.execute(
            "UPDATE Cards SET TypeTextId=? WHERE GrpId=93", (type_loc,)
        )
        self.fixture.conn.execute(
            "UPDATE Cards SET SubtypeTextId=? WHERE GrpId=93",
            (self.fixture.loc1("Human"),),
        )
        # Add a prompt/enum key shared with a subtype on card 93.
        subtype_93 = self.fixture.conn.execute(
            "SELECT SubtypeTextId FROM Cards WHERE GrpId=93"
        ).fetchone()[0]
        self.fixture.conn.execute("INSERT INTO Prompts VALUES (1, ?)", (subtype_93,))
        answers = self.answers(
            {
                "ai": [
                    self.rules_answer(90, type_line="Существо", rules="Способность 90."),
                    self.rules_answer(91, type_line="Существо", rules="Способность 91."),
                    self.rules_answer(92, type_line="Существо", rules="Способность 92."),
                    self.rules_answer(
                        93,
                        type_line="Существо — Человек",
                        rules="Способность 93.",
                    ),
                ]
            }
        )
        result = self.build(
            answer_paths=answers,
            min_cards=1,
            max_cards=1,
            max_affected=2,
        )
        stats = result["stats"]
        self.assertEqual(stats["selected_cards"], 1)
        self.assertEqual(stats["with_rules"], 1)
        self.assertEqual(stats["with_type"], 0)
        self.assertEqual(stats["complete_cards"], 0)
        omitted = stats["omitted_shared_fields"]
        self.assertEqual(omitted.get("type_common"), 1)
        self.assertNotIn(type_loc, {e["loc_id"] for e in result["package"]["entries"]})
        self.assertGreaterEqual(stats["prompt_intersections"], 1)

    def test_reserved_title_prompt_enum_keys_never_in_package(self) -> None:
        title_loc = self.fixture.loc({0: "Reserved", 1: "Reserved", 2: "Reserved"})
        type_loc = self.fixture.loc({1: "Instant"})
        subtype_loc = self.fixture.loc({1: "Human"})
        ability_loc = self.fixture.loc1("Do a thing.")
        self.fixture.conn.execute("INSERT INTO Prompts VALUES (1, ?)", (type_loc,))
        self.fixture.conn.execute("INSERT INTO Enums VALUES ('Test', 1, ?)", (subtype_loc,))
        self.fixture.conn.execute("INSERT INTO Enums VALUES ('Test', 2, ?)", (ability_loc,))
        self.fixture.card(
            100,
            title=title_loc,
            type_id=type_loc,
            subtype=subtype_loc,
            abilities=[(1, ability_loc)],
        )
        self.fixture.multi_card(101, title_en="Omega", type_en="Instant")
        answers = self.answers(
            {
                "ai": [
                    self.rules_answer(
                        100,
                        type_line="Мгновенное заклинание — Человек",
                        rules="Сделайте действие.",
                    ),
                    self.rules_answer(101, type_line="Мгновенное заклинание", rules="Действие."),
                ]
            }
        )
        result = self.build(answer_paths=answers, min_cards=1, max_cards=1)
        stats = result["stats"]
        package_locs = {e["loc_id"] for e in result["package"]["entries"]}
        for loc_id in (title_loc, type_loc, subtype_loc, ability_loc):
            self.assertNotIn(loc_id, package_locs)
        self.assertEqual(stats["selected_grp_ids"], [101])
        self.assertGreaterEqual(stats["skipped"].get("ability_reserved", 0), 1)
        self.assertGreaterEqual(stats["title_intersections"], 0)
        self.assertGreaterEqual(stats["prompt_intersections"], 1)
        self.assertGreaterEqual(stats["enum_intersections"], 2)

    def test_sidecar_rejected_before_output(self) -> None:
        self.fixture.multi_card(110, title_en="Sidecar", type_en="Instant")
        answers = self.answers(
            {"ai": [self.rules_answer(110, type_line="Мгновенное заклинание", rules="Действие.")]}
        )
        self.fixture.close()
        for suffix in ("-wal", "-shm", "-journal"):
            sidecar = Path(str(self.fixture.db) + suffix)
            sidecar.write_bytes(b"")
            with self.assertRaises(RuntimeError):
                bp.build_pilot(
                    self.fixture.db,
                    self.root / "side.json",
                    answer_paths=answers,
                    min_cards=1,
                    max_cards=1,
                )
            self.assertFalse((self.root / "side.json").exists())
            sidecar.unlink()

    def test_flavor_markup_variant_difference_skips_card(self) -> None:
        self.fixture.multi_card(
            120,
            title_en="Flavor",
            type_en="Instant",
            flavor_en="Quote.",
            flavor_variants={0: "Quote.", 1: "<i>Quote.</i>", 2: "“Quote.”"},
        )
        self.fixture.multi_card(121, title_en="Valid", type_en="Instant")
        answers = self.answers(
            {
                "ai": [
                    self.rules_answer(120, type_line="Мгновенное заклинание", rules="Действие."),
                    self.flavor_answer(120, text="Цитата."),
                    self.rules_answer(121, type_line="Мгновенное заклинание", rules="Действие."),
                ]
            }
        )
        result = self.build(answer_paths=answers, min_cards=1, max_cards=1)
        self.assertEqual(result["stats"]["selected_grp_ids"], [121])
        self.assertEqual(result["stats"]["skipped"].get("flavor_markup"), 1)


if __name__ == "__main__":
    unittest.main()
