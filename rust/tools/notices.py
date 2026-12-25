#!/usr/bin/env python3
"""Bibliotheques Rust livrees avec le serveur et le poste.

  python3 tools/notices.py            ecrit THIRD-PARTY-NOTICES.md (liste, version, licence, projet)
  python3 tools/notices.py --check    echoue si ce fichier n'est plus a jour
  python3 tools/notices.py --texts X  ecrit dans X les textes de licence complets, a livrer avec les programmes
"""
import json
import pathlib
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
LISTING = ROOT / "THIRD-PARTY-NOTICES.md"
PROGRAMS = [
    ("radio-server-host", "Serveur", ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"]),
    ("radio-client-desktop", "Poste", ["x86_64-pc-windows-msvc", "x86_64-apple-darwin", "aarch64-apple-darwin", "x86_64-unknown-linux-gnu"]),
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


def listing(known):
    text = [
        "# Bibliothèques Rust livrées",
        "",
        "Écrit par `python3 tools/notices.py`, à relancer à chaque changement de dépendance. Chaque bibliothèque reste sous sa propre licence ;",
        "les textes complets s'obtiennent avec `python3 tools/notices.py --texts <fichier>`. Le code repris d'autres projets, les polices et les",
        "programmes externes sont dans le [fichier principal](../THIRD-PARTY-NOTICES.md).",
    ]
    for program, title, targets in PROGRAMS:
        text += ["", f"## {title}", "", "| Bibliothèque | Version | Licence | Projet |", "|---|---|---|---|"]
        for key in sorted(shipped(program, targets)):
            package = known[key]
            licence = package["license"] or f"voir `{package['license_file']}`"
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
        if LISTING.read_text(encoding="utf-8") != listing(known):
            sys.exit("THIRD-PARTY-NOTICES.md n'est plus à jour : python3 tools/notices.py")
    else:
        LISTING.write_text(listing(known), encoding="utf-8")


main()
