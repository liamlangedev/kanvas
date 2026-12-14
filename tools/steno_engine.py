#!/usr/bin/env python3
"""steno_engine: Plover-freier Mini-Uebersetzer fuer Lapwing-Dicts.

Nimmt Steno-Chords (frozenset, vgl. `STENO_ORDER` und `stroke_to_rtfcre`)
und liefert (backspaces, text) zum Tippen per uinput. Mehrstroke-Lookup
mit Ruecknahme, Glue-Flags ({^}, {^ed}), Satzzeichen, {>}/{&x}/{-|}.

Kein Plover, keine Abhaengigkeit ausser evdev (nur fuer type_text).
"""
from __future__ import annotations

import json
import string
from pathlib import Path

# Steno-Reihenfolge (RTFCRE): Zahl, links, Vokale, rechts.
STENO_ORDER = "#STKPWHRAO*EUFRPBLGTSDZ"
_LEFT = "STKPWHR"
_VOWELS = "AO*EU"
_RIGHT = "FRPBLGTSDZ"

# Zahlenleiste: Buchstabe -> Ziffer (Plover-Standard).
NUM_BAR = {"S-": "1", "T-": "2", "P-": "3", "H-": "4", "A": "5",
           "O": "0", "-F": "6", "-R": "7", "-P": "8", "-B": "9"}

MAX_MATCH = 10  # maximale Strokes pro Lookup

PLOVER_DIR = Path.home() / ".config" / "plover"


def stroke_to_rtfcre(stroke) -> str:
    """frozenset von Steno-Keys -> RTFCRE-String (z.B. TEFT)."""
    keys = set(stroke)
    out = []
    if "#" in keys:
        # Zahlenleiste: Ziffern statt Buchstaben (Plover-Regel).
        digits = [NUM_BAR[k] for k in
                  ["S-", "T-", "P-", "H-", "A", "O",
                   "-F", "-R", "-P", "-B", "-L", "-G", "-T", "-S", "-D",
                   "-Z"]
                  if k in keys]
        return "".join(digits)
    left = "".join(c for c in _LEFT if c in keys or c + "-" in keys)
    vowels = "".join(c for c in _VOWELS if c in keys)
    right = "".join(c for c in _RIGHT
                    if c in keys or "-" + c in keys)
    out = left + vowels
    if right and not vowels:
        out += "-"
    return out + right


def load_dicts(paths) -> list[dict]:
    """JSON-Dicts laden (Prioritaet = Reihenfolge, erstes gewinnt)."""
    dicts = []
    for p in paths:
        try:
            with open(p, encoding="utf-8") as fh:
                dicts.append(json.load(fh))
        except (OSError, ValueError):
            continue
    return dicts


def default_dicts() -> list[dict]:
    """user.json (hoechste Prio) + main.json, wie vom User gepflegt."""
    return load_dicts([PLOVER_DIR / "user.json",
                       PLOVER_DIR / "main.json",
                       PLOVER_DIR / "lapwing-base.json"])


def _split_tokens(raw: str) -> list[tuple]:
    """'a{^s} b' -> [('lit','a'),('cmd','^s'),('lit',' b')]."""
    tokens = []
    buf = ""
    i = 0
    while i < len(raw):
        if raw[i] == "{":
            j = raw.find("}", i + 1)
            if j < 0:
                buf += raw[i]
                i += 1
                continue
            if buf:
                tokens.append(("lit", buf))
                buf = ""
            tokens.append(("cmd", raw[i + 1:j]))
            i = j + 1
        else:
            buf += raw[i]
            i += 1
    if buf:
        tokens.append(("lit", buf))
    return tokens


def _format(raw: str, glue_before: bool, cap_next: bool,
            lower_next: bool, at_start: bool = False) -> tuple:
    """Dict-Eintrag -> (text, glue_next, cap_next, lower_next, satz_ende).

    satz_ende = True, wenn der Text mit . ! ? endet (naechstes Wort gross).
    at_start = noch nichts auf dem Schirm -> erstes Wort ohne Leerzeichen.
    """
    parts = []
    glue_b = glue_before
    cap = cap_next
    lower = lower_next
    glue_n = False
    bare = lambda: glue_b or (at_start and not parts)
    for kind, val in _split_tokens(raw):
        if kind == "lit":
            if val:
                w = val
                if lower:
                    w = w[0].lower() + w[1:] if w else w
                    lower = False
                elif cap:
                    w = w[0].upper() + w[1:] if w else w
                    cap = False
                parts.append(w if bare() else " " + w)
                glue_b = False
            continue
        inner = val.replace("~|", "")
        if inner.startswith(("PLOVER:", "MODE:")):
            continue  # Steuerbefehl, keine Ausgabe
        gb = inner.startswith("^")
        gn = inner.endswith("^")
        core = inner.strip("^")
        glue_b = glue_b or gb
        if not core:  # reines {^}: nur kleben
            glue_b = True
            glue_n = glue_n or gn
        elif core == ">":
            glue_n, cap = True, True
        elif core == "<":
            glue_n = True
        elif core == "-|":
            lower = True
        elif core.startswith("&") and len(core) > 1:
            ch = core[1:]
            if lower:
                ch = ch.lower()
                lower = False
            elif cap:
                ch = ch.upper()
                cap = False
            parts.append(ch)  # klebt beidseitig
            glue_n = True
        elif core and not any(ch.isalpha() for ch in core):
            parts.append(core)  # Satzzeichen klebt links
            glue_n = gn
        else:
            w = core
            if lower:
                w = w[0].lower() + w[1:]
                lower = False
            elif cap:
                w = w[0].upper() + w[1:]
                cap = False
            parts.append(w if bare() else " " + w)
            glue_n = gn
        glue_b = False if core else glue_b
    text = "".join(parts)
    satz = bool(text) and text[-1] in ".!?"
    return text, glue_n, cap or satz, lower, satz


