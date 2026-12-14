#!/usr/bin/env bash
# Headless-Smoke des Notiz-Puffers: Kopieren, Einfuegen, Ausschneiden.
#
# Verfolgt den ganzen Weg wie der Betrieb: echte Maus-Klicks auf der Canvas
# (Auswahl), Steno-Chords ueber den inputd-Link (Kopieren/Einfuegen), danach
# die Tastenbelegung per xdotool (Ctrl+X/Ctrl+V) und ein sauberer Exit, der
# die aufgelaufenen Mutationen ueber den StoreWriter schreibt.
#
# Headless-Verfahren wie smoke_lasso.sh: Xvfb + bspwm (sonst kein
# Eingabefokus), lavapipe als Software-Vulkan, Fenstertitel als Sonde.
#
# Geometrie: Kamera aus `views.config.last_pose` = 0/0/1.0, Fenster 1600x1000
# unter Xvfb = Massstab 1 -> Bildschirm = Welt + (800,500). Drei Zettel
# (380x84) bei Welt (0,0), (600,0), (1200,0) liegen auf 800..1180 /
# 1400..1780 in x, alle bei y 500..584.
#
# Auswahl ist {a, b}; die Kante b->c zeigt nach AUSSEN und darf nicht
# mitkommen. Geprueft wird:
#   P1/P2: Auswahl steht (Titel "2 gewaehlt").
#   P3:    Steno -F+-S (Kopieren) + -F+-Z (Einfuegen) -> Titel nennt
#          "2 Zettel eingefuegt, 1 Kante(n)".
#   P4:    Ctrl+X (Ausschneiden) -> Titel nennt "Ausschneiden: 2 Zettel im
#          Puffer"; Ctrl+V danach wieder "2 Zettel eingefuegt" (Tastenbelegung).
#   S1-S4: Nach dem sauberen Exit stehen die neuen Objekte, Platzierungen,
#          die innere Kante und die Verwerfungen in der DB.
set -u
ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)"
BIN="$ROOT/rust/target/debug/thoughtloom-render"
DISP="${DISPLAY:-:79}"
WORK=$(mktemp -d /tmp/thoughtloom-clip-XXXXXX)
STORE="$WORK/store.sqlite3"
SOCK="$WORK/input.sock"
LOG="$WORK/render.log"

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

# Store mit drei Zetteln, zwei Kanten und fester Startpose. Die Kante b->c
# liegt ausserhalb der Auswahl {a, b} — nur die Kante a->b ist "innerhalb".
python3 - "$STORE" <<'PY'
import json, sqlite3, sys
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
pose = json.dumps({"last_pose": {"center": {"x": 0.0, "y": 0.0}, "zoom": 1.0}})
c.execute("INSERT INTO workspaces VALUES('ws','Test','2026-01-01T00:00:00')")
c.execute("INSERT INTO views VALUES('v1','ws','canvas',?,'2026-01-01T00:00:00',0)", (pose,))
for oid, text, x in (("a", "alpha", 0.0), ("b", "beta", 600.0), ("c", "gamma", 1200.0)):
    c.execute("INSERT INTO objects VALUES(?,?,?,?,?,?,0)", (oid, "ws", "note", text, "2026-01-01T00:00:00", "2026-01-01T00:00:00"))
    c.execute("INSERT INTO attributes VALUES(?,'role','statement','text')", (oid,))
    c.execute("INSERT INTO placements VALUES('v1',?,?,0.0,0.0,0.0,0,0.0,0)", (oid, x))
    c.execute("INSERT INTO search_fts(content,workspace,object_id) VALUES(?,?,?)", (text, "ws", oid))
c.execute("INSERT INTO relations VALUES('r1','ws','a','sys:causes','b','2026-01-01T00:00:00',0,0)")
c.execute("INSERT INTO relations VALUES('r2','ws','b','sys:causes','c','2026-01-01T00:00:00',0,0)")
c.execute("INSERT INTO view_edges VALUES('v1','r1','{}')")
c.execute("INSERT INTO view_edges VALUES('v1','r2','{}')")
c.commit(); c.close()
PY

