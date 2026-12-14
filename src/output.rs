//! Only known format identifiers may be emitted. Unknown names are represented by position.
pub fn record(name: &str) -> &str {
    match name {
        "save" | "save__Backup" | "core" | "options" => name,
        _ => "unknown",
    }
}

pub fn section(name: &str) -> &str {
    match name {
        "MISCPROG" | "SAVE STATE" => name,
        _ => "unknown",
    }
}

pub fn field(name: &str) -> &str {
    match name {
        "CURRENTSLUGCAT"
        | "SHELTERLIST"
        | "CONDITIONALSHELTERDATA"
        | "SAINTSTOMACH"
        | "CLOAKTIMELINE"
        | "CAMPAIGNTIME"
        | "VISITED"
        | "INTEGERS"
        | "INTEGERSMMF"
        | "INTEGERSMSC"
        | "INTEGERSWATCHER"
        | "LEVELTOKENS"
        | "SANDBOXTOKENS"
        | "SAFARITOKENS"
        | "KARMA"
        | "KARMACAP"
        | "CYCLENUM"
        | "FOOD"
        | "SLOT"
        | "LEVEL"
        | "POINTS"
        | "TOTALPOINTS"
        | "PERKLIMIT"
        | "SLUG"
        | "SLUGWINS"
        | "TOTALCHALLENGES"
        | "TOTALHIDDENCHALLENGES"
        | "WINS"
        | "UNLOCKS"
        | "QUESTS"
        | "MISSIONS"
        | "NEWSONGS" => name,
        _ => "unknown",
    }
}

pub fn block(name: &str) -> &str {
    match name {
        "CHALLENGES" | "UNLOCKS" | "PASSAGES" | "MISSION" | "MISSIONS" | "CONTENT" | "QUESTS" => {
            name
        }
        _ => "unknown",
    }
}

/// Escape terminal controls and non-ASCII characters, including bidi formatting.
/// This is for explicitly selected local paths and diagnostics, not arbitrary save content.
pub fn terminal(text: &str) -> String {
    let mut escaped = String::new();
    for c in text.chars() {
        if c.is_ascii() && !c.is_ascii_control() {
            escaped.push(c);
        } else {
            escaped.extend(c.escape_default());
        }
    }
    escaped
}

pub fn path(path: &std::path::Path) -> String {
    terminal(&crate::discovery::display_path(path))
}
