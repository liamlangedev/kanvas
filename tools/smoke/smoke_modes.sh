#!/usr/bin/env bash
# Headless-Smoke der zwei Zeigermodi (Auswaehlen/Box) des linken Knopfs.
#
# Verfahren wie in smoke_lasso.sh: Xvfb + bspwm (sonst kein Eingabefokus),
# lavapipe als Software-Vulkan, echte Maus-/Tastaturereignisse per xdotool.
# Geprueft wird der Fenstertitel (traegt dauerhaft "Zeiger: <Modus>" plus
# "N gewaehlt" aus `Scene::selection_count`) plus der Store nach dem sauberen
# Exit (`placements` fuer Zettelzuege, `views.config.last_pose` fuer Pan —
# beides schreibt erst `App::shutdown`; die Auswahl schreibt der Klick bzw.
# `finish_lasso` dagegen sofort, `Esc` (Auswahl aufheben) nicht).
#
# Geometrie (Kamera aus `views.config.last_pose` = 0/0/1.0, Fenster 1600x1000
# unter Xvfb = Massstab 1): Bildschirm = Welt + (800,500). Drei Zettel
# (380x84) bei Welt (0,0), (-300,0), (600,0) liegen damit auf
# 800..1180 / 500..880 / 1400..1780 in x, 500..584 in y.
#
# Abschnitte (je ein frischer Store, ein Rendererlauf):
#   A) Vorgabe Auswaehlen: Titel nennt den Modus (A1), Zug auf Zettel
#      bewegt ihn (A2, placements von Zettel a aendern sich), Zug auf
#      freier Flaeche schiebt die Kamera (+70/+50 -> Pose -70/-50,
#      Zoom 1.0, A3), Klick ohne Bewegung auf freier Flaeche (unter der
#      3-px-Klickschwelle) hebt die Auswahl auf (A4, selection ist null).
#   B) `M` -> Box: Zug ueber Zettel bewegt nichts, waehlt aber (>=1, B2);
#      nochmal `M` -> zurueck auf Auswaehlen (B3, kein dritter Modus mehr).
set -u
ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)"
BIN="$ROOT/rust/target/debug/thoughtloom-render"
DISP="${DISPLAY:-:77}"
WORK=$(mktemp -d /tmp/thoughtloom-modes-XXXXXX)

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

# Store-Fixture wie smoke_lasso.sh / smoke_pan.sh: drei Zettel bei Welt
# x=0/-300/+600, Kamera 0/0 Zoom 1.
make_store() {
  python3 - "$1" <<'PY'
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
}

placements_dump() {
  python3 - "$1" <<'PY'
import sqlite3, sys
c = sqlite3.connect(sys.argv[1])
for row in c.execute("SELECT object_id,x,y FROM placements ORDER BY object_id"):
    print(f"{row[0]} {row[1]} {row[2]}")
c.close()
PY
}

selection_dump() {
  python3 - "$1" <<'PY'
import json, sqlite3, sys
c = sqlite3.connect(sys.argv[1])
config = json.loads(c.execute("SELECT config FROM views WHERE id='v1'").fetchone()[0])
print(json.dumps(config.get("selection"), sort_keys=True))
c.close()
PY
}

