#!/usr/bin/env bash
# Headless-Smoke der neuen kleinen 5: Steno-Chords -> echte Store-Mutationen.
#
# Headless-Verfahren wie in smoke_lasso.sh: Xvfb + bspwm (sonst
# kein Eingabefokus), lavapipe als Software-Vulkan, inputd-Socket als
# Produktionspfad. Der Writer schreibt erst beim sauberen Exit.
#
# Geprueft wird (Abschnitt A, ein Rendererlauf mit Chord "A"):
#   R: Renderer startet, Fenster erscheint, Titel nennt Raum + View.
#   I: inputd-Link verbunden (Titel + Stub-Log), Chord geht raus.
#   C: Der Chord wirkt (Titel enthaelt Editor nach dem Chord).
#   S: Store-Mutation landet auf der Platte (objects/placements/events,
#      neuer Zettel 'neu' neben dem alten 'alpha').
set -u
ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)"
BIN="$ROOT/rust/target/debug/thoughtloom-render"
DISP="${DISPLAY:-:77}"
WORK=$(mktemp -d /tmp/thoughtloom-smoke-XXXXXX)
STORE="$WORK/store.sqlite3"
SOCK="$WORK/input.sock"
LOG="$WORK/render.log"
# Chords als erstes Argument (Komma-getrennt, "+" verbindet die Tasten eines
# Strokes); Standard ist der Auto-Editor-Fall.
CHORDS="${1:-A}"

A_OK=1

RPID=""
BPID=""
XPID=""
SPID=""
WIN=""

cleanup() {
  [ -n "${RPID:-}" ] && kill "$RPID" 2>/dev/null
  [ -n "${BPID:-}" ] && kill "$BPID" 2>/dev/null
  [ -n "${XPID:-}" ] && kill "$XPID" 2>/dev/null
  [ -n "${SPID:-}" ] && kill "$SPID" 2>/dev/null
}
trap cleanup EXIT

export VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.x86_64.json
export LIBGL_ALWAYS_SOFTWARE=1

Xvfb "$DISP" -screen 0 1600x1000x24 >/dev/null 2>&1 &
XPID=$!
sleep 1
DISPLAY=$DISP bspwm -c /dev/null >/dev/null 2>&1 &
BPID=$!
sleep 1

# Store anlegen: leere DB, der Renderer migriert/scheitert nicht (--synthetic
# waere ohne Store; wir wollen echte Mutationen, also echten Store).
python3 - "$STORE" <<'PY'
import sqlite3, sys
c = sqlite3.connect(sys.argv[1])
c.execute("CREATE TABLE workspaces (id TEXT PRIMARY KEY, name TEXT NOT NULL, created TEXT NOT NULL)")
c.execute("CREATE TABLE views (id TEXT PRIMARY KEY, workspace TEXT NOT NULL, name TEXT NOT NULL, config TEXT NOT NULL, created TEXT NOT NULL, deleted INTEGER NOT NULL DEFAULT 0)")
c.execute("CREATE TABLE objects (id TEXT PRIMARY KEY, workspace TEXT NOT NULL, kind TEXT NOT NULL, content TEXT NOT NULL, created TEXT NOT NULL, updated TEXT NOT NULL, deleted INTEGER NOT NULL DEFAULT 0)")
c.execute("CREATE TABLE attributes (object_id TEXT NOT NULL, key TEXT NOT NULL, value TEXT NOT NULL, type TEXT NOT NULL, PRIMARY KEY(object_id,key))")
c.execute("CREATE TABLE placements (view_id TEXT NOT NULL, object_id TEXT NOT NULL, x REAL NOT NULL, y REAL NOT NULL, w REAL NOT NULL, h REAL NOT NULL, z INTEGER NOT NULL, ord REAL NOT NULL, collapsed INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(view_id,object_id))")
c.execute("CREATE TABLE relations (id TEXT PRIMARY KEY, workspace TEXT NOT NULL, source TEXT NOT NULL, predicate TEXT NOT NULL, target TEXT NOT NULL, created TEXT NOT NULL, deleted INTEGER NOT NULL DEFAULT 0, cascaded INTEGER NOT NULL DEFAULT 0)")
c.execute("CREATE TABLE view_edges (view_id TEXT NOT NULL, relation_id TEXT NOT NULL, style TEXT NOT NULL, PRIMARY KEY(view_id,relation_id))")
c.execute("PRAGMA user_version=6")
c.execute("CREATE TABLE events (id INTEGER PRIMARY KEY AUTOINCREMENT, workspace TEXT NOT NULL, action TEXT NOT NULL, payload TEXT NOT NULL, created TEXT NOT NULL)")
c.execute("CREATE VIRTUAL TABLE search_fts USING fts5(content, workspace, object_id UNINDEXED, tokenize='unicode61')")
c.execute("INSERT INTO workspaces VALUES('ws','Test','2026-01-01T00:00:00')")
c.execute("INSERT INTO views VALUES('v1','ws','canvas','{}','2026-01-01T00:00:00',0)")
c.execute("INSERT INTO objects VALUES('a','ws','note','alpha','2026-01-01T00:00:00','2026-01-01T00:00:00',0)")
c.execute("INSERT INTO attributes VALUES('a','role','statement','text')")
c.execute("INSERT INTO placements VALUES('v1','a',0.0,0.0,0.0,0.0,0,0.0,0)")
c.execute("INSERT INTO search_fts(content,workspace,object_id) VALUES('alpha','ws','a')")
c.commit(); c.close()
PY

