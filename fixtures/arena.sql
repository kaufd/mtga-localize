-- Synthetic Arena Raw_CardDatabase fixture for builder import tests.
CREATE TABLE Versions (
    Type TEXT PRIMARY KEY NOT NULL,
    Version TEXT NOT NULL
);

CREATE TABLE Localizations (
    LocId INT NOT NULL PRIMARY KEY
);

CREATE TABLE Localizations_enUS (
    LocId INT NOT NULL,
    Formatted INT NOT NULL,
    Loc TEXT,
    PRIMARY KEY (LocId, Formatted)
);

CREATE TABLE Cards (
    GrpId INT PRIMARY KEY NOT NULL,
    ArtId INT NOT NULL DEFAULT 0,
    ArtPath TEXT NOT NULL DEFAULT '',
    TitleId INT NOT NULL DEFAULT 0,
    AltTitleId INT NOT NULL DEFAULT 0,
    InterchangeableTitleId INT NOT NULL DEFAULT 0,
    FlavorTextId INT NOT NULL DEFAULT 0,
    ReminderTextId INT NOT NULL DEFAULT 0,
    TypeTextId INT NOT NULL DEFAULT 0,
    SubtypeTextId INT NOT NULL DEFAULT 0,
    ArtistCredit TEXT,
    ArtSize INT NOT NULL DEFAULT 0,
    Rarity INT NOT NULL DEFAULT 0,
    ExpansionCode TEXT,
    DigitalReleaseSet TEXT,
    IsToken BOOLEAN NOT NULL DEFAULT 0,
    IsPrimaryCard BOOLEAN NOT NULL DEFAULT 1,
    IsDigitalOnly BOOLEAN NOT NULL DEFAULT 0,
    IsRebalanced BOOLEAN NOT NULL DEFAULT 0,
    RebalancedCardGrpId INT NOT NULL DEFAULT 0,
    DefunctRebalancedCardGrpId INT NOT NULL DEFAULT 0,
    AlternateDeckLimit INT NOT NULL DEFAULT 0,
    CollectorNumber TEXT NOT NULL DEFAULT '',
    CollectorMax TEXT NOT NULL DEFAULT '',
    CollectorSuffix TEXT NOT NULL DEFAULT '',
    DraftContent BOOLEAN,
    UsesSideboard BOOLEAN NOT NULL DEFAULT 0,
    OldSchoolManaText TEXT NOT NULL DEFAULT '',
    LinkedFaceType INT NOT NULL DEFAULT 0,
    RawFrameDetail TEXT NOT NULL DEFAULT '',
    Watermark TEXT NOT NULL DEFAULT '',
    TextChangeData TEXT NOT NULL DEFAULT '',
    Power TEXT NOT NULL DEFAULT '',
    Toughness TEXT NOT NULL DEFAULT '',
    Colors TEXT NOT NULL DEFAULT '',
    ColorIdentity TEXT NOT NULL DEFAULT '',
    FrameColors TEXT NOT NULL DEFAULT '',
    IndicatorColors TEXT NOT NULL DEFAULT '',
    Types TEXT NOT NULL DEFAULT '',
    Subtypes TEXT NOT NULL DEFAULT '',
    Supertypes TEXT NOT NULL DEFAULT '',
    AbilityIds TEXT NOT NULL DEFAULT '',
    HiddenAbilityIds TEXT NOT NULL DEFAULT '',
    LinkedFaceGrpIds TEXT NOT NULL DEFAULT '',
    LinkedAbilityTemplateCardGrpIds TEXT NOT NULL DEFAULT '',
    AbilityIdToLinkedTokenGrpId TEXT NOT NULL DEFAULT '',
    AbilityIdToLinkedConjurations TEXT NOT NULL DEFAULT '',
    KnownSupportedStyles TEXT NOT NULL DEFAULT '',
    AdditionalFrameDetails TEXT NOT NULL DEFAULT '',
    ExtraFrameDetails TEXT NOT NULL DEFAULT '',
    Tags TEXT NOT NULL DEFAULT '',
    PromoLabel TEXT NOT NULL DEFAULT '',
    Order_LandLast INT,
    Order_ColorOrder INT,
    Order_CreaturesFirst INT,
    Order_ManaCostDifficulty INT,
    Order_CMCWithXLast INT,
    Order_Title TEXT,
    Order_MythicToCommon INT,
    Order_BasicLandsFirst INT
);

CREATE TABLE Abilities (
    Id INT PRIMARY KEY NOT NULL,
    BaseId INT NOT NULL,
    BaseIdNumeral INT,
    FakeBaseIdNumeral INT NOT NULL DEFAULT 0,
    TextId INT NOT NULL,
    OldSchoolManaText TEXT,
    Category INT NOT NULL DEFAULT 0,
    SubCategory INT NOT NULL DEFAULT 0,
    AbilityWord INT NOT NULL DEFAULT 0,
    NumericAid INT NOT NULL DEFAULT 0,
    RequiresConfirmation INT NOT NULL DEFAULT 0,
    PaymentType INT NOT NULL DEFAULT 0,
    LoyaltyCost TEXT,
    LevelRequirement TEXT,
    Power TEXT,
    Toughness TEXT,
    FullyParsed BOOLEAN NOT NULL DEFAULT 1,
    IsIntrinsicAbility BOOLEAN NOT NULL DEFAULT 0,
    MiscellaneousTerms TEXT,
    EmbeddedActiveAbilityIds TEXT,
    EmbeddedIntoAbilityIds TEXT,
    HiddenAbilityIds TEXT,
    HiddenByAbilityIds TEXT,
    ReferencedAbilityIds TEXT,
    ReferencedKeywordNumerals TEXT,
    ReferencedAbilityTypes TEXT,
    ModalChildIds TEXT,
    ModalParentIds TEXT,
    CostTypes TEXT,
    Tags TEXT,
    ReferencedAbilityManaText TEXT
);

