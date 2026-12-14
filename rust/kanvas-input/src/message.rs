//! Wire-Format des inputd-Links: genau ein JSON-Objekt pro Zeile.
//!
//! Erzeuger ist der Daemon `lapwing-desktop` (`encode` = `json.dumps(msg,
//! sort_keys=True) + "\n"`). Die bekannte Nachricht:
//!
//! ```text
//! {"t": "stroke", "keys": ["S-", "T-"]}                      Steno-Chord
//! ```

use std::error::Error;
use std::fmt;

use serde_json::{Map, Value};

/// Feldname des Nachrichten-Typs im Wire-Format.
const TAG: &str = "t";

/// Nachricht des inputd-Links.
///
/// Unbekannte `t`-Werte landen in [`InputMessage::Unknown`], statt den Strom
/// abzubrechen: eine neuere Daemon-Version darf der App nichts kaputtmachen.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum InputMessage {
    /// Steno-Chord der linken Bank.
    Stroke(StrokeMessage),
    /// Unbekannter Nachrichtentyp (Rohdaten bleiben erhalten).
    Unknown(UnknownMessage),
}

impl InputMessage {
    /// Wert des `t`-Feldes.
    pub fn kind(&self) -> &str {
        match self {
            InputMessage::Stroke(_) => StrokeMessage::TAG,
            InputMessage::Unknown(message) => &message.kind,
        }
    }

    /// Dekodiert eine Zeile (ohne abschliessendes `\n`).
    ///
    /// Panikt nie: unbekannte Typen werden zu [`InputMessage::Unknown`],
    /// strukturell kaputte Zeilen zu [`DecodeError`].
    pub fn decode_line(line: &[u8]) -> Result<InputMessage, DecodeError> {
        let value: Value = serde_json::from_slice(line)?;
        if let Some(message) = Self::decode_known(&value)? {
            return Ok(message);
        }
        // Unbekannter `t`-Wert: Rohdaten mitnehmen. Der geliehene Tag wird
        // vor dem Verschieben von `value` in einen eigenen String kopiert.
        let kind = message_kind(&value).to_owned();
        Ok(InputMessage::Unknown(UnknownMessage { kind, raw: value }))
    }

    /// Dekodiert die bekannten Typen; `Ok(None)` = unbekannter `t`-Wert.
    fn decode_known(value: &Value) -> Result<Option<InputMessage>, DecodeError> {
        let Some(object) = value.as_object() else {
            return Err(DecodeError::NotAnObject);
        };
        let Some(Value::String(tag)) = object.get(TAG) else {
            return Err(DecodeError::MissingTag);
        };
        let message = match tag.as_str() {
            "stroke" => InputMessage::Stroke(StrokeMessage::from_object(object)?),
            _ => return Ok(None),
        };
        Ok(Some(message))
    }

    /// Wire-Form als kompaktes JSON-Objekt.
    pub fn to_json(&self) -> String {
        self.to_value().to_string()
    }

    /// Wire-Form als Zeile (mit abschliessendem `\n`) — wie der Daemon sie
    /// schickt.
    pub fn to_json_line(&self) -> String {
        let mut line = self.to_json();
        line.push('\n');
        line
    }

    /// Wire-Form als [`Value`]; die Schluesselreihenfolge ist nicht
    /// Vertragsbestandteil (der Daemon sortiert, `Value` sortiert ebenfalls).
    pub fn to_value(&self) -> Value {
        match self {
            InputMessage::Stroke(message) => object([
                (TAG, Value::String(StrokeMessage::TAG.into())),
                (
                    "keys",
                    Value::Array(
                        message
                            .keys
                            .iter()
                            .map(|key| Value::String(key.clone()))
                            .collect(),
                    ),
                ),
            ]),
            InputMessage::Unknown(message) => message.raw.clone(),
        }
    }
}

/// `t`-Wert einer Nachricht, sofern vorhanden (leer statt Panik).
fn message_kind(value: &Value) -> &str {
    value
        .get(TAG)
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// JSON-Objekt aus Schluessel/Wert-Paaren.
fn object<const N: usize>(entries: [(&str, Value); N]) -> Value {
    let mut map = Map::with_capacity(N);
    for (key, value) in entries {
        map.insert(key.to_owned(), value);
    }
    Value::Object(map)
}

/// `{"t": "stroke", "keys": ["S-", "T-", ...]}` — ein Chord der linken Bank.
///
/// Der Daemon sortiert die Tasten vor dem Senden; die Reihenfolge bleibt hier
/// erhalten.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StrokeMessage {
    /// Gedrueckte Steno-Tasten, z. B. `["S-", "T-"]`.
    pub keys: Vec<String>,
}

impl StrokeMessage {
    /// `t`-Wert dieser Nachricht.
    pub const TAG: &'static str = "stroke";

    fn from_object(object: &Map<String, Value>) -> Result<StrokeMessage, DecodeError> {
        let keys = field(object, Self::TAG, "keys")?
            .as_array()
            .ok_or_else(|| DecodeError::invalid_field(Self::TAG, "keys"))?;
        let mut out = Vec::with_capacity(keys.len());
        for key in keys {
            let key = key
                .as_str()
                .ok_or_else(|| DecodeError::invalid_field(Self::TAG, "keys"))?;
            out.push(key.to_owned());
        }
        Ok(StrokeMessage { keys: out })
    }
}

