# Save-format notes

These notes describe structures observed in Rain World files and installed assets. They are not a promise that every game version or mod uses an identical schema.

## Outer save container

The inspected save files use a .NET XML-serialized Hashtable with parallel `Keys` and `Values` collections. Values are strings. Some files have trailing NUL padding; readers should remove only trailing NUL bytes before UTF-8/XML parsing.

A parser must reject mismatched key/value counts and duplicate keys. It should preserve unknown records and fields.

## Campaign and world saves

Campaign/world payloads commonly begin with a 32-character hexadecimal checksum followed by the serialized payload. The observed checksum is:

```text
MD5(UTF-8(payload + game_checksum_salt))
```

The checksum salt is derived from a long Base64-like UTF-16LE string embedded in the installed `Assembly-CSharp.dll`; the checksum salt is the substring at character offsets 64 through 160 (end-exclusive 161). The CLI extracts this string from the local assembly and fails closed if the candidate is missing or ambiguous.

The campaign payload uses delimiters including:

- `<progDivA>` and `<progDivB>` for sections.
- `<mpdA>` and `<mpdB>` for miscellaneous progression fields.
- `<svA>` and `<svB>` for save-state fields.

Campaign comparisons preserve the ordered sequence of parsed fields and opaque segments, including duplicate field occurrences and repeated sections. The comparison uses SHA-256 fingerprints for equality checks and reports only section/field paths, never the stored values or opaque content.

Observed miscellaneous progression sections include `CURRENTSLUGCAT`, `SHELTERLIST`, `CONDITIONALSHELTERDATA`, `SAINTSTOMACH`, `CLOAKTIMELINE`, `CAMPAIGNTIME`, `VISITED`, `INTEGERS`, `INTEGERSMMF`, `INTEGERSMSC`, and `INTEGERSWATCHER`. The CLI reports structure and field names; it does not claim every numeric flag has been mapped to a human-readable unlock.

## Expedition core

The inspected `expCore1` record contains a text payload split by `<expC>`. Scalar fields include `LEVEL`, `POINTS`, `TOTALPOINTS`, `TOTALCHALLENGES`, `TOTALHIDDENCHALLENGES`, `WINS`, `PERKLIMIT`, `SLUG`, `SLUGWINS`, `UNLOCKS`, `NEWSONGS`, `QUESTS`, and `MISSIONS`. Bracketed blocks include challenges, unlocks, passages, mission state and content.

The core record observed in the installed game has no 32-character checksum prefix. This is treated as structural validation only, not cryptographic integrity verification.

## Rain Meadow

The installation also uses a separate `meadow.json` configuration/progression file. It is validated as JSON, but its values are not yet interpreted as a complete Arena/Safari/Sandbox unlock map.

## Validation boundaries

- A valid checksum proves only that the payload matches its checksum under the extracted salt. It does not prove that arbitrary field combinations are semantically valid or accepted by the game.
- The CLI is read-only except for the explicit backup command.
- No live save writer is included in this milestone.
- Save layouts may change across game updates or mods; unknown fields are not discarded.
