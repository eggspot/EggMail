#!/usr/bin/env python3
"""Writes the licences of everything that is compiled into the server or bundled into the two web apps.

    python3 .github/scripts/third-party-notices.py THIRD-PARTY-NOTICES.txt

Needs `cargo` with the crates of Cargo.lock downloaded (`cargo fetch --locked`) and `npm ci` run in dashboard/ and webmail/.
"""
import argparse
import json
import pathlib
import subprocess
import sys

SERVER = "eggmail-server"
WEB_APPS = ("dashboard", "webmail")
LICENCE_FILE_NAMES = ("license", "licence", "copying", "notice", "copyright", "unlicense")
STANDARD_LIBRARY = {
    "name": "Rust standard library",
    "version": "",
    "licence": "MIT OR Apache-2.0",
    "source": "https://github.com/rust-lang/rust",
    "texts": [],
}


def licence_texts(directory, named=None):
    files = {path for path in directory.iterdir() if path.is_file() and path.name.lower().startswith(LICENCE_FILE_NAMES)}
    if named and (directory / named).is_file():
        files.add(directory / named)
    texts = [path.read_text(encoding="utf-8", errors="replace").replace("\r\n", "\n").strip() for path in sorted(files)]
    return [text for text in texts if text]


def crates():
    command = ["cargo", "metadata", "--format-version", "1", "--locked", "--offline"]
    metadata = json.loads(subprocess.run(command, check=True, capture_output=True, encoding="utf-8").stdout)
    packages = {package["id"]: package for package in metadata["packages"]}
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
    waiting = [identifier for identifier, package in packages.items() if package["name"] == SERVER]
    reached = set()
    while waiting:
        identifier = waiting.pop()
        if identifier in reached:
            continue
        reached.add(identifier)
        for dependency in nodes[identifier]["deps"]:
            if any(kind["kind"] is None for kind in dependency["dep_kinds"]):
                waiting.append(dependency["pkg"])
    for package in (packages[identifier] for identifier in reached):
        if package["source"] is None:
            continue
        directory = pathlib.Path(package["manifest_path"]).parent
        yield {
            "name": package["name"],
            "version": package["version"],
            "licence": package["license"] or "see the text below",
            "source": package["repository"] or "https://crates.io/crates/" + package["name"],
            "texts": licence_texts(directory, package["license_file"]),
        }


def npm_packages(app):
    lock = json.loads(pathlib.Path(app, "package-lock.json").read_text(encoding="utf-8"))
    for path, entry in lock["packages"].items():
        if not path or entry.get("dev") or entry.get("link"):
            continue
        directory = pathlib.Path(app, path)
        if not directory.is_dir():
            if entry.get("optional"):
                continue
            sys.exit("%s is missing: run npm ci in %s" % (directory, app))
        yield {
            "name": path.rsplit("node_modules/", 1)[-1],
            "version": entry["version"],
            "licence": entry.get("license", "see the text below"),
            "source": "https://www.npmjs.com/package/" + path.rsplit("node_modules/", 1)[-1],
            "texts": licence_texts(directory),
        }


def notices(components):
    unique = {(component["name"], component["version"]): component for component in components}
    ordered = [unique[key] for key in sorted(unique, key=lambda key: (key[0].lower(), key[1]))]
    texts = {}
    lines = ["EggMail contains the software listed here. Each part keeps its own licence.", ""]
    for component in ordered:
        numbers = [texts.setdefault(text, len(texts) + 1) for text in component["texts"]]
        lines.append("%s %s" % (component["name"], component["version"]))
        lines.append("  %s" % component["licence"])
        lines.append("  %s" % component["source"])
        if numbers:
            lines.append("  Licence text: %s" % ", ".join("[%d]" % number for number in numbers))
        lines.append("")
    for text, number in texts.items():
        lines += ["=" * 80, "[%d]" % number, "=" * 80, "", text, ""]
    return "\n".join(lines) + "\n", len(ordered), len(texts)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("output")
    args = parser.parse_args()
    components = [STANDARD_LIBRARY, *crates()]
    for app in WEB_APPS:
        components += npm_packages(app)
    text, count, licences = notices(components)
    pathlib.Path(args.output).write_text(text, encoding="utf-8", newline="\n")
    print("%s: %d components, %d licence texts" % (args.output, count, licences))


if __name__ == "__main__":
    main()
