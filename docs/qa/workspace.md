# Итоговый прогон workspace

Дата: 28 декабря 2026.

## Сборка overlay

Команда:

```sh
cargo build --locked --offline -p overlay
```

Результат: **успешно** (exit code 0). Было неблокирующее предупреждение о будущей совместимости зависимостей `block v0.1.6` и `proc-macro-error2 v2.0.1`.

## Тесты

Команда:

```sh
cargo test --workspace --all-targets --locked --offline
```

Результат: **51 тест прошёл, 0 failed, 0 ignored** (exit code 0).

| Пакет / цель | Пройдено |
| --- | ---: |
| builder: unit | 9 |
| builder: coverage | 3 |
| builder: import | 2 |
| builder: translations | 9 |
| catalog: unit | 0 |
| catalog: lookup | 6 |
| engine: unit | 0 |
| engine: hold | 3 |
| engine: log | 2 |
| engine: replay | 3 |
| overlay: unit (lib/main) | 7 |
| overlay: app | 3 |
| overlay: metrics | 1 |
| overlay: platform | 3 |
| overlay: примеры demo/probe (unit harness) | 0 |
| replay: unit | 0 |
| **Итого** | **51** |

Компиляция прошла; предупреждение о будущей несовместимости `block v0.1.6` и `proc-macro-error2 v2.0.1` неблокирующее.

## Форматирование

Команда:

```sh
cargo fmt --all -- --check
```

Результат: **успешно** (exit code 0, вывода нет).

## Ограничения

- Проверены только указанные локальные команды; сетевые и GUI-сценарии не проверялись.
- GUI, `probe` и примеры не запускались; выполнялись только сборка, тесты и проверка форматирования.
- Предупреждение о будущей несовместимости двух зависимостей не влияло на результат текущего прогона.
