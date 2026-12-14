#!/usr/bin/env bash
# Headless-Smoke der WebP-Anzeige: ein `kind=image`-Zettel mit WebP-Datei
# wird im vollen LOD als Bild gezeichnet (nicht als Farbblock).
#
# Der Import selbst ist Gegenstand der Unit-Tests; hier geht es um die
# **Anzeige**: der Store wird direkt mit einem Bild-Objekt bestueckt
# (`media/<sha256>.webp` plus Attribute `media`/`media_path` — genau der
# Vertrag von `media::import_image`), dann wird geprueft, dass
#   * kein "Bild ... nicht ladbar" im Renderer-Log steht und
#   * die roten Bildpixel wirklich im Fenster landen (Pixelprobe).
#
# Die Pixelprobe hat eine **Negativ-Kontrolle**: neben dem Bild liegt ein
# gewoehnlicher Zettel, und in dessen Rechteck darf kein einziges kraeftig
# rotes Pixel stehen. Ohne diese Kontrolle waere "viele rote Pixel" kein
# Beweis — eine Zaehlung, die auch auf Rollenfarben oder Fensterdeko
# anspringt, waere gruen, ohne dass ein Bild gezeichnet wurde.
set -u
ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)"
BIN="$ROOT/rust/target/debug/thoughtloom-render"
DISP="${DISPLAY:-:81}"
WORK=$(mktemp -d /tmp/thoughtloom-webp-XXXXXX)
STORE="$WORK/store.sqlite3"
SHOT="$WORK/schuss.png"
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

# 64x64 rotes WebP erzeugen (cwebp ist im System vorhanden).
python3 - "$WORK" <<'PY'
import struct, sys, zlib, pathlib
work = pathlib.Path(sys.argv[1])
raw = b''.join(b'\x00' + b'\xff\x00\x00\xff' * 64 for _ in range(64))
def chunk(t, d):
    c = t + d
    return struct.pack('>I', len(d)) + c + struct.pack('>I', zlib.crc32(c) & 0xffffffff)
png = (b'\x89PNG\r\n\x1a\n'
       + chunk(b'IHDR', struct.pack('>IIBBBBB', 64, 64, 8, 6, 0, 0, 0))
       + chunk(b'IDAT', zlib.compress(raw))
       + chunk(b'IEND', b''))
(work / 'rot.png').write_bytes(png)
PY
cwebp -quiet -lossless -exact "$WORK/rot.png" -o "$WORK/rot.webp" || {
  echo "FEHLER: cwebp konnte das Testbild nicht schreiben"; exit 1; }

export VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.x86_64.json
export LIBGL_ALWAYS_SOFTWARE=1

Xvfb "$DISP" -screen 0 1600x1000x24 >/dev/null 2>&1 &
XPID=$!
sleep 1
DISPLAY=$DISP bspwm -c /dev/null >/dev/null 2>&1 &
BPID=$!
sleep 1

# Store + Medienverzeichnis mit dem WebP unter `media/<sha256>.webp`.
python3 - "$STORE" "$WORK" <<'PY'
import hashlib, json, pathlib, shutil, sqlite3, sys
store, work = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2])
data = (work / 'rot.webp').read_bytes()
sha = hashlib.sha256(data).hexdigest()
media = work / 'media'
media.mkdir(exist_ok=True)
(media / f'{sha}.webp').write_bytes(data)
rel = f'media/{sha}.webp'
pose = json.dumps({"last_pose": {"x": 0.0, "y": 0.0, "z": 1.0}})
c = sqlite3.connect(store)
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
c.execute("INSERT INTO views VALUES('v1','ws','canvas',?,'2026-01-01T00:00:00',0)", (pose,))
# Nur der Bild-Zettel: er liegt bei Welt (0,0) -> Bildschirm 800..1180/500..584.
c.execute("INSERT INTO objects VALUES('bild','ws','image','rot.webp','2026-01-01T00:00:00','2026-01-01T00:00:00',0)")
c.execute("INSERT INTO attributes VALUES('bild','media',?, 'text')", (rel,))
c.execute("INSERT INTO attributes VALUES('bild','media_path',?, 'text')", (rel,))
c.execute("INSERT INTO placements VALUES('v1','bild',0.0,0.0,0.0,0.0,0,0.0,0)")
# Negativ-Kontrolle: ein gewoehnlicher Zettel weit weg vom Bild. Bild ist
# 480x270 (IMAGE_W_DEFAULT) und liegt bei Welt (0,0) auf Bildschirm
# 800..1280 / 500..770; die Kontrolle liegt bei Welt (-600,300) ->
# Bildschirm 200..580 / 800..884 und damit ausserhalb.
c.execute("INSERT INTO objects VALUES('zettel','ws','note','Kontrollzettel ohne Bild','2026-01-01T00:00:00','2026-01-01T00:00:00',0)")
c.execute("INSERT INTO attributes VALUES('zettel','role','statement','text')")
c.execute("INSERT INTO placements VALUES('v1','zettel',-600.0,300.0,0.0,0.0,0,0.0,0)")
c.execute("INSERT INTO search_fts(content,workspace,object_id) VALUES('Kontrollzettel ohne Bild','ws','zettel')")
c.commit(); c.close()
print("Store mit WebP:", rel)
PY

