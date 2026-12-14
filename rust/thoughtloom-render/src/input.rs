//! Eingabe aus dem inputd-Link: UNIX-Socket -> Renderzustand.
//!
//! Der Daemon `lapwing-desktop` schickt JSON-Zeilen ueber
//! `$XDG_RUNTIME_DIR/thoughtloom-input.sock`; Wire-Format und Decoder kommen aus
//! `thoughtloom-input`. Dieses Modul verbindet den Link, liest ihn in einem
//! eigenen Thread und weckt den Eventloop per winit-[`EventLoopProxy`] mit
//! [`InputWake`] — der dirty-getriebene Loop schlaeft weiter auf
//! `ControlFlow::Wait`, es gibt **keine** Pollschleife.
//!
//! # Nachrichten und Ereignisse
//!
//! Der Link liefert [`InputMessage`]s: Steno-Chords gehen in den
//! Chord-Dispatcher. [`InputWake`] traegt keine Nachricht — die holt der
//! Eventloop aus der [`InputSession`].
//!
//! # Thread und Lebensdauer
//!
//! Der Thread haelt den `Sender`, der Renderer die [`InputSession`] mit dem
//! Empfaenger. Er verbindet **selbst und dauerhaft**: fehlt der Socket beim
//! Start oder startet der Daemon neu (`Restart=always`), wartet er mit Backoff
//! ([`RETRY_DELAY_MIN`], verdoppelt bis [`RETRY_DELAY_MAX`]) und verbindet
//! erneut — der Renderer braucht keinen Neustart. Gemeldet wird nur ein echter
//! Zustandswechsel, im Leerlauf weckt also nichts den Eventloop. Der Thread
//! endet allein, wenn der Renderer weg ist: schlaegt `Sender::send` fehl
//! (Empfaenger gedroppt) oder ist der Eventloop weg, ist der Leser fertig —
//! EOF und Lesefehler beenden ihn nicht mehr.
//!
//! # Verbindungsaufbau
//!
//! Der Aufbau laeuft im Thread, nie im Eventloop. Einen Connect-Timeout kennt
//! `UnixStream` fuer AF_UNIX nicht; ein fehlender oder toter Pfad kostet hier
//! aber keine Wartezeit (ENOENT bzw. ECONNREFUSED kommen sofort), und der
//! Daemon nimmt in seiner Accept-Schleife dauerhaft an (`lapwing-desktop`),
//! sein Backlog laeuft also nicht voll. Ein harter Timeout kostete `libc` als
//! neue Abhaengigkeit — bewusst nicht genommen.

use std::error::Error;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread;
use std::time::Duration;

use thoughtloom_input::{InputLink, InputMessage};
use winit::event_loop::EventLoopProxy;

/// Erste Wartezeit zwischen zwei Verbindungsversuchen.
const RETRY_DELAY_MIN: Duration = Duration::from_millis(250);

/// Obergrenze der Wartezeit zwischen zwei Verbindungsversuchen.
const RETRY_DELAY_MAX: Duration = Duration::from_secs(5);

/// Wach-Token fuer den Eventloop.
///
/// Traegt bewusst keine Nachricht: der `UserEvent` weckt den Loop nur, die
/// Nachrichten holt er ueber [`InputSession::next_message`] aus dem Kanal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputWake;

/// Verbindet den Renderer mit dem inputd-Link und startet den Leserthread.
///
/// Kehrt sofort zurueck; verbunden und gelesen wird im Thread. Fehlt der
/// Socket gerade, ist das kein Fehler: der Thread wartet mit Backoff und
/// verbindet spaeter — bis dahin zeigt [`InputSession::status_line`] "wartet
/// auf den Daemon". `Err` gibt es nur, wenn der Thread nicht startet.
pub fn connect(path: &Path, wake: EventLoopProxy<InputWake>) -> Result<InputSession, InputFailure> {
    spawn(path, None, move || wake.send_event(InputWake).is_ok())
}