# Workflow-Hook fuer den Live-Beweis: `on_role_changed` legt einen Zettel an,
# damit das Feuern in der DB sichtbar wird. Der aktive Name steht im Sidecar
# (`store.workflows.json` neben dem Store).
mkdir -p "$WORK/workflows"
cat > "$WORK/workflows/hook.rhai" <<'RHAI'
fn on_role_changed(event) {
    spawn_node("hook:" + event.old + "->" + event["new"], "statement", 0.0, 0.0);
}
RHAI
python3 - "$WORK" <<'PY'
import json, pathlib, sys
work = pathlib.Path(sys.argv[1])
(work / "store.workflows.json").write_text(json.dumps({"active": "hook", "items": {}}))
PY

# Chords aus dem Argument (Standard "A" = /steno-free, auto-Editor). Mit
# GO_FILE sendet der Stub erst, wenn der Runner die Auswahl gesetzt hat.
export STUB_GO="$WORK/go"
python3 "$ROOT/rust/target/smoke_stub.py" "$SOCK" "$CHORDS" >"$WORK/stub.log" 2>&1 &
SPID=$!
sleep 0.5

# Renderer starten, auf den ersten Frame warten (lavapipe ist langsam):
# Fenstertitel als Sonde. Setzt RPID und WIN.
start_render() {
  DISPLAY=$DISP "$BIN" --store "$1" --workspace ws --input-socket "$SOCK" >"$2" 2>&1 &
  RPID=$!
  WIN=""
  for _ in $(seq 1 120); do
    sleep 1
    WIN=$(DISPLAY=$DISP xdotool search --name "thoughtloom" 2>/dev/null | head -1)
    [ -n "$WIN" ] && break
  done
  sleep 6
}

win_title() {
  DISPLAY=$DISP xdotool getwindowname "$WIN" 2>/dev/null
}

focus_win() {
  DISPLAY=$DISP xdotool windowactivate --sync "$WIN" >/dev/null 2>&1
  sleep 1
}

# Sauberer Exit (Esc-Kette: Editor zu -> Auswahl weg -> App beendet ->
# Writer schreibt Mutationen + Events). Mit Kill-Fallback, falls Esc verhallt.
clean_exit() {
  for _ in 1 2 3 4; do
    DISPLAY=$DISP xdotool key --clearmodifiers Escape 2>/dev/null
    sleep 1
  done
  sleep 3
  for _ in $(seq 1 30); do
    kill -0 "$RPID" 2>/dev/null || break
    sleep 1
  done
  if kill -0 "$RPID" 2>/dev/null; then
    echo "Hinweis: Renderer reagiert nicht auf Esc, Kill-Fallback"
    kill "$RPID" 2>/dev/null
    sleep 2
    kill -9 "$RPID" 2>/dev/null
  fi
  wait "$RPID" 2>/dev/null
  RPID=""
}

start_render "$STORE" "$LOG"

TITLE0=""
if [ -z "$WIN" ]; then
  echo "FEHLER: R1: kein Renderer-Fenster gefunden"
  A_OK=0
else
  echo "OK: R1: Renderer-Fenster gefunden ($WIN)"
  TITLE0=$(win_title)
  echo "=== Fenstertitel ==="
  echo "$TITLE0"
  if echo "$TITLE0" | grep -q "Raum ws"; then
    echo "OK: R2: Titel enthaelt Raum ws"
  else
    echo "FEHLER: R2: Titel enthaelt nicht 'Raum ws': $TITLE0"
    A_OK=0
  fi
  if echo "$TITLE0" | grep -q "View canvas"; then
    echo "OK: R3: Titel enthaelt View canvas"
  else
    echo "FEHLER: R3: Titel enthaelt nicht 'View canvas': $TITLE0"
    A_OK=0
  fi
  if echo "$TITLE0" | grep -q "inputd-Socket"; then
    echo "OK: I1: Titel enthaelt inputd-Socket (Link verbunden)"
  else
    echo "FEHLER: I1: Titel enthaelt nicht 'inputd-Socket': $TITLE0"
    A_OK=0
  fi
fi

# Auswahl setzen (Maus geht headless; `Key::Character` nicht): auf die
# geseedete Node klicken, dann den Stub losschicken.
if [ -n "${SELECT_CLICK:-}" ]; then
  DISPLAY=$DISP xdotool mousemove 800 500 click 1 2>/dev/null
  sleep 2
