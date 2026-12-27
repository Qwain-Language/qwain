"""Build a native Qwain CLI, test the extracted archive and write a SHA-256 file."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory


ROOT = Path(__file__).resolve().parents[1]


def require_checkout(commit):
    def git(*args):
        return subprocess.check_output(["git", *args], cwd=ROOT, text=True).strip()
    if (not re.fullmatch(r"[a-f0-9]{40}", commit) or git("rev-parse", "HEAD") != commit
            or Path(git("rev-parse", "--show-toplevel")).resolve() != ROOT
            or git("status", "--porcelain", "--untracked-files=normal")):
        raise SystemExit("Package from a clean checkout of the specified commit")


def build():
    info = subprocess.check_output(["rustc", "-vV"], cwd=ROOT, text=True)
    host = next(line[6:] for line in info.splitlines() if line.startswith("host: "))
    if host not in ("x86_64-pc-windows-msvc", "x86_64-unknown-linux-gnu"):
        raise SystemExit(f"No CLI package recipe for {host}")
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--no-deps", "--format-version", "1", "--frozen"], cwd=ROOT
    ))
    cli = next(p for p in metadata["packages"] if p["name"] == "qwain")
    # Keep local paths out of panic messages and the MSVC debug record.
    flags = [
        f"--remap-path-prefix={Path.home()}=/home/builder",
        f"--remap-path-prefix={ROOT}=.",
        "-Cstrip=symbols",
    ]
    if host.endswith("msvc"):
        flags.append("-Clink-arg=/PDBALTPATH:%_PDB%")
    messages = subprocess.check_output(
        ["cargo", "build", "--frozen", "--release", "--target", host, "-p", "qwain",
         "--bin", "qwain", "--message-format=json-render-diagnostics"],
        cwd=ROOT, env=dict(os.environ, CARGO_ENCODED_RUSTFLAGS="\x1f".join(flags)),
    )
    for msg in map(json.loads, messages.splitlines()):
        if (msg["reason"] == "compiler-artifact" and msg["package_id"] == cli["id"]
                and msg["target"]["name"] == "qwain" and msg["executable"]):
            return host, cli["version"], Path(msg["executable"])
    raise SystemExit("Cargo did not report a qwain executable")


def verify(binary, version):
    def run(*args, expected, cwd=binary.parent, data=b""):
        # Users should be able to run this from an empty directory without Cargo.
        output = subprocess.check_output(
            [binary, *args], cwd=cwd, input=data, timeout=30, env=dict(os.environ, PATH="")
        ).decode("utf-8").strip()
        if expected not in output:
            raise SystemExit(f"Unexpected output for {args!r}: {output}")

    with TemporaryDirectory(prefix="qwain home ") as folder:
        home = Path(folder)
        key, name = (("LOCALAPPDATA", "Qwain/bin/qwain.exe") if os.name == "nt"
                     else ("HOME", ".local/bin/qwain"))
        env = dict(os.environ, PATH="", **{key: folder})
        subprocess.run([binary, "install", "--no-path"], env=env, cwd=home, timeout=30, check=True)
        if (home / name).read_bytes() != binary.read_bytes():
            raise SystemExit("Installed CLI differs from the archive")
        subprocess.run([home / name, "--version"], env=env, cwd=home, timeout=30, check=True)
    run("test", "examples/bracket.qw", "--typed", expected="9/9 examples passed")
    run("test", "examples/why-xor/xor.qw", "--typed", expected="8/8 examples passed")
    run("why", "examples/why-xor/xor.qw", "predict(1,1,1,-2,0)", "--view", "layers",
        expected="score = -1")
    run("test", "examples/podium.qw", "--typed", expected="11/11 examples passed")
    run("test", "examples/countdown.qw", "--typed", expected="12/12 examples passed")
    shop = binary.parent / "examples/shop"
    run("distinguish", "cart.qw", "edit.qw", "shipping", "--out", "ask",
        cwd=shop, expected="shipping(50) => ?")
    run("confirm", "cart.qw", "edit.qw", "ask", "0", "--out", "review",
        cwd=shop, expected="50 => 0")
    run("test", "review/candidate.qw", "--typed", cwd=shop, expected="3/3 examples passed")
    league = ("project", "examples/league/main.qw", "--module", "examples/league/cup/round.qwain",
              "--module", "examples/league/cup/rules.qw")
    run(*league, "--test", expected="7/7 examples passed")
    run("project", "examples/league", "--test", expected="7/7 examples passed")
    run("run", "examples/league", "--entry", "history", expected="Qualified last year")
    run("project", "examples/league", "--agent", expected='"schema":"qwain.agent.v1"')
    run(*league, "--impact", "cup.rules.qualifies", "--default", "passing",
        expected="main.invitation -> cup.round.current -> cup.rules.qualifies")
    run("run", "examples/total.qw", expected="45")
    run("run", "examples/total.qw", "--typed", expected="45")
    run("test", "examples/total.qw", "--typed", expected="3/3 examples passed")
    run("--version", expected=f"qwain {version}")
    run("new", "hello", expected="main.qw")
    project = binary.parent / "hello"
    run("run", expected="Hello, Qwain!", cwd=project)
    run("test", "--typed", expected="1/1 examples passed", cwd=project)
    run("demo", "--out", "review", expected="shipping(50) => ?", data=b"0\n")
    run("test", "review/candidate.qw", "--typed", expected="3/3 examples passed")
    run("why", "review/candidate.qw", "shipping(50)", expected="shipping(50) => 0")
    run("why", "examples/shop/checkout.qw", "checkout(25,4)", "--focus", "delivery",
        expected="delivery = shipping(subtotal) => 5")
    run("why", "examples/shop/edit.qw", "shipping(50)", "vs", "shipping(51)",
        expected="51 > 50 => true")
    run("why", "examples/warehouse.qw", "Stock(free: 10, held: 2).reserve!(11)",
        "--focus", "after.held", expected="after.held (retained) 2 => 2")
    check = subprocess.run(
        [binary, "why", "examples/shop/boundary.qw", "shipping(50)", "--json"],
        cwd=binary.parent, timeout=30, env=dict(os.environ, PATH=""), capture_output=True,
    )
    if check.returncode != 1 or json.loads(check.stdout)["suggestions"] != [
        {"target": "e1", "line": 7, "replacement": "total >= 50", "examples": 3}
    ]:
        raise SystemExit(f"Unexpected boundary explanation: {check!r}")
    # Both the CLI and editor packagers call verify on the unpacked executable.
    subprocess.run([sys.executable, "-B", ROOT / "tools/check_workloads.py", binary], check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True, help="new output directory")
    parser.add_argument("--commit", help="verify a clean checkout and include its full Git SHA")
    args = parser.parse_args()
    out = args.out.resolve()
    if out.exists():
        parser.error(f"{out} already exists. Choose a new directory.")
    if args.commit:
        require_checkout(args.commit)
    host, version, binary = build()
    package(out, args.commit, host, version, binary)


def package(out, commit, host, version, binary):
    """Package one already-built binary. Only build() selects the executable."""
    with TemporaryDirectory() as working:
        temp = Path(working)
        staging = temp / "bundle"
        staging.mkdir()
        if commit:
            (staging / "SOURCE_COMMIT").write_bytes((commit + "\n").encode("ascii"))
        for path in [binary, ROOT / "LICENSE", ROOT / "NOTICE", ROOT / "TRADEMARKS.md"]:
            shutil.copyfile(path, staging / path.name)
        for path in ("docs/quickstart.md", "docs/why.md", "examples/shop/boundary.qw",
                     "examples/shop/cart.qw", "examples/countdown.qw", "examples/podium.qw", "examples/bracket.qw",
                     "examples/why-xor/xor.qw",
                     "examples/shop/checkout.qw", "examples/warehouse.qw", "examples/total.qw",
                     "examples/shop/edit.qw", "examples/receipts/main.qw",
                     "examples/receipts/receipts.qw", "docs/projects.md", "examples/league/main.qw",
                     "examples/league/history.qw", "examples/league/qwain.toml",
                     "examples/league/cup/round.qwain", "examples/league/cup/rules.qw"):
            (staging / path).parent.mkdir(exist_ok=True, parents=True)
            shutil.copyfile(ROOT / path, staging / path)
        if os.name == "posix":
            # A checkout on a Windows mount can report 0777 for every file.
            for path in staging.rglob("*"):
                path.chmod(0o755 if path.is_dir() or path.name == binary.name else 0o644)
        archive = Path(shutil.make_archive(
            str(temp / f"qwain-{version}-{host}"),
            "zip" if host.endswith("msvc") else "gztar",
            root_dir=staging,
            owner="root", group="root",
        ))
        extracted = temp / "extracted"
        shutil.unpack_archive(archive, extracted)
        verify(extracted / binary.name, version)
        if commit:
            require_checkout(commit)
        checksum = hashlib.sha256(archive.read_bytes()).hexdigest()
        out.mkdir(parents=True)
        shutil.copyfile(archive, out / archive.name)
        (out / (archive.name + ".sha256")).write_bytes(
            f"{checksum}  {archive.name}\n".encode("ascii")
        )
        print(f"Verified {out / archive.name}\nSHA-256 {checksum}")


if __name__ == "__main__":
    main()
