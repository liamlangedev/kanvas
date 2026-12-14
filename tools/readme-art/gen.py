#!/usr/bin/env python3
"""Generate the kanvas README graphics as SVG. Colours, edge markers and
role styles mirror rust/kanvas-render/src/{color,edges}.rs."""
import math, sys, os
from html import escape

OUT = sys.argv[1]

BG0 = "#1d2021"; BG = "#282828"; BG_SOFT = "#32302f"; BG1 = "#3c3836"; BG2 = "#504945"
GRAY1 = "#7c6f64"; GRAY2 = "#665c54"; FG0 = "#fbf1c7"; FG1 = "#ebdbb2"; MUTED = "#a89984"
BLUE = "#83a598"; YELLOW = "#fabd2f"; GREEN = "#b8bb26"; RED = "#fb4934"
PURPLE = "#d3869b"; AQUA = "#8ec07c"; ORANGE = "#fe8019"

SANS = "Ubuntu Sans, Ubuntu, system-ui, sans-serif"
MONO = "JetBrains Mono, DejaVu Sans Mono, monospace"

ROLES = {  # key: (bg, frame, glyph, english label, UI label)
    "statement":    (BG1, GRAY1, "",       "Statement",  "Aussage"),
    "question":     (BG_SOFT, YELLOW, "?", "Question",   "Frage"),
    "axiom":        (BG2, RED, "!",        "Axiom",      "Kernpunkt"),
    "action":       (BG, GREEN, "[ ]",     "Action",     "Aufgabe"),
    "definition":   (GRAY2, BLUE, "#",     "Definition", "Begriff"),
    "code":         (BG, PURPLE, "{}",     "Code",       "Code"),
    "beleg":        (BG_SOFT, ORANGE, "▮", "Evidence", "Beleg"),
    "ziel":         (BG2, AQUA, "◎",  "Goal",       "Ziel"),
    "entscheidung": (BG, MUTED, "✓",  "Decision",   "Entscheidung"),
}

# predicate: (colour, marker, arrow, marker_at_origin)  -- edges.rs::edge_style
EDGES = {
    "sys:child":       (GRAY1, None, True, False),
    "sys:part_of":     (GRAY1, "diamond", True, True),
    "sys:alternative": (GRAY1, "bars", False, False),
    "sys:relates":     (GRAY1, None, False, False),
    "sys:causes":      (YELLOW, None, True, False),
    "sys:pipeline":    (BLUE, "chevron", False, False),
    "sys:because":     (PURPLE, "dots", True, False),
    "sys:example":     (PURPLE, "square", True, False),
    "sys:conflicts":   (RED, "x", False, False),
    "sys:replaces":    (MUTED, "chevron", True, False),
}
LINE_WIDTH, ARROW_LEN, ARROW_HALF, MARKER_STROKE = 4.5, 20.0, 9.0, 3.5


def t(x, y, s, size=16, fill=FG0, weight=400, family=SANS, anchor="start", extra=""):
    return (f'<text x="{x:.1f}" y="{y:.1f}" font-family="{family}" font-size="{size}" '
            f'font-weight="{weight}" fill="{fill}" text-anchor="{anchor}" {extra}>{escape(s)}</text>')


def seg(a, b, w, c):
    return (f'<line x1="{a[0]:.2f}" y1="{a[1]:.2f}" x2="{b[0]:.2f}" y2="{b[1]:.2f}" '
            f'stroke="{c}" stroke-width="{w}" stroke-linecap="round"/>')


def poly(pts, c):
    return f'<polygon points="{" ".join(f"{x:.2f},{y:.2f}" for x, y in pts)}" fill="{c}"/>'