fi
touch "$WORK/go"

# Chords abwarten (1,2 s Abstand im Stub) plus Nachlauf fuer den Workflow.
sleep 8
TITLE1=""
if [ -n "$WIN" ]; then
  TITLE1=$(win_title)
  echo "=== Titel nach Chords ==="
  echo "$TITLE1"
  if echo "$TITLE1" | grep -q "Editor"; then
    echo "OK: C1: Chord wirkt (Titel enthaelt Editor)"
  else
    echo "FEHLER: C1: Chord wirkt nicht (Titel ohne Editor): $TITLE1"
    A_OK=0
  fi
else
  echo "FEHLER: C1: kein Fenster, Chord-Wirkung nicht pruefbar"
  A_OK=0
fi

# Sauberer Exit: Escape-Kette (Editor zu -> Auswahl weg -> App beendet).
clean_exit
echo "=== Renderer-Log (Auszug) ==="
grep -iE "mutation|editor|raum|node|chord|fehler|error" "$LOG" | tail -25
echo "=== Stub-Log ==="
cat "$WORK/stub.log"
if grep -q "Renderer verbunden" "$WORK/stub.log" 2>/dev/null; then
  echo "OK: I2: Stub meldet Renderer verbunden"
else
  echo "FEHLER: I2: Stub meldet nicht 'Renderer verbunden'"
  A_OK=0
fi
if grep -q "gesendet" "$WORK/stub.log" 2>/dev/null; then
  echo "OK: I3: Stub hat den Chord gesendet"
else
  echo "FEHLER: I3: Stub-Log ohne 'gesendet' (Chord ging nicht raus)"
  A_OK=0
fi
echo "=== DB nach Exit ==="
python3 - "$STORE" <<'PY'
import sqlite3, sys
c = sqlite3.connect(sys.argv[1])
for t in ("objects","placements","events","relations","workspaces","views"):
    try:
        n = c.execute(f"SELECT COUNT(*) FROM {t}").fetchone()[0]
        print(f"{t}: {n}")
    except Exception as e:
        print(f"{t}: {e}")
print("objects:", c.execute("SELECT id,kind,content FROM objects").fetchall())
print("placements:", c.execute("SELECT view_id,object_id,x,y FROM placements").fetchall())
print("workspaces:", c.execute("SELECT id,name FROM workspaces").fetchall())
print("relations:", c.execute("SELECT source,predicate,target FROM relations").fetchall())
print("events:", c.execute("SELECT action FROM events ORDER BY id").fetchall())
c.close()
PY
if python3 - "$STORE" <<'PY'
import sqlite3, sys
c = sqlite3.connect(sys.argv[1])
n = c.execute("SELECT COUNT(*) FROM objects").fetchone()[0]
c.close()
sys.exit(0 if n == 2 else 1)
PY
then
  echo "OK: S1: objects = 2 (alter Zettel plus neuer)"
else
  echo "FEHLER: S1: objects != 2"
  A_OK=0
fi
if python3 - "$STORE" <<'PY'
import sqlite3, sys
c = sqlite3.connect(sys.argv[1])
n = c.execute("SELECT COUNT(*) FROM placements").fetchone()[0]
c.close()
sys.exit(0 if n == 2 else 1)
PY
then
  echo "OK: S2: placements = 2"
else
  echo "FEHLER: S2: placements != 2"
  A_OK=0
fi
if python3 - "$STORE" <<'PY'
import sqlite3, sys
c = sqlite3.connect(sys.argv[1])
actions = [r[0] for r in c.execute("SELECT action FROM events")]
c.close()
sys.exit(0 if ("object.create" in actions and "placement.set" in actions) else 1)
PY
then
  echo "OK: S3: events enthaelt object.create und placement.set"
else
  echo "FEHLER: S3: events ohne object.create/placement.set"
  A_OK=0
fi
if python3 - "$STORE" <<'PY'
import sqlite3, sys
c = sqlite3.connect(sys.argv[1])
n_neu = c.execute("SELECT COUNT(*) FROM objects WHERE content='neu'").fetchone()[0]
n_alpha = c.execute("SELECT COUNT(*) FROM objects WHERE content='alpha'").fetchone()[0]
c.close()
sys.exit(0 if (n_neu == 1 and n_alpha == 1) else 1)
PY
then
  echo "OK: S4: neuer Zettel 'neu' plus alter 'alpha' (je genau einer)"
else
  echo "FEHLER: S4: content-Verteilung falsch (erwartet je ein 'neu' und 'alpha')"
  A_OK=0
fi

echo "================================================================"
echo "=== FAZIT ==="
[ "$A_OK" -eq 1 ] && echo "A: OK" || echo "A: FEHLER"
echo "WORKDIR=$WORK"
if [ "$A_OK" -eq 1 ]; then echo "ALLE ABSCHNITTE OK"; exit 0; else echo "MIND. EIN ABSCHNITT FEHLER"; exit 1; fi