# Renderer starten, auf den ersten Frame warten (lavapipe ist langsam):
# Fenstertitel als Sonde. Setzt RPID und WIN.
start_render() {
  DISPLAY=$DISP "$BIN" --store "$1" --workspace ws >"$2" 2>&1 &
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

press_m() {
  focus_win
  DISPLAY=$DISP xdotool key --clearmodifiers m 2>/dev/null
  sleep 3
}

# Links-Zug mit zwei Zwischenstationen (wie die Vorlagen): Druck, bewegen,
# bewegen, loslassen.
left_drag() {
  DISPLAY=$DISP xdotool mousemove "$1" "$2" 2>/dev/null
  sleep 1
  DISPLAY=$DISP xdotool mousedown 1 2>/dev/null
  sleep 1
  DISPLAY=$DISP xdotool mousemove "$3" "$4" 2>/dev/null
  sleep 1
  DISPLAY=$DISP xdotool mousemove "$5" "$6" 2>/dev/null
  sleep 1
  DISPLAY=$DISP xdotool mouseup 1 2>/dev/null
  sleep 3
}

# Klick ohne Bewegung (Druck + Loslassen an derselben Stelle, unter der
# 3-px-Klickschwelle): hebt im Auswahl-Modus die Auswahl auf. Dieselben
# sleeps wie `left_drag`, damit der Renderer jeden Schritt sieht.
left_click() {
  DISPLAY=$DISP xdotool mousemove "$1" "$2" 2>/dev/null
  sleep 1
  DISPLAY=$DISP xdotool mousedown 1 2>/dev/null
  sleep 1
  DISPLAY=$DISP xdotool mouseup 1 2>/dev/null
  sleep 3
}

# Sauberer Exit (Esc-Kette: ggf. Auswahl weg -> App beendet -> Writer
# schreibt placements + Kamera). Mit Kill-Fallback, falls Esc verhallt.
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

A_OK=1
B_OK=1

echo "================================================================"
echo "Abschnitt A: Vorgabe = Auswaehlen"
echo "================================================================"
STORE_A="$WORK/a.sqlite3"
LOG_A="$WORK/a.log"
make_store "$STORE_A"
PL_A_BEFORE=$(placements_dump "$STORE_A")
echo "--- placements vor A ---"
echo "$PL_A_BEFORE"
start_render "$STORE_A" "$LOG_A"
if [ -z "$WIN" ]; then
  echo "FEHLER: A: kein Renderer-Fenster gefunden"
  A_OK=0
else
  TITLE_A0=$(win_title)
  echo "--- Titel vor dem Zug (A) ---"
  echo "$TITLE_A0"
  if echo "$TITLE_A0" | grep -q "Zeiger: Auswaehlen"; then
    echo "OK: A1: Vorgabe ist Auswaehlen"
  else
    echo "FEHLER: A1: Titel enthaelt nicht 'Zeiger: Auswaehlen': $TITLE_A0"
    A_OK=0
  fi
  # Zug AUF Zettel a (Bildschirm 900,540 = Welt 100,40, mitten auf a):
  # Delta (+50,+30). Der Druck waehlt a zugleich aus (Vorbedingung fuer A4).
  focus_win
  left_drag 900 540 925 555 950 570
  TITLE_A2=$(win_title)
  echo "--- Titel nach dem Zettelzug (A) ---"
  echo "$TITLE_A2"
  N_A2=$(echo "$TITLE_A2" | grep -oE "[0-9]+ gewaehlt" | head -1 | cut -d' ' -f1)
  if [ -n "${N_A2:-}" ] && [ "$N_A2" -ge 1 ]; then
    echo "OK: A4vor: Zettelzug waehlt $N_A2 Zettel (>=1, Vorbedingung)"
  else
    echo "FEHLER: A4vor: nach dem Zettelzug ist nichts gewaehlt (Titel: $TITLE_A2)"
    A_OK=0
  fi
  # Zug auf FREIER Flaeche (400,300 -> 470,350) = Welt (-400,-200)..(-330,-150):
  # trifft keinen Zettel, schiebt also die Kamera (Delta +70/+50).
  focus_win
  left_drag 400 300 435 325 470 350
  TITLE_A3=$(win_title)
  echo "--- Titel nach dem Kamera-Zug (A) ---"
  echo "$TITLE_A3"
  # Klick ohne Bewegung auf freier Flaeche (200,200: auch nach dem
  # Kamera-Zug noch frei): hebt die Auswahl auf.
  focus_win
  left_click 200 200
  TITLE_A4=$(win_title)
  echo "--- Titel nach dem Klick (A) ---"
  echo "$TITLE_A4"
  N_A4=$(echo "$TITLE_A4" | grep -oE "[0-9]+ gewaehlt" | head -1 | cut -d' ' -f1)
  if [ -n "${N_A4:-}" ] && [ "$N_A4" -eq 0 ]; then
    echo "OK: A4a: Klick hebt die Auswahl auf (0 gewaehlt)"
  else
    echo "FEHLER: A4a: Klick hebt die Auswahl nicht auf (Titel: $TITLE_A4)"
    A_OK=0
  fi
fi
clean_exit
echo "--- placements nach A ---"
PL_A_AFTER=$(placements_dump "$STORE_A")
echo "$PL_A_AFTER"
XA_BEFORE=$(echo "$PL_A_BEFORE" | awk '$1=="a"{print $2}')
XA_AFTER=$(echo "$PL_A_AFTER" | awk '$1=="a"{print $2}')
if python3 - "$XA_BEFORE" "$XA_AFTER" <<'PY'
import sys
before, after = float(sys.argv[1]), float(sys.argv[2])
sys.exit(0 if abs(after - before) > 1e-9 else 1)
PY
then
  echo "OK: A2: Zettel a verschoben (x $XA_BEFORE -> $XA_AFTER)"
else
  echo "FEHLER: A2: Zettel a nicht verschoben (x vorher/nachher: $XA_BEFORE/$XA_AFTER)"
  A_OK=0
fi
echo "--- DB nach A (Kamera + Auswahl) ---"
POSE_A=$(python3 - "$STORE_A" <<'PY'
import json, sqlite3, sys
c = sqlite3.connect(sys.argv[1])
config = json.loads(c.execute("SELECT config FROM views WHERE id='v1'").fetchone()[0])
pose = config.get("last_pose") or {}
print(pose.get("x"), pose.get("y"), pose.get("z"))
c.close()
PY
)
echo "last_pose: $POSE_A"
echo "$POSE_A" | python3 -c '
import sys
x, y, z = (float(v) for v in sys.stdin.read().split())
ok = True
if abs(x + 70.0) > 0.5 or abs(y + 50.0) > 0.5:
    print(f"FEHLER: A3: Kamera nicht verschoben (erwartet -70/-50, war {x}/{y})"); ok = False
else:
    print(f"OK: A3: Kamera verschoben auf {x}/{y} (Delta +70/+50)")
if abs(z - 1.0) > 1e-6:
    print(f"FEHLER: A3: Zoom hat sich geaendert ({z})"); ok = False
else:
    print("OK: A3: Zoom bleibt 1.0")
sys.exit(0 if ok else 1)
'
[ $? -eq 0 ] || A_OK=0
SEL_A_AFTER=$(selection_dump "$STORE_A")
if [ "$SEL_A_AFTER" = "null" ]; then
  echo "OK: A4b: Auswahl aufgehoben (selection=$SEL_A_AFTER)"
else
  echo "FEHLER: A4b: Auswahl nicht aufgehoben (selection=$SEL_A_AFTER)"
  A_OK=0
fi

echo "================================================================"
echo "Abschnitt B: M -> Box, danach M -> Auswaehlen"
echo "================================================================"
STORE_B="$WORK/b.sqlite3"
LOG_B="$WORK/b.log"
make_store "$STORE_B"
PL_B_BEFORE=$(placements_dump "$STORE_B")
start_render "$STORE_B" "$LOG_B"
if [ -z "$WIN" ]; then
  echo "FEHLER: B: kein Renderer-Fenster gefunden"
  B_OK=0
else
  press_m
  TITLE_B0=$(win_title)
  echo "--- Titel nach einmal M (B) ---"
  echo "$TITLE_B0"
  if echo "$TITLE_B0" | grep -q "Zeiger: Box"; then
    echo "OK: B1: einmal M schaltet auf Box"
  else
    echo "FEHLER: B1: Titel enthaelt nicht 'Zeiger: Box': $TITLE_B0"
    B_OK=0
  fi
  # Zug UEBER Zettel a (900,540 -> 1000,600): im Box-Modus ein
  # Auswahl-Rechteck (Welt 100,40..200,100 schneidet a), kein Zettelzug.
  focus_win
  left_drag 900 540 950 570 1000 600
  TITLE_B1=$(win_title)
  echo "--- Titel nach dem Box-Zug (B) ---"
  echo "$TITLE_B1"
  N_B=$(echo "$TITLE_B1" | grep -oE "[0-9]+ gewaehlt" | head -1 | cut -d' ' -f1)
  if [ -n "${N_B:-}" ] && [ "$N_B" -ge 1 ]; then
    echo "OK: B2: Box-Zug waehlt $N_B Zettel (>=1)"
  else
    echo "FEHLER: B2: Box-Zug waehlt nichts (Titel: $TITLE_B1)"
    B_OK=0
  fi
  press_m
  TITLE_B2=$(win_title)
  echo "--- Titel nach zweimal M (B) ---"
  echo "$TITLE_B2"
  if echo "$TITLE_B2" | grep -q "Zeiger: Auswaehlen"; then
    echo "OK: B3: zweimal M schaltet zurueck auf Auswaehlen (kein dritter Modus)"
  else
    echo "FEHLER: B3: Titel enthaelt nicht 'Zeiger: Auswaehlen': $TITLE_B2"
    B_OK=0
  fi
fi
clean_exit
echo "--- placements nach B ---"
PL_B_AFTER=$(placements_dump "$STORE_B")
echo "$PL_B_AFTER"
if [ "$PL_B_BEFORE" = "$PL_B_AFTER" ]; then
  echo "OK: B2b: placements unveraendert (Box zieht nur Rechtecke)"
else
  echo "FEHLER: B2b: placements haben sich geaendert"
  B_OK=0
fi

echo "================================================================"
echo "=== FAZIT ==="
[ "$A_OK" -eq 1 ] && echo "A: OK" || echo "A: FEHLER"
[ "$B_OK" -eq 1 ] && echo "B: OK" || echo "B: FEHLER"
echo "WORKDIR=$WORK"
if [ "$A_OK" -eq 1 ] && [ "$B_OK" -eq 1 ]; then
  echo "ALLE ABSCHNITTE OK"
  exit 0
else
  echo "MIND. EIN ABSCHNITT FEHLER"
  exit 1
fi