/// Nachricht mit unbekanntem `t`-Wert.
#[derive(Debug, Clone, PartialEq)]
pub struct UnknownMessage {
    /// Der unbekannte `t`-Wert.
    pub kind: String,
    /// Vollstaendiger Rohinhalt der Nachricht.
    pub raw: Value,
}

/// Warum eine Zeile keine Nachricht ergibt.
#[derive(Debug)]
#[non_exhaustive]
pub enum DecodeError {
    /// Kein gueltiges JSON.
    Json(serde_json::Error),
    /// Gueltiges JSON, aber kein Objekt.
    NotAnObject,
    /// Objekt ohne `t`-Feld (oder `t` ist keine Zeichenkette).
    MissingTag,
    /// Bekannter Typ, aber ein Feld fehlt oder hat den falschen Typ.
    InvalidField {
        /// `t`-Wert der betroffenen Nachricht.
        kind: String,
        /// Name des Feldes.
        field: &'static str,
    },
}

impl DecodeError {
    fn invalid_field(kind: &str, field: &'static str) -> DecodeError {
        DecodeError::InvalidField {
            kind: kind.to_owned(),
            field,
        }
    }
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DecodeError::Json(error) => write!(f, "kein gueltiges JSON: {error}"),
            DecodeError::NotAnObject => f.write_str("Nachricht ist kein JSON-Objekt"),
            DecodeError::MissingTag => {
                write!(f, "Feld '{}' fehlt oder ist keine Zeichenkette", TAG)
            }
            DecodeError::InvalidField { kind, field } => write!(
                f,
                "Nachricht '{kind}': Feld '{field}' fehlt oder hat den falschen Typ"
            ),
        }
    }
}

impl Error for DecodeError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            DecodeError::Json(error) => Some(error),
            _ => None,
        }
    }
}

impl From<serde_json::Error> for DecodeError {
    fn from(error: serde_json::Error) -> DecodeError {
        DecodeError::Json(error)
    }
}

fn field<'a>(
    object: &'a Map<String, Value>,
    kind: &str,
    name: &'static str,
) -> Result<&'a Value, DecodeError> {
    object
        .get(name)
        .ok_or_else(|| DecodeError::invalid_field(kind, name))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Die Zeilen, die `lapwing-desktop` real schickt.
    ///
    /// Woertlich abgegriffen an einem laufenden Daemon (LinkServer +
    /// `FakeStrokeSource`, Chords `# KW` / `# #KH` / `# KW*` / `# S` /
    /// `# TW`). Das ist die Naht zwischen den beiden Projekten: aendert
    /// lapwing die Schreibweise der Tasten, faellt es hier auf und nicht
    /// erst am Board.
    const LAPWING_ZEILEN: [(&str, &[&str]); 5] = [
        // `#` + `KW` — Nord-Sprung.
        (r#"{"keys":["K-","W-"],"t":"stroke"}"#, &["K-", "W-"]),
        // `#` + `#KH` — Spawn Nord-Ost: der Leader frisst das erste `#`,
        // das zweite gehoert zum Chord.
        // Das JSON enthaelt `"#` — deshalb `r##"`, sonst endet der
        // Raw-String mitten in den keys.
        (r##"{"keys":["#","H-","K-"],"t":"stroke"}"##, &["#", "H-", "K-"]),
        // `#` + `KW*` — Nord-Bewegung; `*` steht vor der K-Reihe.
        (r#"{"keys":["*","K-","W-"],"t":"stroke"}"#, &["*", "K-", "W-"]),
        // `#` + `S` — Rolle Statement (Einzeltaste mit Strich).
        (r#"{"keys":["S-"],"t":"stroke"}"#, &["S-"]),
        // `#` + `TW` — Relation.
        (r#"{"keys":["T-","W-"],"t":"stroke"}"#, &["T-", "W-"]),
    ];

    #[test]
    fn dekodiert_lapwing_strokes() {
        for (zeile, erwartet) in LAPWING_ZEILEN {
            let message = InputMessage::decode_line(zeile.as_bytes())
                .unwrap_or_else(|e| panic!("{zeile} nicht dekodiert: {e:?}"));
            match message {
                InputMessage::Stroke(stroke) => assert_eq!(
                    stroke.keys,
                    erwartet.iter().map(|k| (*k).to_string()).collect::<Vec<_>>(),
                    "Tasten von {zeile}"
                ),
                other => panic!("{zeile} ergab {other:?} statt Stroke"),
            }
        }
    }

    #[test]
    fn unbekannte_nachrichten_bleiben_erhalten() {
        // Der Daemon darf neue Nachrichtenarten schicken, ohne den Renderer
        // zu stoeren: sie werden zu `Unknown` statt zu einem Fehler.
        let message = InputMessage::decode_line(br#"{"t":"kartei-ping","n":7}"#)
            .expect("unbekannter Typ darf nicht scheitern");
        assert_eq!(message.kind(), "kartei-ping");
    }
}
