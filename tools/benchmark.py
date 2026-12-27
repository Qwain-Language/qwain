"""Time complete Qwain CLI runs on fixed inputs. Use only binaries you trust."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import random
from statistics import median
import subprocess
from tempfile import TemporaryDirectory
from time import perf_counter_ns


LIST = """fn lookup(xs: List[int], j: int) -> int:
	return xs[j]

fn main() -> Result[Unit, IoError] uses [console.write]:
	var xs: List[int] = []
	for n in 0..SIZE:
		xs.push!(n)
	var total = 0
	for k in 0..READS:
		let i = k % (SIZE - 1)
		let j = i + 1
		BODY
	return runtime.out.write("{total}\\n")
"""

MATRIX = r"""fn cell(m: List[List[int]], y: int, x: int) -> int:
	return m[y][x]

fn main() -> Result[Unit, IoError] uses [console.write]:
	var grid: List[List[int]] = []
	for y in 0..32:
		var row: List[int] = []
		for x in 0..32:
			row.push!(y * 32 + x)
		grid.push!(row)
	var total = 0
	for k in 0..256:
		total = total + cell(grid, k % 32, 1)
	return runtime.out.write("{total}\n")
"""

SCALAR = """fn main() -> Result[Unit, IoError] uses [console.write]:
	var total = 0
	for k in 0..25000:
		total = total + k
	return runtime.out.write("{total}\\n")
"""


def workloads():
    # The checksums come from the inputs, independently of either CLI.
    yield "scalar", SCALAR, sum(range(25000))
    yield "matrix", MATRIX, sum((k % 32) * 32 + 1 for k in range(256))
    for label, size, count, expression in [
        ("named", 512, 1200, "total = total + xs[j]"),
        ("computed", 512, 1200, "total = total + xs[i + 1]"),
        ("copy", 512, 500, "let saved = xs\n\t\ttotal = total + saved[j]"),
        ("lookup", 512, 500, "total = total + lookup(xs, j)"),
        ("named-9990", 1000, 9990, "total = total + xs[j]"),
        ("computed-9990", 1000, 9990, "total = total + xs[i + 1]"),
    ]:
        source = LIST.replace("SIZE", str(size)).replace("READS", str(count))
        yield label, source.replace("BODY", expression), sum(k % (size - 1) + 1 for k in range(count))


def measure(command, folder):
    env = dict(os.environ, PATH="")
    start = perf_counter_ns()
    run = subprocess.run(command, cwd=folder, stdin=subprocess.DEVNULL, capture_output=True,
                         env=env, timeout=30)
    return run, perf_counter_ns() - start


def compare(binaries, rounds, folder):
    lanes = list(binaries)
    rng = random.Random(42)
    results = []
    for case, source, answer in workloads():
        (folder / "bench.qw").write_bytes(source.encode())
        expected = f"{answer}\n".encode()
        for engine, flags in (("source", []), ("typed", ["--typed"])):
            row = {"case": case, "engine": engine, "answer": answer, "samples_ns": {}}
            # Warm each CLI once. Randomize which binary goes first in every pair.
            for iteration in range(rounds + 1):
                rng.shuffle(lanes)
                for lane in lanes:
                    samples = row["samples_ns"]
                    if samples.get(lane) == "limit.memory":
                        continue
                    run, elapsed = measure([binaries[lane], "run", "bench.qw", *flags], folder)
                    if (not iteration and lane == "baseline" and case.endswith("-9990")
                            and run.returncode == 2 and not run.stdout
                            and run.stderr.strip().endswith(b" limit.memory")):
                        samples[lane] = "limit.memory"
                        continue
                    if run.returncode or run.stdout != expected or run.stderr:
                        raise SystemExit(f"{case} {engine} {lane}: expected {expected!r}, got {run!r}")
                    if iteration:
                        samples.setdefault(lane, []).append(elapsed)
            results.append(row)
    return results


def describe(binary):
    version = subprocess.check_output([binary, "--version"], timeout=10).decode().strip()
    return {"version": version, "sha256": hashlib.sha256(binary.read_bytes()).hexdigest()}


def executable(path):
    if os.name == "nt" and not path.suffix:
        path = path.with_suffix(".exe")
    return path.resolve(strict=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--baseline", type=Path, help="optionally compare against the preview.6 CLI")
    parser.add_argument("--rounds", type=int, default=11, help="timed runs after one warm-up per case")
    parser.add_argument("--out", type=Path, help="new JSON file for the raw samples")
    args = parser.parse_args()
    if args.rounds < 1:
        parser.error("--rounds must be positive")
    if args.out and args.out.exists():
        parser.error("--out needs a fresh filename")
    binaries = {"candidate": executable(args.candidate)}
    if args.baseline:
        binaries["baseline"] = executable(args.baseline)
    report = {"schema": "qwain.benchmark.v1", "rounds": args.rounds,
              "system": platform.system(), "machine": platform.machine(),
              "binaries": {k: describe(b) for k, b in binaries.items()}}
    with TemporaryDirectory(prefix="qwain bench ") as folder:
        report["results"] = compare(binaries, args.rounds, Path(folder))
    if args.out:
        with args.out.open("x", encoding="utf-8", newline="\n") as out:
            json.dump(report, out, indent=2)
            out.write("\n")
    for lane, info in report["binaries"].items():
        print(f"{lane} {info['version']}  sha256 {info['sha256']}")
    print("Median elapsed time per process, in ms")
    print(f"{'case':<16} {'engine':<8}", *(f"{name:>14}" for name in binaries))
    for row in report["results"]:
        values = []
        for lane in binaries:
            sample = row["samples_ns"][lane]
            values.append(f"{median(sample) / 1e6:14.3f}" if isinstance(sample, list) else f"{sample:>14}")
        print(f"{row['case']:<16} {row['engine']:<8}", *values)


if __name__ == "__main__":
    main()