# Steno-Stub: erst Kopieren (-F+-S), dann Einfuegen (-F+-Z). Er wartet auf
# das Go-File, damit der Runner vorher die Auswahl setzen kann.
export STUB_GO="$WORK/go"
python3 "$ROOT/rust/target/smoke_stub.py" "$SOCK" "-F+-S,-F+-Z" >"$WORK/stub.log" 2>&1 &
SPID=$!
sleep 0.5

DISPLAY=$DISP "$BIN" --store "$STORE" --workspace ws --input-socket "$SOCK" >"$LOG" 2>&1 &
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
echo "=== Fenstertitel vor der Auswahl ==="
win_title

# Auswahl {a, b}: Klick auf a, dann Ctrl-Klick auf b (Ctrl schaltet den
# zweiten Zettel zur Auswahl dazu).
DISPLAY=$DISP xdotool windowactivate --sync "$WIN" >/dev/null 2>&1
sleep 1
DISPLAY=$DISP xdotool mousemove 900 540 2>/dev/null
sleep 1
DISPLAY=$DISP xdotool click 1 2>/dev/null
sleep 2
DISPLAY=$DISP xdotool keydown ctrl 2>/dev/null
sleep 1
DISPLAY=$DISP xdotool mousemove 1500 540 2>/dev/null
sleep 1
DISPLAY=$DISP xdotool click 1 2>/dev/null
sleep 1
DISPLAY=$DISP xdotool keyup ctrl 2>/dev/null
sleep 2
TITLE_SEL=$(win_title)
echo "=== Fenstertitel nach der Auswahl ==="
echo "$TITLE_SEL"

# Jetzt die Steno-Chords losschicken.
touch "$WORK/go"
sleep 8
TITLE_CLIP=$(win_title)
echo "=== Fenstertitel nach -F+-S und -F+-Z (Steno) ==="
echo "$TITLE_CLIP"

# Tastenbelegung: die eingefuegten Zettel sind ausgewaehlt -> Ctrl+X
# schneidet sie aus, Ctrl+V fuegt sie wieder ein.
DISPLAY=$DISP xdotool key --clearmodifiers ctrl+x 2>/dev/null
sleep 3
TITLE_CUT=$(win_title)
echo "=== Fenstertitel nach Ctrl+X ==="
echo "$TITLE_CUT"
DISPLAY=$DISP xdotool key --clearmodifiers ctrl+v 2>/dev/null
sleep 3
TITLE_PASTE=$(win_title)
echo "=== Fenstertitel nach Ctrl+V ==="
echo "$TITLE_PASTE"

# Sauberer Exit (Esc-Kette: Auswahl weg -> App schliesst -> Writer schreibt).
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

echo "=== Renderer-Log (Auszug) ==="
grep -iE "mutation|schreibt|fehler|error|Frames" "$LOG" | tail -10
echo "=== Stub-Log ==="
cat "$WORK/stub.log"
echo "=== DB nach dem Exit ==="
python3 - "$STORE" <<'PY'
import sqlite3, sys
c = sqlite3.connect(sys.argv[1])
print("objects (live,deleted):",
      c.execute("SELECT COUNT(*) FROM objects WHERE deleted=0").fetchone()[0],
      c.execute("SELECT COUNT(*) FROM objects WHERE deleted=1").fetchone()[0])
print("placements live:", c.execute(
    "SELECT COUNT(*) FROM placements p JOIN objects o ON o.id=p.object_id WHERE o.deleted=0").fetchone()[0])
print("relations (live,deleted):",
      c.execute("SELECT COUNT(*) FROM relations WHERE deleted=0").fetchone()[0],
      c.execute("SELECT COUNT(*) FROM relations WHERE deleted=1").fetchone()[0])
print("inhalte:", sorted(r[0] for r in c.execute(
    "SELECT content FROM objects WHERE deleted=0")))
print("kanten:", c.execute(
    "SELECT source,predicate,target,deleted FROM relations").fetchall())
