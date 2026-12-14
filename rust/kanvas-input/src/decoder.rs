//! Bytestrom -> Zeilen. Das Stueck, das Teilpakete, Leerzeilen und
//! ueberlange Zeilen aushalten muss, bevor [`crate::InputMessage::decode_line`]
//! daraus Nachrichten macht.

use std::fmt;

/// Ergebnis von [`LineDecoder::next_line`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Line<'a> {
    /// Vollstaendige Zeile ohne abschliessendes `\n` (darf leer sein).
    Data(&'a [u8]),
    /// Zeile ueberschritt das Limit und wurde verworfen.
    TooLong,
}

impl<'a> Line<'a> {
    /// Zeileninhalt, oder `None` bei [`Line::TooLong`].
    pub fn data(self) -> Option<&'a [u8]> {
        match self {
            Line::Data(bytes) => Some(bytes),
            Line::TooLong => None,
        }
    }

    /// Zeileninhalt ohne `\n`, bereinigt um ein evtl. abschliessendes `\r`
    /// (das Wire-Format nutzt `\n`). Leere Zeilen ergeben `None`.
    pub fn trimmed(self) -> Option<&'a [u8]> {
        let bytes = self.data()?;
        let bytes = match bytes.strip_suffix(b"\r") {
            Some(stripped) => stripped,
            None => bytes,
        };
        if bytes.is_empty() {
            None
        } else {
            Some(bytes)
        }
    }
}

/// Zerlegt einen Bytestrom in Zeilen.
///
/// ```text
/// push(b"{\"t\":\"str")   -> next_line() == None
/// push(b"oke\"}\n")       -> next_line() == Some(Line::Data(b"{\"t\":\"stroke\"}"))
/// ```
///
/// Zeilen laenger als [`LineDecoder::max_line`] Bytes werden verworfen und
/// einmal als [`Line::TooLong`] gemeldet; weitergelesen wird hinter dem
/// naechsten `\n`. Der Puffer bleibt dadurch beschraenkt, auch wenn der Peer
/// nie ein Zeilenende schickt.
#[derive(Debug)]
pub struct LineDecoder {
    buf: Vec<u8>,
    /// Start der noch nicht ausgelieferten Daten in `buf`.
    start: usize,
    max_line: usize,
    /// Rest einer zu langen Zeile wird bis zum naechsten `\n` verworfen.
    discarding: bool,
    /// `Line::TooLong` wurde fuer die laufende Verwurfphase schon gemeldet.
    reported: bool,
    /// Nach einer gemeldeten Ueberlaenge wird die naechste vollstaendige
    /// Zeile als Recovery akzeptiert.
    accept_next: bool,
    done: bool,
}
impl LineDecoder {
    /// Standardlimit einer Zeile (1 MiB) — weit ueber jeder echten Nachricht.
    pub const DEFAULT_MAX_LINE: usize = 1024 * 1024;

    /// Neuer Decoder mit [`LineDecoder::DEFAULT_MAX_LINE`].
    pub fn new() -> LineDecoder {
        LineDecoder::with_max_line(LineDecoder::DEFAULT_MAX_LINE)
    }

    /// Neuer Decoder mit eigenem Zeilenlimit.
    pub fn with_max_line(max_line: usize) -> LineDecoder {
        LineDecoder {
            buf: Vec::new(),
            start: 0,
            max_line,
            discarding: false,
            reported: false,
            accept_next: false,
            done: false,
        }
    }
    pub fn max_line(&self) -> usize {
        self.max_line
    }

    /// Noch nicht ausgelieferte Bytes.
    pub fn buffered(&self) -> usize {
        self.buf.len() - self.start
    }

    /// Haengt empfangene Bytes an. Nach [`LineDecoder::finish`] ein No-op.
    pub fn push(&mut self, chunk: &[u8]) {
        if self.done || chunk.is_empty() {
            return;
        }
        if self.start == self.buf.len() {
            // Alles ausgeliefert: hier ist kein Borrow aktiv, also darf der
            // Puffer zurueckgesetzt werden.
            self.buf.clear();
            self.start = 0;
        }
        self.buf.extend_from_slice(chunk);
    }

    /// Ende des Bytestroms: die letzte Zeile darf ohne `\n` kommen.
    pub fn finish(&mut self) {
        self.done = true;
    }

    /// Naechste Zeile, `None` solange keine vollstaendige Zeile vorliegt.
    ///
    /// Solange die gelieferte [`Line`] lebt, ist der Decoder geliehen; sie
    /// muss vor dem naechsten [`LineDecoder::push`] verarbeitet oder kopiert
    /// werden.
    pub fn next_line(&mut self) -> Option<Line<'_>> {
        loop {
            if self.start >= self.buf.len() {
                // Alles ausgeliefert: hier ist kein Borrow aktiv, also darf
                // der Puffer zurueckgesetzt werden.
                self.buf.clear();
                self.start = 0;
                if self.discarding && !self.reported {
                    self.reported = true;
                    return Some(Line::TooLong);
                }
                return None;
            }
            let begin = self.start;
            match self.buf[begin..].iter().position(|&byte| byte == b'\n') {
                Some(offset) => {
                    let end = begin + offset;
                    self.start = end + 1;
                    if self.discarding {
                        // Zeilenende der verworfenen Zeile: Verwerfen beenden.
                        self.discarding = false;
                        self.reported = false;
                        continue;
                    }
                    if self.accept_next {
                        self.accept_next = false;
                        return Some(Line::Data(&self.buf[begin..end]));
                    }
                    if end - begin > self.max_line {
                        self.accept_next = true;
                        return Some(Line::TooLong);
                    }
                    return Some(Line::Data(&self.buf[begin..end]));
                }
                None => {
                    if self.discarding {
                        // Weiter verwerfen, ohne den Puffer wachsen zu lassen.
                        self.start = self.buf.len();
                        continue;
                    }
                    if self.buffered() > self.max_line {
                        self.start = self.buf.len();
                        self.discarding = true;
                        self.reported = false;
                        self.accept_next = true;
                        continue;
                    }
                    if !self.done {
                        return None;
                    }
                    // Letzte Zeile ohne abschliessendes '\n'.
                    self.start = self.buf.len();
                    return Some(Line::Data(&self.buf[begin..]));
                }
            }
        }
    }
}

impl Default for LineDecoder {
    fn default() -> LineDecoder {
        LineDecoder::new()
    }
}

impl fmt::Display for Line<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Line::Data(bytes) => write!(f, "{}", String::from_utf8_lossy(bytes)),
            Line::TooLong => f.write_str("<zu lange Zeile>"),
        }
    }
}