/// Wie [`connect`], meldet dem Daemon aber die eigene Fenster-ID.
///
/// Ohne diese Meldung muesste der Daemon raten, ob thoughtloom den Fokus hat
/// (WM_CLASS, Fenstertitel). Mit ihr vergleicht er die ID mit dem
/// fokussierten Fenster — eine Identitaet, keine Heuristik.
pub fn connect_for_window(
    path: &Path,
    window: u64,
    wake: EventLoopProxy<InputWake>,
) -> Result<InputSession, InputFailure> {
    spawn(path, Some(window), move || wake.send_event(InputWake).is_ok())
}

/// Gemeinsamer Aufbau der Sitzung: startet den Leserthread auf `path`.
///
/// `wake` weckt im Betrieb den Eventloop ueber den Proxy und liefert `false`,
/// sobald der Loop weg ist; im Test steht dafuer ein Zaehler. Getrennt von
/// [`connect`], weil ein `EventLoopProxy` nur mit Eventloop entsteht — ohne
/// diese Naht waere der Leser nur mit Fenster pruefbar.
fn spawn(
    path: &Path,
    window: Option<u64>,
    wake: impl Fn() -> bool + Send + 'static,
) -> Result<InputSession, InputFailure> {
    let (sender, receiver) = mpsc::channel();
    let socket = path.to_path_buf();
    thread::Builder::new()
        .name("inputd-link".to_string())
        .spawn(move || read_loop(socket, window, &sender, &wake))
        .map_err(|error| InputFailure {
            path: path.to_path_buf(),
            error,
        })
        .map(|_thread| InputSession {
            receiver,
            path: path.to_path_buf(),
            end: None,
            end_reported: false,
            // Der Startzustand ist "wartend": der erste Frame zeigt ihn schon,
            // der erste gemeldete Wechsel ist damit der erste sichtbare.
            state: LinkState::Waiting { last_error: None },
            state_reported: true,
        })
}

/// Warum der Leserthread des inputd-Links nicht startet.
#[derive(Debug)]
pub struct InputFailure {
    path: PathBuf,
    error: io::Error,
}

impl InputFailure {
    /// Statustext fuer den Fenstertitel.
    pub fn status_line(&self) -> String {
        format!(
            "inputd-Socket {} — Leserthread startet nicht: {}",
            self.path.display(),
            self.error
        )
    }
}

impl fmt::Display for InputFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.status_line())
    }
}

impl Error for InputFailure {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&self.error)
    }
}

/// Laufender Leser des inputd-Links.
///
/// Haelt den Kanal zum Thread und den Pfad; der Thread selbst ist geloest und
/// verbindet und liest selbststaendig weiter ([`connect`]). Er endet nur, wenn
/// diese Sitzung wegfaellt.
#[derive(Debug)]
pub struct InputSession {
    receiver: Receiver<Payload>,
    path: PathBuf,
    /// Ende des Lesers, sobald bekannt — bleibt fuer den Statustext stehen.
    end: Option<ReaderEnd>,
    /// `true`, sobald das Ende einmal gemeldet wurde (Status wurde gesetzt).
    end_reported: bool,
    /// Zuletzt gemeldeter Zustand des Links (verbunden/wartend/getrennt).
    state: LinkState,
    /// `true`, sobald der Startzustand gemeldet wurde.
    state_reported: bool,
}

