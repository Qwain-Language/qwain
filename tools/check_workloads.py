"""Check the execution budgets of a built CLI with generated, deterministic data."""
import argparse
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory


# The two loops and their variables stay identical. Only the key changes.
INDEX = """fn main() -> Result[Unit, IoError] uses [console.write]:
	var xs: List[int] = []
	for n in 0..SIZE:
		xs.push!(n)
	var total = 0
	for k in 0..READS:
		let i = k % (SIZE - 1)
		let j = i + 1
		total = total + xs[KEY]
	return runtime.out.write("{total}\\n")
"""

STREAM = """fn restore(seed: int, line: str) -> Result[int, IoError]:
	let n = line -> int else return Err("Bad checkpoint")
	return Ok(n)

fn advance(state: int, line: str) -> Result[int, IoError]:
	let fields = split(line, ",") else return Err("Bad row")
	let sample = fields[0] -> int else return Err("Bad sample")
	return Ok((state * 31 + sample) % 1000003)

fn main() -> Result[Unit, IoError] uses [files.read, files.create, console.write]:
	let path = runtime.args.get(0) else "seed.txt"
	let state = runtime.files.fold_lines(path, 0, restore) else return
	let first = runtime.files.fold_lines("batch.csv", state, advance) else return
	let saved = runtime.files.create("epoch.txt", "{first}\\n") else return
	let second = runtime.files.fold_lines("batch.csv", first, advance) else return
	return runtime.files.create("model.txt", "{second}\\n")
"""


def run(binary, folder, source, typed, *args, expected=b"", case=""):
    mode = ["--typed"] if typed else []
    result = subprocess.run(
        [binary, "run", source, *mode, *args], cwd=folder, stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=30, env=dict(os.environ, PATH="")
    )
    if result.returncode or result.stdout != expected:
        reason = result.stderr.decode("utf-8", errors="replace").strip()
        context = case or " ".join(args)
        raise SystemExit(f"{source} {'typed' if typed else 'tree'} {context}: exit {result.returncode}, "
                         f"expected {expected!r}, got {result.stdout[:120]!r} {reason[:300]}")


def indices(binary, folder):
    counts = [(1000, 1500), (1000, 9990)] + [(n, 10000) for n in (250, 500, 1000, 2000)]
    keys = ["i + 1", "j", "j + 0", "(j)", "0 + 1", "1"]
    for size, reads in counts:
        # Sum complete cycles of 1..size-1 and the partial final cycle.
        cycles, tail = divmod(reads, size - 1)
        total = cycles * size * (size - 1) // 2 + tail * (tail + 1) // 2
        for key in keys:
            expected = reads if key in ("1", "0 + 1") else total
            code = INDEX.replace("SIZE", str(size)).replace("READS", str(reads)).replace("KEY", key)
            (folder / "read.qw").write_bytes(code.encode())
            for typed in (False, True):
                run(binary, folder, "read.qw", typed, expected=f"{expected}\n".encode(),
                    case=f"xs[{key}], size {size}, reads {reads}")
    print(f"Indexing passed for {len(keys) * len(counts)} cases in each interpreter.")


def checkpoints(binary, folder):
    # Exceed the whole-file read limit. Every row changes the next result.
    samples = [i % 97 for i in range(8192)]
    (folder / "batch.csv").write_bytes(b"".join(
        str(n).encode() + b"," + b"x" * 128 + b"\r\n" for n in samples
    ))
    (folder / "train.qw").write_bytes(STREAM.encode())
    (folder / "seed.txt").write_bytes(b"42\n")
    state = 42
    expected = []
    for _ in range(3):
        for sample in samples:
            state = (state * 31 + sample) % 1_000_003
        expected.append(f"{state}\n".encode())

    for typed in (False, True):
        start = "typed" if typed else "tree"
        for offset, (out, seed) in enumerate([(start, "seed.txt"), (start + "-resume", start + "/epoch.txt")]):
            run(binary, folder, "train.qw", typed, "--allow-read", "batch.csv",
                "--allow-read", seed, "--out", out, "--", seed)
            for i, name in enumerate(("epoch.txt", "model.txt")):
                if (folder / out / name).read_bytes() != expected[offset + i]:
                    raise SystemExit(f"Incorrect checkpoint in {out}/{name}")
    print("Streaming and checkpoint resume passed in both interpreters.")


def why(binary, folder):
    # Exercise the editor's complete trace on a long but bounded example.
    request = b"""@3
fn add(xs: List[int]) -> int:
	examples:
		[0, 1, 2, 3] => 4095
	var total = 0
	for k in 0..2048:
		let i = k % 3
		total = total + xs[i + 1]
	return total
"""
    report = json.loads(subprocess.check_output(
        [binary, "ide", "views"], cwd=folder, input=request, timeout=30, env=dict(os.environ, PATH="")
    ))
    if (report["status"] != "passed" or report["actual"] != 4095 or report["truncated"]
            or not 128 < report["recorded"] == len(report["steps"])):
        raise SystemExit("Incorrect or incomplete long Why trace")
    print(f"Why explained the computed index in {report['recorded']} events.")


def verify_workloads(binary):
    binary = Path(binary).resolve()
    if os.name == "nt" and not binary.suffix:
        binary = binary.with_suffix(".exe")
    if not binary.is_file():
        raise SystemExit(f"Missing Qwain CLI: {binary}")
    with TemporaryDirectory(prefix="qwain workloads ") as tmp:
        indices(binary, Path(tmp))
        checkpoints(binary, Path(tmp))
        why(binary, Path(tmp))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    verify_workloads(parser.parse_args().binary)
