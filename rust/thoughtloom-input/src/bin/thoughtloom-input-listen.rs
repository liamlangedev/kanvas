//! `thoughtloom-input-listen` — zeigt die Nachrichten des inputd-Links.

use std::env;
use std::ffi::OsString;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use thoughtloom_input::{default_socket_path, InputLink};

const USAGE: &str = "\
thoughtloom-input-listen — Eingabenachrichten des inputd-Daemons anzeigen

Aufruf: thoughtloom-input-listen [OPTIONEN]

Optionen:
  -s, --socket PFAD  Socket statt $XDG_RUNTIME_DIR/thoughtloom-input.sock
  -c, --count N      nach N Nachrichten beenden
      --stats        uebersprungene Zeilen am Ende auf stderr melden
  -h, --help         diese Hilfe

Gibt je Nachricht eine JSON-Zeile auf stdout aus und endet mit 0, sobald der
Daemon die Verbindung schliesst (EOF).";

#[derive(Debug, Default)]
struct Args {
    socket: Option<PathBuf>,
    count: Option<u64>,
    stats: bool,
    help: bool,
}

fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Args, String> {
    let mut parsed = Args::default();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("-h" | "--help") => parsed.help = true,
            Some("-s" | "--socket") => {
                let value = args.next().ok_or_else(|| missing(&arg, "einen Pfad"))?;
                parsed.socket = Some(PathBuf::from(value));
            }
            Some("-c" | "--count") => {
                let value = args.next().ok_or_else(|| missing(&arg, "eine Zahl"))?;
                let count = value
                    .to_str()
                    .and_then(|value| value.parse::<u64>().ok())
                    .ok_or_else(|| format!("{}: keine Zahl", value.to_string_lossy()))?;
                parsed.count = Some(count);
            }
            Some("--stats") => parsed.stats = true,
            _ => return Err(format!("unbekannte Option: {}", arg.to_string_lossy())),
        }
    }
    Ok(parsed)
}

fn missing(option: &OsString, what: &str) -> String {
    format!("{} braucht {}", option.to_string_lossy(), what)
}

fn main() -> ExitCode {
    let args = match parse(env::args_os().skip(1)) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("thoughtloom-input-listen: {message}");
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    if args.help {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }

    let path = args.socket.unwrap_or_else(default_socket_path);
    let mut link = match InputLink::connect_path(&path) {
        Ok(link) => link,
        Err(error) => {
            eprintln!(
                "thoughtloom-input-listen: {} nicht verbunden: {error}",
                path.display()
            );
            eprintln!("Laeuft der Daemon?  lapwing-desktop starten");
            return ExitCode::FAILURE;
        }
    };
    eprintln!("verbunden: {}", path.display());

    let stdout = io::stdout();
    let mut out = stdout.lock();
    let mut seen: u64 = 0;
    loop {
        match link.next_message() {
            Ok(Some(message)) => {
                if writeln!(out, "{}", message.to_json()).is_err() {
                    // stdout zugemacht (z. B. `| head -1`): sauber aufhoeren.
                    break;
                }
                seen += 1;
                if args.count.is_some_and(|limit| seen >= limit) {
                    break;
                }
            }
            // Daemon hat geschlossen: regulaeres Ende.
            Ok(None) => break,
            Err(error) => {
                let _ = out.flush();
                eprintln!("thoughtloom-input-listen: Lesefehler: {error}");
                return ExitCode::FAILURE;
            }
        }
    }
    let _ = out.flush();

    if args.stats {
        eprintln!(
            "{seen} Nachrichten, {} uebersprungene Zeilen, {} zu lange Zeilen",
            link.malformed_lines(),
            link.oversized_lines()
        );
    }
    ExitCode::SUCCESS
}
