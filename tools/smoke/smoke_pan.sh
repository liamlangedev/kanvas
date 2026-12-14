#!/usr/bin/env bash
# Headless-Smoke des Mittelklick-Pans: Druck mit der mittleren Taste, Zug,
# Loslassen verschiebt die Kamera — ohne Zoom, ohne Auswahlwirkung.
#
# Headless-Verfahren wie in smoke_lasso.sh (Xvfb + bspwm + lavapipe):
# Xvfb + bspwm (sonst kein Eingabefokus), lavapipe als Software-Vulkan,
# echte Mausereignisse per xdotool. Ohne Moduswechsel: der Mittelklick-Zug
# pannt in jedem Zeigermodus. Geprueft wird
#   1. der Fenstertitel (Zoom bleibt 1.00 — Mittelklick zoomt nicht) und
#   2. `views.config.last_pose` im Store nach dem sauberen Exit
#      (`App::shutdown` schreibt die Kamera).
#
# Geometrie (Kamera aus `views.config.last_pose` = 0/0/1.0, Fenster 1600x1000
# unter Xvfb = Massstab 1): Bildschirm = Welt + (800,500). Ein Zug von
# (400,300) nach (470,350) ist Delta (+70,+50) und damit Kameramitte
# (-70,-50) — der Inhalt folgt der Maus (`Camera::pan_pixels`).
set -u
ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)"
BIN="$ROOT/rust/target/debug/thoughtloom-render"
DISP="${DISPLAY:-:79}"
WORK=$(mktemp -d /tmp/thoughtloom-pan-XXXXXX)
STORE="$WORK/store.sqlite3"
LOG="$WORK/render.log"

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

# Store mit drei Zetteln und fester Startpose (Kamera 0/0, Zoom 1) — der
# Titel zeigt den Zoom, der Store die Kamera nach dem Exit.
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
c.execute("INSERT INTO views VALUES('v1','ws','canvas','{\"last_pose\": {\"x\": 0.0, \"y\": 0.0, \"z\": 1.0}}','2026-01-01T00:00:00',0)")
for oid, x in (("a", 0.0), ("b", -300.0), ("c", 600.0)):
    c.execute("INSERT INTO objects VALUES(?,?,?,?,?,?,0)",
              (oid, "ws", "note", f"Inhalt {oid}", "2026-01-01T00:00:00", "2026-01-01T00:00:00"))
    c.execute("INSERT INTO attributes VALUES(?,'role','statement','text')", (oid,))
    c.execute("INSERT INTO placements VALUES('v1',?,?,0.0,380.0,84.0,0,?,0)", (oid, x, x))
    c.execute("INSERT INTO search_fts(content,workspace,object_id) VALUES(?,'ws',?)", (f"Inhalt {oid}", oid))
c.commit(); c.close()
PY

DISPLAY=$DISP "$BIN" --store "$STORE" --workspace ws >"$LOG" 2>&1 &
RPID=$!

# Auf den ersten Frame warten (lavapipe ist langsam): Fenstertitel als Sonde.
for i in $(seq 1 120); do
  sleep 1
  WIN=$(DISPLAY=$DISP xdotool search --name "thoughtloom" 2>/dev/null | head -1)
  [ -n "$WIN" ] && break
done
sleep 6
echo "=== Fenstertitel vor dem Pan ==="
TITLE_BEFORE=$(DISPLAY=$DISP xdotool getwindowname "$WIN" 2>/dev/null)
echo "$TITLE_BEFORE"

# Mittelklick-Zug: Druck (2 = mittlere Taste), Bewegung, Loslassen.
DISPLAY=$DISP xdotool mousemove 400 300 2>/dev/null
sleep 1
DISPLAY=$DISP xdotool mousedown 2 2>/dev/null
sleep 1
DISPLAY=$DISP xdotool mousemove 435 325 2>/dev/null
sleep 1
DISPLAY=$DISP xdotool mousemove 470 350 2>/dev/null
sleep 1
DISPLAY=$DISP xdotool mouseup 2 2>/dev/null
sleep 3

TITLE=$(DISPLAY=$DISP xdotool getwindowname "$WIN" 2>/dev/null)
echo "=== Fenstertitel nach dem Pan ==="
echo "$TITLE"

# Sauberer Exit (Esc-Kette): erst danach schreibt `App::shutdown` die Kamera.
for i in 1 2 3 4; do
  DISPLAY=$DISP xdotool key --clearmodifiers Escape 2>/dev/null
  sleep 1
done
sleep 3
wait "$RPID" 2>/dev/null

echo "=== DB: views.config.last_pose nach dem Pan ==="
POSE=$(python3 - "$STORE" <<'PY'
import json, sqlite3, sys
c = sqlite3.connect(sys.argv[1])
config = json.loads(c.execute("SELECT config FROM views WHERE id='v1'").fetchone()[0])
pose = config.get("last_pose") or {}
print(pose.get("x"), pose.get("y"), pose.get("z"))
c.close()
PY
)
echo "last_pose: $POSE"

echo "=== Renderer-Log (Auszug) ==="
grep -iE "mutation|fehler|error|Szene:" "$LOG" | tail -10

echo "=== Ergebnis ==="
echo "$POSE" | python3 -c '
import sys
x, y, z = (float(v) for v in sys.stdin.read().split())
ok = True
if abs(x + 70.0) > 0.5 or abs(y + 50.0) > 0.5:
    print(f"FEHLER: Kamera nicht verschoben (erwartet -70/-50, war {x}/{y})"); ok = False
else:
    print(f"OK: Kamera verschoben auf {x}/{y} (Delta +70/+50)")
if abs(z - 1.0) > 1e-6:
    print(f"FEHLER: Zoom hat sich geaendert ({z}) — Mittelklick darf nicht zoomen"); ok = False
else:
    print("OK: Zoom bleibt 1.0")
sys.exit(0 if ok else 1)
'
STATUS=$?
echo "$TITLE" | grep -qE "Zoom 1.00|1\.00" || echo "Hinweis: Titel ohne Zoom 1.00: $TITLE"
echo "WORKDIR=$WORK"
exit "$STATUS"
