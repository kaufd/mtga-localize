# Импорт локальной базы Arena: прогон v2

## Прогон

Источник — только локальный `Raw_CardDatabase_*.mtga` из стандартного каталога загрузок MTGA, без передачи содержимого. Выполнена команда:

```sh
cargo run --locked --offline -p builder -- import <source.mtga> data/arena-local-v2.db
```

Итог команды:

```text
source: Data 2026.66.0.4 / GRP 4.1347174
inventory: 27778
imported: 25864
imported without rules: 1402
imported flavors: 13865
scryfall matched: 0
scryfall missing: 0
excluded complex_cost: 533
excluded missing_title_or_type: 4
excluded text_change: 34
excluded token: 1343
notice: local prototype only; distribution rights not verified
```

`scryfall matched/missing: 0` означает, что сверка со Scryfall в этом прогоне не запускалась (JSON не передавался), а не отсутствие кандидатов.

## Сравнение с `data/arena-local-v1.db`

| Показатель | v1 | v2 | Разница |
| --- | ---: | ---: | ---: |
| `cards` | 23652 | 25864 | +2212 |
| `card_editions` | 23652 | 25864 | +2212 |
| `paper` | 22393 | 24399 | +2006 |
| `digital` | 937 | 1107 | +170 |
| `rebalanced` | 322 | 358 | +36 |
| карты с непустым `face` | 0 | 2212 | +2212 |
| издания с `flavor_text` | 13057 | 13865 | +808 |
| `raw_inventory` | 27778 | 27778 | 0 |

Все 27778 исходных строк сохранены в `raw_inventory` в обоих прогонах. Переходы статусов:

| v1 → v2 | Количество |
| --- | ---: |
| `imported` → `imported` | 23652 |
| `linked_faces` → `imported` | 2212 |
| `linked_faces` → `complex_cost` | 100 |
| `complex_cost` → `complex_cost` | 433 |
| `missing_title_or_type` → `missing_title_or_type` | 4 |
| `text_change` → `text_change` | 34 |
| `token` → `token` | 1343 |

В исходной базе 2318 строк с непустым `LinkedFaceGrpIds`; в v2 импортированы 2212 из них с непустым `face`. Оставшиеся распределены по существующим причинам исключения; отдельный статус `linked_faces` в v2 не используется.

## Проверки v2

- `PRAGMA integrity_check`: `ok`.
- `PRAGMA foreign_key_check`: 0 строк.
- Все импортированные `cards.grp_id` присутствуют в исходной `Cards`: 0 отсутствующих.
- Для всех 2212 импортированных связанных карт `cards.face` совпадает с собственным `grp_id`; пустых `face` и непустых `face` у несвязанных карт нет.
- Имена: для всех 25864 карт `original_name` совпало с `Localizations_enUS.Loc` по собственному `TitleId` при `Formatted=1` (расхождений и пропусков 0; для связанных карт — тоже 0).
- Связанные стороны: 2371 направленная ссылка, 1167 рёбер, у которых обе стороны импортированы.
  - `rules_revision` различается на всех 1167 рёбрах (совпадений 0). Это лишь хеш-ревизия, включающая название; различие ревизий не доказывает различие текста правил или его правильность.
  - `original_name` различается на 1145 рёбрах и совпадает на 22.
- Компоненты связанности среди импортированных: 1045, из них 37 размера 1, 906 размера 2, 83 размера 3, 19 размера 6. Во всех 1045 компонентах у карт различные `rules_revision`; компонент с повторяющейся ревизией нет.

## Независимая сверка текста правил связанных карт

Read-only сравнение `data/arena-local-v2.db` с локальной исходной SQLite для всех 2212 импортированных карт с непустым `LinkedFaceGrpIds`. Ожидаемый текст строился только из собственных `Cards.AbilityIds`: пары разбивались по запятой, бралась правая часть после `:`, строка искалась в `Localizations_enUS` по `LocId` при `Formatted=1`, затем выполнялась замена `{o` → `{` и склейка в порядке пар через `\n`. Выполнено точное сравнение с `cards.original_rules` без дополнительной нормализации.

| Результат для 2212 карт | Количество |
| --- | ---: |
| Совпало, текст непустой | 2190 |
| Пусто с обеих сторон | 22 |
| Пропуск локализации (`Formatted=1`) | 0 |
| Ошибка разбора `AbilityIds` | 0 |
| Расхождение текста | 0 |

Отдельно по 1167 рёбрам между импортированными связанными сторонами: одинаковый `original_rules` у 22 рёбер (все непустые), различается у 1145. То есть различие `rules_revision` не равносильно различию текста: на 22 рёбрах ревизии разные при совпадающем тексте правил.

Для контроля по всем 25864 импортированным картам результат тот же по типу: 24462 непустых совпадения и 1402 пустых с обеих сторон, без пропусков, ошибок разбора и расхождений.

Границы проверки: это сверка с текущей локальной выгрузкой и правилами сборки `original_rules`, а не с эталонным Oracle-текстом или официальным переводом; пустое совпадение с обеих сторон не подтверждает корректность отсутствия правил, а совпадение непустых строк не доказывает их семантическую правильность. Названия и остальные поля в эту сверку не входили; использована только одна версия исходной базы.

## Ограничения

- Проверена одна локальная версия `Raw_CardDatabase` (`Data 2026.66.0.4 / GRP 4.1347174`); результаты не доказывают поведение на других версиях.
- Сверка со Scryfall/MTGJSON и проверка полноты русских переводов не выполнялись; запуск был без Scryfall JSON.
- Проверки касаются только агрегатов и внутренней согласованности: наличие отдельного `face` и разные `rules_revision` не доказывают семантическую полноту сторон, официальность переводов или отсутствие иных связей.
- 37 компонент размера 1 означают, что ссылка ведёт на неимпортированную или отсутствующую сторону; их корректность отдельно не исследовалась.
- Условия распространения данных не проверялись; в `metadata` сохранено предупреждение `local prototype only; distribution rights not verified`.

