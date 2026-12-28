# Источники и локальный каталог Arena

Исследование `Raw_CardDatabase_*.mtga` выполнено только на чтение (`mode=ro&immutable=1`), без публикации текстов и идентификаторов пользователя. Документация Scryfall и MTGJSON изучена, выполнена точечная проверка двух числовых ID через публичный API Scryfall; полная сверка каталогов и проверка условий распространения данных **ещё не выполнены**.

## Версия локального источника

- `Versions.Data`: `2026.66.0.4`
- `Versions.GRP`: `4.1347174`

## Агрегаты

- `Cards`: 27 778 уникальных `GrpId`; 26 435 не-токенов и 1 343 токена; 20 631 primary и 7 147 non-primary.
- Печати: 229 `ExpansionCode`, 155 `DigitalReleaseSet` (4 574 строки). Уникальных ключей `(ExpansionCode, CollectorNumber, CollectorMax, CollectorSuffix)` — 25 155; у 1 672 групп несколько `GrpId` (167 групп среди primary).
- Alt-печати: `AltPrintings` — 4 165 записей (3 217 с `SkinCode`, 3 182 alt-art), все non-primary. `AltToBasePrintings` — 5 637 связей: 4 165 alt → 4 484 base; 893 alt имеют несколько base, 851 base — несколько alt.
- Стороны: 2 318 карт с непустым `LinkedFaceGrpIds` (`LinkedFaceType > 0`), ссылки симметричны и разрешаются в `Cards`. Компоненты: 1 067, из них 940 пар, 108 троек и 19 компонент по 6 карт.
- Digital: 1 489 `IsDigitalOnly` (1 126 обычных, 359 rebalanced, 4 токена). 359 `IsRebalanced`, все digital-only. `RebalancedCardGrpId` везде равен 0; `DefunctRebalancedCardGrpId > 0` у 718 карт, цели существуют. Непустой `TextChangeData` у 34 карт.
- Правила: `AbilityIds` у 25 799 карт (49 970 ссылок на 19 901 уникальную способность из 22 140 в `Abilities`), все ссылки разрешаются. `HiddenAbilityIds` у 3 331 карты (5 521 ссылка, все разрешаются). Без `AbilityIds` 1 979 карт: 573 токена и 1 406 не-токенов (1 396 не-токенов non-digital).
- Цитаты: `FlavorTextId > 0` у 27 774 карт; `ReminderTextId > 0` у 9. У 4 карт `TitleId`/`TypeTextId` равны 0.
- Локализации: 69 136 `LocId`; `Localizations_enUS` содержит 113 416 строк из-за вариантов `Formatted` (0/1/2). Есть deDE, esES, frFR, itIT, jaJP, koKR, ptBR и phyrexian. Таблицы `ruRU` нет.

## Правила сопоставления для задачи 8

- Локальная база используется как эталон пространства Arena `grpId`, типов объектов и флагов (token, primary/alt, digital/rebalanced, связанные стороны), а не как готовая нормализованная модель.
- Каждый подтверждённый `grpId` должен однозначно сопоставляться с версией правил и стороной; при неоднозначности запись исключается или цитата скрывается.
- Для печатей учитывать `ExpansionCode`, `CollectorNumber`, `CollectorMax`, `CollectorSuffix`, alt-арты и `DigitalReleaseSet`, но не считать их уникальным идентификатором без дополнительной проверки.
- Внешние ID Scryfall/MTGJSON отсутствуют в локальной базе; совпадение названия не является основанием для связи. Сопоставление по названию/номеру требует отдельной сверки.
- `LinkedFaceGrpIds` — симметричный граф связанных `grpId` через запятую, без явных меток front/back; компоненты могут содержать больше двух карт.
- `AbilityIds`/`HiddenAbilityIds` ссылаются на `Abilities`, английские названия, типы и тексты берутся из `Localizations_enUS` с выбором нужного `Formatted` (иначе возникают дубли).
- При изменении `rules_revision` устаревшие переводы правил исключаются, но оригинальная английская цитата издания сохраняется.
- `IsDigitalOnly` и `IsRebalanced` — флаги; отдельной ревизии или хеша текста правил нет. Digital/rebalanced версии рассматриваются как отдельные версии, а ревизию оригинала следует фиксировать по каноническому английскому тексту.
- Ревизии цитат и правил разделяются: изменение текста правил не должно удалять подтверждённую оригинальную английскую цитату издания.

