CREATE TABLE metadata (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE languages (
    code TEXT PRIMARY KEY,
    name TEXT NOT NULL
);

CREATE TABLE raw_inventory (
    id INTEGER PRIMARY KEY,
    source TEXT NOT NULL,
    source_version TEXT NOT NULL,
    source_date TEXT NOT NULL,
    payload TEXT NOT NULL,
    checksum TEXT NOT NULL
);

CREATE TABLE cards (
    id INTEGER PRIMARY KEY,
    grp_id INTEGER NOT NULL UNIQUE,
    version TEXT NOT NULL,
    face TEXT NOT NULL DEFAULT '',
    rules_revision TEXT NOT NULL,
    original_name TEXT NOT NULL,
    original_type_line TEXT NOT NULL,
    original_rules TEXT NOT NULL,
    cost TEXT NOT NULL,
    characteristics TEXT NOT NULL,
    -- Place among all Arena cards in the draft pack order.
    draft_order INTEGER NOT NULL,
    -- Arena's mulligan order: the frame colour, NULL when unknown, then the rank of the rest of the
    -- key, NULL where Arena gives no land or cost order.
    hand_frame INTEGER,
    hand_rank INTEGER
);

CREATE TABLE card_editions (
    id INTEGER PRIMARY KEY,
    card_id INTEGER NOT NULL REFERENCES cards(id),
    edition TEXT NOT NULL,
    external_id TEXT NOT NULL,
    flavor_text TEXT,
    flavor_attribution TEXT,
    flavor_revision TEXT CHECK ((flavor_text IS NULL) = (flavor_revision IS NULL)),
    provenance TEXT NOT NULL,
    UNIQUE (card_id, edition)
);

CREATE TABLE card_translations (
    id INTEGER PRIMARY KEY,
    card_id INTEGER NOT NULL REFERENCES cards(id),
    lang TEXT NOT NULL REFERENCES languages(code),
    name TEXT NOT NULL,
    type_line TEXT NOT NULL,
    rules TEXT NOT NULL,
    source TEXT NOT NULL CHECK (source IN ('manual', 'official', 'community', 'ai')),
    original_revision TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('accepted', 'pending', 'rejected')),
    provenance TEXT NOT NULL,
    UNIQUE (card_id, lang, source, original_revision)
);

CREATE TABLE flavor_texts (
    id INTEGER PRIMARY KEY,
    edition_id INTEGER NOT NULL REFERENCES card_editions(id),
    lang TEXT NOT NULL REFERENCES languages(code),
    text TEXT NOT NULL,
    attribution TEXT,
    source TEXT NOT NULL CHECK (source IN ('manual', 'official', 'community', 'ai')),
    original_revision TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('accepted', 'pending', 'rejected')),
    provenance TEXT NOT NULL,
    UNIQUE (edition_id, lang, source, original_revision)
);

CREATE TABLE glossary (
    id INTEGER PRIMARY KEY,
    term TEXT NOT NULL,
    lang TEXT NOT NULL REFERENCES languages(code),
    translation TEXT NOT NULL,
    context TEXT NOT NULL,
    version TEXT NOT NULL
);