impl InputSession {
    /// Naechste Nachricht aus dem Kanal; `None`, wenn gerade nichts anliegt.
    ///
    /// Blockiert nie: der Aufrufer wird ueber [`InputWake`] geweckt.
    /// Zustandsmeldungen ([`Payload::State`]) sind keine Nachrichten: sie
    /// landen in [`InputSession::status_line`] und werden hier uebersprungen.
    pub fn next_message(&mut self) -> Option<InputMessage> {
        loop {
            match self.receiver.try_recv() {
                Ok(Payload::Message(message)) => return Some(message),
                Ok(Payload::State(state)) => {
                    self.state = state;
                    self.state_reported = false;
                }
                Ok(Payload::End(end)) => {
                    self.end = Some(end);
                    return None;
                }
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => {
                    // Ohne Abschlussmeldung ist der Kanal weg — der Thread hat
                    // sich verabschiedet oder ist gestorben. Der Zustand bleibt
                    // stehen.
                    self.end.get_or_insert(ReaderEnd::Lost);
                    return None;
                }
            }
        }
    }

    /// Meldet einmalig einen sichtbaren Zustandswechsel des Links.
    ///
    /// `true` heisst: [`InputSession::status_line`] ist ein anderer Text als
    /// zuletzt — der Aufrufer soll ihn setzen. Der Leser meldet nur echte
    /// Wechsel, im Leerlauf steht hier also nichts an.
    pub fn take_state_change(&mut self) -> bool {
        if self.state_reported {
            return false;
        }
        self.state_reported = true;
        true
    }

    /// Meldet einmalig, dass der Leser geendet hat (Kanal weg, Thread weg).
    ///
    /// Der Zustand selbst bleibt in [`InputSession::status_line`] erhalten.
    pub fn take_end(&mut self) -> bool {
        if self.end.is_some() && !self.end_reported {
            self.end_reported = true;
            true
        } else {
            false
        }
    }

    /// Pfad des verbundenen Sockets.
    fn path(&self) -> &Path {
        &self.path
    }

    /// Statustext fuer den Fenstertitel: Pfad und Zustand des Links.
    pub fn status_line(&self) -> String {
        let path = self.path().display();
        match (&self.end, &self.state) {
            // Der Leser ist weg: das bleibt stehen.
            (Some(end), _) => format!("inputd-Socket {path} — {end}"),
            (None, LinkState::Connected) => format!("inputd-Socket {path} — verbunden"),
            (None, LinkState::Waiting { last_error }) => match last_error {
                Some(error) => format!("inputd-Socket {path} — wartet auf den Daemon: {error}"),
                None => format!("inputd-Socket {path} — wartet auf den Daemon"),
            },
            (None, LinkState::Dropped(end)) => {
                format!("inputd-Socket {path} — {end} — neuer Verbindungsversuch")
            }
        }
    }
}

/// Was der Leserthread liefert.
#[derive(Debug)]
enum Payload {
    /// Eine dekodierte Nachricht.
    Message(InputMessage),
    /// Zustand des Links (verbunden, wartend, getrennt) — kein Ende.
    State(LinkState),
    /// Ende des Lesers; danach kommt nichts mehr.
    End(ReaderEnd),
}

/// Sichtbarer Zustand des inputd-Links ([`InputSession::status_line`]).
#[derive(Debug)]
enum LinkState {
    /// Keine Verbindung; der Thread versucht es weiter.
    Waiting { last_error: Option<String> },
    /// Verbunden, wird gelesen.
    Connected,
    /// Verbindung war da und ist weg; der Thread verbindet erneut.
    Dropped(ReaderEnd),
}

/// Warum die Verbindung geendet hat.
#[derive(Debug)]
enum ReaderEnd {
    /// Der Daemon hat die Verbindung geschlossen (EOF).
    Closed(LineStats),
    /// Lesefehler; der Link ist danach erschoepft.
    Failed { error: io::Error, lines: LineStats },
    /// Der Leser endet ohne Abschlussmeldung (Kanal weg, Thread weg).
    Lost,
}

impl fmt::Display for ReaderEnd {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReaderEnd::Closed(lines) => write!(f, "getrennt{}", lines.describe()),
            ReaderEnd::Failed { error, lines } => {
                write!(f, "Lesefehler: {error}{}", lines.describe())
            }
            ReaderEnd::Lost => f.write_str("Leser beendet ohne Abschlussmeldung"),
        }
    }
}