print("events:", c.execute("SELECT action, COUNT(*) FROM events GROUP BY action").fetchall())
c.close()
PY

OK=1
if echo "$TITLE_SEL" | grep -q "2 gewaehlt"; then
  echo "OK: P1/P2: Auswahl {a, b} steht"
else
  echo "FEHLER: P1/P2: Auswahl nicht gesetzt: $TITLE_SEL"; OK=0
fi
if echo "$TITLE_CLIP" | grep -q "2 Zettel eingefuegt, 1 Kante"; then
  echo "OK: P3: Steno-Kopieren/Einfuegen (2 Zettel, nur die innere Kante)"
else
  echo "FEHLER: P3: Titel ohne Einfuege-Meldung: $TITLE_CLIP"; OK=0
fi
if echo "$TITLE_CUT" | grep -q "Ausschneiden: 2 Zettel im Puffer"; then
  echo "OK: P4: Ctrl+X schneidet aus und fuellt den Puffer"
else
  echo "FEHLER: P4: Ctrl+X ohne Ausschneide-Meldung: $TITLE_CUT"; OK=0
fi
if echo "$TITLE_PASTE" | grep -q "2 Zettel eingefuegt"; then
  echo "OK: P5: Ctrl+V fuegt wieder ein"
else
  echo "FEHLER: P5: Ctrl+V ohne Einfuege-Meldung: $TITLE_PASTE"; OK=0
fi
if python3 - "$STORE" <<'PY'
import sqlite3, sys
c = sqlite3.connect(sys.argv[1])
live = c.execute("SELECT COUNT(*) FROM objects WHERE deleted=0").fetchone()[0]
dead = c.execute("SELECT COUNT(*) FROM objects WHERE deleted=1").fetchone()[0]
c.close()
sys.exit(0 if (live, dead) == (5, 2) else 1)
PY
then
  echo "OK: S1: 5 lebende Objekte (a,b,c + zwei Kopien), 2 verworfen (Ctrl+X)"
else
  echo "FEHLER: S1: Objektzahlen passen nicht (erwartet live=5, deleted=2)"; OK=0
fi
if python3 - "$STORE" <<'PY'
import sqlite3, sys
c = sqlite3.connect(sys.argv[1])
rows = c.execute("SELECT source,predicate,target,deleted FROM relations").fetchall()
c.close()
live = [r for r in rows if r[3] == 0]
# Genau die Kopie der inneren Kante a->b lebt zusaetzlich; b->c blieb aussen vor.
sys.exit(0 if len(live) == 3 and len(rows) == 4 else 1)
PY
then
  echo "OK: S2: 3 lebende Kanten (r1, r2, Kopie von r1) — b->c kam nicht mit"
else
  echo "FEHLER: S2: Kantenzahl passt nicht (erwartet 4 Zeilen, 3 lebend)"; OK=0
fi
if python3 - "$STORE" <<'PY'
import sqlite3, sys
c = sqlite3.connect(sys.argv[1])
live = sorted(r[0] for r in c.execute("SELECT content FROM objects WHERE deleted=0"))
c.close()
sys.exit(0 if live == ["alpha", "alpha", "beta", "beta", "gamma"] else 1)
PY
then
  echo "OK: S3: Inhalte der Kopien stimmen (alpha/beta doppelt, gamma einmal)"
else
  echo "FEHLER: S3: Inhalte passen nicht"; OK=0
fi
if grep -q "Mutation(en) geschrieben" "$LOG"; then
  echo "OK: S4: Writer hat den Puffer beim Beenden geschrieben"
else
  echo "FEHLER: S4: keine Writer-Zeile im Log"; OK=0
fi

echo "================================================================"
echo "=== FAZIT ==="
[ "$OK" -eq 1 ] && echo "NOTIZ-PUFFER OK" || echo "NOTIZ-PUFFER FEHLER"
echo "WORKDIR=$WORK"
[ "$OK" -eq 1 ] && exit 0 || exit 1