CREATE TABLE AltPrintings (
    AltGrpId INT PRIMARY KEY NOT NULL,
    IsAltArt BOOLEAN NOT NULL DEFAULT 0,
    SkinCode TEXT
);

CREATE TABLE AltToBasePrintings (
    BaseGrpId INT NOT NULL,
    AltGrpId INT NOT NULL,
    PRIMARY KEY (AltGrpId, BaseGrpId)
);

CREATE TABLE Enums (
    Type TEXT NOT NULL,
    Value INT NOT NULL,
    LocId INT NOT NULL,
    PRIMARY KEY (Type, Value)
);

INSERT INTO Versions VALUES ('Data', '2026.99.0.0'), ('GRP', '9.9999999');

INSERT INTO Localizations VALUES
    (1001), (1002), (1003), (1004),
    (1005), (1006), (1007),
    (1008), (1009), (1010),
    (1011), (1012), (1013),
    (1014), (1015), (1016),
    (1017), (1018),
    (1099), (1100), (1101),
    (2001), (2002), (2003), (2004);

INSERT INTO Localizations_enUS VALUES
    (1001, 1, 'Fixture Archive'),
    (1002, 1, 'Artifact'),
    (1003, 1, 'When Fixture Archive enters, draw a card.'),
    (1004, 0, 'Every archive keeps a secret.'),
    (1005, 1, 'Thornlit Watcher'),
    (1006, 1, 'Creature'),
    (1007, 1, 'Whenever Thornlit Watcher attacks, scry 1.'),
    (1008, 1, 'Decimal Seedling'),
    (1009, 1, 'Instant'),
    (1010, 1, 'Create a 1/1 colorless Construct artifact creature token.'),
    (1011, 1, 'Split Front'),
    (1012, 1, 'Creature'),
    (1013, 1, 'Front side rules.'),
    (1014, 1, 'Split Back'),
    (1015, 1, 'Creature'),
    (1016, 1, 'Back side rules.'),
    (1017, 1, 'Fixture Token'),
    (1018, 1, 'Token Creature'),
    (2001, 1, 'Scout'),
    (2002, 1, 'Knight'),
    (2003, 1, 'Spirit'),
    (2004, 1, 'Construct');

INSERT INTO Abilities (Id, BaseId, TextId) VALUES
    (601, 1, 1003),
    (602, 2, 1007),
    (603, 3, 1010),
    (604, 4, 1013),
    (605, 5, 1016),
    (606, 6, 1101);

INSERT INTO Cards
    (GrpId, TitleId, FlavorTextId, TypeTextId, SubtypeTextId, Rarity, ExpansionCode,
     DigitalReleaseSet, IsToken, IsPrimaryCard, IsDigitalOnly, IsRebalanced,
     CollectorNumber, CollectorMax, CollectorSuffix, LinkedFaceType,
     Power, Toughness, Colors, ColorIdentity, Types, Subtypes, Supertypes,
     AbilityIds, LinkedFaceGrpIds)
VALUES
    (900001, 1001, 1004, 1002, 0, 1, 'fix', NULL,
     0, 1, 0, 0, '1', '7', '', 0,
     '', '', '', '', 'Artifact', '', '',
     '601:1003', ''),
    (900002, 1005, 0, 1006, 2001, 2, 'fix', NULL,
     0, 1, 0, 0, '2', '7', '', 0,
     '2', '2', '[]', '[]', 'Creature', 'Scout', '',
     '602:1007', ''),
    (900003, 1008, 0, 1009, 0, 3, 'fixd', 'FIXD',
     0, 1, 1, 0, '3', '7', '', 0,
     '', '', '[]', '[]', 'Instant', '', '',
     '603:1010', ''),
    (900004, 1011, 0, 1012, 2002, 4, 'fix', NULL,
     0, 1, 0, 0, '4', '7', '', 1,
     '2', '2', '[]', '[]', 'Creature', 'Knight', '',
     '604:1013', '900005'),
    (900005, 1014, 0, 1015, 2003, 4, 'fix', NULL,
     0, 1, 0, 0, '4', '7', '', 1,
     '3', '1', '[]', '[]', 'Creature', 'Spirit', '',
     '605:1016', '900004'),
    (900006, 1017, 0, 1018, 2004, 1, 'tfix', NULL,
     1, 0, 0, 0, '1', '1', '', 0,
     '1', '1', '[]', '[]', 'Creature', 'Construct', '',
     '', ''),
    (900007, 1099, 0, 1100, 0, 1, 'fix', NULL,
     0, 1, 0, 0, '7', '7', '', 0,
     '', '', '[]', '[]', 'Artifact', '', '',
     '606:1101', '');
