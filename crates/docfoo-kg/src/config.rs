pub const ENTITY_TYPES: [&str; 8] = [
    "DEVICE",
    "MATERIAL",
    "CONCEPT",
    "PROCESS",
    "PERSON",
    "ORGANIZATION",
    "EVENT",
    "METRIC",
];

pub const RELATIONS: [&str; 9] = [
    "CAUSES",
    "ENABLES",
    "PART_OF",
    "USES",
    "TRADES_OFF_WITH",
    "INVENTED_BY",
    "DEVELOPED_BY",
    "COMPETES_WITH",
    "MEASURES",
];

pub const GLOSSARY_K: usize = 60;

pub const GLOSSARY_QUERY_TERMS: usize = 12;

pub const GLOSSARY_MAX_DF: usize = 2_000;

pub const MAX_SECTION_CHARS: usize = 6000;

/// Fragments shorter than this are noise and dropped at parse time.
pub const MIN_SECTION_CHARS: usize = 200;

/// Extraction output ceiling per section.
pub const MAX_ENTITIES_PER_SECTION: usize = 12;

/// When a section is list-heavy, only this many load-bearing items.
pub const PRIORITY_ENTITY_COUNT: usize = 8;

pub const EXTRACT_MAX_TOKENS: u32 = 16_384;

pub const BUILD_CONCURRENCY: usize = 8;
