#!/usr/bin/env python3
"""Bibliotheques Rust livrees avec le serveur et le poste.

  python3 tools/notices.py            ecrit THIRD-PARTY-NOTICES.md et .fr.md (liste, version, licence, projet)
  python3 tools/notices.py --check    echoue si ces fichiers ne sont plus a jour
  python3 tools/notices.py --texts X  ecrit dans X les textes de licence complets, a livrer avec les programmes
"""
import json
import pathlib
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
LISTINGS = {"en": ROOT / "THIRD-PARTY-NOTICES.md", "fr": ROOT / "THIRD-PARTY-NOTICES.fr.md"}
PROGRAMS = [
    ("radio-server-host", {"en": "Server", "fr": "Serveur"}, ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"]),
    ("radio-client-desktop", {"en": "Studio app", "fr": "Poste"}, ["x86_64-pc-windows-msvc", "x86_64-apple-darwin", "aarch64-apple-darwin", "x86_64-unknown-linux-gnu"]),
]


def cargo(*args):
    return subprocess.run(["cargo", *args], cwd=ROOT, check=True, capture_output=True, text=True, encoding="utf-8").stdout


def shipped(program, targets):
    """Paquets lies au programme : ni ceux des tests, ni ceux de la construction, ni les notres."""
    found = set()
    for target in targets:
        out = cargo("tree", "--locked", "-p", program, "--target", target, "-e", "normal,no-proc-macro", "--prefix", "none", "-f", "{p}")
        for line in out.splitlines():
            name, version = line.split()[:2]
            if not name.startswith("radio-"):
                found.add((name, version.lstrip("v")))
    return found


def packages():
    data = json.loads(cargo("metadata", "--locked", "--format-version", "1"))
    return {(p["name"], p["version"]): p for p in data["packages"]}


HEADERS = {
    "en": """# Rust libraries shipped

**English** · [Français](THIRD-PARTY-NOTICES.fr.md)

Written by `python3 tools/notices.py`, to run again whenever a dependency changes. Each library keeps its own license; the full texts come from
`python3 tools/notices.py --texts <file>`. Code taken from other projects, fonts and external programs are in the
[main file](../THIRD-PARTY-NOTICES.md).""",
    "fr": """# Bibliothèques Rust livrées

[English](THIRD-PARTY-NOTICES.md) · **Français**

Écrit par `python3 tools/notices.py`, à relancer à chaque changement de dépendance. Chaque bibliothèque reste sous sa propre licence ;
les textes complets s'obtiennent avec `python3 tools/notices.py --texts <fichier>`. Le code repris d'autres projets, les polices et les
programmes externes sont dans le [fichier principal](../THIRD-PARTY-NOTICES.fr.md).""",
}
COLUMNS = {"en": "| Library | Version | License | Project |", "fr": "| Bibliothèque | Version | Licence | Projet |"}
SEE = {"en": "see", "fr": "voir"}


def listings(known):
    keys = {program: sorted(shipped(program, targets)) for program, _, targets in PROGRAMS}
    return {lang: listing(known, keys, lang) for lang in LISTINGS}


def listing(known, keys, lang):
    text = [HEADERS[lang]]
    for program, title, _ in PROGRAMS:
        text += ["", f"## {title[lang]}", "", COLUMNS[lang], "|---|---|---|---|"]
        for key in keys[program]:
            package = known[key]
            licence = package["license"] or f"{SEE[lang]} `{package['license_file']}`"
            page = package["repository"] or package["homepage"] or f"https://crates.io/crates/{key[0]}"
            text.append(f"| {key[0]} | {key[1]} | {licence} | {page} |")
    return "\n".join(text) + "\n"


def texts(known):
    keys = sorted(set().union(*(shipped(program, targets) for program, _, targets in PROGRAMS)))
    users, bare = {}, []
    for key in keys:
        folder = pathlib.Path(known[key]["manifest_path"]).parent
        files = [f for f in sorted(folder.iterdir()) if f.is_file() and f.name.upper().startswith(("LICEN", "COPYING", "NOTICE", "UNLICENSE", "COPYRIGHT"))]
        for file in files:
            users.setdefault(file.read_text(encoding="utf-8", errors="replace").strip(), []).append(" ".join(key))
        if not files:
            bare.append(f"{' '.join(key)} : {known[key]['license']}, {known[key]['repository']}")
    parts = [", ".join(dict.fromkeys(names)) + "\n\n" + body for body, names in users.items()]
    if bare:
        parts.append("Publiées sans texte de licence joint :\n\n" + "\n".join(bare))
    return ("\n\n" + "=" * 100 + "\n\n").join(parts) + "\n"


def main():
    known = packages()
    if sys.argv[1:2] == ["--texts"]:
        pathlib.Path(sys.argv[2]).write_text(texts(known), encoding="utf-8")
    elif sys.argv[1:] == ["--check"]:
        for lang, text in listings(known).items():
            if not LISTINGS[lang].exists() or LISTINGS[lang].read_text(encoding="utf-8") != text:
                sys.exit(f"{LISTINGS[lang].name} is out of date: python3 tools/notices.py")
    else:
        for lang, text in listings(known).items():
            LISTINGS[lang].write_text(text, encoding="utf-8")


main()
