# Русификатор: разработка

Команды на Python запускаются из `russifier/tools/`, пути `pilot-output/…` — локальные рабочие файлы вне git. Готовые переводы лежат в `russifier/data/`.

## Режим `--arena`

Команды из корня репозитория (Arena закрыта, только фиксированные хеши пилота `en-US`):

```
python3 install_pilot.py status --arena
python3 install_pilot.py install --arena --package pilot-output/release-candidate/pilot.json --sha256 00a88c52b7b9fb713fa9fab1b09e9a70108d0465df3b26070c75d060e087fbb2
python3 install_pilot.py restore --arena
```

- Бэкап оригинала: `~/Library/Application Support/MTGA Localize/<sha256 оригинала>/original.db`.
- Меняется только целевая `Raw_CardDatabase_<hash>.mtga`; манифесты и остальные файлы игры не затрагиваются. Тестовый режим с `--database`, `--manifest`, `--state-dir` работает как прежде.
- Локальные материалы ручной проверки вне git: `pilot-output/release-candidate/cards.md` и `pilot-output/release-candidate/deck.txt`.
- Риск модификации файла игры признаётся; безопасность для аккаунта не гарантируется; ручная проверка не проведена. Подробности — в [плане пилота](plan-pilot.md), раздел 6.

## Этап v3 (только тестовые копии)

Живой пилот снят, установка в игру не выполняется; `--arena` не для v3. Все команды ниже — только для копий оригинальной базы и копии `Raw_ClientLocalization_*.mtga` под их оригинальными именами, с официальным `Manifest_*.mtga` и отдельной папкой состояния. Оригинал базы открывается read-only (`immutable`): `~/Library/Application Support/MTGA Localize/0dada8b6a44c471de6dbee0ae89f627b51cddc031ab4235da6d1e1197d7befd2/original.db`. Хеши файлов: `shasum -a 256 FILE` (нижний hex).

Сборка типов/подтипов для трёх вариантов вёрстки (реальные данные — в `pilot-output/expanded/v3/types/`):

```
python3 build_types.py --database ORIGINAL \
  --output pilot-output/expanded/v3/types/full.json \
  --report pilot-output/expanded/v3/types/full-report.txt \
  --overrides pilot-output/expanded/types-final/overrides.json --layout full

python3 build_types.py --database ORIGINAL \
  --output pilot-output/expanded/v3/types/compact.json \
  --report pilot-output/expanded/v3/types/compact-report.txt \
  --overrides pilot-output/expanded/types-final/overrides.json --layout compact \
  --layout-data pilot-output/expanded/v3/types/layout-compact.json

python3 build_types.py --database ORIGINAL \
  --output pilot-output/expanded/v3/types/control.json \
  --report pilot-output/expanded/v3/types/control-report.txt \
  --overrides pilot-output/expanded/types-final/overrides.json --layout control \
  --layout-data pilot-output/expanded/v3/types/layout-control.json
```

Сборка объединённого пакета с правилами, `--rules-extra` и одним из вариантов вёрстки (output — новый локальный путь под `pilot-output/expanded/v3/`):

```
python3 build_pilot.py --database ORIGINAL \
  --output pilot-output/expanded/v3/packages/expanded-full.json \
  --expanded --types pilot-output/expanded/v3/types/full.json \
  --rules-extra pilot-output/expanded/v3/extra/rules-extra.json
```

Для других вариантов подставить `compact.json` или `control.json` и своё имя output. SHA-256 полученного пакета — в выводе сборки или `shasum -a 256 <output>`.

Парные `status`/`install`/`restore` только на тестовых копиях (карточная база + клиентская локализация; один общий `--manifest`):

