//! Vertrag gegenueber dem Daemon `lapwing-desktop` und Robustheit des Decoders.
//!
//! Die Zeilen sind woertlich das, was `json.dumps(msg, sort_keys=True) + "\n"`
//! im Daemon erzeugt (inklusive Leerzeichen nach `:` und `,`).

use std::io::Write;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;

use thoughtloom_input::{
    default_socket_path, InputLink, InputMessage, Line, LineDecoder,
    StrokeMessage, UnknownMessage, SOCKET_NAME,
};

const STROKE_LINE: &[u8] = b"{\"t\": \"stroke\", \"keys\": [\"S-\", \"T-\"]}\n";

fn decode(line: &[u8]) -> InputMessage {
    InputMessage::decode_line(line).expect("Nachricht")
}


#[test]
fn stroke_line_from_daemon_decodes() {
    assert_eq!(
        decode(STROKE_LINE.strip_suffix(b"\n").unwrap()),
        InputMessage::Stroke(StrokeMessage {
            keys: vec!["S-".into(), "T-".into()]
        })
    );
}


#[test]
fn unknown_kind_is_passed_through() {
    // Platzhalter fuer eine kuenftige Daemon-Nachricht: der Typ ist bewusst
    // erfunden, damit kein echter Geraetetyp als Beispiel dient.
    let line = b"{\"t\": \"zukunft\", \"wert\": 42}";
    let message = decode(line);
    assert_eq!(message.kind(), "zukunft");
    let InputMessage::Unknown(UnknownMessage { kind, raw }) = &message else {
        panic!("kein unbekannter Typ: {message:?}");
    };
    assert_eq!(kind, "zukunft");
    assert_eq!(raw["wert"], 42);
    let actual: serde_json::Value = serde_json::from_str(&message.to_json()).expect("eigenes JSON");
    let expected: serde_json::Value =
        serde_json::from_str("{\"t\": \"zukunft\", \"wert\": 42}").expect("Daemon-JSON");
    assert_eq!(actual, expected);
}


#[test]
fn malformed_lines_are_errors_not_panics() {
    let broken: [&[u8]; 8] = [
        b"",
        b"{",
        b"nicht json",
        b"[]",
        b"42",
        b"{\"x\": 1}",
        b"{\"t\": \"stroke\"}",
        b"{\"t\": \"stroke\", \"keys\": [1]}",
    ];
    for line in broken {
        assert!(
            InputMessage::decode_line(line).is_err(),
            "haette Fehler sein muessen: {line:?}"
        );
    }
}

#[test]
fn json_round_trip_matches_daemon_output() {
    for line in [STROKE_LINE] {
        let text = std::str::from_utf8(line).expect("UTF-8").trim();
        let message = decode(text.as_bytes());
        let expected: serde_json::Value = serde_json::from_str(text).expect("Daemon-JSON");
        let actual: serde_json::Value =
            serde_json::from_str(&message.to_json()).expect("eigenes JSON");
        assert_eq!(actual, expected, "Rundlauf fuer {text:?}");
        assert_eq!(message.to_json_line(), format!("{}\n", message.to_json()));
    }
}

#[test]
fn decoder_handles_split_chunks() {
    let mut decoder = LineDecoder::new();
    decoder.push(b"{\"t\": \"str");
    assert!(decoder.next_line().is_none());
    decoder.push(b"oke\", \"keys\": []}\n{\"t\": \"unknown\",");
    let Some(Line::Data(first)) = decoder.next_line() else {
        panic!("erste Zeile fehlt");
    };
    assert_eq!(decode(first), InputMessage::Stroke(StrokeMessage::default()));
    decoder.push(b" \"x\": 1}\n");
    let Some(Line::Data(second)) = decoder.next_line() else {
        panic!("zweite Zeile fehlt");
    };
    assert_eq!(decode(second).kind(), "unknown");
    assert!(decoder.next_line().is_none());
}

#[test]
fn decoder_keeps_empty_lines_and_crlf() {
    let mut decoder = LineDecoder::new();
    decoder.push(b"\n{\"t\": \"stroke\", \"keys\": []}\r\n");
    assert_eq!(decoder.next_line(), Some(Line::Data(b"")));
    let Some(line) = decoder.next_line() else {
        panic!("Zeile fehlt");
    };
    assert_eq!(decode(line.trimmed().expect("Inhalt")).kind(), "stroke");
}