/// Bilanz der uebersprungenen Zeilen beim Ende des Lesers.
#[derive(Debug, Clone, Copy, Default)]
struct LineStats {
    /// Zeilen ohne gueltige Nachricht.
    malformed: u64,
    /// Zeilen ueber dem Zeilenlimit.
    oversized: u64,
}

impl LineStats {
    /// Kurzform fuer den Statustext; leere Bilanz bleibt leer.
    fn describe(&self) -> String {
        let mut parts = Vec::new();
        if self.malformed > 0 {
            parts.push(format!("{} unlesbare Zeilen", self.malformed));
        }
        if self.oversized > 0 {
            parts.push(format!("{} zu lange Zeilen", self.oversized));
        }
        if parts.is_empty() {
            String::new()
        } else {
            format!(" ({})", parts.join(", "))
        }
    }
}

/// Threadkoerper: verbindet, liest und verbindet nach EOF/Fehler erneut.
///
/// `wake` weckt den Eventloop (`false` = Eventloop weg). Geweckt wird nur bei
/// einer Nachricht oder einem echten Zustandswechsel, dazwischen schlaeft der
/// Thread in `thread::sleep`. Er endet allein, wenn der Renderer weg ist:
/// Kanal gedroppt (`Sender::send` schlaegt fehl) oder Eventloop weg.
fn read_loop(path: PathBuf, window: Option<u64>, sender: &Sender<Payload>, wake: &impl Fn() -> bool) {
    let mut delay = RETRY_DELAY_MIN;
    // Letzter gemeldeter Verbindungsfehler: derselbe Text weckt nicht erneut.
    let mut reported_wait: Option<String> = None;

    loop {
        let link = match InputLink::connect_path(&path).and_then(|mut link| {
            if let Some(window) = window {
                link.announce(window)?;
            }
            Ok(link)
        }) {
            Ok(link) => {
                delay = RETRY_DELAY_MIN;
                reported_wait = None;
                link
            }
            Err(error) => {
                let text = error.to_string();
                if reported_wait.as_deref() != Some(text.as_str()) {
                    let state = LinkState::Waiting {
                        last_error: Some(text.clone()),
                    };
                    if !notify(sender, wake, Payload::State(state)) {
                        return;
                    }
                    reported_wait = Some(text);
                }
                thread::sleep(delay);
                delay = next_delay(delay);
                continue;
            }
        };

        if !notify(sender, wake, Payload::State(LinkState::Connected)) {
            return;
        }

        match read_round(link, sender, wake) {
            Round::Dropped(end) => {
                // `link` ist mit der Runde gefallen: das Socket ist zu, bevor
                // neu verbunden wird.
                if !notify(sender, wake, Payload::State(LinkState::Dropped(end))) {
                    return;
                }
                thread::sleep(delay);
                delay = next_delay(delay);
            }
            Round::Gone(end) => {
                // Letzte Meldung, bestenfalls: bei gedropptem Empfaenger kommt
                // sie nicht mehr an — der Thread endet hier in jedem Fall.
                notify(sender, wake, Payload::End(end));
                return;
            }
        }
    }
}

/// Ausgang einer Leserunde.
#[derive(Debug)]
enum Round {
    /// Die Verbindung ist weg (EOF oder Lesefehler); es wird neu verbunden.
    Dropped(ReaderEnd),
    /// Der Renderer ist weg (Kanal oder Eventloop).
    Gone(ReaderEnd),
}

