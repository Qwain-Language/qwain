"""Replay the editor protocol with fresh CLI processes and fixed expected answers."""
import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import platform
from statistics import median
import subprocess
from tempfile import TemporaryDirectory
from time import perf_counter_ns


EXAMPLES = Path(__file__).resolve().parents[1] / "examples"


def large_project():
    """32 reachable files, 256 examples. Only two failures need a traceable change."""
    zones = range(2, 32)
    totals = range(49, 57)
    main = ("import policy.free\n" + "".join(f"import zone{i}.cost{i}\n" for i in zones)
            + "\nfn shipping(total: int) -> int:\n\texamples:\n"
            + "".join(f"\t\t{x} => {0 if x >= 50 else 5}\n" for x in totals)
            + "\tif free(total):\n\t\treturn 0\n\treturn 5\n")
    policy = ("pub fn free(total: int) -> bool:\n\texamples:\n"
              + "".join(f"\t\t{x} => {str(x >= 50).lower()}\n" for x in totals)
              + "\treturn total > 50\n")
    files = {"main.qw": main.encode(), "policy.qw": policy.encode()}
    for zone in zones:
        functions = []
        for tier in range(8):
            name = f"pub fn cost{zone}" if not tier else f"fn price{tier}"
            fees = [(zone * 3 + j + tier) % 127 + 1 for j in range(200)]
            functions.append(
                f"{name}(base: int) -> int:\n\texamples:\n\t\t{zone} => {zone + sum(fees)}\n"
                + "\tvar amount = base\n" + "".join(f"\tamount = amount + {fee}\n" for fee in fees)
                + "\treturn amount\n")
        files[f"zone{zone}.qw"] = "\n".join(functions).encode()
    return files


def workloads():
    yield ("shop", {"": (EXAMPLES / "shop/boundary.qw").read_bytes()}, 4, 3, 1, "",
           "total > 50", "total >= 50")
    league = {name: (EXAMPLES / "league" / name).read_bytes()
              for name in ("main.qw", "cup/round.qwain", "cup/rules.qw")}
    league["cup/rules.qw"] = league["cup/rules.qw"].replace(b">= passing", b"> passing")
    yield ("league", league, 7, 7, 5, "cup/rules.qw", "player.score > passing", "player.score >= passing")
    yield ("large", large_project(), 36, 256, 2, "policy.qw", "total > 50", "total >= 50")


def frame(files):
    if "" in files:
        return files[""]
    return b"".join(f"{path} {len(source)}\n".encode() + source for path, source in files.items())


def need(condition, detail):
    if not condition:
        raise ValueError(f"Unexpected repair result: {detail}")


def index_traffic(binary, folder, case):
    """Measure wire bytes separately. Check every expanded reply against a complete index."""
    name, files, _, _, _, target, original, replacement = case
    fixed = {**files, target: files[target].replace(original.encode(), replacement.encode(), 1)}
    frames = [frame(group) for group in (files, files, fixed)]
    data = b"".join(str(len(snapshot)).encode() + b"\n" + snapshot for snapshot in frames)

    def session(*args):
        proc = subprocess.run([binary, "ide", "project", "session", *args], input=data, cwd=folder,
                              capture_output=True, env=dict(os.environ, PATH=""), timeout=30)
        need(proc.returncode == 0 and not proc.stderr, (name, args, proc.stderr[:250]))
        replies = proc.stdout.splitlines(keepends=True)
        need(len(replies) == len(frames), (name, args, len(replies)))
        return replies

    previous = {}
    sizes = {}
    for label, full, delta in zip(("open", "unchanged", "after_repair"), session(), session("--delta")):
        expected, actual = json.loads(full), json.loads(delta)
        need(actual["schema"] == "qwain.project.delta.v1" and expected["schema"] == "qwain.project.v1", label)
        units = {p: previous[p] for p in actual["reused"]}
        for unit in actual["files"]:
            need(unit["path"] not in units, (name, "duplicate", unit["path"]))
            units[unit["path"]] = unit
        need(len(units) == len(expected["files"]) == len(files) and
             all(units[u["path"]] == u for u in expected["files"]), (name, label))
        need(all(expected[k] == actual[k] for k in ("entry", "complete", "reused")), (name, label))
        if label == "unchanged":
            need(not actual["files"] and len(delta) < len(full), name)
        if label == "after_repair":
            need(any(u["path"] == target for u in actual["files"]), name)
        sizes[label] = {"full_bytes": len(full), "delta_bytes": len(delta), "reused": len(actual["reused"])}
        previous = units
    return sizes


