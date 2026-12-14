# Steno-Anbindung: was thoughtloom von lapwing-desktop erwarten darf

Stand 2026-10-20. Dieses Dokument beschreibt den **Ist-Zustand der Anbindung**
und die Regeln, an die sich neue Chords halten müssen. Es ändert keinen Code.

**Voraussetzung:** die Firmware mit `STN_FN` (§1). Vorher sendet das Board `#`
statt `Fn`, und kein Chord erreicht thoughtloom.

Grundlage: `lapwing-desktop/rust/lapwing-desktop/src/{gemini,input,main}.rs`,
`lapwing-desktop/CONTRACTS.md`, `rust/thoughtloom-render/chords.json`,
`rust/thoughtloom-render/src/chord_dispatcher.rs`.

---

## 1. Der Steuerkanal ist ein Bit, kein Zustand

Das bunnyboard sendet Gemini-PR-Pakete (6 Byte, 42 Bit). Bit 6 von Byte 0
(Slot 0, QMK `STN_FN`) ist **kein Steno-Zeichen** — Lapwing kennt es nicht.
Der Daemon liest es als `Stroke.command` und entfernt es aus den Tasten:

```rust
pub struct Stroke { pub keys: Vec<String>, pub command: bool }
```

Auf der Tastatur liegt `STN_FN` auf der unteren linken Daumentaste (Position 15
der Keymap). `#` bleibt oben links und unten rechts.