/// Liest, bis die Verbindung endet oder der Renderer weg ist.
///
/// `link` gehoert der Runde: mit dem Rueckgabewert ist das Socket geschlossen
/// (`UnixStream` schliesst beim Drop), bevor neu verbunden wird — es bleibt
/// keine Verbindung liegen.
fn read_round(mut link: InputLink, sender: &Sender<Payload>, wake: &impl Fn() -> bool) -> Round {
    loop {
        match link.next_message() {
            Ok(Some(message)) => {
                if !notify(sender, wake, Payload::Message(message)) {
                    return Round::Gone(ReaderEnd::Lost);
                }
            }
            Ok(None) => return Round::Dropped(ReaderEnd::Closed(line_stats(&link))),
            Err(error) => {
                return Round::Dropped(ReaderEnd::Failed {
                    error,
                    lines: line_stats(&link),
                })
            }
        }
    }
}

/// Naechste Wartezeit: verdoppeln bis [`RETRY_DELAY_MAX`].
fn next_delay(delay: Duration) -> Duration {
    (delay * 2).min(RETRY_DELAY_MAX)
}

/// Legt `payload` in den Kanal und weckt danach den Eventloop.
///
/// Die Reihenfolge ist Absicht: der Loop findet die Meldung vor, wenn er
/// aufwacht. `false` heisst: der Renderer ist weg — Kanal oder Eventloop.
fn notify(sender: &Sender<Payload>, wake: &impl Fn() -> bool, payload: Payload) -> bool {
    sender.send(payload).is_ok() && wake()
}

