from pathlib import Path
import json, os, re
root = Path(__file__).resolve().parent.parent
doc = (root / 'docs/STENO-ANBINDUNG.md').read_text()
c = json.loads((root / 'rust/thoughtloom-render/chords.json').read_text())['chords']
config = os.environ.get('LAPWING_DESKTOP_CONFIG')
if not config:
    raise SystemExit('Set LAPWING_DESKTOP_CONFIG to the external daemon\'s lapwing.json')
d = json.load(open(config))['chords']['global']
LEFT, VOW, RIGHT = "STKPWHR", "AO*EU", "FRPBLGTSDZ"


def ps(s):
    k = []
    rm = False
    sv = False
    for ch in s:
        if ch == '#':
            k.append('#')
        elif ch == '-':
            rm = True
        elif ch in VOW:
            k.append(ch)
            sv = True
        elif rm or sv:
            k.append('-' + ch)
        elif ch in LEFT:
            k.append(ch + '-')
        else:
            k.append('-' + ch)
    return k


O = ["#", "S-", "T-", "K-", "P-", "W-", "H-", "R-", "A", "O", "*", "E", "U",
     "-F", "-R", "-P", "-B", "-L", "-G", "-T", "-S", "-D", "-Z"]


def cn(k):
    return '+'.join(sorted(set(k), key=lambda x: O.index(x) if x in O else 99))


cm = {cn(x.split('+')) for x in c}
hit = [k for k in d if cn(ps(k)) in cm]
free = [k for k in d if cn(ps(k)) not in cm]
table = set(re.findall(r'^\| `([^`]+)` \| `/', doc, re.M))
print(f"chords.json: {len(c)} (Doku: 74)")
print(f"Desktop: {len(d)} (Doku: 63)")
print(f"Kollisionen: {len(hit)} (Doku: 30)")
print(f"frei: {len(free)} (Doku: 33)")
print(f"Tabellenzeilen: {len(table)} (muss {len(hit)})")
print("fehlt in Tabelle:", sorted(set(hit) - table), "| zuviel:", sorted(table - set(hit)))