**Folge für thoughtloom:** `K-+W-` ist immer Text („request"). `Fn`+`K-+W-` ist
immer ein Befehl. Es gibt keinen Timeout, keinen Leader-Zustand und keine
Modal-Erkennung mehr, die dazwischenraten könnte.

---

## 2. Auflösungsreihenfolge im thoughtloom-Fenster

```
Fn + Chord
  ├─ ist es der Panik-Chord (#)?          → Desktop-Aktion (bleibt überall erreichbar)
  ├─ steht der Chord in chords.json?      → {"t":"stroke","keys":[…]} an den Socket
  ├─ steht er in der Desktop-Config?      → Desktop-Aktion
  └─ sonst                                → OSD-Fehler „kein Befehl", niemals Text
```

Die Reihenfolge ist bewusst so: **im thoughtloom-Fenster gewinnt `chords.json`**
(CHORDS §8.2). Das ist die Regel, die dieses Dokument fortschreibt.

### Wie der Daemon „thoughtloom" erkennt

Nicht mehr über WM_CLASS oder Fenstertitel, sondern über Identität: der
Renderer meldet beim Verbinden

```json
{"t":"hello","window":"0x1400003"}
```

Der Daemon vergleicht diese ID mit dem fokussierten Fenster (`bspc query -N -n
focused`), normalisiert Hex-Nullen und liefert `thoughtloom` nur bei Gleichheit.
Die Meldung kommt aus `thoughtloom-input::InputLink::announce`, aufgerufen in
`thoughtloom-render/src/input.rs` (`read_loop`) bei jedem Verbindungsaufbau, mit
der X11-ID aus `raw-window-handle`.

Ohne Meldung (Wayland, oder Client ohne Fenster) fällt der Daemon auf die alte
WM_CLASS-Heuristik zurück. Sie ist langsamer und gelegentlich falsch; die
Meldung ist der verlässliche Weg.

---

## 3. Die Kollisionen, die es gibt

Gemessen gegen `config/lapwing.json` (63 Desktop-Chords) und `chords.json`
(74 Chords). **Innerhalb von `chords.json` kollidiert nichts** — alle 74 sind
kanonisch eindeutig.

Zwischen den beiden Tabellen kollidieren **30 der 63 Desktop-Chords**. Im
thoughtloom-Fenster gewinnt jeweils die thoughtloom-Bedeutung; der Desktop-Befehl ist
dort **nicht** erreichbar:

| Desktop-Chord (mit `Fn`) | thoughtloom-Chord | Desktop-Aktion, die dort ausfällt |
|---|---|---|
| `*FB` | `/steno-move-se` | pointer.zone.sw |
| `*FG` | `/steno-move-sw` | pointer.zone.se |
| `*FL` | `/steno-move-d` | pointer.zone.s |
| `*U` | `/steno-undo` | global.undo |
| `-FB` | `/steno-jump-se` | global.focus.se |
| `-FG` | `/steno-jump-sw` | global.focus.sw |
| `-FL` | `/steno-jump-s` | global.focus.s |
| `-FP` | `/steno-link` | global.focus.e |
| `A` | `/steno-free statement` | global.ws.5 |
| `A*` | `/steno-wider` | window.float |
| `E` | `/steno-free action` | global.ws.7 |
| `H` | `/steno-role-code` | global.ws.4 |
| `K` | `/steno-role-axiom` | global.ws.9 |
| `KH` | `/steno-jump-ne` | global.focus.ne |
| `KH*` | `/steno-move-ne` | pointer.zone.n |
| `KP` | `/steno-jump-nw` | global.focus.nw |
| `KP*` | `/steno-move-nw` | pointer.zone.w |
| `KW` | `/steno-jump-n` | global.focus.n |
| `KW*` | `/steno-move-u` | pointer.zone.nw |
| `O` | `/steno-free question` | global.ws.6 |
| `O*` | `/steno-narrower` | window.fullscreen |
| `O*U` | `/steno-redo` | window.close |
| `P` | `/steno-role-action` | global.ws.3 |
| `S` | `/steno-role-statement` | global.ws.1 |
| `ST` | `/steno-role-ziel` | system.thoughtloom |
| `SW` | `/steno-rel-causes` | system.terminal |
| `T` | `/steno-role-question` | global.ws.2 |
| `TW` | `/steno-rel-example` | system.browser |
| `U` | `/steno-free` | global.ws.8 |
| `W` | `/steno-role-definition` | global.ws.10 |

Die Zahl ist größer, als sie aussieht: betroffen sind die **gesamte
Hex-Navigation** (`K`/`KP`/`KH`/`KW` mit und ohne `*`), die **Fokus-Richtungen**
(`-FB`/`-FG`/`-FL`/`-FP`), die **Rollen-Chords** (`S`/`T`/`K`/`P`/`W`/`H`), die
**Relationen** (`ST`/`SW`/`TW`), die **Vokale** (`A`/`O`/`E`/`U`), `A*`/`O*`/`O*U`
und `*U`.

**Alle zehn Workspace-Chords kollidieren**, ebenso alle Fokus-Richtungen.
Kollisionsfrei bleiben 33 der 63 Desktop-Chords. Was davon im thoughtloom-Fenster
wirklich nutzbar ist:

| Familie | Chords | Aktion |
|---|---|---|
| Panik | `#` | `system.panic` |
| Zeiger-Klicks | `*P` `*B` `*L` `*G` | links, rechts, Mitte, Doppelklick |
| Zeiger-Scroll | `*S` `*T` `*D` `*Z` | hoch, runter, rechts, links |
| Zeiger-Bewegung | `SH*` `SK*` `SW*` `SR*` | hoch, links, rechts, runter |
| Zeiger-Zonen | `*FP` `TR*` `AO*` | Ost, Nordost, Mitte |
| Audio | `-RD` `-RG` `-RZ` | leiser, lauter, stumm |
| Launcher | `KR` | `system.launcher` |
| Hilfe | `PU` | `system.help` |
| Fenster verschieben | `S*` `T*` `P*` `H*` `K*` `W*` `*E` | Workspace 1-10 verschieben |
| Fenster-Größe | `SHR` `SKH` `STW` `TKP` | Ost, Nord, West, Süd |

**Nicht** nutzbar sind dort: Workspace-Wechsel, Fokus-Richtung, Terminal/
Browser/Thoughtloom öffnen, und `global.undo` (`*U`). Wer im Thoughtloom-Fenster
einen Desktop-Befehl braucht, hat also Zeiger, Ton, Fenster-Verschieben,
Fenster-Größe, Launcher, Hilfe und Panik — aber keine Navigation.

Das ist eine Entscheidung, die man kennen muss, keine Selbstverständlichkeit.
Drei Wege, damit umzugehen:

1. **So lassen.** Wer in thoughtloom arbeitet, arbeitet dort; Fensterwechsel macht
   er mit der Maus oder `bspc` in einem Terminal. Die Regel bleibt einfach.
2. **Desktop-Chords umbelegen**, sodass sie nicht mehr auf thoughtloom-Chords
   fallen. Das ist Arbeit in `config/lapwing.json`, nicht in `chords.json`.
3. **Vorrang umdrehen** (Desktop gewinnt). Davon ist abzuraten: dann wäre die
   halbe thoughtloom-Navigation aus dem thoughtloom-Fenster unerreichbar, und der
   Renderer könnte seine eigenen Chords nicht mehr auslösen.

Die Vorrangregel selbst zu ändern ist der falsche Weg — sie schützt den
thoughtloom-Fall. Wer die Kollisionen auflösen will, ändert eine der beiden
Tabellen.

## 4. Regeln für neue Chords

Diese Regeln folgen aus dem neuen Steuerkanal. Sie gelten für `chords.json`
und für `config/lapwing.json`.

1. **Kein Chord darf ohne `Fn` ein Befehl sein.** Erreichbar ist ein Chord nur
   als `Fn`+Chord. Ein nackter Stroke ist immer Text — auch wenn er wie ein
   Befehl aussieht.
2. **Ein Chord darf nie ein Wort sein, das man tippen will.** Früher war `K-`
   gleichzeitig „can" und `/steno-role-axiom`; heute ist `K-` immer „can" und
   der Befehl ist `Fn`+`K-`. Wer einen neuen Chord vorschlägt, prüft ihn gegen
   die Wörterbücher: ergibt derselbe Stroke einen Text, ist das nur zulässig,
   weil `Fn` davor steht.
3. **`#` in einem Chord ist kein Befehlsschlüssel.** `#+K-` ist ein Stroke mit
   der Zahlentaste, also `/steno-hop-n`. Der Befehlsschlüssel ist `Fn` und
   steht nie im Chord.
4. **Keine Argumente in Chords.** Das Board hat keine Ziffern; ein Slot
   (`1`-`9`), ein Grad oder ein Prädikat lässt sich in einem Chord nicht
   tragen. Solche Dinge bleiben Tokens (`/steno-goto`, `/steno-review 3`,
   `/chain <prädikat>`). Das ist in `chords.json` (`_meta.phase11`) schon so
   festgehalten — es ist eine Regel, kein Einzelfall.
5. **Ein Chord, eine Bedeutung.** `chord_dispatcher::normalize_chord` macht den
   Lookup reihenfolgenunabhängig; zwei Einträge, die kanonisch gleich sind,
   sind ein Fehler. Prüfen mit dem Snippet in §6.
6. **Kein Chord für etwas, das Text braucht.** Editor, Suche und
   Befehlszeile sind Textfelder. Dort ist ein Chord ein Tippfehler mit
   Nebenwirkung — siehe §5.

---

## 5. Offener Punkt: die Modal-Marker im Fenstertitel

`thoughtloom-render/src/app.rs` setzt weiterhin `" · Editor"`, `" · Suche"`,
`" · Befehl"` und `" · Karte"` in den Fenstertitel, und der Kommentar dort
behauptet einen Vertrag mit `lapwing-desktop`:

> „Die Modal-Marker sind der Vertrag mit `lapwing-desktop`: sie schalten dort
> Strokes von Chords auf Text."

**Dieser Vertrag existiert nicht mehr.** Der Daemon liest keinen Fenstertitel
und schaltet nichts mehr um; Text und Befehl entscheidet allein `Fn`.

Die Marker sind deshalb nur noch Anzeige. Der Kommentar in `app.rs` ist
veraltet und sollte beim nächsten Anfassen korrigiert werden — nicht weil
etwas kaputt ist, sondern weil er einen Zusammenhang behauptet, den es nicht
gibt.

**Was daraus folgt:** Wer im thoughtloom-Editor sitzt und `Fn` drückt, löst den
Chord aus — der Editor schützt nicht. Das ist die logische Konsequenz daraus,
kein Zustand zu raten: der Daemon weiß nicht, ob ein Textfeld den Fokus hat,
und der Renderer sagt es ihm nicht. Wenn dieses Verhalten stört, ist die
richtige Lösung eine Meldung des Renderers (wie `hello`), nicht ein
Titel-Parsing.

---

## 6. Prüf-Snippets

Kanonische Eindeutigkeit innerhalb `chords.json`:

```sh
python3 - <<'PY'
import json, collections
c = json.load(open('rust/thoughtloom-render/chords.json'))['chords']
# Genau die Ordnung aus chord_dispatcher::STENO_ORDER — Tastennamen, keine
# Einzelzeichen. `-F` ist eine Taste, `F` allein gibt es nicht.
ORDER = ["#","S-","T-","K-","P-","W-","H-","R-","A","O","*","E","U",
         "-F","-R","-P","-B","-L","-G","-T","-S","-D","-Z"]
def canon(k):
    p = [x for x in k.split('+') if x]
    return '+'.join(sorted(p, key=lambda x: ORDER.index(x) if x in ORDER else 99))
seen = collections.Counter(canon(k) for k in c)
print('Chords:', len(c), 'doppelt:', [k for k, n in seen.items() if n > 1])
PY
```

Kollisionen gegen die Desktop-Tabelle:

```sh
LAPWING_DESKTOP_CONFIG=/path/to/lapwing.json python3 - <<'PY'
import json, os
c = json.load(open('rust/thoughtloom-render/chords.json'))['chords']
d = json.load(open(os.environ['LAPWING_DESKTOP_CONFIG']))['chords']['global']
ORDER = ["#","S-","T-","K-","P-","W-","H-","R-","A","O","*","E","U",
         "-F","-R","-P","-B","-L","-G","-T","-S","-D","-Z"]
def canon(k):
    p = [x for x in k.split('+') if x]
    return '+'.join(sorted(p, key=lambda x: ORDER.index(x) if x in ORDER else 99))
# Die Desktop-Config schreibt Kurzform (`KW`), chords.json Tastennamen
# (`K-+W-`). Deshalb die Kurzform erst in Tasten zerlegen.
def split_short(k):
    left, vowels, right = "STKPWHR", "AO*EU", "FRPBLGTSDZ"
    out = ['#'] if '#' in k else []
    rest = k.replace('#', '')
    right_only = any(ch in right for ch in rest) and not any(v in rest for v in vowels)
    for ch in rest:
        if ch in vowels:
            out.append(ch)
        elif ch in right or (right_only and ch in right):
            out.append('-' + ch)
        elif ch in left:
            out.append(ch + '-')
        else:
            out.append(ch + '-')
    return out
for k in sorted(d):
    for ck in c:
        if canon('+'.join(split_short(k))) == canon(ck):
            print(f'Fn+{k:6} == {ck:12} {c[ck]}')
PY
```

Erwartete Ausgabe: die 30 Zeilen aus §3.

Beide Prüfungen stecken in `tools/check_steno_doc.py`; es zählt auch die
Zahlen dieses Dokuments nach:

```sh
python3 tools/check_steno_doc.py
```

Erwartet: `Kollisionen: 30`, `frei: 33`, `fehlt in Tabelle: []`.

---

## 7. Was der Daemon am Draht schickt

Genau ein JSON-Objekt pro Zeile, `\n`-terminiert:

```json
{"keys":["K-","W-"],"t":"stroke"}
{"keys":["#","K-"],"t":"stroke"}
{"keys":["*"],"t":"stroke"}
```

`keys` sind **rohe Steno-Tasten** in der Reihenfolge, in der sie in
`chords.json` stehen (mit `+` getrennt dort, als Array hier). Der Renderer
kanonisiert selbst über `normalize_chord` — die Reihenfolge im Array ist
deshalb unkritisch, aber nicht beliebig: der Daemon schickt sie unverändert
weiter.

Ein Client, der nicht verbunden ist, ist der Normalfall: `send` schlägt dann
still fehl, der Daemon arbeitet weiter (`fail-open`).

---

## 8. Was noch offen ist

- **Firmware flashen.** Ohne `STN_FN` im laufenden Board sendet die Tastatur
  `#` statt `Fn`; kein Chord erreicht thoughtloom. UF2 liegt in
  `../bunnyboard-ergo/firmware/bunnyboard_snipchu.uf2`.
- **Modal-Marker-Kommentar** in `app.rs` korrigieren (siehe §5).
- **`O` allein** hat keinen Wörterbucheintrag und tippt roh `O`. Kein Fehler,
  nur eine Lücke im Lapwing-Stack; relevant, weil `Fn`+`O` im thoughtloom
  `/steno-free question` ist.
- **Wayland.** Ohne X11 gibt es keine Fenster-ID; dort greift weiterhin die
  WM_CLASS-Heuristik.
- **Kollisionen aus §3.** Solange die acht Chords in beiden Tabellen stehen,
  ist der Desktop-Befehl im thoughtloom-Fenster unerreichbar. Bewusst offen; die
  Entscheidung gehört zu dem Schritt, in dem die Tabellen geschnitten werden.