# Импорт локальной базы Arena: прогон v3 (нормализация маны и тегов)

## Прогон

Источник — локальный `Raw_CardDatabase_*.mtga` (`Data 2026.66.0.4 / GRP 4.1347174`), открытый только на чтение. Выполнено:

```sh
cargo run --locked --offline -p builder -- import <source.mtga> data/arena-local-v3.db
```

`data/arena-local-v3.db` создан как новый файл; предыдущие базы не перезаписывались.

Итог импорта:

```text
source: Data 2026.66.0.4 / GRP 4.1347174
inventory: 27778
imported: 26397
imported without rules: 1402
imported flavors: 14100
scryfall matched: 0
scryfall missing: 0
excluded missing_title_or_type: 4
excluded text_change: 34
excluded token: 1343
notice: local prototype only; distribution rights not verified
```

Отличия от v2: импортировано на 533 карты больше, `complex_cost` исчез из отчёта, число импортированных цитат выросло с 13865 до 14100. Все 27778 строк инвентаря сохранены в `raw_inventory`.

## Проверки

- `PRAGMA integrity_check`: `ok`.
- `PRAGMA foreign_key_check`: 0 строк.
- `cards`: 26397; `raw_inventory`: 27778.
- Оставшаяся разметка в `cards.original_rules`:
  - карты с любыми `<...>`: 0;
  - карты с известными тегами `<nobr>`, `<i>`, `<indent=4%>`, `<sup>`, `<cspace=.1em>`: 0;
  - карты с ненормализованными `{o...}`: 0;
  - карты с фигурными скобками (нормализованные символы маны): 9045.

## Аудит

Команда `cargo run --locked --offline -p builder -- audit data/arena-local-v3.db` завершилась с кодом 1, как и ожидалось из-за отсутствия русских переводов:

```text
database: Data 2026.66.0.4 / GRP 4.1347174
source date: 2026-12-20
build date: 2026-12-28
inventory: 27778
tokens (out of scope): 1343
cards with rules: 25029
ru rules: 0/25029
missing ru rules, text_change: 34
missing ru rules, untranslated: 24995
cards without rules: 1406
flavors en: 14114
flavors shown: 14100
flavors ru: 0
result: FAIL
```

Проверены только импорт, схема, отсутствие разметки и работа аудита; полнота русских переводов и GUI-приёмка не выполнялись.

# Импорт локальной базы Arena: прогон v4 (активные AbilityIds и заголовки)

## Прогон

Источник — локальный `Raw_CardDatabase_*.mtga` (`Data 2026.66.0.4 / GRP 4.1347174`), открытый только на чтение. Выполнено:

```sh
cargo run --locked --offline -p builder -- import <source.mtga> data/arena-local-v4.db
```

`data/arena-local-v4.db` создан как новый файл; предыдущие базы не перезаписывались.

Итог импорта:

```text
source: Data 2026.66.0.4 / GRP 4.1347174
inventory: 27778
imported: 26431
imported without rules: 1402
imported flavors: 14114
scryfall matched: 0
scryfall missing: 0
excluded missing_title_or_type: 4
excluded token: 1343
notice: local prototype only; distribution rights not verified
```

Отличия от v3: импортировано на 34 карты больше; все карты с `TextChangeData` импортированы по активным парам `AbilityIds`, скрытые старые способности не использовались; `text_change` и `complex_cost` в отчёте отсутствуют. Число импортированных цитат выросло с 14100 до 14114. Все 27778 строк инвентаря сохранены в `raw_inventory`.

## Проверки

- `rustfmt` изменённых файлов; `cargo test --locked --offline -p builder`: все unit- и интеграционные тесты прошли, включая регрессионные тесты активной локализации и заголовка `A-`.
- `PRAGMA integrity_check`: `ok`.
- `PRAGMA foreign_key_check`: 0 строк.
- `cards`: 26431; `raw_inventory`: 27778.
- Статусы `raw_inventory`: `imported` 26431, `missing_title_or_type` 4, `token` 1343.
- Все 34 бывших `text_change`-карты присутствуют в `cards`; их `original_rules` совпадают с нормализованными активными локализациями `AbilityIds` (34/34), со скрытыми `HiddenAbilityIds` — 0/34.
- Остаточная разметка в `cards.original_rules`:
  - карты с любыми `<...>`: 0;
  - карты с ненормализованными `{o...}`: 0.
- Остаточная разметка в `cards.original_name`:
  - карты с любыми `<...>`: 0;
  - карты с префиксом `A-`: 359, все 359 карт с исходным `<sprite>` получили маркер `A-`.

## Аудит

Команда `cargo run --locked --offline -p builder -- audit data/arena-local-v4.db` завершилась с кодом 1 из-за отсутствия русских переводов:

```text
database: Data 2026.66.0.4 / GRP 4.1347174
source date: 2026-12-20
build date: 2026-12-28
inventory: 27778
tokens (out of scope): 1343
cards with rules: 25029
ru rules: 0/25029
missing ru rules, untranslated: 25029
cards without rules: 1406
flavors en: 14114
flavors shown: 14114
flavors ru: 0
result: FAIL
```

Проверены только импорт, схема, отсутствие разметки и работа аудита; полнота русских переводов и GUI-приёмка не выполнялись.
