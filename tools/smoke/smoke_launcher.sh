#!/usr/bin/env bash
# Vertrag des Wrappers `./thoughtloom`: er funktioniert aus JEDEM
# Arbeitsverzeichnis und benutzt dabei den Store der Repo-Wurzel.
#
# Warum das ein eigener Test ist: der Renderer loest seinen Standard-Store
# relativ zum CWD auf (`DEFAULT_DB_REL_PATH = .thoughtloom-data/store.sqlite3`,
# `Database::open_default`); `Database::open` legt eine fehlende Datei NICHT
# an, sondern bricht mit `Store nicht gefunden` ab. Ein Wrapper, der nach
# `rust/` wechselt, startet deshalb nicht mehr aus Rofi, `sxhkd` oder einem
# fremden Terminal — und aus Rofi unsichtbar, weil dessen Start stdout und
# stderr verwirft.
#
# Geprueft wird ohne Fenster (`--list-workspaces` beendet vor dem
# GPU-/Fensterstart), also ohne Xvfb. `cargo run` baut den aktuellen
# Quellstand: ist er warm, laeuft der Test in unter einer Sekunde.
set -u
ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)"
WORK=$(mktemp -d /tmp/thoughtloom-launcher-XXXXXX)
trap 'rm -rf "$WORK"' EXIT

OK=1
pruef() { # $1 = Name, $2 = Bedingung (0 = gut), $3 = Detail
  if [ "$2" -eq 0 ]; then
    echo "OK: $1"
  else
    echo "FEHLER: $1 — $3"; OK=0
  fi
}

# 1) Aus dem Systemverzeichnis heraus aufrufen (wie ein Starter, der kein
#    Arbeitsverzeichnis setzt).
AUSGABE=$(cd / && "$ROOT/thoughtloom" --list-workspaces 2>&1)
RC=$?
pruef "L1: Wrapper laeuft aus / (rc=0)" "$([ "$RC" -eq 0 ] && echo 0 || echo 1)" "rc=$RC, Ausgabe: $AUSGABE"

# 2) Der Store der **Repo-Wurzel** wird benutzt, nicht `rust/.thoughtloom-data`.
case "$AUSGABE" in
  *"Raeume in .thoughtloom-data/store.sqlite3"*) rc=0 ;;
  *) rc=1 ;;
esac
pruef "L2: Store der Repo-Wurzel (nicht rust/.thoughtloom-data)" "$rc" "$AUSGABE"

# 3) Die Fehlermeldung des kaputten Zustands darf nicht auftreten.
case "$AUSGABE" in
  *"Store nicht gefunden"*) rc=1 ;;
  *) rc=0 ;;
esac
pruef "L3: kein 'Store nicht gefunden'" "$rc" "$AUSGABE"

# 4) Es entsteht kein Streu-Store neben dem Crate.
[ -e "$ROOT/rust/.thoughtloom-data" ] && { echo "FEHLER: L4: rust/.thoughtloom-data existiert"; OK=0; } \
  || echo "OK: L4: kein rust/.thoughtloom-data"

# 5) Ein zweites Arbeitsverzeichnis (verschachtelt) aendert nichts.
AUSGABE2=$(cd "$ROOT/rust" && "$ROOT/thoughtloom" --list-workspaces 2>&1)
case "$AUSGABE2" in
  *"Store nicht gefunden"*) rc=1 ;;
  *) rc=0 ;;
esac
pruef "L5: Wrapper auch aus rust/ heraus" "$rc" "$AUSGABE2"

# 6) Der Raum, in dem der Desktop-Eintrag landet, hat eine Canvas-View —
#    sonst startet er mit einer leeren Szene und ohne Store-Provenienz.
AUSGABE3=$(cd / && "$ROOT/thoughtloom" --list-views --workspace test 2>&1)
case "$AUSGABE3" in
  *canvas*) rc=0 ;;
  *) rc=1 ;;
esac
pruef "L6: Raum test hat eine canvas-View" "$rc" "$AUSGABE3"

# 7) Der Desktop-Eintrag zeigt auf genau diesen Wrapper. Wandert das Repo,
#    startet ihn niemand mehr — und Rofi zeigt die Ursache nicht an.
ENTRY="$HOME/.local/share/applications/thoughtloom.desktop"
if [ -f "$ENTRY" ]; then
  EXEC=$(grep -h '^Exec=' "$ENTRY")
  case "$EXEC" in
    *"$ROOT"*thoughtloom*) rc=0 ;;
    *) rc=1 ;;
  esac
  pruef "L7: thoughtloom.desktop startet den Wrapper in $ROOT" "$rc" "$EXEC"
else
  echo "Hinweis: L7 uebersprungen — $ENTRY fehlt (kein Desktop-Eintrag installiert)"
fi

echo "================================================================"
echo "=== FAZIT ==="
[ "$OK" -eq 1 ] && echo "LAUNCHER OK" || echo "LAUNCHER FEHLER"
[ "$OK" -eq 1 ] && exit 0 || exit 1
