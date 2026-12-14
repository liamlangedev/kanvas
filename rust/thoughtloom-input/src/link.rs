//! Client des inputd-Links: UNIX-Socket, JSON-Zeilen, blockierendes Lesen.

use std::env;
use std::io::{self, Read};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

use crate::decoder::{Line, LineDecoder};
use crate::message::InputMessage;

/// Dateiname des Links (Socket-Pfad des Daemons `lapwing-desktop`).
pub const SOCKET_NAME: &str = "thoughtloom-input.sock";

/// Groesse eines Leseblocks beim Lesen des Sockets.
const READ_CHUNK: usize = 4096;

/// Socket-Verzeichnis wie im Daemon: `$XDG_RUNTIME_DIR`, sonst `/tmp`.
///
/// Ein gesetztes, aber leeres `XDG_RUNTIME_DIR` gilt als nicht gesetzt —
/// sonst landete der Socket im Arbeitsverzeichnis.
pub fn runtime_dir() -> PathBuf {
    match env::var_os("XDG_RUNTIME_DIR") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => PathBuf::from("/tmp"),
    }
}

/// Voller Pfad des inputd-Links.
pub fn default_socket_path() -> PathBuf {
    runtime_dir().join(SOCKET_NAME)
}

/// Verbindung zum inputd-Link.
///
/// Liest blockierend: [`InputLink::next_message`] kehrt zurueck, sobald eine
/// Nachricht da ist, und meldet `None`, wenn der Daemon die Verbindung
/// schliesst. Kaputte Zeilen werden uebersprungen und gezaehlt.
#[derive(Debug)]
pub struct InputLink {
    stream: UnixStream,
    lines: LineDecoder,
    malformed: u64,
    oversized: u64,
    eof: bool,
}

impl InputLink {
    /// Verbindet mit `$XDG_RUNTIME_DIR/thoughtloom-input.sock`.
    pub fn connect() -> io::Result<InputLink> {
        InputLink::connect_path(default_socket_path())
    }

    /// Verbindet mit einem bestimmten Socket.
    pub fn connect_path(path: impl AsRef<Path>) -> io::Result<InputLink> {
        Ok(InputLink::from_stream(UnixStream::connect(path.as_ref())?))
    }

    /// Meldet dem Daemon das eigene Fenster (`{"t":"hello","window":"0x…"}`).
    ///
    /// Damit ist der thoughtloom-Kontext eine Identitaet statt einer Heuristik
    /// ueber WM_CLASS oder Fenstertitel: der Daemon vergleicht die ID mit dem
    /// fokussierten Fenster. Der Daemon liest die Zeile nur, wenn sie sofort
    /// nach dem Verbinden kommt — deshalb hier, vor dem ersten Lesen.
    pub fn announce(&mut self, window: u64) -> io::Result<()> {
        use std::io::Write;
        let line = format!("{{\"t\":\"hello\",\"window\":\"0x{window:x}\"}}\n");
        self.stream.write_all(line.as_bytes())?;
        self.stream.flush()
    }

    /// Baut den Link auf eine bereits bestehende Verbindung.
    pub fn from_stream(stream: UnixStream) -> InputLink {
        InputLink {
            stream,
            lines: LineDecoder::new(),
            malformed: 0,
            oversized: 0,
            eof: false,
        }
    }

    /// Naechste Nachricht; `None` = Daemon hat geschlossen (EOF).
    ///
    /// Zeilen ohne gueltige Nachricht kosten nur einen Zaehler, nie einen
    /// Abbruch — ein unbekannter Nachrichtentyp kommt als
    /// [`InputMessage::Unknown`] an.
    pub fn next_message(&mut self) -> io::Result<Option<InputMessage>> {
        loop {
            if let Some(line) = self.lines.next_line() {
                if matches!(line, Line::TooLong) {
                    self.oversized += 1;
                    continue;
                }
                match line.trimmed() {
                    None => continue,
                    Some(bytes) => match InputMessage::decode_line(bytes) {
                        Ok(message) => return Ok(Some(message)),
                        Err(_) => {
                            self.malformed += 1;
                            continue;
                        }
                    },
                }
            }
            if self.eof {
                return Ok(None);
            }
            if !self.fill()? {
                self.eof = true;
                self.lines.finish();
            }
        }
    }

    /// Iterator ueber alle weiteren Nachrichten (blockiert am Socket).
    pub fn messages(self) -> Messages {
        Messages {
            link: self,
            done: false,
        }
    }

    /// Anzahl uebersprungener Zeilen ohne gueltige Nachricht.
    pub fn malformed_lines(&self) -> u64 {
        self.malformed
    }

    /// Anzahl verworfener Zeilen ueber dem Zeilenlimit.
    pub fn oversized_lines(&self) -> u64 {
        self.oversized
    }

    /// Verbindung zum Socket (z. B. fuer `set_read_timeout`).
    pub fn stream(&self) -> &UnixStream {
        &self.stream
    }

    /// Liest einen Block; `false` = Peer hat geschlossen.
    fn fill(&mut self) -> io::Result<bool> {
        let mut chunk = [0u8; READ_CHUNK];
        loop {
            match self.stream.read(&mut chunk) {
                Ok(0) => return Ok(false),
                Ok(read) => {
                    self.lines.push(&chunk[..read]);
                    return Ok(true);
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
    }
}

impl IntoIterator for InputLink {
    type Item = io::Result<InputMessage>;
    type IntoIter = Messages;

    fn into_iter(self) -> Messages {
        self.messages()
    }
}

/// Iterator von [`InputLink::messages`].
///
/// Nach EOF oder einem Lesefehler ist der Iterator erschoepft; ein Fehler wird
/// genau einmal geliefert.
#[derive(Debug)]
pub struct Messages {
    link: InputLink,
    done: bool,
}

impl Messages {
    /// Anzahl uebersprungener Zeilen ohne gueltige Nachricht.
    pub fn malformed_lines(&self) -> u64 {
        self.link.malformed_lines()
    }

    /// Anzahl verworfener Zeilen ueber dem Zeilenlimit.
    pub fn oversized_lines(&self) -> u64 {
        self.link.oversized_lines()
    }
}

impl Iterator for Messages {
    type Item = io::Result<InputMessage>;

    fn next(&mut self) -> Option<io::Result<InputMessage>> {
        if self.done {
            return None;
        }
        match self.link.next_message() {
            Ok(Some(message)) => Some(Ok(message)),
            Ok(None) => {
                self.done = true;
                None
            }
            Err(error) => {
                self.done = true;
                Some(Err(error))
            }
        }
    }
}
