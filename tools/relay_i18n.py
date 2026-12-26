"""Checks the dictionaries in server/i18n and builds server/src/admin_lang.js from them.

    python tools/relay_i18n.py

These are the texts of the relay's window (the administration page). fr.json is
the reference: every other file must have the same keys and the same {0} placeholders,
and no markup at all (the page escapes the texts). Add a text: give it a key in the
20 files, use it in server/src/admin.html with t("key") or th("key"), run this again.
"""
import json, os, re, sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SRC = os.path.join(ROOT, "server", "i18n")
OUT = os.path.join(ROOT, "server", "src", "admin_lang.js")
ORDER = ["en", "fr", "es", "de", "pt-BR", "it", "nl", "sv", "pl", "ru", "uk", "tr", "ar", "hi", "zh", "ja", "ko", "th", "vi", "id"]

marks = lambda s: sorted(re.findall(r"\{\d\}", s))
ref = json.load(open(os.path.join(SRC, "fr.json"), encoding="utf-8"))
out, bad = {}, 0
for code in ORDER:
    path = os.path.join(SRC, code + ".json")
    if not os.path.exists(path):
        print(f"{code}: no dictionary"); bad += 1; continue
    d = json.load(open(path, encoding="utf-8"))
    for k in ref:
        if k not in d or not str(d[k]).strip():
            print(f"{code}: missing {k}"); bad += 1
        elif marks(d[k]) != marks(ref[k]):
            print(f"{code}: placeholders differ in {k}: {d[k]!r}"); bad += 1
        elif re.search(r"<[a-zA-Z/]", d[k]):
            print(f"{code}: markup in {k}: {d[k]!r}"); bad += 1
    for k in d:
        if k not in ref:
            print(f"{code}: unknown key {k}"); bad += 1
    out[code] = {k: d[k] for k in ref if k in d}
if bad:
    sys.exit(f"{bad} problem(s), admin_lang.js not written")

used = set()
for name in (os.path.join("server", "src", "admin.html"), os.path.join("app", "src", "relay.rs")):
    text = open(os.path.join(ROOT, name), encoding="utf-8").read()
    used |= set(re.findall(r'\bth?\("([a-z0-9_]+)"', text)) | set(re.findall(r'data-t="([a-z0-9_]+)"', text)) | set(re.findall(r'message\("([a-z0-9_]+)"', text))
    used |= set(re.findall(r'\btag\("([a-z0-9_]+)"', text))
used |= {"running", "stopped"}   # chosen by a condition in showStatus()
used |= {"dir_private", "dir_pending", "dir_listed", "dir_unreachable", "dir_refused", "dir_offline"}   # t("dir_" + status)
used |= {"ins_voice", "ins_guitar", "ins_bass", "ins_drums", "ins_keys", "ins_other", "track"}   # the INSTRUMENT table of admin.html; same words as ui/i18n
used.discard("dir_")
unknown = sorted(used - set(ref))
if unknown:
    sys.exit("keys used but not in the dictionaries: " + ", ".join(unknown))
unused = sorted(set(ref) - used - {"_name"})
if unused:
    print("not used by the page: " + ", ".join(unused))

body = "// Built by tools/relay_i18n.py from server/i18n/*.json. Do not edit.\nwindow.TUTTI_RELAY_LANG = " + json.dumps(out, ensure_ascii=False, separators=(",", ":")).replace("<", "\\u003c") + ";\n"
with open(OUT + ".tmp", "w", encoding="utf-8", newline="\n") as f:
    f.write(body)
os.replace(OUT + ".tmp", OUT)
print(f"{len(ORDER)} languages, {len(ref)} texts each, {len(body.encode('utf-8'))} bytes -> server/src/admin_lang.js")