```
python3 install_pilot.py status --database COPY_CARD --manifest COPY_MANIFEST \
  --state-dir STATE_DIR --client-database COPY_CLIENT

python3 install_pilot.py install --database COPY_CARD --manifest COPY_MANIFEST \
  --state-dir STATE_DIR --client-database COPY_CLIENT \
  --package pilot-output/expanded/v3/packages/expanded-full.json --sha256 PACKAGE_SHA256 \
  --mechanics pilot-output/expanded/mechanics/ru-dictionary.json --mechanics-sha256 DICT_SHA256

python3 install_pilot.py restore --database COPY_CARD --manifest COPY_MANIFEST \
  --state-dir STATE_DIR --client-database COPY_CLIENT
```

- `PACKAGE_SHA256` — SHA-256 выбранного пакета, `DICT_SHA256` — `shasum -a 256 pilot-output/expanded/mechanics/ru-dictionary.json`. Словарь механик лежит вне git и не устанавливается в игру; на копии меняются только 725 строк `enUS` ветки `AbilityHanger/Keyword`, парное восстановление возвращает обе копии.
- Устройство строк типов и пояснений: [mechanics.md](qa/mechanics.md), [type-layout.md](qa/type-layout.md); план — [expanded.md](plan.md).

## Этап v4 (только тестовые копии)

Живой пилот снят; v4 не устанавливается в игру, `--arena` не используется. Все реальные данные — локально вне git под `pilot-output/expanded/v4/`. Команды из корня репозитория; `ORIGINAL` — read-only `immutable` оригинал `~/Library/Application Support/MTGA Localize/0dada8b6…befd2/original.db`; `PACKAGE_SHA256` и `DICT_SHA256` — `shasum -a 256 FILE`. Живой клиент остаётся оригинальным.

Типы/подтипы с исключениями `Enums` (локальный `types/enum-exceptions.json`):

```
python3 build_types.py --database ORIGINAL \
  --output pilot-output/expanded/v4/types/full.json \
  --report pilot-output/expanded/v4/types/full-report.txt \
  --overrides pilot-output/expanded/v4/types/overrides.json \
  --enum-exceptions pilot-output/expanded/v4/types/enum-exceptions.json --layout full

python3 build_types.py --database ORIGINAL \
  --output pilot-output/expanded/v4/types/compact.json \
  --report pilot-output/expanded/v4/types/compact-report.txt \
  --overrides pilot-output/expanded/v4/types/overrides.json \
  --enum-exceptions pilot-output/expanded/v4/types/enum-exceptions.json --layout compact \
  --layout-data pilot-output/expanded/v4/types/layout-compact.json

python3 build_types.py --database ORIGINAL \
  --output pilot-output/expanded/v4/types/control.json \
  --report pilot-output/expanded/v4/types/control-report.txt \
  --overrides pilot-output/expanded/v4/types/overrides.json \
  --enum-exceptions pilot-output/expanded/v4/types/enum-exceptions.json --layout control \
  --layout-data pilot-output/expanded/v4/types/layout-control.json
```

Сборка правил из 8 частей `out/part0.json`…`part7.json` и `proof/proof.json` с объединением базового `v3/extra/rules-extra.json`:

```
python3 pilot-output/expanded/v4/pack.py \
  --database ORIGINAL \
  --full pilot-output/expanded/v3/final/full.json \
  --base-extra pilot-output/expanded/v3/extra/rules-extra.json \
  --proof pilot-output/expanded/v4/proof/proof.json \
  --input-dir pilot-output/expanded/v4/input \
  --parts-dir pilot-output/expanded/v4/out \
  --output pilot-output/expanded/v4/out/rules-extra.json \
  --report pilot-output/expanded/v4/out/rules-extra-report.txt \
  --version extra-v4-1
```

Итоговые пакеты `pilot-output/expanded/v4/final/{full,compact,control}.json`:

```
python3 build_pilot.py --database ORIGINAL \
  --output pilot-output/expanded/v4/final/full.json --expanded \
  --types pilot-output/expanded/v4/types/full.json \
  --rules-extra pilot-output/expanded/v4/out/rules-extra.json
```

Для `compact` и `control` подставить соответствующий `types/*.json` и имя output.

