"""Collect actual license and attribution files for the locked Linux build."""

import argparse
import json
import shutil
import sys
from pathlib import Path


def notice_files(root):
    prefixes = ("LICENSE", "LICENCE", "COPYRIGHT", "COPYING", "NOTICE", "UNLICENSE")
    for path in sorted(root.rglob("*")):
        if path.is_file() and not path.is_symlink():
            relative = path.relative_to(root)
            if any(part.upper().startswith(prefixes) for part in relative.parts):
                yield path


def copy_notice(source, destination):
    destination.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(source, destination)


def vcs_revision(root):
    vcs_info = root / ".cargo_vcs_info.json"
    return json.loads(vcs_info.read_text())["git"]["sha1"] if vcs_info.is_file() else None


def main():
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument("output", type=Path)
    args.add_argument("--rust-sysroot", type=Path, required=True)
    config = args.parse_args()
    metadata = json.load(sys.stdin)
    packages = {package["id"]: package for package in metadata["packages"]}
    crates = [packages[node["id"]] for node in metadata["resolve"]["nodes"] if packages[node["id"]]["source"]]
    fallbacks = Path(__file__).parent.parent / "license-fallbacks"
    config.output.mkdir(parents=True, exist_ok=True)
    index = [
        "# Third-party notices",
        "",
        "Cargo package notices are collected from the locked dependency graph for Linux x86_64.",
        "The inventory also includes build and test dependencies and is intentionally conservative.",
        "Each package remains subject to its own declared license. Rust standard library notices",
        "are included in `rust-standard-library/COPYRIGHT-library.html`.",
        "",
        "| Package | Declared license | Notices |",
        "| --- | --- | --- |",
    ]

    sdk = next(package for package in crates if package["name"] == "whatsapp-rust")
    sdk_root = Path(sdk["manifest_path"]).parent
    sdk_revision = vcs_revision(sdk_root)
    for crate in sorted(crates, key=lambda package: (package["name"], package["version"])):
        name = crate["name"]
        root = Path(crate["manifest_path"]).parent
        folder_name = f"{name}-{crate['version']}"
        folder = config.output / folder_name
        files = set(notice_files(root))
        if crate["license_file"]:
            files.add(root / crate["license_file"])
        for source in sorted(files):
            relative = source.relative_to(root)
            copy_notice(source, folder / relative)

        # The SDK's workspace crates inherit its MIT license. Some of their
        # packaged sources also contain their own upstream notices (e.g. BSD).
        if name.startswith(("wacore", "whatsapp-rust-")) and vcs_revision(root) == sdk_revision:
            copy_notice(sdk_root / "LICENSE", folder / "WORKSPACE-LICENSE-MIT")
        if not folder.exists():
            sha = vcs_revision(root)
            if name == "diesel_attribute_parser" and sha == "f01af46c267ad842db2f3140ba76ac993910eda3":
                copy_notice(fallbacks / "diesel-attribute-parser-LICENSE-MIT", folder / "LICENSE-MIT")
            elif name.startswith("libcrux-") and sha in {
                "24330863b3d1d4179e4bcea8cef6bf6fa313057e",
                "42d68bd49b244b09bd02626c6ffa95e54dc64f91",
            }:
                copy_notice(fallbacks / f"libcrux-{sha[:8]}-LICENSE", folder / "LICENSE")
            else:
                raise SystemExit(f"License files missing for {folder_name}; review its package before distribution")

        if name == "libsqlite3-sys":
            # The amalgamation contains SQLite's public-domain statement in its
            # source header rather than a separate SQLite license file.
            source = root / "sqlite3" / "sqlite3.c"
            with source.open(encoding="utf-8") as file:
                header = "".join(next(file) for _ in range(80))
            start = header.index("** The author disclaims copyright")
            end = header.index("** Internal interface definitions", start)
            (folder / "SQLITE-PUBLIC-DOMAIN.txt").write_text(header[start:end].rstrip() + "\n", encoding="utf-8")

        index.append(f"| {folder_name} | {crate['license'] or 'See license file'} | [`{folder_name}/`]({folder_name}/) |")

    rust_copyright = config.rust_sysroot / "share" / "doc" / "rust" / "COPYRIGHT-library.html"
    copy_notice(rust_copyright, config.output / "rust-standard-library" / rust_copyright.name)
    copy_notice(fallbacks / "SOURCE.md", config.output / "UPSTREAM-SOURCES.md")
    (config.output / "README.md").write_text("\n".join(index) + "\n", encoding="utf-8")
    print(f"Collected notice files for {len(crates)} dependency packages and Rust standard library")


if __name__ == "__main__":
    main()
