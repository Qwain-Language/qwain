"""Build the VSIX, portable LSP adapter and a matching native CLI together."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory
import zipfile

from package_cli import ROOT, build, package, require_checkout, verify

EDITOR = ROOT / "editors/vscode"
VSCE = ROOT / "tools/vsce/node_modules/@vscode/vsce/vsce"
BRIDGE = "editors/vscode/src/core.cjs"
LSP = "editors/lsp/server.cjs"


def check_vsix(package):
    with zipfile.ZipFile(package) as archive:
        members = archive.namelist()
        expected = {"extension.vsixmanifest", "[Content_Types].xml",
                    "extension/package.json", "extension/readme.md", "extension/LICENSE.txt",
                    "extension/NOTICE", "extension/TRADEMARKS.md", "extension/language-configuration.json",
                    "extension/images/icon.png", "extension/images/on-dark.svg", "extension/images/on-light.svg",
                    "extension/snippets/qwain.json", "extension/syntaxes/qwain.tmLanguage.json",
                    "extension/src/core.cjs", "extension/src/extension.cjs", "extension/src/why.cjs"}
        if sorted(members) != sorted(expected):
            raise ValueError(f"Unexpected VSIX contents: {members}")
        for path in members:
            if not path.startswith("extension/"):
                continue
            name = path.removeprefix("extension/")
            local = {"readme.md": "README.md", "LICENSE.txt": "LICENSE"}.get(name, name)
            if archive.read(path) != (EDITOR / local).read_bytes():
                raise ValueError(f"Packaged file differs from source in {path}")
        meta = json.loads(archive.read("extension/package.json"))
        if (meta["name"], meta["publisher"], meta["main"]) != ("qwain", "qwain-language", "./src/extension.cjs"):
            raise ValueError("Check VSIX publisher and entry point")
        if any(key in meta for key in ("browser", "dependencies", "extensionDependencies", "extensionPack")):
            raise ValueError("Review new runtime dependencies before packaging the VSIX")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True, help="new directory for the archive and checksums")
    parser.add_argument("--commit", help="require a clean checkout of this SHA")
    parser.add_argument("--cli-out", type=Path, help="also package this exact CLI in a standalone archive")
    args = parser.parse_args()
    out = args.out.resolve()
    if out.exists():
        parser.error("--out requires a new directory")
    cli_out = args.cli_out.resolve() if args.cli_out else None
    if cli_out and (cli_out.exists() or out.is_relative_to(cli_out) or cli_out.is_relative_to(out)):
        parser.error("--cli-out needs a separate new directory")
    if args.commit:
        require_checkout(args.commit)
    if not VSCE.is_file():
        parser.error("Run npm ci --ignore-scripts in tools/vsce and editors/vscode first")
    host, cli_version, binary = build()
    digest = hashlib.sha256(binary.read_bytes()).digest()
    if cli_out:
        package(cli_out, args.commit, host, cli_version, binary)
    extension = json.loads((EDITOR / "package.json").read_bytes())["version"]
    env = dict(os.environ, QWAIN_BIN=str(binary))
    subprocess.run(["node", "--test", "test/grammar.test.cjs", "test/ide.test.cjs"],
                   env=env, cwd=EDITOR, check=True)
    with TemporaryDirectory() as working:
        tmp = Path(working)
        stage = tmp / "bundle"
        stage.mkdir()
        vsix = stage / f"qwain-vscode-{extension}.vsix"
        subprocess.run(["node", VSCE, "package", "--pre-release", "--no-dependencies", "--out", vsix],
                       cwd=EDITOR, check=True)
        check_vsix(vsix)
        shutil.copyfile(binary, stage / binary.name)
        for name in (LSP, BRIDGE, "editors/lsp/README.md", "editors/vscode/README.md",
                     "LICENSE", "NOTICE", "TRADEMARKS.md", "examples/shop/boundary.qw",
                     "examples/shop/cart.qw", "examples/countdown.qw", "examples/podium.qw", "examples/bracket.qw",
                     "examples/why-xor/xor.qw",
                     "examples/shop/checkout.qw", "examples/shop/edit.qw", "examples/warehouse.qw",
                     "examples/records.qw", "examples/total.qw", "docs/projects.md", "docs/why.md", "examples/league/main.qw",
                     "examples/league/history.qw", "examples/league/qwain.toml",
                     "examples/league/cup/round.qwain", "examples/league/cup/rules.qw"):
            dest = stage / name
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / name, dest)
        info = {"cli": cli_version, "extension": extension, "host": host,
                "protocol": "qwain.ide.v1", "commit": args.commit}
        (stage / "build.json").write_text(json.dumps(info, indent=2) + "\n", encoding="utf-8")
        if os.name == "posix":
            for item in stage.rglob("*"):
                item.chmod(0o755 if item.is_dir() or item.name == binary.name else 0o644)
        archive = Path(shutil.make_archive(str(tmp / f"qwain-editors-{extension}-{host}"),
                                          "zip" if host.endswith("msvc") else "gztar",
                                          root_dir=stage, owner="root", group="root"))
        test = tmp / "unpacked"
        shutil.unpack_archive(archive, test)
        if hashlib.sha256((test / binary.name).read_bytes()).digest() != digest:
            raise ValueError("CLI changed during editor packaging")
        verify(test / binary.name, cli_version)
        subprocess.run([test / binary.name, "test", "examples/records.qw", "--typed"], cwd=test, check=True)
        subprocess.run([test / binary.name, "why", "examples/why-xor/xor.qw", "predict(1,1,0,1,0)",
                        "vs", "predict(1,1,1,-2,0)", "--view", "summary"], cwd=test, check=True)
        check_vsix(test / vsix.name)
        # With no code launcher on PATH, fail before writing any user files.
        probe = subprocess.run([test / binary.name, "install", "--vscode", "--no-path"],
                               env=dict(os.environ, PATH="", HOME=str(tmp), LOCALAPPDATA=str(tmp)),
                               cwd=tmp, capture_output=True, timeout=30)
        if probe.returncode != 2 or b"Add the VS Code command" not in probe.stderr:
            raise ValueError(f"Installer did not recognize the bundled VSIX: {probe!r}")
        # Test the extracted server and CLI without access to the source tree.
        shutil.copyfile(ROOT / "editors/lsp/server.test.cjs", test / "editors/lsp/server.test.cjs")
        subprocess.run(["node", "--test", "editors/lsp/server.test.cjs"], cwd=test, check=True,
                       env=dict(os.environ, QWAIN_BIN=str(test / binary.name)))
        if args.commit:
            require_checkout(args.commit)
        out.mkdir(parents=True)
        digests = []
        for path in (vsix, archive):
            shutil.copyfile(path, out / path.name)
            digests.append(f"{hashlib.sha256(path.read_bytes()).hexdigest()}  {path.name}\n")
        (out / "SHA256SUMS").write_bytes("".join(digests).encode("ascii"))
        print(f"Verified {out / archive.name}")


if __name__ == "__main__":
    main()
