import hashlib
import json
import sqlite3
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import build_pilot as bp
import build_types as bt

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
CREATE TABLE Abilities(Id INT PRIMARY KEY, TextId INT);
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
        reminder: int = 0,
        abilities: list[tuple[int, int]] | None = None,
        hidden: list[tuple[int, int]] | None = None,
        mana: str = "",
        power: str = "",
        toughness: str = "",
        alt: int = 0,
        inter: int = 0,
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
                line = bp.rule_line(text(int(right)))
                if line is not None:
                    lines.append(line)
        rules = "\n".join(lines)
        cost = bp.normalize_cost(row[4])
        if row[5] == "" and row[6] == "":
            chars = ""
        else:
            chars = f"{row[5]}/{row[6]}"
        return bp.fnv1a64(f"{title}\0{type_line}\0{cost}\0{rules}\0{chars}")

    def close(self) -> None:
        self.conn.commit()
        self.conn.close()


class TypeBuilderTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.fixture = Fixture(self.root)
        self.act = self.fixture.loc1("Act.")
        self.common_title = self.fixture.loc1("Synthetic Title")

    def tearDown(self) -> None:
        try:
            self.fixture.close()
        except sqlite3.ProgrammingError:
            pass
        self.tmp.cleanup()

    def answer_paths(self, records: dict[str, list[dict]]) -> dict[str, Path]:
        paths = {}
        for source in bp.PRIORITY:
            path = self.root / f"answers-{source}.json"
            path.write_text(
                json.dumps(records.get(source, []), ensure_ascii=False),
                encoding="utf-8",
            )
            paths[source] = path
        return paths

    def glossary(self, terms: list[dict]) -> Path:
        path = self.root / "glossary.json"
        path.write_text(
            json.dumps(
                {"version": "3", "terms": terms},
                ensure_ascii=False,
            ),
            encoding="utf-8",
        )
        return path

    def add_card(
        self,
        grp: int,
        *,
        title_en: str,
        type_id: int,
        subtype: int = 0,
        flavor: int = 0,
        reminder: int = 0,
    ) -> tuple[int, int, int, int]:
        title = self.fixture.loc1(title_en)
        self.fixture.card(
            grp,
            title=title,
            type_id=type_id,
            subtype=subtype,
            flavor=flavor,
            reminder=reminder,
            abilities=[(1, self.act)],
        )
        return title, type_id, subtype, reminder

    def rules_answer(
        self,
        grp: int,
        type_line: str,
        *,
        revision: str | None = None,
        source: str = "ai",
    ) -> dict:
        if revision is None:
            revision = self.fixture.revision(grp)
        return {
            "key": f"rules:{grp}",
            "revision": revision,
            "provenance": "synthetic",
            "name": "Синтетическое имя",
            "type_line": type_line,
            "rules": "Сделайте действие.",
            "source": source,
        }

    def overrides(self, entries: list[dict]) -> Path:
        path = self.root / "type-overrides.json"
        path.write_text(
            json.dumps(
                {"version": "types-overrides-1", "entries": entries},
                ensure_ascii=False,
            ),
            encoding="utf-8",
        )
        return path

    def build(
        self,
        *,
        answers: dict[str, list[dict]] | None = None,
        terms: list[dict] | None = None,
        overrides: list[dict] | None = None,
        enum_exceptions: list[dict] | None = None,
        layout: str = "full",
        layout_data: dict | None = None,
        output: str = "types.json",
        report: str = "types-report.txt",
    ) -> dict:
        answer_paths = self.answer_paths(answers or {})
        glossary_path = self.glossary(terms or [])
        overrides_path = self.overrides(overrides or [])
        layout_data_path = None
        if layout_data is not None:
            layout_data_path = self.root / "layout-data.json"
            layout_data_path.write_text(
                json.dumps(layout_data, ensure_ascii=False),
                encoding="utf-8",
            )
        enum_exceptions_path = None
        if enum_exceptions is not None:
            enum_exceptions_path = self.root / "enum-exceptions.json"
            enum_exceptions_path.write_text(
                json.dumps(
                    {"version": "enum-exceptions-1", "entries": enum_exceptions},
                    ensure_ascii=False,
                ),
                encoding="utf-8",
            )
        self.fixture.close()
        return bt.build_types(
            self.fixture.db,
            self.root / output,
            self.root / report,
            answer_paths=answer_paths,
            glossary_path=glossary_path,
            overrides_path=overrides_path,
            layout=layout,
            layout_data_path=layout_data_path,
            enum_exceptions_path=enum_exceptions_path,
        )

    def entries_by_loc(self, result: dict) -> dict[int, dict[int, dict]]:
        output: dict[int, dict[int, dict]] = {}
        for entry in result["package"]["entries"]:
            output.setdefault(entry["loc_id"], {})[entry["formatted"]] = entry
        return output

    def test_package_schema_readonly_determinism_and_title_exclusion(self) -> None:
        title_a, type_a, subtype_a, _ = self.add_card(
            10, title_en="Alpha", type_id=self.fixture.loc1("Creature"),
            subtype=self.fixture.loc1("Tester"),
        )
        title_b, type_b, subtype_b, _ = self.add_card(
            11, title_en="Beta", type_id=type_a,
            subtype=self.fixture.loc1("Goblin"),
        )
        # The subtype LocId is also a title on another card: it must stay English.
        title_c, _, _, _ = self.add_card(
            12, title_en="Gamma", type_id=type_a,
            subtype=subtype_b,
        )
        # Add a second title reference to the same subtype key.
        self.fixture.card(
            13,
            title=self.fixture.loc1("Delta"),
            alt=subtype_b,
            type_id=type_a,
            abilities=[(1, self.act)],
        )
        answers = {
            "ai": [
                self.rules_answer(10, "Существо — Тестер"),
                self.rules_answer(11, "Существо — Гоблин"),
                self.rules_answer(12, "Существо — Гоблин"),
            ]
        }
        self.fixture.close()
        before = hashlib.sha256(self.fixture.db.read_bytes()).hexdigest()
        captured = []
        original_connect = sqlite3.connect

        def connect(dsn, *args, **kwargs):
            captured.append(dsn)
            return original_connect(dsn, *args, **kwargs)

        paths = self.answer_paths(answers)
        glossary = self.glossary([])
        with mock.patch.object(bt.sqlite3, "connect", side_effect=connect):
            first = bt.build_types(
                self.fixture.db,
                self.root / "one.json",
                self.root / "one-report.txt",
                answer_paths=paths,
                glossary_path=glossary,
            )
        self.assertTrue(captured and "mode=ro" in captured[0] and "immutable=1" in captured[0])
        self.assertEqual(before, hashlib.sha256(self.fixture.db.read_bytes()).hexdigest())
        package = first["package"]
        self.assertEqual(
            set(package),
            {"schema_version", "version", "source_db_sha256", "entries"},
        )
        self.assertEqual(package["schema_version"], 1)
        self.assertEqual(package["version"], "types-1")
        self.assertEqual(
            package["source_db_sha256"],
            hashlib.sha256(self.fixture.db.read_bytes()).hexdigest(),
        )
        entries = package["entries"]
        self.assertEqual(
            entries,
            sorted(entries, key=lambda entry: (entry["loc_id"], entry["formatted"])),
        )
        by_loc = self.entries_by_loc(first)
        self.assertEqual(by_loc[type_a][1]["ru_text"], "Существо")
        self.assertEqual(by_loc[subtype_a][1]["ru_text"], "Тестер")
        self.assertNotIn(subtype_b, by_loc)
        self.assertIn("title_shared", first["stats"]["skipped_by_reason"])
        skipped = {record["loc_id"]: record for record in first["skipped"]}
        self.assertNotIn(type_a, skipped)
        self.assertEqual(skipped[subtype_b]["reason"], "title_shared")
        raw_type = "Creature"
        raw_subtype = "Tester"
        self.assertEqual(
            by_loc[type_a][1]["source_sha256"],
            hashlib.sha256(raw_type.encode("utf-8")).hexdigest(),
        )
        self.assertEqual(
            by_loc[subtype_a][1]["source_sha256"],
            hashlib.sha256(raw_subtype.encode("utf-8")).hexdigest(),
        )
        payload = (self.root / "one.json").read_bytes()
        self.assertEqual(
            first["package_sha256"],
            hashlib.sha256(payload).hexdigest(),
        )
        existing = (self.root / "one.json").read_bytes()
        with self.assertRaises(FileExistsError):
            bt.build_types(
                self.fixture.db,
                self.root / "one.json",
                self.root / "other-report.txt",
                answer_paths=paths,
                glossary_path=glossary,
            )
        self.assertEqual(existing, (self.root / "one.json").read_bytes())
        second = bt.build_types(
            self.fixture.db,
            self.root / "two.json",
            self.root / "two-report.txt",
            answer_paths=paths,
            glossary_path=glossary,
        )
        self.assertEqual(first["package_sha256"], second["package_sha256"])
        self.assertEqual(
            (self.root / "one.json").read_bytes(),
            (self.root / "two.json").read_bytes(),
        )

    def test_priority_glossary_conflicts_and_unresolved_context(self) -> None:
        manual_type = self.fixture.loc1("Manualtype")
        self.add_card(20, title_en="Manual Card", type_id=manual_type)
        same_type = self.fixture.loc1("Same")
        self.add_card(21, title_en="Same A", type_id=same_type)
        self.add_card(22, title_en="Same B", type_id=same_type)
        gloss_type = self.fixture.loc1("Gloss")
        self.add_card(23, title_en="Gloss Card", type_id=gloss_type)
        creature_type = self.fixture.loc1("Creature")
        self.add_card(24, title_en="Creature Card", type_id=creature_type)
        gremlin_sub = self.fixture.loc1("Gremlin")
        self.add_card(
            25, title_en="Gremlin Card", type_id=gloss_type, subtype=gremlin_sub
        )
        two_terms_type = self.fixture.loc1("TwoTerms")
        self.add_card(26, title_en="Terms Card", type_id=two_terms_type)
        stale_type = self.fixture.loc1("Stale")
        self.add_card(27, title_en="Stale Card", type_id=stale_type)
        case_type = self.fixture.loc1("CaseType")
        self.add_card(28, title_en="Case A", type_id=case_type)
        self.add_card(29, title_en="Case B", type_id=case_type)
        conflict_gloss_type = self.fixture.loc1("ConflictGloss")
        self.add_card(30, title_en="Conflict A", type_id=conflict_gloss_type)
        self.add_card(31, title_en="Conflict B", type_id=conflict_gloss_type)
        answers = {
            "manual": [
                self.rules_answer(20, "Ручнойтип", source="manual"),
            ],
            "community": [
                self.rules_answer(20, "Печатныйтип", source="community"),
                self.rules_answer(24, "Существо", source="community"),
                self.rules_answer(25, "Глянец — Гремлин_Один", source="community"),
            ],
            "ai": [
                self.rules_answer(20, "ИИтип", source="ai"),
                self.rules_answer(21, "Первыйвариант", source="ai"),
                self.rules_answer(22, "Второйвариант", source="ai"),
                self.rules_answer(28, "Регистр", source="ai"),
                self.rules_answer(29, "регистр", source="ai"),
                self.rules_answer(30, "КонфликтОдин", source="ai"),
                self.rules_answer(31, "КонфликтДва", source="ai"),
            ],
        }
        terms = [
            {"term": "Gloss", "translation": "Глянец", "context": "card type"},
            {"term": "Creature", "translation": "существо", "context": "card type"},
            {"term": "Gremlin", "translation": "Гремлин Один", "context": "subtype"},
            {"term": "TwoTerms", "translation": "Первый", "context": "card type"},
            {"term": "TwoTerms", "translation": "Второй", "context": "card type"},
            {"term": "ConflictGloss", "translation": "Глянцевый Конфликт", "context": "card type"},
        ]
        result = self.build(answers=answers, terms=terms)
        by_loc = self.entries_by_loc(result)
        self.assertEqual(by_loc[manual_type][1]["ru_text"], "Ручнойтип")
        self.assertNotIn(same_type, by_loc)
        self.assertEqual(by_loc[gloss_type][1]["ru_text"], "Глянец")
        self.assertEqual(by_loc[creature_type][1]["ru_text"], "Существо")
        self.assertEqual(by_loc[gremlin_sub][1]["ru_text"], "Гремлин_Один")
        self.assertEqual(by_loc[case_type][1]["ru_text"], "Регистр")
        self.assertEqual(
            by_loc[conflict_gloss_type][1]["ru_text"], "Глянцевый Конфликт"
        )
        self.assertNotIn(two_terms_type, by_loc)
        self.assertNotIn(stale_type, by_loc)
        reasons = result["stats"]["skipped_by_reason"]
        self.assertEqual(reasons.get("same_source_conflict"), 1)
        self.assertEqual(reasons.get("glossary_conflict"), 1)
        self.assertEqual(reasons.get("no_translation"), 1)
        self.assertGreaterEqual(
            result["stats"]["glossary_disagreements_ignored"], 1
        )
        self.assertGreaterEqual(
            result["stats"]["glossary_resolved_semantic_conflict"], 1
        )
        self.assertGreaterEqual(result["stats"]["glossary_case_only"], 1)
        self.assertGreaterEqual(result["stats"]["case_conflicts_collapsed"], 1)
        self.assertGreaterEqual(
            result["stats"]["priority_disagreements_resolved"], 1
        )
        skipped = {record["loc_id"]: record for record in result["skipped"]}
        self.assertEqual(skipped[same_type]["reason"], "same_source_conflict")
        self.assertIn("Первыйвариант", skipped[same_type]["answer_sources"]["ai"])
        self.assertEqual(skipped[two_terms_type]["reason"], "glossary_conflict")
        self.assertEqual(skipped[stale_type]["reason"], "no_translation")
        self.assertEqual(result["stats"]["overrides_applied"], [])

    def test_simple_types_and_context_intersections(self) -> None:
        dungeon = self.fixture.loc1("Dungeon")
        self.add_card(30, title_en="Dungeon Card", type_id=dungeon)
        basic_land = self.fixture.loc1("Basic Land")
        self.add_card(31, title_en="Basic Card", type_id=basic_land)
        token = self.fixture.loc1("Token")
        self.add_card(32, title_en="Token Card", type_id=token)
        unknown = self.fixture.loc1("Artifact Creature")
        self.add_card(33, title_en="Unknown Card", type_id=unknown)
        common_type = self.fixture.loc1("Creature")
        self.add_card(34, title_en="Common Card", type_id=common_type)
        prompt_type = self.fixture.loc1("Prompted")
        self.add_card(35, title_en="Prompt Card", type_id=prompt_type)
        self.fixture.conn.execute("INSERT INTO Prompts VALUES (1, ?)", (prompt_type,))
        enum_type = self.fixture.loc1("Enumerated")
        self.add_card(36, title_en="Enum Card", type_id=enum_type)
        self.fixture.conn.execute("INSERT INTO Enums VALUES ('CardType', 1, ?)", (enum_type,))
        phase_type = self.fixture.loc1("PhaseType")
        self.add_card(37, title_en="Phase Card", type_id=phase_type)
        self.fixture.conn.execute("INSERT INTO Enums VALUES ('Phase', 1, ?)", (phase_type,))
        ability_type = self.fixture.loc1("AbilityShared")
        self.add_card(38, title_en="Ability Type Card", type_id=ability_type)
        self.fixture.conn.execute("INSERT INTO Abilities VALUES (1, ?)", (ability_type,))
        title_sub = self.fixture.loc1("TitleSub")
        self.add_card(39, title_en="Title Sub Card", type_id=common_type, subtype=title_sub)
        self.add_card(40, title_en="Title Sub Owner", type_id=common_type)
        self.fixture.conn.execute(
            "UPDATE Cards SET TitleId=? WHERE GrpId=40", (title_sub,)
        )
        prompt_sub = self.fixture.loc1("PromptSub")
        self.add_card(41, title_en="Prompt Sub Card", type_id=common_type, subtype=prompt_sub)
        self.fixture.conn.execute("INSERT INTO Prompts VALUES (2, ?)", (prompt_sub,))
        sub_enum = self.fixture.loc1("SubEnumerated")
        self.add_card(42, title_en="Sub Enum Card", type_id=common_type, subtype=sub_enum)
        self.fixture.conn.execute("INSERT INTO Enums VALUES ('SubType', 1, ?)", (sub_enum,))
        counter_sub = self.fixture.loc1("CounterSub")
        self.add_card(43, title_en="Counter Card", type_id=common_type, subtype=counter_sub)
        self.fixture.conn.execute("INSERT INTO Enums VALUES ('SubType', 2, ?)", (counter_sub,))
        self.fixture.conn.execute("INSERT INTO Enums VALUES ('CounterType', 1, ?)", (counter_sub,))
        flavor_sub = self.fixture.loc1("FlavorSub")
        self.add_card(
            44, title_en="Flavor Card", type_id=common_type, subtype=flavor_sub, flavor=flavor_sub
        )
        context_type = self.fixture.loc1("ContextType")
        self.add_card(45, title_en="Context Card", type_id=context_type)
        answers = {
            "ai": [
                self.rules_answer(34, "Существо"),
                self.rules_answer(35, "Промпт"),
                self.rules_answer(36, "Перечисленный"),
                self.rules_answer(37, "Фазовый"),
                self.rules_answer(38, "Способностный"),
                self.rules_answer(39, "Существо — Заголовок"),
                self.rules_answer(41, "Существо — Промпт"),
                self.rules_answer(42, "Существо — Подтип"),
                self.rules_answer(43, "Существо — Счётчик"),
                self.rules_answer(44, "Существо — Вкус"),
            ]
        }
        override_entries = [
            {"kind": "type", "en": "Dungeon", "ru_text": "Тестовое Подземелье"},
            {"kind": "type", "en": "Basic Land", "ru_text": "Тестовая Земля"},
            {"kind": "type", "en": "Token", "ru_text": "Тестовая Фишка"},
        ]
        result = self.build(
            answers=answers,
            terms=[
                {"term": "ContextType", "translation": "Контекст", "context": "keyword"}
            ],
            overrides=override_entries,
        )
        by_loc = self.entries_by_loc(result)
        self.assertEqual(by_loc[dungeon][1]["ru_text"], "Тестовое Подземелье")
        self.assertEqual(by_loc[basic_land][1]["ru_text"], "Тестовая Земля")
        self.assertEqual(by_loc[token][1]["ru_text"], "Тестовая Фишка")
        self.assertEqual(by_loc[common_type][1]["ru_text"], "Существо")
        self.assertNotIn(unknown, by_loc)
        self.assertNotIn(context_type, by_loc)
        self.assertEqual(by_loc[enum_type][1]["ru_text"], "Перечисленный")
        self.assertEqual(by_loc[sub_enum][1]["ru_text"], "Подтип")
        for loc_id in (
            prompt_type,
            phase_type,
            ability_type,
            title_sub,
            prompt_sub,
            counter_sub,
            flavor_sub,
        ):
            self.assertNotIn(loc_id, by_loc)
        skipped = {record["loc_id"]: record for record in result["skipped"]}
        self.assertEqual(skipped[prompt_type]["reason"], "prompt_shared")
        self.assertEqual(skipped[phase_type]["reason"], "enum_ambiguous")
        self.assertEqual(skipped[ability_type]["reason"], "ability_text_shared")
        self.assertEqual(skipped[title_sub]["reason"], "title_shared")
        self.assertEqual(skipped[prompt_sub]["reason"], "prompt_shared")
        self.assertEqual(skipped[counter_sub]["reason"], "enum_ambiguous")
        self.assertEqual(skipped[flavor_sub]["reason"], "flavor_shared")
        self.assertEqual(skipped[unknown]["reason"], "no_translation")
        self.assertEqual(skipped[context_type]["reason"], "no_translation")
        self.assertEqual(skipped[context_type]["glossary"], [])
        self.assertEqual(len(result["stats"]["overrides_applied"]), 3)
        self.assertEqual(
            result["stats"]["selected_by_source"].get("override"), 3
        )
        intersections = result["stats"]["intersections"]
        self.assertEqual(intersections["type"]["prompt"], 1)
        self.assertEqual(intersections["type"]["enums"], 2)
        self.assertEqual(intersections["subtype"]["title"], 1)
        self.assertEqual(intersections["subtype"]["prompt"], 1)
        self.assertEqual(intersections["subtype"]["flavor"], 1)
        self.assertEqual(intersections["subtype"]["enums"], 2)
        self.assertEqual(
            result["stats"]["enums_shared_selected_locids"],
            {"type": 1, "subtype": 1},
        )
        self.assertEqual(
            result["stats"]["enums_shared_selected_entries"],
            {"type": 1, "subtype": 1},
        )
        self.assertEqual(
            result["stats"]["enums_shared_selected_by_context"],
            {"CardType": 1, "SubType": 1},
        )
        report = (self.root / "types-report.txt").read_text(encoding="utf-8")
        self.assertIn("unresolved_and_skipped_context:", report)
        self.assertIn('"reason": "prompt_shared"', report)
        self.assertIn('"reason": "enum_ambiguous"', report)
        self.assertIn("enums_shared_selected_locids:", report)
        self.assertIn("overrides_applied:", report)

    def test_revision_handles_empty_abilities_service_lines_and_cyrillic(self) -> None:
        empty_type = self.fixture.loc1("EmptyType")
        self.fixture.card(
            60,
            title=self.fixture.loc1("Empty Card"),
            type_id=empty_type,
            abilities=[],
        )
        service_line = self.fixture.loc1("CLASSLEVEL 1 [1] [1]")
        service_type = self.fixture.loc1("ServiceType")
        self.fixture.card(
            61,
            title=self.fixture.loc1("Service Card"),
            type_id=service_type,
            abilities=[(1, service_line), (2, self.act)],
        )
        only_service_type = self.fixture.loc1("OnlyServiceType")
        self.fixture.card(
            62,
            title=self.fixture.loc1("Only Service Card"),
            type_id=only_service_type,
            abilities=[(1, service_line)],
        )
        latin_type = self.fixture.loc1("LatinType")
        self.add_card(63, title_en="Latin Card", type_id=latin_type)
        answers = {
            "ai": [
                self.rules_answer(60, "Пустойтип"),
                self.rules_answer(61, "Служебныйтип"),
                self.rules_answer(62, "Толькослужебный"),
                self.rules_answer(63, "LatinOnly"),
            ]
        }
        result = self.build(answers=answers)
        by_loc = self.entries_by_loc(result)
        self.assertEqual(by_loc[empty_type][1]["ru_text"], "Пустойтип")
        self.assertEqual(by_loc[service_type][1]["ru_text"], "Служебныйтип")
        self.assertEqual(by_loc[only_service_type][1]["ru_text"], "Толькослужебный")
        self.assertNotIn(latin_type, by_loc)
        skipped = {record["loc_id"]: record for record in result["skipped"]}
        self.assertEqual(skipped[latin_type]["reason"], "untranslated")

    def test_tags_and_all_formatted_variants_preserved_atomically(self) -> None:
        common_type = self.fixture.loc1("Creature")
        self.add_card(50, title_en="Type Card", type_id=common_type)
        whole_variants = {
            0: "Synthetic-Tester",
            1: "<nobr>Synthetic-Tester</nobr>",
            2: "Synthetic-Tester",
        }
        whole_sub = self.fixture.loc(whole_variants)
        self.add_card(51, title_en="Whole Card", type_id=common_type, subtype=whole_sub)
        word_variants = {
            0: "Synthetic Tester",
            1: "<nobr>Synthetic</nobr> Tester",
            2: "Synthetic Tester",
        }
        word_sub = self.fixture.loc(word_variants)
        self.add_card(52, title_en="Word Card", type_id=common_type, subtype=word_sub)
        mismatch_sub = self.fixture.loc(
            {0: "Other", 1: "Synthetic", 2: "Synthetic"}
        )
        self.add_card(53, title_en="Mismatch Card", type_id=common_type, subtype=mismatch_sub)
        unmappable_sub = self.fixture.loc(
            {0: "Synth-Tester", 1: "<nobr>Synth</nobr>-Tester", 2: "Synth-Tester"}
        )
        self.add_card(54, title_en="Unmappable Card", type_id=common_type, subtype=unmappable_sub)
        answers = {
            "ai": [
                self.rules_answer(50, "Существо"),
                self.rules_answer(51, "Существо — Синтетический-Тестер"),
                self.rules_answer(52, "Существо — Синтетический Тестер"),
                self.rules_answer(53, "Существо — Синтетика"),
                self.rules_answer(54, "Существо — Синт-Тестер"),
            ]
        }
        result = self.build(answers=answers)
        by_loc = self.entries_by_loc(result)
        self.assertEqual(by_loc[common_type][1]["ru_text"], "Существо")
        whole = by_loc[whole_sub]
        self.assertEqual(set(whole), {0, 1, 2})
        self.assertEqual(whole[0]["ru_text"], "Синтетический-Тестер")
        self.assertEqual(whole[1]["ru_text"], "<nobr>Синтетический-Тестер</nobr>")
        self.assertEqual(whole[2]["ru_text"], "Синтетический-Тестер")
        for formatted, raw in whole_variants.items():
            self.assertEqual(
                whole[formatted]["source_sha256"],
                hashlib.sha256(raw.encode("utf-8")).hexdigest(),
            )
        word = by_loc[word_sub]
        self.assertEqual(set(word), {0, 1, 2})
        self.assertEqual(word[0]["ru_text"], "Синтетический Тестер")
        self.assertEqual(word[1]["ru_text"], "<nobr>Синтетический</nobr> Тестер")
        self.assertEqual(word[2]["ru_text"], "Синтетический Тестер")
        self.assertNotIn(mismatch_sub, by_loc)
        self.assertNotIn(unmappable_sub, by_loc)
        skipped = {record["loc_id"]: record for record in result["skipped"]}
        self.assertEqual(skipped[mismatch_sub]["reason"], "variant_mismatch")
        self.assertEqual(skipped[unmappable_sub]["reason"], "markup_unmappable")
        self.assertEqual(result["stats"]["type_entries"], 1)
        self.assertEqual(result["stats"]["subtype_entries"], 6)

    def test_case_canonicalization_uses_glossary_lowercase_phrases(self) -> None:
        common = self.fixture.loc1("Creature")
        self.add_card(100, title_en="Common", type_id=common)
        legend = self.fixture.loc1("Legendary Creature")
        self.add_card(101, title_en="Legend", type_id=legend)
        instant = self.fixture.loc1("Instant")
        self.add_card(102, title_en="Instant Card", type_id=instant)
        token = self.fixture.loc1("Token Creature")
        self.add_card(103, title_en="Token Card", type_id=token)
        bat = self.fixture.loc1("Zombie Bat")
        self.add_card(104, title_en="Bat Card", type_id=common, subtype=bat)
        bat_god = self.fixture.loc1("Bat God")
        self.add_card(105, title_en="Bat God Card", type_id=common, subtype=bat_god)
        starfish = self.fixture.loc1("Starfish Wizard")
        self.add_card(106, title_en="Star Card", type_id=common, subtype=starfish)
        ship = self.fixture.loc1("Spacecraft")
        self.add_card(107, title_en="Ship Card", type_id=common, subtype=ship)
        arcane = self.fixture.loc1("Arcane")
        self.add_card(108, title_en="Arcane Card", type_id=common, subtype=arcane)
        hyphen = self.fixture.loc1("Terminus Stone")
        self.add_card(109, title_en="Hyphen Card", type_id=common, subtype=hyphen)
        answers = {
            "ai": [
                self.rules_answer(100, "Существо"),
                self.rules_answer(101, "Легендарное существо"),
                self.rules_answer(102, "Мгновенное заклинание"),
                self.rules_answer(103, "Фишка-существо"),
                self.rules_answer(104, "Существо — Зомби Летучая мышь"),
                self.rules_answer(105, "Существо — Летучая мышь бог"),
                self.rules_answer(106, "Существо — Морская звезда чародей"),
                self.rules_answer(107, "Существо — Космический корабль"),
                self.rules_answer(108, "Существо — Тайные знания"),
                self.rules_answer(109, "Существо — Терминус-камень"),
            ]
        }
        terms = [
            {"term": "instant", "translation": "мгновенное заклинание", "context": "card type"},
            {"term": "bat", "translation": "Летучая мышь", "context": "subtype"},
            {"term": "starfish", "translation": "Морская звезда", "context": "subtype"},
            {"term": "wizard", "translation": "Чародей", "context": "subtype"},
            {"term": "spacecraft", "translation": "Космический корабль", "context": "subtype"},
            {"term": "arcane", "translation": "Тайные знания", "context": "subtype"},
        ]
        result = self.build(answers=answers, terms=terms)
        by_loc = self.entries_by_loc(result)
        self.assertEqual(by_loc[legend][1]["ru_text"], "Легендарное Существо")
        self.assertEqual(by_loc[instant][1]["ru_text"], "Мгновенное заклинание")
        self.assertEqual(by_loc[token][1]["ru_text"], "Фишка-Существо")
        self.assertEqual(by_loc[bat][1]["ru_text"], "Зомби Летучая мышь")
        self.assertEqual(by_loc[bat_god][1]["ru_text"], "Летучая мышь Бог")
        self.assertEqual(by_loc[starfish][1]["ru_text"], "Морская звезда Чародей")
        self.assertEqual(by_loc[ship][1]["ru_text"], "Космический корабль")
        self.assertEqual(by_loc[arcane][1]["ru_text"], "Тайные знания")
        self.assertEqual(by_loc[hyphen][1]["ru_text"], "Терминус-Камень")

    def test_overrides_resolve_conflicts_markup_and_keep_protection(self) -> None:
        common = self.fixture.loc1("Creature")
        self.add_card(110, title_en="Common", type_id=common)
        conflict_type = self.fixture.loc1("Same")
        self.add_card(111, title_en="Same A", type_id=conflict_type)
        self.add_card(112, title_en="Same B", type_id=conflict_type)
        protected_sub = self.fixture.loc1("Protected")
        self.add_card(113, title_en="Protected Card", type_id=common, subtype=protected_sub)
        title_owner, _, _, _ = self.add_card(114, title_en="Owner", type_id=common)
        self.fixture.conn.execute(
            "UPDATE Cards SET TitleId=? WHERE GrpId=114", (protected_sub,)
        )
        tagged_sub = self.fixture.loc(
            {
                0: "Synthetic-N’Akat Advisor",
                1: "<nobr>Synthetic-N</nobr>’Akat Advisor",
                2: "Synthetic-N’Akat Advisor",
            }
        )
        self.add_card(115, title_en="Tagged Card", type_id=common, subtype=tagged_sub)
        prompt_type = self.fixture.loc1("Prompted")
        self.add_card(116, title_en="Prompt Card", type_id=prompt_type)
        self.fixture.conn.execute("INSERT INTO Prompts VALUES (1, ?)", (prompt_type,))
        answers = {
            "ai": [
                self.rules_answer(110, "Существо"),
                self.rules_answer(111, "Первыйвариант"),
                self.rules_answer(112, "Второйвариант"),
                self.rules_answer(113, "Существо — Защищённый"),
            ]
        }
        overrides = [
            {
                "kind": "type",
                "loc_id": conflict_type,
                "en": "Same",
                "ru_text": "Переопределённый Тип",
            },
            {
                "kind": "subtype",
                "loc_id": protected_sub,
                "en": "Protected",
                "ru_text": "Защищённый",
            },
            {
                "kind": "subtype",
                "loc_id": tagged_sub,
                "en": "Synthetic-N’Akat Advisor",
                "ru_text": "Синтетический-Н’Акат Советник",
                "ru_variants": {
                    "0": "Синтетический-Н’Акат Советник",
                    "1": "<nobr>Синтетический-Н</nobr>’Акат Советник",
                    "2": "Синтетический-Н’Акат Советник",
                },
            },
            {
                "kind": "type",
                "loc_id": prompt_type,
                "en": "Prompted",
                "ru_text": "Промптовый",
            },
        ]
        result = self.build(answers=answers, overrides=overrides)
        by_loc = self.entries_by_loc(result)
        self.assertEqual(by_loc[conflict_type][1]["ru_text"], "Переопределённый Тип")
        self.assertNotIn(protected_sub, by_loc)
        self.assertNotIn(prompt_type, by_loc)
        tagged = by_loc[tagged_sub]
        self.assertEqual(tagged[0]["ru_text"], "Синтетический-Н’Акат Советник")
        self.assertEqual(
            tagged[1]["ru_text"], "<nobr>Синтетический-Н</nobr>’Акат Советник"
        )
        self.assertEqual(tagged[2]["ru_text"], "Синтетический-Н’Акат Советник")
        skipped = {record["loc_id"]: record for record in result["skipped"]}
        self.assertEqual(skipped[protected_sub]["reason"], "title_shared")
        self.assertEqual(skipped[prompt_type]["reason"], "prompt_shared")
        self.assertEqual(
            len(result["stats"]["overrides_applied"]), 2
        )
        self.assertEqual(result["stats"]["selected_by_source"].get("override"), 2)

    def test_layouts_full_compact_control_diffs_and_validation(self) -> None:
        short_type = self.fixture.loc1("Creature")
        self.add_card(120, title_en="Short Type Card", type_id=short_type)
        long_type = self.fixture.loc1("Long Type")
        self.add_card(121, title_en="Long Type Card", type_id=long_type)
        short_sub = self.fixture.loc1("Tester")
        self.add_card(122, title_en="Short Sub Card", type_id=short_type, subtype=short_sub)
        long_sub = self.fixture.loc1("Long Subtype")
        self.add_card(123, title_en="Long Sub Card", type_id=short_type, subtype=long_sub)
        answers = {
            "ai": [
                self.rules_answer(120, "Существо"),
                self.rules_answer(121, "Очень длинное синтетическое заклинание"),
                self.rules_answer(122, "Существо — Тестер"),
                self.rules_answer(123, "Существо — Очень длинный синтетический подтип"),
            ]
        }
        answer_paths = self.answer_paths(answers)
        glossary_path = self.glossary([])
        overrides_path = self.overrides([])
        self.fixture.close()

        def run_layout(name: str, layout: str, data: dict | None = None) -> dict:
            layout_data_path = None
            if data is not None:
                layout_data_path = self.root / f"{name}-layout.json"
                layout_data_path.write_text(
                    json.dumps(data, ensure_ascii=False), encoding="utf-8"
                )
            return bt.build_types(
                self.fixture.db,
                self.root / f"{name}.json",
                self.root / f"{name}-report.txt",
                answer_paths=answer_paths,
                glossary_path=glossary_path,
                overrides_path=overrides_path,
                layout=layout,
                layout_data_path=layout_data_path,
            )

        full = run_layout("full", "full")
        full_by_loc = self.entries_by_loc(full)
        self.assertEqual(
            full_by_loc[long_type][1]["ru_text"],
            "Очень Длинное Синтетическое Заклинание",
        )
        self.assertEqual(
            full_by_loc[long_sub][1]["ru_text"],
            "Очень Длинный Синтетический Подтип",
        )
        compact_data = {
            "version": "types-layout-1",
            "layout": "compact",
            "entries": [
                {
                    "kind": "type",
                    "loc_id": long_type,
                    "en": "Long Type",
                    "ru_text": "Краткий Тип",
                },
                {
                    "kind": "subtype",
                    "loc_id": long_sub,
                    "en": "Long Subtype",
                    "ru_text": "Краткий Подтип",
                },
            ],
        }
        compact = run_layout("compact", "compact", compact_data)
        compact_by_loc = self.entries_by_loc(compact)
        self.assertEqual(set(compact_by_loc), set(full_by_loc))
        self.assertEqual(compact_by_loc[long_type][1]["ru_text"], "Краткий Тип")
        self.assertEqual(compact_by_loc[long_sub][1]["ru_text"], "Краткий Подтип")
        self.assertEqual(compact_by_loc[short_type][1]["ru_text"], "Существо")
        self.assertEqual(compact_by_loc[short_sub][1]["ru_text"], "Тестер")
        self.assertEqual(compact["stats"]["layout_changed_locids"], 2)
        self.assertEqual(compact["stats"]["layout_omitted_locids"], 0)
        compact_report = (self.root / "compact-report.txt").read_text(encoding="utf-8")
        self.assertIn("layout_diff:", compact_report)
        self.assertIn('"change": "compact"', compact_report)

        control_data = {
            "version": "types-layout-1",
            "layout": "control",
            "omit_loc_ids": [long_type, short_sub],
        }
        control = run_layout("control", "control", control_data)
        control_by_loc = self.entries_by_loc(control)
        self.assertEqual(set(control_by_loc), {short_type, long_sub})
        self.assertEqual(control["stats"]["layout_omitted_locids"], 2)
        self.assertEqual(control["stats"]["entries"], 2)
        for missing in (long_type, short_sub):
            self.assertNotIn(missing, control_by_loc)
            skipped = {record["loc_id"]: record for record in full["skipped"]}
            self.assertNotIn(missing, skipped)
        control_report = (self.root / "control-report.txt").read_text(encoding="utf-8")
        self.assertIn('"change": "omit"', control_report)

        # Missing compact data for a long key is rejected.
        bad_compact = {
            "version": "types-layout-1",
            "layout": "compact",
            "entries": [compact_data["entries"][0]],
        }
        with self.assertRaises(ValueError):
            run_layout("bad-missing", "compact", bad_compact)
        # A numeric change in compact text is rejected.
        bad_numbers = {
            "version": "types-layout-1",
            "layout": "compact",
            "entries": [
                compact_data["entries"][0],
                {
                    "kind": "subtype",
                    "loc_id": long_sub,
                    "en": "Long Subtype",
                    "ru_text": "Краткий Подтип 2",
                },
            ],
        }
        with self.assertRaises(ValueError):
            run_layout("bad-numbers", "compact", bad_numbers)
        # Unknown control LocId is rejected.
        with self.assertRaises(ValueError):
            run_layout(
                "bad-control",
                "control",
                {
                    "version": "types-layout-1",
                    "layout": "control",
                    "omit_loc_ids": [999999],
                },
            )

    def test_enum_exceptions_require_hash_and_all_contexts(self) -> None:
        common = self.fixture.loc1("Creature")
        self.add_card(130, title_en="Common", type_id=common)
        gadget = self.fixture.loc1("Gadget")
        self.add_card(131, title_en="Gadget Card", type_id=gadget)
        self.fixture.conn.execute("INSERT INTO Enums VALUES ('CardColor', 7, ?)", (gadget,))
        self.fixture.conn.execute("INSERT INTO Enums VALUES ('CardType', 1, ?)", (gadget,))
        wrong_hash = self.fixture.loc1("Wrong")
        self.add_card(132, title_en="Wrong Card", type_id=wrong_hash)
        self.fixture.conn.execute("INSERT INTO Enums VALUES ('CardColor', 8, ?)", (wrong_hash,))
        self.fixture.conn.execute("INSERT INTO Enums VALUES ('CardType', 2, ?)", (wrong_hash,))
        extra_context = self.fixture.loc1("Extra")
        self.add_card(133, title_en="Extra Card", type_id=extra_context)
        self.fixture.conn.execute("INSERT INTO Enums VALUES ('CardColor', 9, ?)", (extra_context,))
        self.fixture.conn.execute("INSERT INTO Enums VALUES ('CardType', 3, ?)", (extra_context,))
        self.fixture.conn.execute("INSERT INTO Enums VALUES ('Phase', 1, ?)", (extra_context,))
        eggish = self.fixture.loc1("Eggish")
        self.add_card(134, title_en="Eggish Card", type_id=common, subtype=eggish)
        self.fixture.conn.execute("INSERT INTO Enums VALUES ('CounterType', 130, ?)", (eggish,))
        self.fixture.conn.execute("INSERT INTO Enums VALUES ('SubType', 350, ?)", (eggish,))
        prompted = self.fixture.loc1("Prompted")
        self.add_card(135, title_en="Prompted Card", type_id=prompted)
        self.fixture.conn.execute("INSERT INTO Prompts VALUES (1, ?)", (prompted,))
        self.fixture.conn.execute("INSERT INTO Enums VALUES ('CardColor', 10, ?)", (prompted,))
        self.fixture.conn.execute("INSERT INTO Enums VALUES ('CardType', 4, ?)", (prompted,))
        answers = {
            "ai": [
                self.rules_answer(130, "Существо"),
                self.rules_answer(131, "Устройство"),
                self.rules_answer(132, "Неверный"),
                self.rules_answer(133, "Лишний"),
                self.rules_answer(134, "Существо — Яйцевидный"),
                self.rules_answer(135, "Промпт"),
            ]
        }

        def digest(text: str) -> str:
            return hashlib.sha256(text.encode("utf-8")).hexdigest()

        exceptions = [
            {
                "kind": "type",
                "source_sha256": digest("Gadget"),
                "contexts": ["CardColor", "CardType"],
                "loc_id": gadget,
                "en": "Gadget",
            },
            {
                "kind": "type",
                "source_sha256": digest("Wrong"),
                "contexts": ["CardColor"],
                "loc_id": wrong_hash,
                "en": "Wrong",
            },
            {
                "kind": "type",
                "source_sha256": digest("Extra"),
                "contexts": ["CardColor", "CardType"],
                "loc_id": extra_context,
                "en": "Extra",
            },
            {
                "kind": "subtype",
                "source_sha256": digest("Eggish"),
                "contexts": ["CounterType", "SubType"],
                "loc_id": eggish,
                "en": "Eggish",
            },
            {
                "kind": "type",
                "source_sha256": digest("Prompted"),
                "contexts": ["CardColor", "CardType"],
                "loc_id": prompted,
                "en": "Prompted",
            },
        ]
        result = self.build(answers=answers, enum_exceptions=exceptions)
        by_loc = self.entries_by_loc(result)
        self.assertEqual(by_loc[gadget][1]["ru_text"], "Устройство")
        self.assertEqual(by_loc[eggish][1]["ru_text"], "Яйцевидный")
        self.assertNotIn(wrong_hash, by_loc)
        self.assertNotIn(extra_context, by_loc)
        self.assertNotIn(prompted, by_loc)
        skipped = {record["loc_id"]: record for record in result["skipped"]}
        self.assertEqual(skipped[wrong_hash]["reason"], "enum_ambiguous")
        self.assertEqual(skipped[extra_context]["reason"], "enum_ambiguous")
        self.assertEqual(skipped[prompted]["reason"], "prompt_shared")
        self.assertEqual(
            {item["loc_id"] for item in result["stats"]["enum_exceptions_applied"]},
            {gadget, eggish},
        )
        report = (self.root / "types-report.txt").read_text(encoding="utf-8")
        self.assertIn("enum_exceptions_applied:", report)


if __name__ == "__main__":
    unittest.main()