## Ограничения

1. Официального русского языка в локальной базе нет; русские переводы должны приходить из отдельного согласованного источника.
2. Печать неоднозначна: ключ издания и номера коллекции не уникален для `GrpId`, alt-арты связаны many-to-many, внешние ID отсутствуют.
3. Стороны не имеют явных названий сторон; граф связей включает компоненты из 2, 3 и 6 карт.
4. Нет ревизий правил и надёжной связи rebalanced/digital с бумажным аналогом: `RebalancedCardGrpId` пуст, остаются только флаги, `DefunctRebalancedCardGrpId` и `TextChangeData`.

## Сверка со Scryfall и MTGJSON

### Документация

- Scryfall, Card Objects: `arena_id` — необязательный идентификатор Arena; `printed_name`, `printed_text`, `printed_type_line` — локализованные поля печати, для многосторонних карт они находятся в `card_faces`. Наличие поля не подтверждает соответствие конкретной записи: <https://scryfall.com/docs/api/cards>
- Scryfall, `/cards/arena/:id`: поиск карты по числовому Arena ID: <https://scryfall.com/docs/api/cards/arena>
- Scryfall, языки: `ru` поддерживается, но покрытие и полнота локализаций ограничены отдельными наборами: <https://scryfall.com/docs/api/languages>
- MTGJSON, Identifiers: `mtgArenaId` — строковый идентификатор карты Arena в `identifiers`; это поле описания, а не подтверждение связи: <https://mtgjson.com/data-models/identifiers/>
- MTGJSON, Card (Set): `foreignData`, `language`, `flavorText`, `text`, `number`, `setCode`, `isOnlineOnly`, `isRebalanced`, `originalPrintings`, `rebalancedPrintings`, `otherFaceIds`: <https://mtgjson.com/data-models/card/card-set/>
- MTGJSON, Foreign Data: альтернативные языки содержат `language`, `name`, `text`, `type`, `flavorText` и идентификаторы: <https://mtgjson.com/data-models/foreign-data/>
- MTGJSON, Translations: переводится название набора, а не обязательно тексты карт: <https://mtgjson.com/data-models/translations/>

### Точечная проверка через публичный API Scryfall

Выполнено 2 запроса из 4 разрешённых, с обязательными `User-Agent` и `Accept`, с паузами и без загрузки каталогов:

1. `GET https://api.scryfall.com/cards/arena/98588` → `arena_id = 98588`, `name = Overgrown Tomb`, `lang = en`, `set = ecl`, `collector_number = 266`, `layout = normal`, `digital = false`, `games = [paper, arena, mtgo]`, без `card_faces`.
2. `GET https://api.scryfall.com/cards/arena/75528` → `arena_id = 75528`, `name = Tin Street Cadet`, `lang = en`, `set = anb`, `collector_number = 87`, `layout = normal`, `digital = true`, `games = [arena]`, без `card_faces`.

Это подтверждает соответствие выбранных числовых ID заявленным картам, но не доказывает однозначность для остальных `grpId` и не заменяет полную сверку: соответствие `arena_id`/`mtgArenaId` следует проверять по каждому кандидату, а совпадение набора, номера и названия само по себе не является доказательством версии правил или стороны.

### Условия использования источников

- Scryfall API требует `User-Agent` и `Accept`, ограничивает частоту запросов и рекомендует кэшировать данные/использовать bulk-файлы: <https://scryfall.com/docs/api/>, <https://scryfall.com/docs/api/rate-limits>
- Scryfall публикует отдельные условия использования данных и Terms of Service; их применимость к поставке базы требует отдельной проверки: <https://scryfall.com/docs/api/>, <https://scryfall.com/docs/terms>
- MTGJSON публикует лицензию MIT и FAQ по источникам и форматам: <https://mtgjson.com/license/>, <https://mtgjson.com/faq/>
- Выводы о допустимости публикации базы и переводов не сделаны: условия источников требуют отдельной проверки до включения данных в поставку.

## Ещё не выполнено

- Полная сверка всех локальных `grpId` со Scryfall и MTGJSON, фиксация расхождений и выбор основного источника.
- Проверка фактической полноты и качества русских переводов и цитат во внешних источниках (наличие поля или языка не подтверждает содержание).
- Проверка условий распространения и публикации выбранных данных; правовых выводов нет.
- Импорт и нормализация в схему каталога (задача 8).