Парная проверка/установка/восстановление только на тестовых копиях (карточная база, копия `Raw_ClientLocalization_*.mtga`, официальный `Manifest_*.mtga`, отдельный `--state-dir`):

```
python3 install_pilot.py status --database COPY_CARD --manifest COPY_MANIFEST \
  --state-dir STATE_DIR --client-database COPY_CLIENT

python3 install_pilot.py install --database COPY_CARD --manifest COPY_MANIFEST \
  --state-dir STATE_DIR --client-database COPY_CLIENT \
  --package pilot-output/expanded/v4/final/full.json --sha256 PACKAGE_SHA256 \
  --mechanics pilot-output/expanded/v4/mechanics/ru-dictionary.json --mechanics-sha256 DICT_SHA256

python3 install_pilot.py restore --database COPY_CARD --manifest COPY_MANIFEST \
  --state-dir STATE_DIR --client-database COPY_CLIENT
```

Ограничения: только `en-US`, английские названия без изменений, словарь механик вне git и не устанавливается в игру; изменения бандлов не выполняются; ручная A/B-проверка вёрстки и установка в игру не входят.

## Рабочая установка `--arena-pair` (только закреплённая версия v4)

Эксперимент разрешён только для конкретной версии v4 `full` + `mechanics-3` и закреплённых шести SHA из решения 062; другая версия или хеши отклоняются. Состояние и отдельные бэкапы: `~/Library/Application Support/MTGA Localize/pair-v4/`. Изменяются только целевые `Raw_CardDatabase_*.mtga` и `Raw_ClientLocalization_*.mtga`; манифесты и остальные файлы игры не меняются. Риски модификации файлов игры признаются; успех установки не заявляется. Arena должна быть закрыта.

```
python3 install_pilot.py status --arena-pair
python3 install_pilot.py install --arena-pair \
  --package pilot-output/expanded/v4/final/full.json \
  --sha256 e2499fc04d184aea98b9cefed4e5c40174309f86e8fc3ce83b3a480bbdff5209 \
  --mechanics pilot-output/expanded/v4/mechanics/ru-dictionary.json \
  --mechanics-sha256 8966088700cd3e1b75f2030a87cebef81422ee5a4d72bfb6aed6177f4aeb90c8
python3 install_pilot.py restore --arena-pair
```

## Этап v5 (`font_v5.py`, только по результатам QA и ревью)

v5 — обратимый переход с точной установленной v4 (`full` + `mechanics-3`), без пересборки v4 и без `--arena`. Если на базе ещё стоит двухстрочная проба `Font_Title_RU`, сначала снимите её возвратом к v4. Состояние v5 и проверенные копии v4: `~/Library/Application Support/MTGA Localize/pair-v5-font/`; бэкапы оригиналов в `pair-v4` только читаются. Команды из корня репозитория, Arena закрыта; реальные данные — локально в `pilot-output/expanded/v5/` вне git. Факт установки v5 не заявляется.

```
python3 font_v5.py status
python3 font_v5.py apply \
  --card-result-sha256 CARD_RESULT_SHA256 \
  --client-result-sha256 CLIENT_RESULT_SHA256
python3 font_v5.py restore
```

- `apply` требует точной v4 на обеих базах и для реального HOME — обоих QA SHA-256 результата (`CARD_RESULT_SHA256`, `CLIENT_RESULT_SHA256`); по умолчанию берутся `pilot-output/expanded/v4/types/full.json` и `pilot-output/expanded/v4/mechanics/ru-dictionary.json` (можно задать `--types` и `--mechanics`).
- Меняются только `Localizations_enUS` (`Formatted=1`, типы/подтипы) и заголовки механик в `Raw_ClientLocalization_*.mtga`; варианты 0/2, названия, правила, пояснения и бандлы не меняются. Риски: 164 `Enums` (поиск, фильтры, счётчики) и общие ключи; визуальная проверка в Arena отдельно.
- Возврат: `python3 font_v5.py restore` возвращает точную v4; затем при необходимости `python3 install_pilot.py restore --arena-pair` возвращает оригиналы.