def edge(pa, pb, pred, scale=1.0):
    """Port of edges.rs::push_edge for a straight segment pa->pb."""
    col, marker, arrow, at_origin = EDGES[pred]
    dx, dy = pb[0] - pa[0], pb[1] - pa[1]
    ln = math.hypot(dx, dy)
    u = (dx / ln, dy / ln); n = (-u[1], u[0])
    out = [seg(pa, pb, LINE_WIDTH * scale, col)]
    sc = scale
    mid = ((pa[0] + pb[0]) / 2, (pa[1] + pb[1]) / 2)
    tip = (mid[0] + u[0] * ARROW_LEN * sc / 2, mid[1] + u[1] * ARROW_LEN * sc / 2)
    if arrow:
        base = (tip[0] - u[0] * ARROW_LEN * sc, tip[1] - u[1] * ARROW_LEN * sc)
        out.append(poly([tip, (base[0] + n[0] * ARROW_HALF * sc, base[1] + n[1] * ARROW_HALF * sc),
                         (base[0] - n[0] * ARROW_HALF * sc, base[1] - n[1] * ARROW_HALF * sc)], col))
    if marker:
        if at_origin:
            c = (pa[0] + u[0] * 16 * sc, pa[1] + u[1] * 16 * sc)
        else:
            mb = (ARROW_LEN * sc + 14 * sc) if arrow else 0
            c = (tip[0] - u[0] * mb, tip[1] - u[1] * mb)
        pt = lambda du, dn: (c[0] + u[0] * du + n[0] * dn, c[1] + u[1] * du + n[1] * dn)
        sw = MARKER_STROKE * sc
        if marker == "x":
            a = 9 * sc
            out += [seg(pt(a, a), pt(-a, -a), sw, col), seg(pt(a, -a), pt(-a, a), sw, col)]
        elif marker == "chevron":
            for off in (10 * sc, -2 * sc):
                out += [seg(pt(off, 0), pt(off - 9 * sc, 8 * sc), sw, col),
                        seg(pt(off, 0), pt(off - 9 * sc, -8 * sc), sw, col)]
        elif marker == "diamond":
            out.append(poly([pt(10 * sc, 0), pt(0, 7 * sc), pt(-10 * sc, 0), pt(0, -7 * sc)], col))
        elif marker == "square":
            h = 7 * sc
            out.append(f'<rect x="{c[0]-h:.2f}" y="{c[1]-h:.2f}" width="{2*h:.2f}" height="{2*h:.2f}" fill="{col}"/>')
        elif marker == "dots":
            for p in (pt(8 * sc, 0), pt(-5 * sc, 5.5 * sc), pt(-5 * sc, -5.5 * sc)):
                out.append(f'<circle cx="{p[0]:.2f}" cy="{p[1]:.2f}" r="{3*sc:.2f}" fill="{col}"/>')
        elif marker == "bars":
            for off in (5 * sc, -5 * sc):
                out.append(seg(pt(off, 8 * sc), pt(off, -8 * sc), sw, col))
    return "".join(out)


def clip(box, toward):
    """Point where the line from the box centre to `toward` leaves the box."""
    x, y, w, h = box
    cx, cy = x + w / 2, y + h / 2
    dx, dy = toward[0] - cx, toward[1] - cy
    s = min((w / 2) / abs(dx) if dx else 1e9, (h / 2) / abs(dy) if dy else 1e9)
    return (cx + dx * s, cy + dy * s)


def center(b):
    return (b[0] + b[2] / 2, b[1] + b[3] / 2)


def link(a, b, pred, gap=6, scale=1.0):
    pa, pb = clip(a, center(b)), clip(b, center(a))
    d = math.hypot(pb[0] - pa[0], pb[1] - pa[1])
    u = ((pb[0] - pa[0]) / d, (pb[1] - pa[1]) / d)
    pa = (pa[0] + u[0] * gap, pa[1] + u[1] * gap)
    pb = (pb[0] - u[0] * gap, pb[1] - u[1] * gap)
    return edge(pa, pb, pred, scale)


def note(box, role, lines, size=16, label=True, mono=False):
    bg, frame, glyph, en, _ = ROLES[role]
    x, y, w, h = box
    o = [f'<rect x="{x}" y="{y}" width="{w}" height="{h}" fill="{bg}"/>',
         f'<rect x="{x}" y="{y}" width="{w}" height="6" fill="{frame}"/>']
    ty = y + 30
    if label:
        lab = (glyph + "  " if glyph else "") + role
        o.append(t(x + 14, y + 26, lab, 12, frame, 600, MONO))
        ty = y + 52
    for i, line in enumerate(lines):
        o.append(t(x + 14, ty + i * (size + 7), line, size, AQUA if mono else FG0,
                   400, MONO if mono else SANS))
    return "".join(o)


def header(eyebrow, title, sub, w, y=0):
    return (t(48, y + 54, eyebrow, 14, YELLOW, 700, MONO, extra='letter-spacing="2"') +
            t(48, y + 98, title, 36, FG0, 700) +
            t(48, y + 130, sub, 18, MUTED) +
            f'<rect x="48" y="{y+156}" width="{w-96}" height="2" fill="{BG1}"/>')


def svg(w, h, body, title):
    return (f'<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}" '
            f'role="img"><title>{escape(title)}</title>'
            f'<rect width="{w}" height="{h}" fill="{BG0}"/>{body}</svg>')


