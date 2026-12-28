"""Exercise the installed CLI on the shipping project, offline, in a fresh directory."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory

DEMO = Path(__file__).resolve().parents[1] / "examples/postage"


def check(binary: Path, demo: Path) -> None:
    with TemporaryDirectory(prefix="qwain local ") as temp:
        home = Path(temp)
        project = home / "delivery"
        project.mkdir()
        for name in ("main.qw", "offer.qw", "qwain.toml", "qwain.lock"):
            shutil.copyfile(demo / name, project / name)
        for version in ("original", "higher", "strict"):
            folder = Path("packages") / version
            (project / folder).mkdir(parents=True)
            for name in ("price.qwain", "rates.qw"):
                shutil.copyfile(demo / folder / name, project / folder / name)
        env = {k: os.environ[k] for k in ("SystemRoot", "WINDIR", "TEMP", "TMP") if k in os.environ}
        env.update(PATH="", HOME=temp, LOCALAPPDATA=temp, USERPROFILE=temp)

        def run(*args, code=0):
            output = subprocess.run([binary, *args], env=env, cwd=project, input=b"",
                                    capture_output=True, timeout=30)
            if output.returncode != code:
                raise SystemExit(f"{args} returned {output.returncode}, expected {code}: {output.stderr!r}")
            if args[-1] in ("--json", "--agent"):
                return json.loads(output.stdout)
            return output.stdout.decode("utf-8").strip()

        saved = (project / "qwain.lock").read_bytes()
        (project / "qwain.lock").unlink()
        pin = run("deps", "pin", "postage", "0.1.0", "packages/original", "--json")
        if pin["ready"] or (project / "qwain.lock").read_bytes() != saved:
            raise SystemExit("Pin must reproduce the distributed lock without installing any module")
        if run("deps", "--json", code=1)["ready"] or (project / "vendor").exists():
            raise SystemExit("Status performed an implicit restore")
        run("deps", "restore")
        installed = run("deps", "--json")
        for item in installed["packages"][0]["files"]:
            expected = hashlib.sha256((project / item["path"]).read_bytes()).hexdigest()
            if item["actual"] != expected or item["expected"] != expected:
                raise SystemExit(f"Wrong SHA-256 for {item['path']}")
        if run("run") != "Fee 0" or run("run", "--typed") != "Fee 0":
            raise SystemExit("Unexpected delivery fee")
        agent = run("project", "--agent")
        visible = [{"path": "offer.qw", "source": (project / "offer.qw").read_bytes().decode("utf-8")}]
        if agent != {"schema": "qwain.agent.v1", "files": visible}:
            raise SystemExit("Package restore changed the agent view")

        for version, passed, executed in (("higher", 2, 3), ("strict", 1, 4)):
            cmd = ["deps", "preview", "postage", "0.2.0", "packages/" + version]
            static = run(*cmd, "--json")
            checked = run(*cmd, "--test", "--json", code=1)
            chains = [row["chain"] for row in checked["impact"]]
            expected = ["main.main", "main.checkout", "offer.quote",
                        "vendor.postage.price.shipping", "vendor.postage.rates.free"]
            if (static["tests"] is not None or not static["complete"] or static["impact"] != checked["impact"]
                    or expected not in chains or any(c[0] == "offer.earlier" for c in chains) != (version == "strict")):
                raise SystemExit(f"Incorrect call graph for {version}")
            before, after = checked["tests"]["before"], checked["tests"]["after"]
            if (checked["ok"] or before["passed"] != 4 or after["passed"] != passed or after["total"] != 4
                    or after["executed"] != executed or after["reused"] != 4 - executed):
                raise SystemExit(f"Unexpected example selection for {version}")
            cases = [case for f in after["files"] for case in f["failures"] if case["function"] == "quote"]
            if len(cases) != 1 or (cases[0]["inputs"], cases[0]["expected"], cases[0]["actual"]) != ([50], "Fee 0", "Fee 5"):
                raise SystemExit(f"Missing boundary order in {version}")
        if (project / "qwain.lock").read_bytes() != saved or run("deps", "--json") != installed:
            raise SystemExit("Review changed the installed version")

        # A machine with no access to the package source can still reuse a verified install.
        (project / "packages").rename(project / "away")
        run("deps", "restore")
        if run("project", "--agent") != agent or run("run") != "Fee 0":
            raise SystemExit("Reusing the installed copy changed the answer")
        # Cross-check single and double padding blocks and the largest accepted source.
        sizes = [1, 55, 56, 63, 64, 65, 119, 120, 128, 65536]
        names = [f"file{i}.qw" for i in sizes]
        (project / "qwain.lock").unlink()
        (project / "qwain.toml").write_text(
            '[project]\nentry = "main.qw"\n[dependencies]\nblocks = ' + json.dumps(names) + '\n',
            encoding="utf-8")
        blobs = project / "blobs"
        blobs.mkdir()
        checksums = {}
        for file, size in zip(names, sizes):
            body = (b"#" + "შ".encode() * ((size - 1) // 3)).ljust(size, b" ")
            (blobs / file).write_bytes(body)
            checksums["vendor/blocks/" + file] = hashlib.sha256(body).hexdigest()
        pinned = run("deps", "pin", "blocks", "1", "blobs", "--json")
        if {f["path"]: f["expected"] for f in pinned["packages"][0]["files"]} != checksums:
            raise SystemExit("Source digests differ from hashlib at block boundaries")
    print("Offline project: 4 examples, two updates, one exported module, SHA-256 verified")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--project", type=Path, default=DEMO)
    args = parser.parse_args()
    cli = args.binary.resolve()
    if os.name == "nt" and not cli.suffix:
        cli = cli.with_suffix(".exe")
    check(cli, args.project.resolve())