## Этапы v6–v9 (`keys_v6.py`)

`keys_v6.py` — обратимый переход с точной установленной v5 по пакету `changes.json`. Текущий пакет — v9 (формат `schema_version: 4` и состав — [план](plan.md), раздел 12). Пакеты v6–v8 прежних форматов больше не применяются, но установленные v6–v8 снимаются обычным `restore`. Инструмент обозначает любой активный пакет состоянием `v6`. Хеши v5 берутся из `pair-v5-font/v5.json`; состояние, журнал и проверенные копии v5 — в `~/Library/Application Support/MTGA Localize/pair-v6-keys/`. Папки `pair-v4` и `pair-v5-font` только читаются. Arena закрыта.

```
python3 keys_v6.py status
python3 keys_v6.py restore   # если активен прежний пакет (v6–v8)
python3 keys_v6.py apply \
  --package pilot-output/expanded/v9/changes.json \
  --package-sha256 PACKAGE_SHA256 \
  --card-result-sha256 CARD_RESULT_SHA256 \
  --client-result-sha256 CLIENT_RESULT_SHA256
```

- Для реального HOME все три SHA-256 обязательны, значения берутся из QA. На копии с подменённым `HOME` первый `apply` можно запустить без них: он выведет хеши результата.
- Пакет применяется целиком или отклоняется целиком, в том числе если строка подсказки или все варианты ключа карты уже равны новому тексту.
- QA и установка выполняются одним и тем же `python3`: версия SQLite входит в файл базы и меняет SHA-256 результата.
- Если `pair-v5-font/v5.json` потерян при активном пакете `keys_v6.py`, создать его заново с содержимым `{"result_sha256": ["<карты>", "<клиент>"]}` (хеши — в [qa/v5.md](qa/v5.md)), затем выполнить `keys_v6.py restore`.
- `search_formatted: 3` — обязательное поле пакета. Инструмент сам добавляет в `enUS` поисковую строку каждому переведённому типу, подтипу и правилу карт, включая переводы из v4 и v5; их число — `search_rows` в выводе `apply`. Текст строки: все официальные английские варианты ключа без тегов и повторов через пробел.
- Новые `LocId` идут после максимального: сначала `loc_splits`, затем `title_splits`, в порядке записей.
- Порядок полного отката: v6–v9 → v5 → v4 → оригинал. При активном пакете `keys_v6.py` команды возврата v5 и v4 отказывают, ничего не меняя.

```
python3 keys_v6.py restore
python3 font_v5.py restore
python3 install_pilot.py restore --arena-pair
```

## Приложение `mtga-ru`

Программа на Rust ставит перевод одной командой и возвращает оригинал ([план](plan.md), раздел 14). Она заменяет цепочку v4 → v5 → v10; Python остаётся для сборки переводов. Крейт — `russifier/`, упаковка — `packaging/russifier.sh`. Требования: Apple Silicon и macOS 14 или новее либо Windows x64.

| Файл | Содержание |
|---|---|
| `src/install.rs` | установка, возврат, состояние, журнал |
| `src/package.rs` | пакет перевода и запись его строк в копию базы |
| `src/manifest.rs` | официальные базы по манифестам Arena |
| `src/files.rs` | SHA-256, проверенные копии, атомарная запись |
| `src/menu.rs` | общее меню: строки, доступность действий, фоновая работа |
| `src/macos.rs`, `src/macos/menu.rs` | всё системное: папка игры, запущена ли Arena, язык, место на диске, меню |
| `src/windows.rs`, `src/windows/` | то же для Windows; разбор путей и настроек в `windows.rs` проверяется тестами и на macOS |
| `src/main.rs`, `src/bin/mtga-ru-tray.rs` | команды и значок; значок без окна консоли для Windows |

Тесты и сборка (Arena закрыта; HOME подменён, поэтому `CARGO_HOME` задаётся явно):