/// Fehlzeilen-Bilanz des Links.
fn line_stats(link: &InputLink) -> LineStats {
    LineStats {
        malformed: link.malformed_lines(),
        oversized: link.oversized_lines(),
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::os::unix::net::UnixListener;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Instant;

    const STROKE_LINE: &[u8] = b"{\"t\": \"stroke\", \"keys\": [\"S-\", \"T-\"]}\n";

    /// Obergrenze fuers Warten im Test; der Link probiert alle 250 ms bis 5 s.
    const TIMEOUT: Duration = Duration::from_secs(10);

    fn temp_socket(tag: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "thoughtloom-render-input-{}-{tag}.sock",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        path
    }

    /// Sitzung ohne Eventloop: `spawn` ist die Naht, ein `EventLoopProxy`
    /// waere hier nur mit Fenster zu haben.
    fn session(path: &Path) -> InputSession {
        spawn(path, None, || true).expect("Leserthread")
    }

    /// Wartet, bis der Status `needle` enthaelt (Nachrichten werden dabei
    /// verworfen, hier zaehlt nur der Linkzustand).
    fn wait_line(session: &mut InputSession, needle: &str) -> String {
        let deadline = Instant::now() + TIMEOUT;
        while Instant::now() < deadline {
            let _ = session.next_message();
            let line = session.status_line();
            if line.contains(needle) {
                return line;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("Status ohne '{needle}': {}", session.status_line());
    }

    /// Wartet auf die naechste Nachricht; `None` bei Timeout.
    fn wait_message(session: &mut InputSession) -> Option<InputMessage> {
        let deadline = Instant::now() + TIMEOUT;
        while Instant::now() < deadline {
            if let Some(message) = session.next_message() {
                return Some(message);
            }
            thread::sleep(Duration::from_millis(10));
        }
        None
    }


    /// Der Kern: der Daemon startet erst nach dem Renderer.
    #[test]
    fn link_finds_server_that_starts_later() {
        let path = temp_socket("late");
        let mut session = session(&path);

        // Ohne Socket wartet der Link — kein Ende, kein Fehlschlag.
        assert!(
            session.status_line().contains("wartet auf den Daemon"),
            "{}",
            session.status_line()
        );
        let line = wait_line(&mut session, "wartet auf den Daemon:");
        assert!(line.contains("os error"), "kein Verbindungsfehler im Text: {line}");

        // Erst jetzt bindet der "Daemon" den Socket.
        let listener = UnixListener::bind(&path).expect("bind");
        wait_line(&mut session, " — verbunden");

        // Der Link hat sich gemeldet, `accept` kommt also ohne Warten zurueck.
        let (mut daemon, _) = listener.accept().expect("accept");
        daemon.write_all(STROKE_LINE).expect("schreiben");
        match wait_message(&mut session) {
            Some(InputMessage::Stroke(stroke)) => assert_eq!(stroke.keys, ["S-", "T-"]),
            other => panic!("kein Stroke: {other:?}"),
        }

        drop(daemon);
        drop(listener);
        let _ = std::fs::remove_file(&path);
    }

    /// Der Daemon startet neu: EOF ist kein Ende, der Link verbindet erneut.
    #[test]
    fn link_reconnects_after_daemon_restart() {
        let path = temp_socket("restart");
        let listener = UnixListener::bind(&path).expect("bind");
        let mut session = session(&path);
        wait_line(&mut session, " — verbunden");

        // Erste Verbindung: eine Nachricht, dann schliesst der Daemon.
        let (mut daemon, _) = listener.accept().expect("accept");
        daemon.write_all(STROKE_LINE).expect("schreiben");
        match wait_message(&mut session) {
            Some(InputMessage::Stroke(stroke)) => assert_eq!(stroke.keys, ["S-", "T-"]),
            other => panic!("kein Stroke: {other:?}"),
        }
        drop(daemon);
        drop(listener);
        let _ = std::fs::remove_file(&path);

        // Der Link lebt weiter und meldet den Bruch als Zwischenstand.
        let line = wait_line(&mut session, "neuer Verbindungsversuch");
        assert!(line.contains("getrennt"), "{line}");

        // Zweite Verbindung: der neu gestartete Daemon liefert wieder.
        let listener = UnixListener::bind(&path).expect("bind");
        wait_line(&mut session, " — verbunden");
        let (mut daemon, _) = listener.accept().expect("accept");
        daemon.write_all(STROKE_LINE).expect("schreiben");
        match wait_message(&mut session) {
            Some(InputMessage::Stroke(stroke)) => assert_eq!(stroke.keys, ["S-", "T-"]),
            other => panic!("kein Stroke: {other:?}"),
        }

        drop(daemon);
        drop(listener);
        let _ = std::fs::remove_file(&path);
    }

    /// Socket-Datei ohne Empfaenger (Daemon abgestuerzt): kein Haengebleiben,
    /// der Fehler steht im Status.
    #[test]
    fn stale_socket_file_waits_instead_of_hanging() {
        let path = temp_socket("stale");
        let listener = UnixListener::bind(&path).expect("bind");
        drop(listener);
        let mut session = session(&path);

        let line = wait_line(&mut session, "wartet auf den Daemon:");
        assert!(line.contains("os error"), "{line}");
        let _ = std::fs::remove_file(&path);
    }

    /// Der Backoff waechst und bleibt gedeckelt.
    #[test]
    fn retry_delay_doubles_and_caps() {
        assert_eq!(next_delay(RETRY_DELAY_MIN), Duration::from_millis(500));
        assert_eq!(next_delay(Duration::from_secs(4)), RETRY_DELAY_MAX);
        assert_eq!(next_delay(RETRY_DELAY_MAX), RETRY_DELAY_MAX);
    }

    /// Im Leerlauf weckt der Link den Eventloop nicht: derselbe Fehler wird
    /// genau einmal gemeldet, danach wird nur noch geschlafen und probiert.
    #[test]
    fn idle_link_does_not_wake_the_eventloop() {
        let path = temp_socket("idle");
        let count = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&count);
        let mut session = spawn(&path, None, move || {
            counter.fetch_add(1, Ordering::SeqCst);
            true
        })
        .expect("Leserthread");

        wait_line(&mut session, "wartet auf den Daemon:");
        let first = count.load(Ordering::SeqCst);
        assert_eq!(first, 1, "erster Fehlversuch weckt genau einmal");

        // Mehrere weitere Fehlversuche, alle mit demselben Text.
        thread::sleep(Duration::from_millis(1500));
        let _ = session.next_message();
        assert_eq!(count.load(Ordering::SeqCst), first, "Leerlauf weckt doch");
    }

}
