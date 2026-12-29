# Локальная упаковка и протокол выпуска

28 декабря 2026 года собрано приложение `dist/MTGA Overlay.app` на реальной базе `data/cards-ru-v6.db` (схема 3) с локальной подписью ad-hoc. Приложение не открывалось, окно и меню в работе не проверялись; приёмка в матче не выполнялась.

## Скрипт сборки

```
CARGO_BUILD_JOBS=2 nice -n 19 bash packaging/build.sh data/cards-ru-v6.db
```

Без второго аргумента результат создаётся в `dist/MTGA Overlay.app`. Второй аргумент нужен для изолированной проверки во временном каталоге, чтобы не помещать синтетические данные в `dist/`. `dist/` уже исключён из git через `.gitignore`. Число задач Cargo задаётся снаружи; сам скрипт его не меняет.

`packaging/build.sh`:

- проверяет наличие исходной базы и отказывается перезаписывать существующий `output.app` (проверка до сборки и повторно перед публикацией);
- собирает release-бинарники без сети: `cargo build --locked --offline --release -p builder -p overlay`; GPUI берётся из локальной копии `vendor/gpui`;
- собирает `Contents/Info.plist`, `Contents/MacOS/overlay` и `Contents/Resources/{cards.db,en.ftl,ru.ftl}` во временном каталоге;
- кладёт в `Contents/Resources` лицензии `LICENSE.txt` (MIT проекта), `Mana-LICENSE.txt` и `GPUI-LICENSE-APACHE.txt`;
- проверяет `Info.plist` через `plutil -lint`;
- запускает `builder audit` на точной копии базы, помещённой в `Contents/Resources/cards.db`; при ненулевом коде выхода временная сборка удаляется, а `.app` не публикуется;
- подписывает временную сборку `codesign --force --sign -` и проверяет `codesign --verify --deep --strict`;
- переносит готовый `.app` в целевой путь только после успешного аудита и проверки подписи.

`packaging/Info.plist` задаёт `CFBundleExecutable = overlay`, `CFBundleIdentifier = local.mtga-overlay`, `LSUIElement = true` и `NSHighResolutionCapable = true`. Минимальная версия macOS не указана: она ещё не определена. Настройки пользователя приложение хранит вне `.app`, в `~/Library/Application Support/MTGA Overlay/settings.conf`; ресурсы базы и языков лежат внутри `Contents/Resources`. Без аргументов исполняемый файл ищет базу относительно себя в `Contents/Resources/cards.db`.

## Проверки на реальной базе

Среда: macOS 27.3, arm64. Приложение не открывалось и окон не создавало; запускался только файл внутри `.app` в режиме `--replay`.

| Проверка | Команда | Результат |
| --- | --- | --- |
| Синтаксис скрипта | `bash -n packaging/build.sh` | код 0 |
| Аудит базы при сборке | `packaging/build.sh` → `builder audit` | `result: PASS`: инвентарь 27 778, токенов 1 343, карт с правилами 25 029, `ru rules: 25 029/25 029`, цитат ru 14 114/14 114 |
| Формат plist | `plutil -lint "dist/MTGA Overlay.app/Contents/Info.plist"` | `OK` |
| Подпись | `codesign --verify --deep --strict --verbose=2` | `valid on disk`, `satisfies its Designated Requirement`, подпись adhoc |
| Архитектура | `file`, `lipo -archs` | Mach-O 64-bit executable arm64 |
| Копия базы | `shasum -a 256 data/cards-ru-v6.db …/Contents/Resources/cards.db` | обе `95c7dc017130ba8585a9950ba9cde889bc882cb4e83fef0fc919cb77c2bc448f` |
| Лицензии | `cmp` с исходниками | `LICENSE.txt`, `Mana-LICENSE.txt`, `GPUI-LICENSE-APACHE.txt` совпадают |
| Поиск пути к базе без аргумента | `"dist/MTGA Overlay.app/Contents/MacOS/overlay" --replay fixtures/match.log` | `events: 6`, `translations: 3`, `hidden: 5`, `OK`, код 0 |
| Абсолютные пути пользователя | `grep` по `Contents/Info.plist` и `Contents/Resources` | не найдены |
| Размер | `du -sh "dist/MTGA Overlay.app"` | 43M |

## Проверки на синтетической базе

Ранее были проверены отказ при неполной базе и защита от перезаписи: `builder audit` вернул `result: FAIL` на базе без локализаций, сборка завершилась с кодом 1 без публикации `.app`; повторный запуск с существующим `.app` завершился с `output already exists, refusing to overwrite`, контрольная сумма базы внутри `.app` не изменилась.

## Ограничения

- Приложение не запускалось двойным щелчком из Finder, меню MTGA и закрытие через «Выход» не проверялись.
- Подпись локальная ad-hoc, без аккаунта Apple, Developer ID и нотариализации; поведение Gatekeeper при переносе на другой Mac не проверялось.
- Работа окна над игрой, доступ к `Player.log`, выбор языка и закрытие через меню в реальной сессии не проверялись; `--replay` окон не открывает.
- Чистый запуск, сохранение настроек при обновлении, повреждение или отсутствие базы и приёмка в матче не проверялись.
- Скрипт не заменяет собой приёмку задачи 10 и не означает готовность поставки к публичному распространению: условия распространения данных не проверены.

## Выпуск 0.2.0, 29 декабря 2026

| Файл | SHA256 |
| --- | --- |
| `MTGA-Overlay-macOS.zip` | `60256bf5f2a83b2eff71151c8409e762f67869c350732e0d5f6fdcb5c71c1186` |
| `MTGA-Overlay-Windows.zip` | `3d62d398b5fe438898f60161c651a1d506b6bc5226f45a1fb50c2de1abeed294` |
| `cards-ru-v7.db` | `75bb85058acc531f355d1f6ab07dde2f3f5f46b06add7a24537325dec692a746` |

- Тесты: 137 passed на macOS и на Windows x64. Аудит базы в обоих комплектах — `PASS`, 25 792 из 25 792.
- macOS: arm64, подпись ad-hoc действительна и после распаковки ZIP, реплей `fixtures/match.log` — `OK`. В игре проверялись более ранние сборки 0.2, эта не открывалась.
- Windows: x64, только системные DLL. Владелец запустил комплект и подтвердил, что он работает; отдельного протокола по DPI, мониторам и трею нет.