def dotgrid(x0, y0, x1, y1, step=24, col="#2e3133"):
    return (f'<pattern id="dots" x="{x0}" y="{y0}" width="{step}" height="{step}" patternUnits="userSpaceOnUse">'
            f'<rect width="3" height="3" fill="{col}"/></pattern>'
            f'<rect x="{x0}" y="{y0}" width="{x1-x0}" height="{y1-y0}" fill="url(#dots)"/>')


def mark(x, y, s):
    """Logo: six role-coloured squares on a squared graph."""
    k = s / 180
    g = [f'<g transform="translate({x},{y}) scale({k})">',
         '<path d="M43 46h94M43 46v90h94M137 46v90M43 91h94" fill="none" stroke="#a89984" stroke-width="8" stroke-linecap="square"/>']
    for (px, py), c in zip([(27, 30), (121, 30), (27, 75), (121, 75), (27, 120), (121, 120)],
                           [BLUE, YELLOW, RED, GREEN, PURPLE, AQUA]):
        g.append(f'<rect x="{px}" y="{py}" width="32" height="32" fill="{BG}" stroke="{c}" stroke-width="7"/>')
    g.append("</g>")
    return "".join(g)


def write(name, content):
    with open(os.path.join(OUT, name + ".svg"), "w") as f:
        f.write(content)


# ---------------------------------------------------------------- hero
def hero():
    W, H = 1280, 420
    b = [dotgrid(660, 0, W, H),
         f'<linearGradient id="fade" x1="0" x2="1"><stop offset="0" stop-color="{BG0}"/>'
         f'<stop offset="1" stop-color="{BG0}" stop-opacity="0"/></linearGradient>'
         f'<rect x="660" y="0" width="120" height="{H}" fill="url(#fade)"/>',
         f'<rect x="0" y="0" width="8" height="{H}" fill="{YELLOW}"/>',
         mark(64, 118, 84),
         t(168, 186, "kanvas", 96, FG0, 700, extra='letter-spacing="-2"'),
         t(68, 250, "A spatial canvas for thinking, linking and recall.", 25, FG1),
         ]
    chips = [("local-first", YELLOW), ("Rust + wgpu", ORANGE), ("SQLite", BLUE), ("FSRS-6", AQUA)]
    x = 68
    for label, c in chips:
        w = 26 + len(label) * 9.6
        b.append(f'<rect x="{x}" y="288" width="{w:.0f}" height="34" fill="{BG}" stroke="{c}" stroke-width="2"/>')
        b.append(t(x + 13, 310, label, 15, c, 600, MONO))
        x += w + 12
    Q = (690, 28, 232, 76); Y = (1024, 28, 232, 76)
    S = (842, 172, 266, 76)
    E = (690, 316, 232, 76); G = (1024, 316, 232, 76)
    b += [link(S, Q, "sys:because"), link(S, Y, "sys:conflicts"),
          link(E, S, "sys:part_of"), link(S, G, "sys:pipeline")]
    b += [note(Q, "question", ["Why are the rings so thin?"]),
          note(Y, "axiom", ["The rings are young."]),
          note(S, "statement", ["Collisions damp vertical motion."]),
          note(E, "beleg", ["Cassini occultation scans"]),
          note(G, "ziel", ["Explain the E ring"])]
    write("hero", svg(W, H, "".join(b), "kanvas: a spatial canvas for thinking, linking and recall"))


