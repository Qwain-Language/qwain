"""Time complete CLI runs on generated orders. Use only trusted Qwain executables."""
import argparse
from dataclasses import dataclass
from hashlib import sha256
import json
import os
from pathlib import Path
import platform
import random
from statistics import median
import subprocess
from tempfile import TemporaryDirectory
from time import perf_counter_ns

from benchmark import describe, executable


ROUND_TRIP = """fn main() -> Result[Unit, IoError] uses [files.read, console.write]:
	let text = runtime.files.read_text("orders.json") else return
	let orders = Orders.from_json(text) else return
	return runtime.out.write(orders.to_json())
"""


def compact(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"), allow_nan=False).encode()


@dataclass(frozen=True)
class Case:
    name: str
    count: int
    program: str
    arguments: tuple[str, ...]
    data: bytes
    answer: bytes
    before: bytes | None = None
    after: bytes | None = None


def cases(examples):
    pick = (examples / "pick.qw").read_text(encoding="utf-8")
    ship = (examples / "ship.qw").read_text(encoding="utf-8")
    schemas, separator, _ = pick.partition("fn units(")
    if not separator:
        raise SystemExit("Cannot find the order types in pick.qw")
    sku = 'чай "А"\\B\t🍵'

    def order(i):
        return {"id": f"order-{i}", "paid": i % 5 != 4,
                "items": [{"sku": sku, "qty": i % 7 + 1}, {"sku": "cup", "qty": 2}]}

    def total(rows):
        return sum(item["qty"] for row in rows if row["paid"] for item in row["items"])

    orders = [order(i) for i in range(1024)]
    raw = compact(orders)
    yield Case("read", len(orders), pick, ("orders.json",), raw, f"Pick {total(orders)} units\n".encode())
    yield Case("round-trip", len(orders), schemas + ROUND_TRIP, ("orders.json",), raw, raw)
    lines = [order(i) for i in range(20_000)]
    yield Case("stream", len(lines), pick, ("orders.json", "lines"),
               b"".join(compact(v) + b"\n" for v in lines), f"Pick {total(lines)} units\n".encode())
    del lines
    grants = ("--allow-read", "shipped.json", "--allow-read", "orders.json",
              "--allow-save", "shipped.json", "--", "orders.json")
    for count in (64, 256, 512, 2048):
        batch = [order(i) for i in range(count)]
        state = compact({v["id"]: v["items"] for v in batch if v["paid"]})
        data = compact(batch)
        yield Case("save", count, ship, grants, data, f"Ship {total(batch)} units\n".encode(), b"{}", state)
        yield Case("replay", count, ship, grants, data, b"No new shipments\n", state, state)


def memory_limit(report, error):
    # The CLI follows the primary diagnostic with advice about --budget.
    # Require the diagnostic at the same line as the structured failure.
    if not isinstance(report, dict) or report.get("schema") != "qwain.budget.v1":
        return False
    failure = report.get("memory_failure")
    if not isinstance(failure, dict) or failure.get("scope") != "main":
        return False
    line = failure.get("line")
    return (type(line) is int and line > 0
            and error.partition(b"\n")[0].rstrip(b"\r") == f"main.qw:{line} limit.memory".encode())


def sample(binary, folder, case, engine, *, probe=False, allow_limit=False):
    mode = ["--typed"] if engine == "typed" else []
    flags = ["--budget"] if probe else []
    cmd = [binary, "run", "main.qw", *mode, *flags, *case.arguments]
    state = folder / "shipped.json"
    if case.before is not None:
        state.write_bytes(case.before)
    env = dict(os.environ, PATH="")
    start = perf_counter_ns()
    run = subprocess.run(cmd, cwd=folder, stdin=subprocess.DEVNULL, capture_output=True,
                         timeout=30, env=env)
    elapsed = perf_counter_ns() - start
    label = f"{case.name}-{case.count}/{engine}"
    if (folder / ".qwain-shipped.json.pending").exists():
        raise SystemExit(f"{label}: leftover pending file")
    budget, _, error = run.stderr.partition(b"\n") if probe else (None, None, run.stderr)
    report = json.loads(budget) if budget and budget.startswith(b"{") else None
    if (allow_limit and probe and case.before is not None and run.returncode == 2
            and not run.stdout and memory_limit(report, error) and state.read_bytes() == case.before):
        return None, report
    if (run.returncode or error or run.stdout != case.answer
            or (case.after is not None and state.read_bytes() != case.after)):
        raise SystemExit(f"{label}: exit {run.returncode}, stdout {run.stdout[:64]!r}, "
                         f"stderr {run.stderr[-300:]!r}")
    if probe and (not report or report["schema"] != "qwain.budget.v1" or "memory_failure" in report):
        raise SystemExit(f"{label}: invalid budget")
    return elapsed, report


def benchmark(folder, case, binaries, rounds, rng):
    (folder / "main.qw").write_bytes(case.program.encode())
    (folder / "orders.json").write_bytes(case.data)
    rows, lanes = [], []
    for label, binary in binaries.items():
        budgets = []
        for engine in ("source", "typed"):
            ok, report = sample(binary, folder, case, engine, probe=True, allow_limit=label == "baseline")
            budgets.append(report)
            row = {"binary": label, "engine": engine, "case": case.name, "orders": case.count,
                   "input_bytes": len(case.data), "input_sha256": sha256(case.data).hexdigest(),
                   "program_sha256": sha256(case.program.encode()).hexdigest(),
                   "budget": report, "samples_ns": []}
            rows.append(row)
            if ok is None:
                row["status"] = "limit.memory"
                continue
            row["status"] = "ok"
            row["output_sha256"] = sha256(case.answer).hexdigest()
            if case.after is not None:
                row["journal_sha256"] = sha256(case.after).hexdigest()
            sample(binary, folder, case, engine)
            lanes.append(row)
        if budgets[0] != budgets[1]:
            raise SystemExit(f"{label} {case.name}-{case.count}: budget mismatch {budgets}")
    for iteration in range(rounds):
        if iteration % len(lanes) == 0:
            rng.shuffle(lanes)
        else:
            lanes = lanes[1:] + lanes[:1]
        for row in lanes:
            elapsed, _ = sample(binaries[row["binary"]], folder, case, row["engine"])
            row["samples_ns"].append(elapsed)
    for row in rows:
        result = row["status"]
        if row["samples_ns"]:
            result = f'{median(row["samples_ns"]) / 1e6:.2f} ms'
        print(f'{row["case"]}-{row["orders"]} {row["binary"]} {row["engine"]} {result}', flush=True)
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--baseline", type=Path, help="another build with JSON and files.save")
    parser.add_argument("--rounds", default=12, type=int)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    if not 1 <= args.rounds <= 100:
        parser.error("Choose between 1 and 100 rounds")
    if args.out and args.out.exists():
        parser.error("Choose a new report path")
    bins = {"candidate": executable(args.candidate)}
    if args.baseline:
        bins["baseline"] = executable(args.baseline)
    result = {"schema": "qwain.benchmark.json.v1", "platform": platform.platform(),
              "machine": platform.machine(), "rounds": args.rounds,
              "binaries": {name: describe(path) for name, path in bins.items()}, "results": []}
    rng = random.Random(11)
    examples = Path(__file__).resolve().parents[1] / "examples/orders"
    with TemporaryDirectory(prefix="qwain json ") as folder:
        for case in cases(examples):
            result["results"].extend(benchmark(Path(folder), case, bins, args.rounds, rng))
    if args.out:
        with args.out.open("x", encoding="utf-8") as out:
            json.dump(result, out, indent=2)
            out.write("\n")


if __name__ == "__main__":
    main()