def replay(binary, folder, case):
    name, files, line, total, failures, target, original, replacement = case
    data = frame(files)
    project = bool(target)
    entry = ["main.qw"] if project else []
    prefix = [binary, "ide"] + (["project"] if project else [])
    records = {}

    def request(label, args, stdin):
        start = perf_counter_ns()
        proc = subprocess.run([*prefix, *args], input=stdin, cwd=folder, capture_output=True,
                              env=dict(os.environ, PATH=""), timeout=30)
        elapsed = perf_counter_ns() - start
        need(proc.returncode == 0 and not proc.stderr, (name, args, proc.stderr[:250]))
        records[label] = {"ns": elapsed, "in": len(stdin), "out": len(proc.stdout)}
        return json.loads(proc.stdout)

    test = request("test", ["test", *entry], data)
    need(line in {f["line"] for f in test["failures"]}, test)
    why = request("why", ["views", *entry], f"@{line}\n".encode() + data)
    need(why["status"] == "failed" and why["example"]["line"] == line, name)
    args = ["repair", *entry, str(line)]
    report = request("repair", args, data)
    edits = [s for s in report["sites"] if "replacement" in s]
    need(report["status"] == "verified" and report["total"] == total and report["failures"] == failures
         and report["files"] == len(files) and len(edits) == 1, report)
    site = edits[0]
    need((site["path"], site["original"], site["replacement"]) == (target, original, replacement)
         and site["event"] in why["selected"], site)
    source = files[target]
    at = site["offset"]
    need(source[at:at + len(original)] == original.encode(), site)
    fixed = source[:at] + replacement.encode() + source[at + len(original):]
    checked = request("verify", ["verify"], frame({**files, target: fixed}))
    if project:
        need(checked["passed"] == checked["total"] == total and len(checked["files"]) == len(files), checked)
    else:
        need(checked["passed"] == [3, 4, 5] and not checked["failures"], checked)
    # This separate request measures a supplied expression, outside the four-step cycle.
    address = (target + ":" if project else "") + site["target"]
    trial = request("proposal", [*args, "--replace", address], replacement.encode() + b"\n" + data)
    need(trial["status"] == "verified" and trial["probes"] == 1 and trial["total"] == total
         and [s["replacement"] for s in trial["sites"] if "replacement" in s] == [replacement], trial)
    return records


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--baseline", type=Path, help="another trusted build with the same repair protocol")
    parser.add_argument("--rounds", type=int, default=5)
    args = parser.parse_args()
    if args.rounds < 1:
        parser.error("--rounds must be positive")
    from benchmark import executable
    binaries = {"current": executable(args.binary)}
    if args.baseline:
        binaries["baseline"] = executable(args.baseline)
    from package_cli import verify_repair
    verify_repair(binaries["current"], EXAMPLES)
    results = {}
    with TemporaryDirectory() as temp:
        for case in workloads():
            name, files = case[:2]
            measurements = {key: [] for key in binaries}
            for i in range(args.rounds):
                order = list(binaries)[::1 if i % 2 == 0 else -1]
                for key in order:
                    measurements[key].append(replay(binaries[key], temp, case))
            summary = {}
            for key, rounds in measurements.items():
                elapsed = [sum(row[s]["ns"] for s in ("test", "why", "repair", "verify")) for row in rounds]
                summary[key] = {"cycle_median_ms": round(median(elapsed) / 1e6, 3), "samples": rounds}
            results[name] = {"files": len(files), "source_bytes": sum(map(len, files.values())),
                             "input_sha256": sha256(frame(files)).hexdigest(), "examples": case[3],
                             "results": summary}
            if len(files) > 1:
                results[name]["index"] = index_traffic(binaries["current"], temp, case)
    print(json.dumps({"schema": "qwain.benchmark.repair.v1", "platform": platform.platform(),
                      "cli_sha256": {k: sha256(v.read_bytes()).hexdigest() for k, v in binaries.items()},
                      "workloads": results}, indent=2))


if __name__ == "__main__":
    main()