# ---------------------------------------------------------------- relations
def relations():
    W = 1280
    names = [("sys:child", "Child"), ("sys:part_of", "Part of"), ("sys:alternative", "Alternative"),
             ("sys:relates", "Relates"), ("sys:causes", "Causes"), ("sys:pipeline", "Pipeline"),
             ("sys:because", "Because"), ("sys:example", "Example"), ("sys:conflicts", "Conflicts"),
             ("sys:replaces", "Replaces")]
    descr = {None: "", "diamond": "diamond at source", "bars": "parallel bars", "chevron": "double chevron",
             "dots": "three dots", "square": "square", "x": "cross"}
    cw, ch, gap, x0, y0 = 224, 196, 22, 48, 190
    b = [header("RELATIONS · 10 PREDICATES", "Every edge says what it means",
                "Colour, marker and direction, ported 1:1 from the renderer’s edge styles.", W)]
    for i, (pred, name) in enumerate(names):
        col, marker, arrow, _ = EDGES[pred]
        x = x0 + (i % 5) * (cw + gap); y = y0 + (i // 5) * (ch + gap)
        b.append(f'<rect x="{x}" y="{y}" width="{cw}" height="{ch}" fill="{BG}"/>')
        b.append(f'<rect x="{x}" y="{y}" width="{cw}" height="4" fill="{col}"/>')
        b.append(t(x + 18, y + 40, name, 22, FG0, 700))
        b.append(t(x + 18, y + 64, pred, 13, col, 600, MONO))
        A = (x + 18, y + 98, 26, 26); B = (x + cw - 44, y + 98, 26, 26)
        for bx in (A, B):
            b.append(f'<rect x="{bx[0]}" y="{bx[1]}" width="26" height="26" fill="{BG1}" stroke="{GRAY2}" stroke-width="2"/>')
        b.append(t(A[0] + 13, A[1] + 18, "A", 13, MUTED, 700, MONO, "middle"))
        b.append(t(B[0] + 13, B[1] + 18, "B", 13, MUTED, 700, MONO, "middle"))
        b.append(edge((A[0] + 32, y + 111), (B[0] - 6, y + 111), pred))
        d = "directed" if arrow else "undirected"
        if descr[marker]:
            d += " · " + descr[marker]
        b.append(t(x + 18, y + ch - 22, d, 14, MUTED))
    H = y0 + 2 * ch + gap + 48
    write("relations", svg(W, H, "".join(b), "The ten edge predicates of kanvas"))


# ---------------------------------------------------------------- roles
def roles():
    W = 1280
    ex = {"statement": "A thought, written down.", "question": "What do I want to know?",
          "axiom": "An assumption everything rests on.", "action": "Something to do.",
          "definition": "A precise meaning.", "code": "fn period(a) = a.powf(1.5)",
          "beleg": "What supports the claim?", "ziel": "Where this is heading.",
          "entscheidung": "What we chose, and why."}
    cw, ch, gap, x0, y0 = 376, 112, 22, 48, 190
    b = [header("NOTES · 9 ROLES", "The right shape for every thought",
                "Background and frame per role, straight from the renderer’s Gruvbox palette.", W)]
    for i, (key, (bg, frame, glyph, en, ui)) in enumerate(ROLES.items()):
        x = x0 + (i % 3) * (cw + gap); y = y0 + (i // 3) * (ch + gap)
        b.append(f'<rect x="{x}" y="{y}" width="{cw}" height="{ch}" fill="{bg}"/>')
        b.append(f'<rect x="{x}" y="{y}" width="{cw}" height="6" fill="{frame}"/>')
        b.append(t(x + 46, y + 18, glyph, 30, frame, 700, MONO, "middle",
                   'dominant-baseline="hanging"') if glyph else "")
        b.append(t(x + 92, y + 44, en, 22, FG0, 700))
        b.append(t(x + cw - 18, y + 42, key, 13, frame, 600, MONO, "end"))
        mono = key == "code"
        b.append(t(x + 92, y + 80, ex[key], 15, AQUA if mono else FG1, 400, MONO if mono else SANS))
    H = y0 + 3 * ch + 2 * gap + 48
    write("roles", svg(W, H, "".join(b), "The nine note roles of kanvas"))


# ---------------------------------------------------------------- orbits
def orbits():
    W = 1280
    planets = [("Mercury", "88 days"), ("Venus", "225 days"), ("Earth", "365 days"), ("Mars", "687 days"),
               ("Jupiter", "11.9 years"), ("Saturn", "29.5 years"), ("Uranus", "84 years"), ("Neptune", "165 years")]
    pw, ph, pg, px0, py = 136, 88, 14, 48, 470
    pb = [(px0 + i * (pw + pg), py, pw, ph) for i in range(8)]
    b = [header("EXAMPLE · A SMALL CANVAS", "One question, eight answers",
                "A question note, three definitions and eight pieces of evidence, linked with sys:child.", W)]
    Q = (W / 2 - 220, 200, 440, 80)
    def gbox(i0, i1, w=240):
        cx = (center(pb[i0])[0] + center(pb[i1])[0]) / 2
        return (cx - w / 2, 330, w, 80)
    groups = [(gbox(0, 3), "Rocky planets", (0, 4)), (gbox(4, 5), "Gas giants", (4, 6)),
              (gbox(6, 7), "Ice giants", (6, 8))]
    for g, _, (a, z) in groups:
        b.append(link(Q, g, "sys:child", gap=4, scale=0.8))
        for i in range(a, z):
            b.append(link(g, pb[i], "sys:child", gap=4, scale=0.8))
    b.append(note(Q, "question", ["How long is a year on each planet?"], 19))
    for g, label, _ in groups:
        b.append(note(g, "definition", [label], 17))
    for box, (name, per) in zip(pb, planets):
        x, y, w, h = box
        bg, frame = ROLES["beleg"][:2]
        b.append(f'<rect x="{x}" y="{y}" width="{w}" height="{h}" fill="{bg}"/>')
        b.append(f'<rect x="{x}" y="{y}" width="{w}" height="6" fill="{frame}"/>')
        b.append(t(x + 14, y + 38, name, 18, FG0, 700))
        b.append(t(x + 14, y + 66, per, 15, ORANGE, 600, MONO))
    H = py + ph + 48
    write("orbits", svg(W, H, "".join(b), "Example canvas: orbital periods of the eight planets"))


# ---------------------------------------------------------------- recall
def recall():
    W = 1280
    b = [header("RECALL · FSRS-6", "Cut a region out of the graph and learn it",
                "Cards stay live: they resolve against the graph every time they come up.", W)]
    y0 = 190; pw = 581; ph = 330
    # left: region card
    L = (48, y0, pw, ph)
    b.append(f'<rect x="{L[0]}" y="{L[1]}" width="{pw}" height="{ph}" fill="{BG}"/>')
    b.append(f'<rect x="{L[0]}" y="{L[1]}" width="{pw}" height="4" fill="{YELLOW}"/>')
    b.append(t(L[0] + 24, y0 + 44, "Region card", 24, FG0, 700))
    b.append(t(L[0] + pw - 24, y0 + 42, "kind = region", 13, YELLOW, 600, MONO, "end"))
    for j, (form, desc) in enumerate([("kontext", "notes keep frame, text hidden"),
                                      ("gegend", "only coloured silhouettes")]):
        fx = L[0] + 24 + j * 276; fy = y0 + 72; fw = 257; fh = 170
        b.append(f'<rect x="{fx}" y="{fy}" width="{fw}" height="{fh}" fill="{BG0}" '
                 f'stroke="{GRAY2}" stroke-width="2" stroke-dasharray="6 5"/>')
        n1 = (fx + 16, fy + 20, 96, 46); n2 = (fx + 145, fy + 104, 96, 46)
        b.append(link(n1, n2, "sys:causes", gap=3, scale=0.6))
        for nb, c in ((n1, BLUE), (n2, PURPLE)):
            if form == "kontext":
                b.append(f'<rect x="{nb[0]}" y="{nb[1]}" width="{nb[2]}" height="{nb[3]}" fill="{BG1}"/>')
                b.append(f'<rect x="{nb[0]}" y="{nb[1]}" width="{nb[2]}" height="5" fill="{c}"/>')
                b.append(f'<rect x="{nb[0]+10}" y="{nb[1]+18}" width="{nb[2]-30}" height="7" fill="{GRAY2}"/>')
                b.append(f'<rect x="{nb[0]+10}" y="{nb[1]+31}" width="{nb[2]-50}" height="7" fill="{GRAY2}"/>')
            else:
                b.append(f'<rect x="{nb[0]}" y="{nb[1]}" width="{nb[2]}" height="{nb[3]}" fill="{c}"/>')
        b.append(t(fx, fy + fh + 30, f"form = {form}", 14, FG0, 600, MONO))
        b.append(t(fx, fy + fh + 54, desc, 15, MUTED))
    # right: question card
    R = (48 + pw + 22, y0, pw, ph)
    b.append(f'<rect x="{R[0]}" y="{R[1]}" width="{pw}" height="{ph}" fill="{BG}"/>')
    b.append(f'<rect x="{R[0]}" y="{R[1]}" width="{pw}" height="4" fill="{AQUA}"/>')
    b.append(t(R[0] + 24, y0 + 44, "Question card", 24, FG0, 700))
    b.append(t(R[0] + pw - 24, y0 + 42, "kind = frage", 13, AQUA, 600, MONO, "end"))
    qn = (R[0] + 24, y0 + 72, 300, 80); an = (R[0] + 24, y0 + 226, 300, 80)
    b.append(link(an, qn, "sys:because", gap=4, scale=0.8))
    b.append(note(qn, "question", ["What feeds the E ring?"], 16))
    b.append(note(an, "statement", ["Ice jets on Enceladus."], 16))
    b.append(t(R[0] + 352, y0 + 112, "Prompt: the question note.", 15, FG1))
    b.append(t(R[0] + 352, y0 + 136, "Answer: the linked note,", 15, FG1))
    b.append(t(R[0] + 352, y0 + 160, "revealed on demand.", 15, FG1))
    b.append(t(R[0] + 352, y0 + 258, "Edit the note on the canvas", 15, MUTED))
    b.append(t(R[0] + 352, y0 + 282, "and the card follows.", 15, MUTED))
    # ratings
    ry = y0 + ph + 40
    b.append(t(48, ry + 6, "THEN RATE YOURSELF", 14, YELLOW, 700, MONO, extra='letter-spacing="2"'))
    rw = (W - 96 - 3 * 22) / 4
    for i, (n, name, d, c) in enumerate([(1, "Again", "forgot it, start over", RED),
                                         (2, "Hard", "got it, with effort", ORANGE),
                                         (3, "Good", "recalled correctly", GREEN),
                                         (4, "Easy", "instant, no effort", AQUA)]):
        x = 48 + i * (rw + 22)
        b.append(f'<rect x="{x:.1f}" y="{ry+24}" width="{rw:.1f}" height="92" fill="{BG}"/>')
        b.append(f'<rect x="{x:.1f}" y="{ry+24}" width="6" height="92" fill="{c}"/>')
        b.append(t(x + 30, ry + 82, str(n), 40, c, 700, MONO))
        b.append(t(x + 80, ry + 64, name, 22, FG0, 700))
        b.append(t(x + 80, ry + 92, d, 15, MUTED))
    H = ry + 24 + 92 + 48
    write("recall", svg(W, H, "".join(b), "Region cards, question cards and FSRS ratings"))


# ---------------------------------------------------------------- architecture
def architecture():
    W = 1280
    b = [header("ARCHITECTURE · 4 CRATES", "One writer, many readers",
                "The graph is read through a read-only connection; every change goes through one transaction.", W)]
    def box(bx, title, sub, col, mono=True):
        x, y, w, h = bx
        return (f'<rect x="{x}" y="{y}" width="{w}" height="{h}" fill="{BG}"/>'
                f'<rect x="{x}" y="{y}" width="{w}" height="5" fill="{col}"/>' +
                t(x + 20, y + 40, title, 20, FG0, 700, MONO if mono else SANS) +
                "".join(t(x + 20, y + 68 + i * 22, s, 15, MUTED) for i, s in enumerate(sub)))
    render = (48, 196, 1184, 92)
    core = (48, 370, 352, 120); kartei = (464, 370, 352, 120); inp = (880, 370, 352, 120)
    store = (48, 572, 352, 64); kdb = (464, 572, 352, 64); daemon = (880, 572, 352, 64)
    arrows = [((224, 288), (224, 370), YELLOW), ((640, 288), (640, 370), AQUA), ((1056, 288), (1056, 370), BLUE),
              ((464, 430), (400, 430), AQUA),
              ((224, 490), (224, 572), YELLOW), ((640, 490), (640, 572), AQUA), ((1056, 572), (1056, 490), BLUE)]
    for a, z, c in arrows:
        b.append(edge(a, z, "sys:child", 0.8).replace(GRAY1, c))
    b.append(box(render, "kanvas-render", ["winit window · wgpu batched renderer · spatial culling · text atlas · images · egui panels"], ORANGE))
    b.append(box(core, "kanvas-core", ["graph model · canvas session · undo", "FTS5 search · Rhai workflows"], YELLOW))
    b.append(box(kartei, "kanvas-kartei", ["FSRS-6 scheduling · card sets", "live resolution against the graph"], AQUA))
    b.append(box(inp, "kanvas-input", ["JSON-lines over a UNIX socket", "optional stenography strokes"], BLUE))
    for bx, title, col in ((store, "store.sqlite3  +  media/", YELLOW), (kdb, "kartei.sqlite3", AQUA),
                           (daemon, "external steno daemon", BLUE)):
        x, y, w, h = bx
        b.append(f'<rect x="{x}" y="{y}" width="{w}" height="{h}" fill="{BG0}" stroke="{col}" stroke-width="2" stroke-dasharray="7 5"/>')
        b.append(t(x + w / 2, y + 39, title, 17, col, 600, MONO, "middle"))
    H = 636 + 44
    write("architecture", svg(W, H, "".join(b), "kanvas architecture"))


for f in (hero, relations, roles, orbits, recall, architecture):
    f()
print("ok")
