#!/usr/bin/env bash
# Headless-Smoke der Kartei-Sets: `/set create` und `/set list` ueber die
# echte Command-Zeile.
#
# Verfahren wie smoke_runner.sh: Xvfb + bspwm (sonst kein Eingabefokus),
# lavapipe als Software-Vulkan. Getippt wird per xdotool (`/` oeffnet die
# Command-Zeile, dann der Befehl, dann Enter) — derselbe Weg wie im Betrieb.
#
# Wichtig: die Kartei-DB liegt laut `KarteiSession::open_default()` in
# `.thoughtloom-data/kartei.sqlite3` **relativ zum Arbeitsverzeichnis**. Der
# Renderer wird deshalb aus dem Temp-Verzeichnis gestartet, damit der Lauf
# nichts ins Repository schreibt; `--store` bekommt den absoluten Pfad.
set -u
ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)"
BIN="$ROOT/rust/target/debug/thoughtloom-render"
DISP="${DISPLAY:-:80}"
WORK=$(mktemp -d /tmp/thoughtloom-sets-XXXXXX)
STORE="$WORK/store.sqlite3"
KDIR="$WORK/.thoughtloom-data"
KDB="$KDIR/kartei.sqlite3"
LOG="$WORK/render.log"

RPID=""
BPID=""
XPID=""
WIN=""

cleanup() {
  [ -n "${RPID:-}" ] && kill "$RPID" 2>/dev/null
  [ -n "${BPID:-}" ] && kill "$BPID" 2>/dev/null
  [ -n "${XPID:-}" ] && kill "$XPID" 2>/dev/null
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

# Graph-Store mit einem Zettel (die Kartei braucht einen Raum, der existiert).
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

cd "$WORK" || exit 1
DISPLAY=$DISP "$BIN" --store "$STORE" --workspace ws >"$LOG" 2>&1 &
RPID=$!
WIN=""
for _ in $(seq 1 120); do
  sleep 1
  WIN=$(DISPLAY=$DISP xdotool search --name "thoughtloom" 2>/dev/null | head -1)
  [ -n "$WIN" ] && break
done
sleep 6

win_title() { DISPLAY=$DISP xdotool getwindowname "$WIN" 2>/dev/null; }

if [ -z "$WIN" ]; then
  echo "FEHLER: kein Renderer-Fenster gefunden"; exit 1
fi
DISPLAY=$DISP xdotool windowactivate --sync "$WIN" >/dev/null 2>&1
sleep 1

# `/set create BWL` tippen (Command-Zeile: Slash oeffnet, Enter fuehrt aus).
DISPLAY=$DISP xdotool key --clearmodifiers slash 2>/dev/null
sleep 1
DISPLAY=$DISP xdotool type --delay 60 'set create BWL' 2>/dev/null
sleep 1
TITLE_TYPED=$(win_title)
echo "=== Titel mit getipptem Befehl ==="
echo "$TITLE_TYPED"
DISPLAY=$DISP xdotool key --clearmodifiers Return 2>/dev/null
sleep 3
TITLE_CREATE=$(win_title)
echo "=== Titel nach /set create BWL ==="
echo "$TITLE_CREATE"

# `/set list` danach.
DISPLAY=$DISP xdotool key --clearmodifiers slash 2>/dev/null
sleep 1
DISPLAY=$DISP xdotool type --delay 60 'set list' 2>/dev/null
sleep 1
DISPLAY=$DISP xdotool key --clearmodifiers Return 2>/dev/null
sleep 3
TITLE_LIST=$(win_title)
echo "=== Titel nach /set list ==="
echo "$TITLE_LIST"

# `/set create` ohne Namen: sichtbare Ablehnung, kein zweites Set.
DISPLAY=$DISP xdotool key --clearmodifiers slash 2>/dev/null
sleep 1
DISPLAY=$DISP xdotool type --delay 60 'set create' 2>/dev/null
sleep 1
DISPLAY=$DISP xdotool key --clearmodifiers Return 2>/dev/null
sleep 3
TITLE_LEER=$(win_title)
echo "=== Titel nach /set create (ohne Namen) ==="
echo "$TITLE_LEER"

# Sauberer Exit (Esc-Kette).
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
  kill "$RPID" 2>/dev/null; sleep 2; kill -9 "$RPID" 2>/dev/null
fi
wait "$RPID" 2>/dev/null
RPID=""

echo "=== Kartei-DB: card_sets ==="
python3 - "$KDB" <<'PY'
import sqlite3, sys, os
path = sys.argv[1]
if not os.path.exists(path):
    print("FEHLT:", path)
    raise SystemExit(0)
c = sqlite3.connect(path)
rows = c.execute("SELECT id, workspace, name, deleted FROM card_sets").fetchall()
print("card_sets:", rows)
print("Karten:", c.execute("SELECT COUNT(*) FROM cards").fetchone()[0])
c.close()
PY

OK=1
if echo "$TITLE_TYPED" | grep -q "Befehl"; then
  echo "OK: T1: Command-Zeile offen, Befehl steht im Titel"
else
  echo "FEHLER: T1: Command-Zeile nicht offen: $TITLE_TYPED"; OK=0
fi
if echo "$TITLE_CREATE" | grep -q 'Set "BWL" angelegt und gewaehlt'; then
  echo "OK: T2: /set create legt an und waehlt das Set"
else
  echo "FEHLER: T2: keine Anlege-Meldung: $TITLE_CREATE"; OK=0
fi
if echo "$TITLE_LIST" | grep -q "BWL (0 Karten)"; then
  echo "OK: T3: /set list nennt das Set mit Kartenzahl"
else
  echo "FEHLER: T3: /set list nennt das Set nicht: $TITLE_LIST"; OK=0
fi
if echo "$TITLE_LEER" | grep -q "braucht einen Namen"; then
  echo "OK: T4: /set create ohne Namen ist eine sichtbare Ablehnung"
else
  echo "FEHLER: T4: keine Ablehnung ohne Namen: $TITLE_LEER"; OK=0
fi
if python3 - "$KDB" <<'PY'
import sqlite3, sys, os
path = sys.argv[1]
if not os.path.exists(path):
    sys.exit(1)
c = sqlite3.connect(path)
rows = c.execute("SELECT workspace, name, deleted FROM card_sets WHERE deleted=0").fetchall()
c.close()
sys.exit(0 if rows == [("ws", "BWL", 0)] else 1)
PY
then
  echo "OK: S1: genau ein lebendes Set 'BWL' im Raum ws in der Lern-DB"
else
  echo "FEHLER: S1: card_sets enthaelt nicht genau das erwartete Set"; OK=0
fi

echo "================================================================"
echo "=== FAZIT ==="
[ "$OK" -eq 1 ] && echo "KARTEI-SETS OK" || echo "KARTEI-SETS FEHLER"
echo "WORKDIR=$WORK"
[ "$OK" -eq 1 ] && exit 0 || exit 1