```
cd russifier
CARGO_HOME="$HOME/.cargo" CARGO_TARGET_DIR="$PWD/../target" HOME="$(mktemp -d)" \
  nice -n 19 cargo test --locked --offline -j 2
cd ..
packaging/russifier.sh pilot-output/app/package.db
```

Результат — `dist/MTGA Russifier.app` с пакетом внутри и подписью ad-hoc; существующее приложение скрипт не перезаписывает. Без команды программа показывает значок в строке меню, с командой работает в терминале:

```
APP="dist/MTGA Russifier.app/Contents/MacOS/mtga-ru"
HOME=QA_HOME "$APP" status
HOME=QA_HOME "$APP" install     # другой пакет: --package ФАЙЛ
HOME=QA_HOME "$APP" restore
```

- Код выхода 0 — успех, 1 — ошибка. Без `HOME=QA_HOME` команды меняют настоящую игру.
- В копии HOME нужны `Library/Application Support/com.wizards.mtga/Downloads` с манифестами и `Raw`, а для `install` ещё `Library/Preferences/com.wizards.mtga.plist` с `ClientLanguage` = `en-US`.
- В песочнице чужие процессы не видны, поэтому `install` и `restore` там отказывают.
- `~/Library/Application Support/MTGA Russifier/`: официальные базы под своими именами, `state.json` с версией и SHA-256 результата, `journal.json` на время замены. Резервная копия каждой версии Arena остаётся там, около 293 МБ; программа старые копии не удаляет.
- Другая версия перевода собирается из резервной копии, снимать прежнюю не нужно.
- Прерванную операцию завершает или отменяет следующая команда `install` либо `restore`.
- Если файлы изменены другой программой или потерян `state.json`, `install` предлагает сначала вернуть оригинал. `restore` ставит резервную копию, если её SHA-256 совпадает с текущим манифестом Arena. Без годной копии файлы не меняются, в сообщении указаны их пути. После этапов v4–v10 резервной копии у программы может не быть: тогда вернуть оригинал тем инструментом, которым они установлены.

### Исправить тексты в готовом пакете

```
python3 russifier/tools/update_package.py package-1.1.db russifier/data/v12-updates.json package-1.2.db
```

Список — `loc_id`, `formatted`, прежний и новый текст. Если прежний текст или версия пакета не совпали, инструмент ничего не создаёт. Пакет 1.1 лежит внутри приложения 0.4.0.

### Windows

Код для Windows написан по образцу оверлея и ещё не проверялся на компьютере с Arena. Сборка в PowerShell из корня проекта, нужны MSVC Build Tools, Rust для `x86_64-pc-windows-msvc` и заполненный кеш Cargo:

```powershell
powershell -ExecutionPolicy Bypass -File .\packaging\russifier-windows.ps1 .\package.db
```

Результат — папка `dist\MTGA Russifier\`: `MTGA Russifier.exe` показывает значок в области уведомлений, `mtga-ru.exe` выполняет те же команды в консоли, `package.db` лежит рядом. Без Windows-машины папку собирает workflow `russifier-windows-x64` при отправке ветки `russifier-windows-x64-build`; в его артефакт `package.db` нужно положить вручную.

- Папка игры ищется в `Program Files` (установщик Wizards и Epic Games) и в библиотеках Steam. Если найдено несколько или ни одной, задать папку с `MTGA.exe` в переменной `MTGA_DIR`. Для проверки на копии подменить также `LOCALAPPDATA`.
- Состояние и резервные копии — `%LOCALAPPDATA%\MTGA Russifier\`.
- Язык читается из `HKCU\Software\Wizards Of The Coast\MTGA`. Если он не определён, установка отказывает, возврат работает.
- Для записи в `Program Files` могут понадобиться права администратора: программа сообщает об этом, но сама их не запрашивает. Запускать от имени того же пользователя Windows, иначе `HKCU` и `LOCALAPPDATA` будут чужими.
