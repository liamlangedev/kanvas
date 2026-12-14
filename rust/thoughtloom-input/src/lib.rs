//! Eingabe-Vertrag von thoughtloom.
//!
//! Ein Weg, ein Modell: der **inputd-Link** ([`InputLink`]). Der Daemon
//! `lapwing-desktop` besitzt das Steno-Device exklusiv und schickt Strokes als
//! JSON-Zeilen ueber `$XDG_RUNTIME_DIR/thoughtloom-input.sock`. Das ist der Pfad,
//! den die App benutzt.
//!
//! Die Bibliothek braucht weder UI noch Threads: [`InputLink::next_message`]
//! liest blockierend, der Aufrufer entscheidet, wo er wartet.
//!
//! ```
//! use thoughtloom_input::{InputMessage, Line, LineDecoder, StrokeMessage};
//!
//! let mut decoder = LineDecoder::new();
//! decoder.push(b"{\"t\": \"stroke\", \"keys\": [\"S-\", \"T-\"]}\n");
//! match decoder.next_line() {
//!     Some(Line::Data(line)) => assert_eq!(
//!         InputMessage::decode_line(line).expect("Nachricht"),
//!         InputMessage::Stroke(StrokeMessage { keys: vec!["S-".into(), "T-".into()] }),
//!     ),
//!     other => panic!("keine Zeile: {other:?}"),
//! }
//! ```

#![deny(unsafe_op_in_unsafe_fn)]

mod decoder;
mod link;
mod message;

pub use decoder::{Line, LineDecoder};
pub use link::{default_socket_path, runtime_dir, InputLink, Messages, SOCKET_NAME};
pub use message::{DecodeError, InputMessage, StrokeMessage, UnknownMessage};
