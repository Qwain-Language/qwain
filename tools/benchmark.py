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

ZIPPED = r"""fn main() -> Result[Unit, IoError] uses [console.write]:
	let bits = BITS
	let weights = WEIGHTS
	var total = 0
	for i in 0..1024:
		var score = weights[35]
		for bit, weight in bits, weights:
			score = score + bit * weight
		total = total + score
	return runtime.out.write("{total}\n")
"""


SPARSE = r"""fn main() -> Result[Unit, IoError] uses [console.write]:
	let active = ACTIVE
	let weights = WEIGHTS
	var total = 0
	for i in 0..1024:
		var score = weights[35]
		for pixel in active:
			score = score + weights[pixel]
		total = total + score
	return runtime.out.write("{total}\n")
"""

STATE = r"""type State:
	weights: List[List[int]]
	count: int
	total: int

fn update(state: State, line: str) -> Result[State, IoError]:
	let i = state.count
	let weight = state.weights[i % 40][i % 36]
	return Ok(State(state.weights, i + 1, state.total + weight))

fn main() -> Result[Unit, IoError] uses [files.read, console.write]:
	var weights: List[List[int]] = []
	for y in 0..40:
		var row: List[int] = []
		for x in 0..36:
			row.push!(y * 36 + x)
		weights.push!(row)
	let result = runtime.files.fold_lines("rows.txt", State(weights, 0, 0), update) else return
	return runtime.out.write("{result.total}\n")
"""

ROWS = 1024

TEXT = r"""IMPORTSfn render(previous: str, part: str) -> Result[str, IoError]:
	BODY
	return Ok(text)

fn main() -> Result[Unit, IoError] uses [files.read, console.write]:
	let result = runtime.files.fold_lines("parts.txt", "", render) else return
	return runtime.out.write("{result}\n")
"""

TEXT_ROWS = 32


def text_cases():
    # Each input line starts a new string. Keep the final result so we
    # can check every byte, including separators and UTF-8 boundaries.
    append = """var text = ""
	for i in 0..3200:
		text = text + part"""
    for label, part in [("ascii", "code"), ("utf8", "Яя"), ("emoji", "🙂")]:
        yield label, part, "", append, part * 3200
    join = """var parts: List[str] = []
	for i in 0..1500:
		parts.push!(part)
	let text = join(parts, "|")"""
    yield "join", "Яя", "import std.text.join\n\n", join, "|".join(["Яя"] * 1500)
    template = '''var text = ""
	for i in 0..3200:
		text = "{part}/{i}/{part}"'''
    yield "template", "Яя", "", template, "Яя/3199/Яя"
    split = """let parts = split(part, "|") else return Err("Invalid row")
	let text = parts[0] + parts[1023]"""
    yield "split", "a|" + "Яя|" * 1022 + "🙂", "", split, "a🙂"


def string_workloads(folder):
    for label, part, imports, body, answer in text_cases():
        (folder / "parts.txt").write_bytes((part + "\n").encode() * TEXT_ROWS)
        yield "text-" + label, TEXT.replace("IMPORTS", imports).replace("BODY", body), answer


def workloads(training=False):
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
    # The last weight is the bias. Only the other 35 enter the dot product.
    bits = [(i * 5 % 7) % 2 for i in range(35)]
    weights = [13 * i - 226 for i in range(35)] + [919]
    source = ZIPPED.replace("BITS", str(bits)).replace("WEIGHTS", str(weights))
    score = weights[-1] + sum(bit * weights[i] for i, bit in enumerate(bits))
    yield "zipped", source, score * 1024
    if training:
        active = [i for i, bit in enumerate(bits) if bit]
        source = SPARSE.replace("ACTIVE", str(active)).replace("WEIGHTS", str(weights))
        yield "sparse", source, score * 1024
        yield "state", STATE, sum((i % 40) * 36 + i % 36 for i in range(ROWS))


def measure(command, folder):
    env = dict(os.environ, PATH="")
    start = perf_counter_ns()
    run = subprocess.run(command, cwd=folder, stdin=subprocess.DEVNULL, capture_output=True,
                         env=env, timeout=30)
    return run, perf_counter_ns() - start


def compare(binaries, rounds, folder, training=False, strings=False):
    lanes = list(binaries)
    rng = random.Random(42)
    results = []
    if training:
        (folder / "rows.txt").write_bytes(b"x\n" * ROWS)
    cases = string_workloads(folder) if strings else workloads(training)
    for case, source, answer in cases:
        (folder / "bench.qw").write_bytes(source.encode())
        grants = ["--allow-read", "rows.txt"] if case == "state" else []
        if strings:
            grants = ["--allow-read", "parts.txt"]
        expected = f"{answer}\n".encode()
        for engine, flags in (("source", []), ("typed", ["--typed"])):
            row = {"case": case, "engine": engine, "samples_ns": {}}
            if strings:
                row["stdout_sha256"] = hashlib.sha256(expected).hexdigest()
            else:
                row["answer"] = answer
            # Warm each CLI configuration once. Rotate the timed order so
            # every configuration runs first equally often in a full block.
            for iteration in range(rounds + 1):
                if not iteration or (iteration - 1) % len(lanes) == 0:
                    rng.shuffle(lanes)
                else:
                    lanes = lanes[1:] + lanes[:1]
                for lane in lanes:
                    samples = row["samples_ns"]
                    if samples.get(lane) == "limit.memory":
                        continue
                    extra = ["--profile"] if lane == "profile" else []
                    run, elapsed = measure([binaries[lane], "run", "bench.qw", *flags, *extra, *grants], folder)
                    if (not iteration and lane == "baseline" and case.endswith("-9990")
                            and run.returncode == 2 and not run.stdout
                            and run.stderr.strip().endswith(b" limit.memory")):
                        samples[lane] = "limit.memory"
                        continue
                    if lane == "profile":
                        if not (run.stderr.startswith(b"Memory budget spent by source line")
                                and b"top operation" in run.stderr and b"line " in run.stderr):
                            raise SystemExit(f"{case} {engine}: candidate did not print a profile")
                    elif run.stderr:
                        raise SystemExit(f"{case} {engine} {lane}: unexpected stderr {run.stderr!r}")
                    if run.returncode or run.stdout != expected:
                        raise SystemExit(f"{case} {engine} {lane}: exit {run.returncode}, "
                                         f"expected {expected[:80]!r}, got {run.stdout[:80]!r}")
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
    parser.add_argument("--baseline", type=Path, help="also measure an older CLI")
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--training", action="store_true",
                       help="include sparse weights and a matrix carried through fold_lines")
    group.add_argument("--strings", action="store_true",
                       help="run the UTF-8, join, interpolation and split cases only")
    parser.add_argument("--profile", action="store_true",
                        help="also time the candidate with the memory profile table enabled")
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
    if args.profile:
        binaries["profile"] = binaries["candidate"]
    report = {"schema": "qwain.benchmark.v1", "rounds": args.rounds,
              "system": platform.system(), "machine": platform.machine(),
              "binaries": {k: describe(b) for k, b in binaries.items()}}
    if args.profile:
        report["binaries"]["profile"]["flags"] = ["--profile"]
    with TemporaryDirectory(prefix="qwain bench ") as folder:
        report["results"] = compare(binaries, args.rounds, Path(folder), args.training, args.strings)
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
