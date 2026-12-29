INSERT INTO metadata (key, value) VALUES
    ('schema_version', '4'),
    ('database_version', 'test-2026-12-28'),
    ('build_date', '2026-12-28');

INSERT INTO languages (code, name) VALUES
    ('en', 'English'),
    ('ru', 'Русский');

INSERT INTO raw_inventory (id, source, source_version, source_date, payload, checksum) VALUES
    (1, 'synthetic', 'test-1', '2026-12-28', '{"grpId":100,"name":"Priority Card"}', 'synthetic-100'),
    (2, 'synthetic', 'test-1', '2026-12-28', '{"grpId":300,"name":"Many Editions"}', 'synthetic-300');

INSERT INTO cards
    (id, grp_id, version, face, rules_revision, original_name, original_type_line,
     original_rules, cost, characteristics, draft_order, hand_frame, hand_rank)
VALUES
    (1, 100, 'v1', '', 'r1', 'Priority Card', 'Instant', 'Original rules.',
     '{1}{U}', '', 1, 12, 2),
    (2, 200, 'v1', '', 'm1', 'Mixed Card', 'Creature — Wizard',
     'Original rules with (reminder).', '{2}{U}', '2/3', 2, NULL, NULL),
    (3, 300, 'v1', '', 'e1', 'Many Editions', 'Sorcery', 'Shared rules text.',
     '{3}{R}', '', 3, NULL, NULL),
    (4, 400, 'digital-1', '', 'd1', 'Digital Card', 'Instant', 'Digital rules v1.',
     '{U}', '', 4, NULL, NULL),
    (5, 401, 'digital-2', '', 'd2', 'Digital Card', 'Instant', 'Digital rules v2.',
     '{U}', '', 5, NULL, NULL),
    (6, 500, 'v1', 'front', 'f1', 'Two Faced', 'Creature', 'Front rules.',
     '{1}{G}', '1/1', 6, NULL, NULL),
    (7, 501, 'v1', 'back', 'f2', 'Two Faced', 'Creature', 'Back rules.',
     '', '2/2', 7, NULL, NULL),
    (8, 700, 'v1', '', 'n1', 'Land Card', 'Land', '', '', 'T: Add {C}.', 8, NULL, 1),
    (9, 800, 'v1', '', 'l1', 'Long Rules Card', 'Creature — Wizard',
     'Original long rules.', '{4}{U}{U}', '3/4', 9, NULL, NULL);

INSERT INTO card_editions
    (id, card_id, edition, external_id, flavor_text, flavor_attribution, flavor_revision, provenance)
VALUES
    (1, 1, 'm21', 'arena-100', 'Original flavor.', 'Flavor Author', 'r1', 'synthetic'),
    (2, 2, 'dom', 'arena-200', 'English flavor quote.', 'Flavor Author', 'm1', 'synthetic'),
    (3, 3, 'alpha', 'arena-300a', 'Quote alpha.', 'A1', 'e1', 'synthetic'),
    (4, 3, 'beta', 'arena-300b', 'Quote beta.', 'A2', 'e1', 'synthetic'),
    (5, 4, 'arena-digital', 'arena-400', NULL, NULL, NULL, 'synthetic'),
    (6, 5, 'arena-digital', 'arena-401', NULL, NULL, NULL, 'synthetic'),
    (7, 6, 'mid', 'arena-500', 'Front flavor.', 'F1', 'f1', 'synthetic'),
    (8, 7, 'mid', 'arena-501', NULL, NULL, NULL, 'synthetic'),
    (9, 8, 'm21', 'arena-700', 'Quiet land flavor.', 'L1', 'n1', 'synthetic'),
    (10, 9, 'm21', 'arena-800', 'Long flavor.', 'L2', 'l1', 'synthetic');

INSERT INTO card_translations
    (id, card_id, lang, name, type_line, rules, source, original_revision, status, provenance)
VALUES
    (1, 1, 'ru', 'Приоритет (вручную)', 'Мгновенное заклинание',
     'Русские правила: ручная правка.', 'manual', 'r1', 'accepted', 'synthetic'),
    (2, 1, 'ru', 'Приоритет (официально)', 'Мгновенное заклинание',
     'Русские правила: официальный перевод.', 'official', 'r1', 'accepted', 'synthetic'),
    (3, 1, 'ru', 'Приоритет (сообщество)', 'Мгновенное заклинание',
     'Русские правила: перевод сообщества.', 'community', 'r1', 'accepted', 'synthetic'),
    (4, 1, 'ru', 'Приоритет (ИИ)', 'Мгновенное заклинание',
     'Русские правила: перевод ИИ.', 'ai', 'r1', 'accepted', 'synthetic'),
    (5, 2, 'ru', 'Смешанная карта', 'Существо — Волшебник',
     'Русские правила (пояснение).', 'official', 'm1', 'accepted', 'synthetic'),
    (6, 3, 'ru', 'Много изданий', 'Волшебство',
     'Общие правила.', 'official', 'e1', 'accepted', 'synthetic'),
    (7, 4, 'ru', 'Цифровая карта', 'Мгновенное заклинание',
     'Цифровые правила v1.', 'official', 'd1', 'accepted', 'synthetic'),
    (8, 5, 'ru', 'Цифровая карта (устарело)', 'Мгновенное заклинание',
     'Устаревшие правила v1.', 'official', 'd1', 'accepted', 'synthetic'),
    (9, 6, 'ru', 'Двуликая (лицо)', 'Существо',
     'Правила лицевой стороны.', 'official', 'f1', 'accepted', 'synthetic'),
    (10, 8, 'ru', 'Карта земли', 'Земля',
     '', 'official', 'n1', 'accepted', 'synthetic'),
    (11, 9, 'ru', 'Карта с длинными правилами', 'Существо — Волшебник',
     'Когда эта карта выходит на поле битвы, выберите одно. Целевое существо под вашим контролем получает +2/+2 до конца хода. Другое целевое существо под вашим контролем получает +0/+0 и не может быть целью заклинаний или способностей оппонентов до вашего следующего хода.',
     'community', 'l1', 'accepted', 'synthetic'),
    (12, 5, 'ru', 'Цифровая карта (ожидает)', 'Мгновенное заклинание',
     'Правила, ожидающие проверки.', 'ai', 'd2', 'pending', 'synthetic');

INSERT INTO flavor_texts
    (id, edition_id, lang, text, attribution, source, original_revision, status, provenance)
VALUES
    (1, 2, 'ru', 'Непринятая цитата.', 'Автор', 'official', 'm1', 'pending', 'synthetic');
