"""Time the same functions on prepared inputs. No generated or downloaded code."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import random
import statistics
import subprocess as sp
import sys
import tempfile
from time import perf_counter_ns

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]
SUFFIX = ".exe" if os.name == "nt" else ""
ENGINES = ("source", "typed", "python", "rust")
MAX_BATCH = 1 << 24


def count_many(xs, repeats):
    total = 0
    for _ in range(repeats):
        total += len(xs)
    return total


def dot(xs, ys):
    total = 0
    for x, y in zip(xs, ys):
        total += x * y
    return total


def sparse(weights, indices):
    total = 0
    for i in indices:
        total += weights[i]
    return total


def branch(xs):
    total = 0
    for x in xs:
        if x > 0:
            total += x
        else:
            total -= 1
    return total


def append_text(part, repeats):
    text = ""
    for _ in range(repeats):
        text += part
    return text


def positives(xs):
    total = 0
    for x in xs:
        if x <= 0:
            continue
        total += x
    return total


def cases():
    xs = [i * 37 % 251 - 125 for i in range(60000)]
    ys = [i * 17 % 107 - 53 for i in range(60000)]
    indices = [i * 101 % 60000 for i in range(30000)]
    parts = ["Яя", "", "ab", "🙂"] * 1024
    yield "empty", lambda: 0, (), 0
    yield "count_many", count_many, (xs[:256], 1024), 262144
    yield "dot", dot, (xs, ys), sum(a * b for a, b in zip(xs, ys))
    yield "sparse", sparse, (xs, indices), sum(xs[i] for i in indices)
    yield "branch", branch, (xs,), sum(x if x > 0 else -1 for x in xs)
    yield "positives", positives, (xs,), sum(x for x in xs if x > 0)
    yield "append_text", append_text, ("Яя", 30000), "Яя" * 30000
    yield "join_text", "|".join, (parts,), "Яя||ab|🙂|" * 1023 + "Яя||ab|🙂"


def build(folder):
    # Reuse the workspace's locked release library. Compile the host separately.
    cmd = ["cargo", "build", "--release", "--frozen", "--message-format=json",
           "-p", "qwain-core", "-p", "qwain", "--lib", "--bin", "qwain"]
    result = sp.run(cmd, check=True, cwd=REPO, stdout=sp.PIPE)
    targets = {}
    for line in result.stdout.splitlines():
        item = json.loads(line)
        if item["reason"] == "compiler-message":
            print(item["message"]["rendered"], file=sys.stderr)
        if item["reason"] == "compiler-artifact":
            targets[item["target"]["name"]] = item
    library = Path(next(f for f in targets["qwain_core"]["filenames"] if f.endswith(".rlib")))
    cli = Path(targets["qwain"]["executable"])
    host = folder / ("worker" + SUFFIX)
    sp.run(["rustc", "--edition=2021", "-O", HERE / "run.rs", "--extern",
            f"qwain_core={library}", "-L", f"dependency={library.parent / 'deps'}",
            "-o", host], check=True, cwd=REPO)
    return cli, host


def order(rng, rounds):
    lanes = list(ENGINES)
    for i in range(rounds):
        if i % len(lanes) == 0:
            rng.shuffle(lanes)
        else:
            lanes = lanes[1:] + lanes[:1]
        yield tuple(lanes)


def startup(cli, host, folder, rng, rounds):
    (folder / "empty.qw").write_text("fn main() -> Unit:\n\treturn ()\n", encoding="utf-8")
    commands = {"rust": [host], "source": [cli, "run", "empty.qw"],
                "typed": [cli, "run", "empty.qw", "--typed"],
                "python": [sys.executable, "-I", "-S", "-c", "pass"]}
    samples = {e: [] for e in ENGINES}
    for i, sequence in enumerate([ENGINES, *order(rng, rounds)]):
        for engine in sequence:
            start = perf_counter_ns()
            p = sp.run(commands[engine], cwd=folder, stdin=sp.DEVNULL, capture_output=True, timeout=30)
            duration = perf_counter_ns() - start
            if p.returncode or p.stdout or p.stderr:
                raise RuntimeError((engine, p.returncode, p.stdout, p.stderr))
            if i:
                samples[engine].append(duration)
    return samples


def sample(host, case, rng, rounds, reuse_worker):
    name, function, args, expected = case
    answer = str(expected).encode()
    if function(*args) != expected:
        raise ValueError(f"{name} failed its Python check")
    with sp.Popen([host, name], stdin=sp.PIPE, stdout=sp.PIPE) as worker:
        try:
            if worker.stdout.readline() != answer + b"\n":
                raise ValueError(f"{name} failed its Qwain check")

            def elapsed(engine, n):
                if engine == "python":
                    start = perf_counter_ns()
                    for _ in range(n):
                        function(*args)
                    duration = perf_counter_ns() - start
                    if function(*args) != expected:
                        raise ValueError(name)
                    return duration
                if reuse_worker and engine in ("source", "typed"):
                    engine += "_shared"
                worker.stdin.write(f"{engine} {n}\n".encode())
                worker.stdin.flush()
                return int(worker.stdout.readline())

            # Calibrate separately. The worker times only the loop, excluding IPC.
            batches = {}
            for engine in ENGINES:
                elapsed(engine, 1)
                n = 1
                while n < MAX_BATCH:
                    ns = elapsed(engine, n)
                    if ns >= 8_000_000:
                        break
                    n = min(MAX_BATCH, n * min(16, max(2, 10_000_000 // max(1, ns))))
                batches[engine] = n
            samples = {e: [] for e in ENGINES}
            for sequence in order(rng, rounds):
                for engine in sequence:
                    samples[engine].append(elapsed(engine, batches[engine]))
        finally:
            worker.stdin.close()
        if worker.wait(timeout=30):
            raise RuntimeError(f"worker failed on {name}")
    return {"case": name, "bytes": len(answer), "sha256": hashlib.sha256(answer).hexdigest(),
            "calls_per_sample": batches, "batch_ns": samples}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rounds", type=int, default=12)
    parser.add_argument("--reuse-worker", action="store_true",
                        help="run a series of independent Qwain calls on one stack worker")
    parser.add_argument("--out", type=Path, required=True, help="fresh JSON file")
    args = parser.parse_args()
    if args.rounds < 4 or args.rounds % 4:
        parser.error("--rounds must be a positive multiple of four")
    if args.out.exists():
        parser.error("--out needs a fresh filename")
    rng = random.Random(42)
    with tempfile.TemporaryDirectory(prefix="qwain languages ") as tmp:
        folder = Path(tmp)
        cli, host = build(folder)
        report = {"system": platform.platform(), "rounds": args.rounds,
                  "reuse_worker": args.reuse_worker,
                  "python": platform.python_implementation() + " " + platform.python_version(),
                  "rustc": sp.check_output(["rustc", "-V"], text=True).strip(),
                  "cli": hashlib.sha256(cli.read_bytes()).hexdigest(),
                  "files": {p.name: hashlib.sha256(p.read_bytes()).hexdigest()
                            for p in (HERE / "run.rs", HERE / "cases.qw", Path(__file__))},
                  "startup_ns": startup(cli, host, folder, rng, args.rounds), "results": []}
        print("Median microseconds per call,",
              "one Qwain worker per batch" if args.reuse_worker else "one Qwain worker per call")
        print("case", *ENGINES)
        for case in cases():
            row = sample(host, case, rng, args.rounds, args.reuse_worker)
            report["results"].append(row)
            print(row["case"], *(f"{statistics.median(row['batch_ns'][e]) / row['calls_per_sample'][e] / 1000:.4f}"
                                 for e in ENGINES), flush=True)
        with args.out.open("x", encoding="utf-8") as output:
            json.dump(report, output, indent=2)
            output.write("\n")


if __name__ == "__main__":
    main()