DISPLAY=$DISP "$BIN" --store "$STORE" --workspace ws >"$LOG" 2>&1 &
RPID=$!
WIN=""
for _ in $(seq 1 120); do
  sleep 1
  WIN=$(DISPLAY=$DISP xdotool search --name "thoughtloom" 2>/dev/null | head -1)
  [ -n "$WIN" ] && break
done
sleep 6

if [ -z "$WIN" ]; then
  echo "FEHLER: kein Renderer-Fenster gefunden"; exit 1
fi
echo "=== Fenstertitel ==="
DISPLAY=$DISP xdotool getwindowname "$WIN"
echo "=== Pixelprobe: rote Bildflaeche ==="
DISPLAY=$DISP import -window root "$SHOT" 2>/dev/null
# Zaehlt kraeftig rote Pixel in einem Rechteck; gibt "<rot> <gesamt>" aus.
zaehle_rot() {
python3 - "$SHOT" "$1" <<'PY'
import subprocess, sys
out = subprocess.run(
    ["convert", sys.argv[1], "-crop", sys.argv[2], "+repage", "txt:-"],
    capture_output=True, text=True).stdout
rot = gesamt = 0
for line in out.splitlines()[1:]:
    if "#" not in line:
        continue
    # Das Rechteck des Vordergrunds: alles, was nicht die Fensterfarbe ist,
    # zaehlt als Flaeche — so wird die Quote vergleichbar.
    hexval = line.split("#")[1].split()[0][:6]
    r, g, b = int(hexval[0:2], 16), int(hexval[2:4], 16), int(hexval[4:6], 16)
    gesamt += 1
    if r > 150 and g < 90 and b < 90:
        rot += 1
print(rot, gesamt)
PY
}
read -r PIX PIX_GES < <(zaehle_rot "380x84+800+500")
read -r KTRL KTRL_GES < <(zaehle_rot "380x84+200+800")
echo "Bildrechteck:    $PIX rote von $PIX_GES Pixel"
echo "Kontrollzettel:  $KTRL rote von $KTRL_GES Pixel"

echo "=== Renderer-Log: Bildmeldungen ==="
if grep -i "nicht ladbar\|Bild " "$LOG"; then
  :
else
  echo "(keine Bildfehler im Log)"
fi

# Sauberer Exit.
for _ in 1 2 3 4; do
  DISPLAY=$DISP xdotool key --clearmodifiers Escape 2>/dev/null
  sleep 1
done
sleep 3
wait "$RPID" 2>/dev/null
RPID=""

OK=1
if grep -qi "nicht ladbar" "$LOG"; then
  echo "FEHLER: W1: WebP wurde nicht dekodiert (Log meldet einen Fehler)"; OK=0
else
  echo "OK: W1: keine Dekodier-Fehlermeldung im Log"
fi
if [ "$PIX" -ge 5000 ]; then
  echo "OK: W2: rote Bildpixel im Fenster ($PIX von $PIX_GES)"
else
  echo "FEHLER: W2: zu wenige rote Pixel ($PIX von $PIX_GES) — das Bild wird nicht gezeichnet"; OK=0
fi
# Negativ-Kontrolle: derselbe Zaehler auf einem Zettel ohne Bild muss leer
# bleiben. Sonst beweist W2 nichts.
if [ "$KTRL" -eq 0 ]; then
  echo "OK: W3: Kontrollzettel ohne Bild hat keine roten Pixel — der Zaehler unterscheidet"
else
  echo "FEHLER: W3: $KTRL rote Pixel im Kontrollzettel — der Zaehler springt auch ohne Bild an"; OK=0
fi

echo "================================================================"
echo "=== FAZIT ==="
[ "$OK" -eq 1 ] && echo "WEBP-ANZEIGE OK" || echo "WEBP-ANZEIGE FEHLER"
echo "WORKDIR=$WORK"
[ "$OK" -eq 1 ] && exit 0 || exit 1
