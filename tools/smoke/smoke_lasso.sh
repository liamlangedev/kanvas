#!/usr/bin/env bash
# Headless-Smoke des Lasso: Rechteck auf freier Flaeche zieht auf und
# selektiert beim Loslassen alles darin. Das Lasso gibt es nur im
# Box-Modus — darum schaltet das Skript vorher mit genau einmal `M` um
# (Vorgabe ist Auswaehlen; dort schiebt derselbe Zug die Kamera).
#
# Headless-Verfahren wie in smoke_runner.sh: Xvfb + bspwm (sonst kein
# Eingabefokus), lavapipe als Software-Vulkan,
# echte Mausereignisse per xdotool. Geprueft wird der Fenstertitel — er
# traegt "N gewaehlt" aus `Scene::selection_count` — plus die
# Lasso-Zeile im Renderer-Log (stderr).
#
# Geometrie (Kamera aus `views.config.last_pose` = 0/0/1.0, Fenster 1600x1000
# unter Xvfb = Massstab 1): Bildschirm = Welt + (800,500). Drei Zettel
# (380x84) bei Welt (0,0), (-300,0), (600,0) liegen damit auf
# 800..1180 / 500..880 / 1400..1780 in x. Das Lasso (450,300)..(900,700)
# entspricht Welt (-350,-200)..(100,200) und faengt genau die ersten zwei.
set -u
ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)"
BIN="$ROOT/rust/target/debug/thoughtloom-render"
DISP="${DISPLAY:-:78}"
WORK=$(mktemp -d /tmp/thoughtloom-lasso-XXXXXX)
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

# Store mit drei Zetteln und fester Startpose (Kamera 0/0, Zoom 1) — nur so
# ist die Bildschirmposition der Zettel vorhersagbar.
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
echo "=== Fenstertitel vor dem Lasso ==="
DISPLAY=$DISP xdotool getwindowname "$WIN" 2>/dev/null
echo "=== Fenstergeometrie ==="
DISPLAY=$DISP xdotool getwindowgeometry "$WIN" 2>/dev/null

# Box-Modus einschalten (genau einmal M): nur dort zieht ein Zug ein
# Auswahl-Rechteck — im Auswahl-Modus schiebt er die Kamera.
DISPLAY=$DISP xdotool windowactivate --sync "$WIN" >/dev/null 2>&1
sleep 1
DISPLAY=$DISP xdotool key --clearmodifiers m 2>/dev/null
sleep 3
echo "=== Fenstertitel nach einmal M (Box-Modus) ==="
DISPLAY=$DISP xdotool getwindowname "$WIN" 2>/dev/null

# Lasso ziehen: Druck auf freier Flaeche, Bewegung, Loslassen.
DISPLAY=$DISP xdotool mousemove 450 300 2>/dev/null
sleep 1
DISPLAY=$DISP import -window root "$WORK/vor.png" 2>/dev/null
DISPLAY=$DISP xdotool mousedown 1 2>/dev/null
sleep 1
DISPLAY=$DISP xdotool mousemove 700 500 2>/dev/null
sleep 1
DISPLAY=$DISP xdotool mousemove 900 700 2>/dev/null
sleep 1
# Stand MITTEN im Zug festhalten: die gestrichelte Linie muss jetzt da sein.
DISPLAY=$DISP import -window root "$WORK/zug.png" 2>/dev/null
DISPLAY=$DISP xdotool mouseup 1 2>/dev/null
sleep 3
DISPLAY=$DISP import -window root "$WORK/nach.png" 2>/dev/null

TITLE=$(DISPLAY=$DISP xdotool getwindowname "$WIN" 2>/dev/null)
echo "=== Fenstertitel nach dem Lasso ==="
echo "$TITLE"

# Auswahl-Persistenz noch **waehrend** der Renderer laeuft lesen: der Writer
# schreibt den Lasso-Release sofort (eigene Verbindung, committet), ein
# Leser sieht den Stand also live. Nach der Esc-Kette (Auswahl weg) waere der
# Stand nicht mehr derselbe.
echo "=== DB: views.config.selection nach dem Lasso ==="
python3 - "$STORE" <<'PY'
import json, sqlite3, sys
c = sqlite3.connect(sys.argv[1])
config = json.loads(c.execute("SELECT config FROM views WHERE id='v1'").fetchone()[0])
print("selection:", config.get("selection"))
c.close()
PY
SEL=$(python3 - "$STORE" <<'PY'
import json, sqlite3, sys
c = sqlite3.connect(sys.argv[1])
config = json.loads(c.execute("SELECT config FROM views WHERE id='v1'").fetchone()[0])
print(len(config.get("selection") or []))
c.close()
PY
)

# Sauberer Exit (Esc-Kette: Auswahl weg -> App beendet).
for i in 1 2 3 4; do
  DISPLAY=$DISP xdotool key --clearmodifiers Escape 2>/dev/null
  sleep 1
done
sleep 3
wait "$RPID" 2>/dev/null

echo "=== Renderer-Log (Lasso-Zeilen) ==="
grep -iE "lasso" "$LOG" || echo "(keine Lasso-Zeile im Log)"
echo "=== Renderer-Log (Auszug) ==="
grep -iE "mutation|fehler|error|Szene:" "$LOG" | tail -10

# Gestrichelte Linie als Pixelprobe: der obere Lassorand liegt im
# Bildschirmstreifen y=298..302, x=452..898 (Druck bei 450,300). Gezaehlt
# werden Pixel nahe dem Gruvbox-Gelb #ebdbb2 — vor dem Zug darf dort nichts
# sein, mitten im Zug eine gestrichelte Reihe.
echo "=== Pixelprobe (oberer Lassorand) ==="
PIX=$(python3 - "$WORK" <<'PY'
import sys
from PIL import Image

def gelb(path):
    im = Image.open(path).convert("RGB")
    n = 0
    for y in range(298, 303):
        for x in range(452, 899):
            r, g, b = im.getpixel((x, y))
            if abs(r - 235) <= 40 and abs(g - 219) <= 40 and abs(b - 178) <= 40:
                n += 1
    return n

work = sys.argv[1]
vor, zug, nach = (gelb(f"{work}/{n}.png") for n in ("vor", "zug", "nach"))
print(f"gelbe Pixel vor={vor} zug={zug} nach={nach}")
print(f"{zug} {vor} {nach}")
PY
)
echo "$PIX" | head -1
ZUG=$(echo "$PIX" | tail -1 | cut -d' ' -f1)
VOR=$(echo "$PIX" | tail -1 | cut -d' ' -f2)

echo "=== Ergebnis ==="
if echo "$TITLE" | grep -q "2 gewaehlt"; then
  echo "OK: Titel meldet 2 gewaehlt"
else
  echo "FEHLER: Titel meldet nicht 2 gewaehlt: $TITLE"
fi
if grep -q "Lasso .* -> 2 Node(s) ausgewaehlt" "$LOG"; then
  echo "OK: stderr meldet Lasso -> 2 Node(s)"
else
  echo "FEHLER: keine Lasso-Zeile mit 2 Nodes im Log"
fi
if [ "$SEL" -ge 2 ]; then
  echo "OK: views.config.selection hat $SEL IDs"
else
  echo "FEHLER: views.config.selection hat $SEL IDs"
fi
if [ "$ZUG" -ge 50 ] && [ "$VOR" -lt 10 ]; then
  echo "OK: gestrichelte Linie sichtbar (zug=$ZUG Pixel, vor=$VOR)"
else
  echo "FEHLER: Lasso-Linie nicht sichtbar (zug=$ZUG, vor=$VOR)"
fi
echo "WORKDIR=$WORK"
