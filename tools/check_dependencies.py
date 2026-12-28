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
        for version in ("original", "higher", "strict", "capped"):
            folder = Path("packages") / version
            (project / folder).mkdir(parents=True)
            for name in ("price.qwain", "rates.qw"):
                shutil.copyfile(demo / folder / name, project / folder / name)
        env = {k: os.environ[k] for k in ("SystemRoot", "WINDIR", "TEMP", "TMP") if k in os.environ}
        env.update(PATH="", HOME=temp, LOCALAPPDATA=temp, USERPROFILE=temp)

        def run(*args, code=0, stdin=b""):
            output = subprocess.run([binary, *args], env=env, cwd=project, input=stdin,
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
        # Both sets of examples pass. The comparison must find the first
        # changed order without revealing the two prices in its question.
        compare = ["deps", "preview", "postage", "0.3.0", "packages/capped", "--probe"]
        limited = run(*compare, "checkout(0..100)", "--json")
        if limited["probe"]["status"] != "no_difference" or limited["probe"]["checked"] != 100:
            raise SystemExit("Incorrect half-open range")
        capped = run(*compare, "checkout(-156..121)", "--out", "partial", "--json", code=1)
        if (capped["complete"] or capped["probe"]["status"] != "incomplete"
                or capped["probe"]["checked"] != 256 or "limit.probe" not in capped["incomplete"]
                or capped["probe"]["remaining"] != "checkout(100..=120)" or (project / "partial").exists()):
            raise SystemExit("The unchecked suffix must start at the first untested input")
        suffix = run(*compare, capped["probe"]["remaining"], "--json", code=1)["probe"]
        if suffix["checked"] != 1 or suffix["question"]["input"] != 100:
            raise SystemExit("The suffix skipped the differing order")
        cmd = [*compare, "checkout(0..121)"]
        plan = run(*cmd, "--plan", "--json")
        if (plan["tests"] is not None or plan["probe"]["status"] != "ready"
                or plan["probe"]["checked"] or plan["probe"]["question"] or plan["exported"]):
            raise SystemExit("A static dependency plan must never evaluate or save anything")
        revision = plan["probe"]["revision"]
        pending = run(*cmd, "--expect", revision, "--json", code=1)
        ask = pending["probe"]
        question = ask["question"]
        if (pending["ok"] or pending["exported"] or not pending["complete"]
                or pending["tests"]["before"]["passed"] != 4 or pending["tests"]["after"]["passed"] != 4
                or ask["status"] != "question" or ask["checked"] != 101
                or question["call"] != "checkout(100)" or question["type"] != "str"
                or question["ticket"] != revision + ".100" or pending != run(*cmd, "--json", code=1)
                or "Fee " in json.dumps(pending) or ask["decision"] is not None):
            raise SystemExit("Expected a blind question about checkout(100)")
        replay = [*cmd, "--answer", question["ticket"]]
        for fee, selected, counts in [(0, "installed", [5, 4]), (5, "candidate", [4, 5]), (3, None, [4, 4])]:
            folder = f"answer-{fee}"
            result = run(*replay, "--out", folder, "--json", code=int(selected is None),
                         stdin=f"Fee {fee}\n".encode())
            decision = result["probe"]["decision"]
            if (decision["selected"] != selected or decision["example"] != f'100 => "Fee {fee}"'
                    or [decision[k]["passed"] for k in ("before", "after")] != counts
                    or any(decision[k]["total"] != 5 for k in ("before", "after"))
                    or result["exported"] != bool(selected) or (project / folder).exists() != bool(selected)):
                raise SystemExit(f"Wrong review for Fee {fee}")
            if selected and (run("test", folder, "--typed", "--json")["passed"] != 5
                             or run("project", folder, "--agent") != agent):
                raise SystemExit("The saved choice did not reproduce the decision")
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
    print("Offline project: three updates, one blind question, three answers, SHA-256 verified")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--project", type=Path, default=DEMO)
    args = parser.parse_args()
    cli = args.binary.resolve()
    if os.name == "nt" and not cli.suffix:
        cli = cli.with_suffix(".exe")
    check(cli, args.project.resolve())