#[test]
fn decoder_yields_trailing_line_without_newline() {
    let mut decoder = LineDecoder::new();
    decoder.push(b"{\"t\": \"stroke\", \"keys\": []}");
    assert!(decoder.next_line().is_none());
    decoder.finish();
    let Some(line) = decoder.next_line() else {
        panic!("Abschlusszeile fehlt");
    };
    assert_eq!(decode(line.data().expect("Inhalt")).kind(), "stroke");
    assert!(decoder.next_line().is_none());
}

#[test]
fn decoder_reports_and_recovers_from_oversized_line() {
    let mut decoder = LineDecoder::with_max_line(16);
    decoder.push(b"{\"t\": \"stroke\", \"keys\": [\"S-\", \"T-\", \"K-\", \"P-\"]}\n");
    assert_eq!(decoder.next_line(), Some(Line::TooLong));
    decoder.push(STROKE_LINE);
    let Some(line) = decoder.next_line() else {
        panic!("Zeile nach Ueberlauf fehlt");
    };
    assert_eq!(decode(line.data().expect("Inhalt")).kind(), "stroke");
}

#[test]
fn decoder_drops_endless_line() {
    let mut decoder = LineDecoder::with_max_line(8);
    decoder.push(b"ohne-zeilenende");
    assert_eq!(decoder.next_line(), Some(Line::TooLong));
    // Der Rest bis zum Zeilenende gehoert zur verworfenen Zeile.
    decoder.push(b"-und-weiter\n");
    assert_eq!(decoder.next_line(), None);
    decoder.push(STROKE_LINE);
    let Some(line) = decoder.next_line() else {
        panic!("Zeile nach Ueberlauf fehlt");
    };
    assert_eq!(decode(line.data().expect("Inhalt")).kind(), "stroke");
}

#[test]
fn link_reads_messages_and_ends_on_eof() {
    let (client, mut daemon) = UnixStream::pair().expect("socketpair");
    let mut link = InputLink::from_stream(client);
    daemon.write_all(STROKE_LINE).expect("schreiben");
    daemon.write_all(STROKE_LINE).expect("schreiben");
    drop(daemon);

    assert_eq!(
        decode(STROKE_LINE.strip_suffix(b"\n").expect("Zeilenende")),
        link.next_message().unwrap().unwrap()
    );
    assert_eq!(link.next_message().unwrap().unwrap().kind(), "stroke");
    assert!(link.next_message().unwrap().is_none());
    assert_eq!(link.malformed_lines(), 0);
    assert_eq!(link.oversized_lines(), 0);
}

#[test]
fn link_skips_broken_lines_and_counts_them() {
    let (client, mut daemon) = UnixStream::pair().expect("socketpair");
    let mut link = InputLink::from_stream(client);
    daemon.write_all(b"{kaputt\n").expect("schreiben");
    daemon.write_all(b"\n").expect("schreiben");
    daemon.write_all(STROKE_LINE).expect("schreiben");

    assert_eq!(link.next_message().unwrap().unwrap().kind(), "stroke");
    assert_eq!(link.malformed_lines(), 1);
    assert_eq!(link.oversized_lines(), 0);
}

#[test]
fn iterator_stops_after_eof() {
    let (client, mut daemon) = UnixStream::pair().expect("socketpair");
    let link = InputLink::from_stream(client);
    daemon.write_all(STROKE_LINE).expect("schreiben");
    drop(daemon);

    let messages: Vec<_> = link.messages().collect();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].as_ref().unwrap().kind(), "stroke");
}

#[test]
fn link_connects_to_socket_path() {
    let path = std::env::temp_dir().join(format!("thoughtloom-input-test-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).expect("bind");
    let mut link = InputLink::connect_path(&path).expect("connect");
    let (mut daemon, _) = listener.accept().expect("accept");
    daemon.write_all(STROKE_LINE).expect("schreiben");
    assert_eq!(link.next_message().unwrap().unwrap().kind(), "stroke");
    drop(daemon);
    assert!(link.next_message().unwrap().is_none());
    drop(listener);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn socket_path_follows_xdg_runtime_dir() {
    let path = default_socket_path();
    assert!(path.ends_with(SOCKET_NAME));
    match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(dir) if !dir.is_empty() => {
            assert_eq!(path, Path::new(&dir).join(SOCKET_NAME));
        }
        _ => assert_eq!(path, Path::new("/tmp").join(SOCKET_NAME)),
    }
}
