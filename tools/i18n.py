"""Checks the dictionaries in ui/i18n and builds ui/web/lang.js from them.

    python tools/i18n.py

fr.json is the reference: every other file must have the same keys, the same
{0} placeholders and the same tags. Add a text: give it a key in the 20 files,
use it in the page (data-t="key") or the script (t("key")), run this again.
"""
import json, os, re, sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SRC = os.path.join(ROOT, "ui", "i18n")
OUT = os.path.join(ROOT, "ui", "web", "lang.js")
ORDER = ["en", "fr", "es", "de", "pt-BR", "it", "nl", "sv", "pl", "ru", "uk", "tr", "ar", "hi", "zh", "ja", "ko", "th", "vi", "id"]
SHORT = {"smp": 5, "roundtrip": 5, "pan_l": 1, "pan_c": 1, "pan_r": 1}

marks = lambda s: sorted(re.findall(r"\{\d\}|</?b>", s))
ref = json.load(open(os.path.join(SRC, "fr.json"), encoding="utf-8"))
out, bad = {}, 0
for code in ORDER:
    d = json.load(open(os.path.join(SRC, code + ".json"), encoding="utf-8"))
    for k in ref:
        if k not in d or not str(d[k]).strip():
            print(f"{code}: missing {k}"); bad += 1
        elif marks(d[k]) != marks(ref[k]):
            print(f"{code}: placeholders differ in {k}: {d[k]!r}"); bad += 1
        elif k in SHORT and len(d[k]) > SHORT[k]:
            print(f"{code}: {k} too long: {d[k]!r}"); bad += 1
    for k in d:
        if k not in ref:
            print(f"{code}: unknown key {k}"); bad += 1
    out[code] = {k: d[k] for k in ref if k in d}
if bad:
    sys.exit(f"{bad} problem(s), lang.js not written")

# Keys used by the page and the script must all exist.
used = set()
for name in ("index.html", "app.js"):
    text = open(os.path.join(ROOT, "ui", "web", name), encoding="utf-8").read()
    used |= set(re.findall(r'data-t[hpte]?="([a-z0-9_]+)"', text)) | set(re.findall(r'\bt\("([a-z0-9_]+)"', text))
unknown = sorted(used - set(ref))
if unknown:
    sys.exit("keys used but not in the dictionaries: " + ", ".join(unknown))

body = "// Built by tools/i18n.py from ui/i18n/*.json. Do not edit.\nwindow.TUTTI_LANG = " + json.dumps(out, ensure_ascii=False, separators=(",", ":")).replace("<", "\\u003c") + ";\n"
with open(OUT + ".tmp", "w", encoding="utf-8", newline="\n") as f:
    f.write(body)
os.replace(OUT + ".tmp", OUT)
print(f"{len(ORDER)} languages, {len(ref)} texts each, {len(body.encode('utf-8'))} bytes -> ui/web/lang.js")
