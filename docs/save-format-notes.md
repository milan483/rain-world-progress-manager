# Save-format notes

These notes describe structures observed in Rain World files and installed assets. They are not a promise that every game version or mod uses an identical schema.

## Outer save container

The inspected save files use a .NET XML-serialized Hashtable with parallel `Keys` and `Values` collections. Values are strings. Some files have trailing NUL padding; readers should remove only trailing NUL bytes before UTF-8/XML parsing.

The observed container is the NetDataContract serialization root `ArrayOfKeyValueOfanyTypeanyType` in the Microsoft Serialization/Arrays namespace, with serialized type `System.Collections.Hashtable`. Direct, unqualified members are `LoadFactor`, `Version`, `Comparer`, `HashCodeProvider`, `HashSize`, `Keys`, and `Values`. The supported form uses nil comparer/provider, typed object-array collections with declared sizes, unique serialization IDs, and namespaced `anyType` entries typed as XML Schema strings. Unsupported variants (such as references or nested entry elements), invalid roots, duplicate members/keys, empty collections and inconsistent counts are rejected. Namespace prefix spelling does not matter.

Campaign/world filenames require a nonempty `save` record and valid checksums on every record. An internal `save__Backup` record may contain a valid checksum of an empty payload (observed in Expedition saves). Options require a nonempty `options` record; other options records are opaque. These are supported-schema and integrity checks, not a complete .NET deserializer or game-semantic validation.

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

Campaign parsing provides ordered comparison hints, including duplicate field occurrences, repeated sections and opaque segments. It may normalize identifiers, skip whitespace and strip checksum-like prefixes for interpretation. The exact decoded record text is the authority for comparison: a differing payload always produces a changed-record result, with redacted field hints where available or an uninterpreted difference otherwise. A changed checksum-like prefix with identical body is identified separately, without claiming the checksum is valid. Supported outer Hashtable metadata changes are also reported. Only equal decoded record contents and supported metadata can be reported as matching despite different container bytes.

The comparison never prints raw stored values or unknown identifiers. Position-based paths include only known format identifiers; unknown names are replaced by placeholders.

Observed miscellaneous progression sections include `CURRENTSLUGCAT`, `SHELTERLIST`, `CONDITIONALSHELTERDATA`, `SAINTSTOMACH`, `CLOAKTIMELINE`, `CAMPAIGNTIME`, `VISITED`, `INTEGERS`, `INTEGERSMMF`, `INTEGERSMSC`, and `INTEGERSWATCHER`. The CLI reports structure and field names; it does not claim every numeric flag has been mapped to a human-readable unlock.

## Expedition core

The inspected `expCore1` record contains a text payload split by `<expC>`. Scalar fields include `LEVEL`, `POINTS`, `TOTALPOINTS`, `TOTALCHALLENGES`, `TOTALHIDDENCHALLENGES`, `WINS`, `PERKLIMIT`, `SLUG`, `SLUGWINS`, `UNLOCKS`, `NEWSONGS`, `QUESTS`, and `MISSIONS`. Bracketed blocks include challenges, unlocks, passages, mission state and content.

The core record observed in the installed game has no 32-character checksum prefix. Validation requires a single nonempty `core` record, signed integer `SLOT`, nonnegative integer `LEVEL`, `POINTS`, and `TOTALPOINTS`, no duplicate scalar keys, and consistent bracketed block boundaries. Unknown tokens are not interpreted as semantic validation. This is structural validation only, not cryptographic integrity verification.

Expedition comparison retains the exact ordered delimiter-separated tokens, including empty tokens, repeated fields/blocks, unknown or malformed markers, and whitespace. Position-based comparison hints cannot collide with arbitrary scalar keys. Inspection's last-value/aggregate-block projections are exploratory only.

## Rain Meadow

The installation also uses a separate `meadow.json` configuration/progression file. It is validated as JSON, but its values are not yet interpreted as a complete Arena/Safari/Sandbox unlock map.

## Validation boundaries

- `localoptions.txt` must actually be readable UTF-8 text; unsupported control characters fail. Unknown filenames are rejected by validation rather than assigned a weaker validation mode.
- Inspection is explicitly labeled unverified. It never establishes a valid source for a future writer.
- A valid checksum proves only that the payload matches its checksum under the extracted salt. It does not prove that arbitrary field combinations are semantically valid or accepted by the game.
- The CLI is read-only except for the explicit backup command.
- No live save writer is included in this milestone.
- Save layouts may change across game updates or mods; unknown record content is preserved for exact comparison, while unsupported container schemas fail closed.