class Translator:
    """Mehrstroke-Uebersetzer mit Ruecknahme (Backspace-Modell)."""

    def __init__(self, dicts: list[dict] | None = None):
        self.dicts = dicts if dicts is not None else default_dicts()
        self.history: list[str] = []     # RTFCRE-Strokes
        self.segments: list[tuple] = []  # (n_strokes, text, glue, cap, lower)
        self._glue = False
        self._cap = False
        self._lower = False

    def lookup(self, strokes: tuple) -> str | None:
        key = "/".join(strokes)
        for d in self.dicts:
            if key in d:
                return d[key]
        return None

    def feed(self, stroke) -> tuple[int, str]:
        """Ein Chord -> (backspaces, text). '*' = letzten loeschen."""
        rtf = stroke_to_rtfcre(stroke)
        if rtf == "*":
            if not self.segments:
                return 0, ""
            n, text, glue, cap, lower = self.segments.pop()
            del self.history[-n:]
            self._glue, self._cap, self._lower = self._flags()
            return len(text), ""
        self.history.append(rtf)
        depth = min(MAX_MATCH, len(self.history))
        match = None
        for j in range(depth, 0, -1):
            raw = self.lookup(tuple(self.history[-j:]))
            if raw is not None:
                match = (j, raw)
                break
        if match is None:
            return 0, ""  # unbekannt: Steno-Fehler, nichts tippen
        j, raw = match
        if isinstance(raw, str) and raw.startswith("/"):
            # thoughtloom-Token (user.json): kein Systemtext
            self.segments.append((j, "", self._glue, self._cap,
                                  self._lower))
            return 0, ""
        # Ueberlappte Segmente zuruecknehmen
        keep = len(self.history) - j
        bs = 0
        covered = sum(s[0] for s in self.segments)
        while covered > keep:
            n, text, _g, _c, _l = self.segments.pop()
            bs += len(text)
            covered -= n
        self._glue, self._cap, self._lower = self._flags()
        at_start = not any(t for _, t, _, _, _ in self.segments)
        text, gn, cn, ln, _satz = _format(raw, self._glue, self._cap,
                                          self._lower, at_start)
        self.segments.append((j, text, gn, cn, ln))
        self._glue, self._cap, self._lower = gn, cn, ln
        return bs, text

    def _flags(self) -> tuple:
        if not self.segments:
            return False, False, False
        _n, _t, g, c, ln = self.segments[-1]
        return g, c, ln


# --- Tippen per uinput (de/nodeadkeys, positionsbasiert) --------------------

def _de_map() -> dict[str, tuple[str, bool]]:
    m: dict[str, tuple[str, bool]] = {}
    low = {c: f"KEY_{c.upper()}" for c in string.ascii_lowercase}
    low["y"], low["z"] = "KEY_Z", "KEY_Y"  # QWERTZ-Tausch
    for ch, code in low.items():
        m[ch] = (code, False)
        m[ch.upper()] = (code, True)
    for d in "1234567890":
        m[d] = (f"KEY_{d}", False)
    m.update({
        " ": ("KEY_SPACE", False), ".": ("KEY_DOT", False),
        ",": ("KEY_COMMA", False), "-": ("KEY_SLASH", False),
        "^": ("KEY_GRAVE", False), "#": ("KEY_BACKSLASH", False),
        "+": ("KEY_RIGHTBRACE", False), "<": ("KEY_102ND", False),
        "\n": ("KEY_ENTER", False), "\t": ("KEY_TAB", False),
        "!": ("KEY_1", True), '"': ("KEY_2", True),
        "$": ("KEY_4", True), "%": ("KEY_5", True),
        "&": ("KEY_6", True), "/": ("KEY_7", True),
        "(": ("KEY_8", True), ")": ("KEY_9", True),
        "=": ("KEY_0", True), "?": ("KEY_COMMA", True),
        ":": ("KEY_DOT", True), ";": ("KEY_COMMA", True),
        "'": ("KEY_BACKSLASH", True), "*": ("KEY_RIGHTBRACE", True),
        ">": ("KEY_102ND", True),
    })
    return m


DE_TYPE_MAP = _de_map()


def type_text(ui, backspaces: int, text: str) -> tuple[int, int]:
    """Loeschen + tippen. Rueckgabe: (getippt, uebersprungen)."""
    from evdev import ecodes
    for _ in range(backspaces):
        ui.write(ecodes.EV_KEY, ecodes.KEY_BACKSPACE, 1)
        ui.write(ecodes.EV_KEY, ecodes.KEY_BACKSPACE, 0)
    ui.syn()
    done = skipped = 0
    shift = ecodes.KEY_LEFTSHIFT
    for ch in text:
        hit = DE_TYPE_MAP.get(ch)
        if hit is None:
            skipped += 1
            continue
        code = getattr(ecodes, hit[0])
        if hit[1]:
            ui.write(ecodes.EV_KEY, shift, 1)
        ui.write(ecodes.EV_KEY, code, 1)
        ui.write(ecodes.EV_KEY, code, 0)
        if hit[1]:
            ui.write(ecodes.EV_KEY, shift, 0)
        done += 1
    ui.syn()
    return done, skipped
