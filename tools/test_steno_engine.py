#!/usr/bin/env python3
"""Tests fuer tools/steno_engine.py (reine Logik, kleine Fake-Dicts)."""
import unittest

from steno_engine import (Translator, _format, stroke_to_rtfcre,
                          DE_TYPE_MAP)


def S(*keys):
    return frozenset(keys)


class TestRtfcre(unittest.TestCase):
    def test_einfach(self):
        self.assertEqual(stroke_to_rtfcre(S("T-", "E", "-F", "-T")), "TEFT")

    def test_rechte_bank_ohne_vokal(self):
        self.assertEqual(stroke_to_rtfcre(S("S-", "-T")), "S-T")

    def test_stern(self):
        self.assertEqual(stroke_to_rtfcre(S("*",)), "*")

    def test_zahlenleiste(self):
        self.assertEqual(
            stroke_to_rtfcre(S("#", "S-", "T-", "O")), "120")


class TestFormat(unittest.TestCase):
    def test_wort(self):
        self.assertEqual(_format("test", False, False, False, True)[0], "test")

    def test_suffix(self):
        self.assertEqual(_format("{^s}", False, False, False)[0], "s")

    def test_komma_klebt(self):
        self.assertEqual(_format("{,}", False, False, False)[0], ",")

    def test_punkt_mit_satz(self):
        text, _g, _c, _l, satz = _format("{.}", False, False, False)
        self.assertEqual(text, ".")
        self.assertTrue(satz)

    def test_fingerspell(self):
        text, gn, cn, _l, _s = _format("{>}{&z}", False, False, False)
        self.assertEqual(text, "Z")
        self.assertTrue(gn)

    def test_praefix(self):
        text, gn, _c, _l, _s = _format("{hydro^}", False, False, False, True)
        self.assertEqual((text, gn), ("hydro", True))

    def test_plover_befehl_leer(self):
        self.assertEqual(
            _format("{PLOVER:TOGGLE}", False, False, False)[0], "")


class TestTranslator(unittest.TestCase):
    def test_einzel(self):
        tr = Translator([{"TEFT": "test"}])
        self.assertEqual(tr.feed(S("T-", "E", "-F", "-T")), (0, "test"))

    def test_suffix_ueber_zwei(self):
        tr = Translator([{"TEFT": "test", "TEFT/-S": "tests"}])
        self.assertEqual(tr.feed(S("T-", "E", "-F", "-T")), (0, "test"))
        bs, text = tr.feed(S("-S",))
        self.assertEqual((bs, text), (4, "tests"))

    def test_satzzeichen_und_gross(self):
        tr = Translator([{"TEFT": "test", "-F": "{.}",
                          "H-L": "hello"}])
        tr.feed(S("T-", "E", "-F", "-T"))
        self.assertEqual(tr.feed(S("-F",)), (0, "."))
        self.assertEqual(tr.feed(S("H-", "-L")), (0, " Hello"))

    def test_stern_loescht(self):
        tr = Translator([{"TEFT": "test"}])
        tr.feed(S("T-", "E", "-F", "-T"))
        self.assertEqual(tr.feed(S("*",)), (4, ""))

    def test_unbekannt_schweigt(self):
        tr = Translator([{"TEFT": "test"}])
        self.assertEqual(tr.feed(S("S-", "T-")), (0, ""))

    def test_combind_token_kein_systemtext(self):
        tr = Translator([{"KART/*N": "/karte-anlegen"}])
        self.assertEqual(
            tr.feed(S("K-", "A", "-R", "-T", "*", "-N")), (0, ""))

    def test_mehrstroke_nur_laengster(self):
        tr = Translator([{"A": "a", "A/-B": "a bee"}])
        self.assertEqual(tr.feed(S("A",)), (0, "a"))
        bs, text = tr.feed(S("-B",))
        self.assertEqual(text, "a bee")
        self.assertEqual(bs, 1)  # "a" zurueck


class TestDeMap(unittest.TestCase):
    def test_qwertz_tausch(self):
        self.assertEqual(DE_TYPE_MAP["y"], ("KEY_Z", False))
        self.assertEqual(DE_TYPE_MAP["z"], ("KEY_Y", False))
        self.assertEqual(DE_TYPE_MAP["Z"], ("KEY_Y", True))

    def test_satzzeichen(self):
        self.assertEqual(DE_TYPE_MAP["?"], ("KEY_COMMA", True))
        self.assertEqual(DE_TYPE_MAP["."], ("KEY_DOT", False))
        self.assertEqual(DE_TYPE_MAP[" "], ("KEY_SPACE", False))


if __name__ == "__main__":
    unittest.main()
