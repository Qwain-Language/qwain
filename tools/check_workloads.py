"""Check the execution budgets of a built CLI with generated, deterministic data."""
import argparse
import errno
import json
import os
from pathlib import Path
import subprocess
import sys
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
    return result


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


def isolation(binary, folder):
    example = Path(__file__).resolve().parents[1] / "examples/list-values.qw"
    for mode in ([], ["--typed"]):
        result = subprocess.check_output([binary, "test", example, *mode], cwd=folder, timeout=30)
        if result.strip() != b"8/8 examples passed":
            raise SystemExit(f"Unexpected isolation results for {mode}: {result[:120]!r}")
    print("All 8 value isolation examples passed in both interpreters.")


def dictionaries(binary, folder):
    source = """fn total(sale: bool) -> int:
	var prices = {}
	if sale:
		prices["tea"] = 75
	else:
		prices["tea"] = 90
	let saved = prices
	prices["tea"] = prices["tea"] + 5
	return saved["tea"] + prices["tea"]

fn main() -> Result[Unit, IoError] uses [console.write]:
	return runtime.out.write((total(true) + total(false)) -> str)
"""
    target = folder / "prices.qw"
    target.write_bytes(source.encode())
    for typed in (False, True):
        run(binary, folder, target.name, typed, expected=b"340")
    target.write_bytes(source.replace('= 90', '= "90"').encode())
    for flags in ([], ["--typed"]):
        result = subprocess.run(
            [binary, "run", target.name, *flags], cwd=folder, stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=30, env=dict(os.environ, PATH="")
        )
        if (result.returncode != 2 or result.stdout
                or not result.stderr.strip().endswith(b"6 type.dict_conflict prices got str (line 4 wrote int)")):
            raise SystemExit(f"Missed dictionary conflict {flags}: {result.stderr[:180]!r}")
    print("Both interpreters preserved dictionary snapshots and reported both conflicting writes.")


def snapshots(binary, folder):
    # Check the result AND the original list after each class of operation.
    program = """fn first(a: List[int]) -> int:
	return a[1]

fn pair(a: List[int], b: List[int]) -> int:
	return a[1] + b[1] - 1

fn identity(a: List[int]) -> List[int]:
	return a

fn main() -> Result[Unit, IoError] uses [console.write]:
	var src: List[int] = []
	for n in 0..SIZE:
		src.push!(n)
	var saved = src
	var total = 0
	for k in 0..4096:
		BODY
	let a = src[0]
	let b = src[1]
	return runtime.out.write("{total} {a} {b}")
"""
    cases = {
        "direct": "total = total + src[1]",
        "saved": "total = total + saved[1]",
        "scalar": "let b = src[1]\ntotal = total + b",
        "letCopy": "let b = src\ntotal = total + b[1]",
        "varCopy": "var b = src\ntotal = total + b[1]",
        "chain": "let a = src\nlet b = a\ntotal = total + b[1]",
        "writeCopy": "var b = src\nb[1] = 2\ntotal = total + b[1] - 1",
        "writeSaved": "saved[1] = 2\ntotal = total + saved[1] - 1",
        "pass": "total = total + first(src)",
        "twoCalls": "total = total + first(src) + first(src) - 1",
        "twoArgs": "total = total + pair(src, src)",
        "roundTrip": "let b = identity(src)\ntotal = total + b[1]",
        "unused": "let b = src\ntotal = total + src[1]",
    }
    for size in (256, 512, 1024):
        for name, body in cases.items():
            code = program.replace("SIZE", str(size)).replace("BODY", body.replace("\n", "\n\t\t"))
            (folder / "copy.qw").write_bytes(code.encode())
            for typed in (False, True):
                run(binary, folder, "copy.qw", typed, expected=b"4096 0 1", case=f"{name} {size}")
    print(f"Snapshot checks passed for {3 * len(cases)} cases in each interpreter.")


def matrices(binary, folder):
    program = """fn cell(m: List[List[int]], y: int, x: int) -> int:
	return m[y][x]

fn column(row: List[int], x: int) -> int:
	return row[x]

fn main() -> Result[Unit, IoError] uses [console.write]:
	var m: List[List[int]] = []
	for r in 0..HEIGHT:
		var row: List[int] = []
		for c in 0..WIDTH:
			row.push!(r * WIDTH + c)
		m.push!(row)
	let before = m
	let i = 0
	let j = 0
	let y = 1
	let x = 1
	var total = 0
	WORK
	let original = before[1][1]
	return runtime.out.write("{total} {original}")
"""
    reads = {"direct": "m[y][x]", "outer": "m[i+1][x]", "inner": "m[y][j+1]",
             "cached": "cached[x]", "matrixCall": "cell(m, y, x)", "rowCall": "column(m[y], x)"}
    updates = {
        "writeBack": "var selected = m[y]\nselected[x] = selected[x] + 1\nm[y] = selected",
        "writeOnce": "selected[x] = selected[x] + 1",
        "nested": "m[y][x] = m[y][x] + 1",
    }
    shapes = [(32, 32), (128, 32), (32, 128), (8, 512), (512, 8), (40, 36), (10, 41)]
    for h, w in shapes:
        for name in [*reads, *updates]:
            work = {"cached": "let cached = m[y]\n", "writeOnce": "var selected = m[y]\n"}.get(name, "")
            work += "for k in 0..4096:\n\t"
            if name in reads:
                work += "total = total + " + reads[name]
                expected = (w + 1) * 4096
            else:
                work += updates[name].replace("\n", "\n\t")
                if name == "writeOnce":
                    work += "\nm[y] = selected"
                work += "\ntotal = m[y][x]"
                expected = w + 1 + 4096
            code = program.replace("HEIGHT", str(h)).replace("WIDTH", str(w))
            (folder / "matrix.qw").write_bytes(code.replace("WORK", work.replace("\n", "\n\t")).encode())
            for typed in (False, True):
                run(binary, folder, "matrix.qw", typed, expected=f"{expected} {w + 1}".encode(),
                    case=f"{name} {h}x{w}")
    print(f"Matrix checks passed for {len(shapes) * (len(reads) + len(updates))} cases in each interpreter.")


def matrix_writes(binary, folder):
    # All rows start by sharing the same list. Only the first write should
    # detach a row. A copy at the end of one iteration dies before the next.
    template = """fn main() -> Result[Unit, IoError] uses [console.write]:
	var row: List[int] = []
	for c in 0..128:
		row.push!(c)
	var grid: List[List[int]] = []
	for r in 0..128:
		grid.push!(row)
	let before = grid
	for i in 0..12000:
		grid[64][63] = grid[64][63] + 1
		COPY
	let answer = grid[64][63]
	let old = before[64][63]
	let neighbor = grid[65][63]
	return runtime.out.write("{answer} {old} {neighbor}")
"""
    for copy in ("", "let copy = grid"):
        (folder / "writes.qw").write_bytes(template.replace("COPY", copy).encode())
        for mode in ([], ["--typed"]):
            result = subprocess.run(
                [binary, "run", "writes.qw", *mode, "--budget"], cwd=folder, timeout=30,
                env=dict(os.environ, PATH=""), capture_output=True, stdin=subprocess.DEVNULL,
            )
            if result.returncode or result.stdout != b"12063 63 63":
                raise SystemExit(f"Wrong matrix update ({mode}, {copy!r}): {result!r}")
            budget = json.loads(result.stderr)
            # Leave room for page size changes without permitting a copy per write.
            if (budget["schema"] != "qwain.budget.v1" or "memory_failure" in budget
                    or not 0 < budget["detach_bytes"] <= 65536
                    or budget["detach_bytes"] > budget["main_bytes"] or budget["rows"] != 0):
                raise SystemExit(f"Unexpected matrix copy charges ({mode}, {copy!r}): {budget}")
    print("12,000 point updates preserved the snapshot and adjacent row with bounded copies.")


def check_profile(budget):
    profile = budget["profile"]
    if profile["schema"] != "qwain.profile.v1":
        raise SystemExit("Missing line profile")
    for key, total in (("main", "main_bytes"), ("rows", "row_bytes")):
        scope = profile[key]
        lines = scope["lines"]
        if (len(lines) > 16 or (len(lines) < 16 and scope["other_lines"])
                or bool(scope["other_lines"]) != bool(scope["other_bytes"])
                or len({(row["module"], row["line"]) for row in lines}) != len(lines)
                or sorted(lines, key=lambda row: (-row["bytes"], row["module"], row["line"])) != lines
                or sum(row["bytes"] for row in lines) + scope["other_bytes"] != budget[total]):
            raise SystemExit(f"Unbalanced or unordered {key} profile: {scope}")
        for row in lines:
            if (not 0 < row["charges"] <= row["bytes"]
                    or sum(row["operations"].values()) != row["bytes"]):
                raise SystemExit(f"Incorrect charges at {row}")


def json_orders(binary, folder, examples):
    # The stream is larger than read_text's 1 MiB cap. Never print a
    # partial total or the input value when the very last record is bad.
    program = examples / "pick.qw"
    row = b'{"id":"A","paid":true,"items":[{"sku":"tea","qty":2}]}\n'
    path = folder / "orders.jsonl"
    count = 20_000
    path.write_bytes(row * count)
    if path.stat().st_size <= 1 << 20:
        raise SystemExit("Order stream must exceed the document size limit")
    reports = []
    for typed in (False, True):
        result = run(binary, folder, program, typed, "--budget", path.name, "lines",
                     expected=f"Pick {2 * count} units\n".encode())
        report = json.loads(result.stderr)
        if report["rows"] != count or report["row_bytes"] <= 0:
            raise SystemExit("Incorrect JSON Lines accounting")
        reports.append(report)
    if reports[0] != reports[1]:
        raise SystemExit("Interpreters disagree on JSON Lines budgets")
    with path.open("ab") as out:
        out.write(row.replace(b'"qty":2', b'"qty":"private-value"'))
    for flags in ([], ["--typed"]):
        bad = subprocess.run([binary, "run", program, *flags, path.name, "lines"],
                             cwd=folder, capture_output=True, timeout=30, stdin=subprocess.DEVNULL)
        expected = f"line {count + 1} json.type $.items[0].qty at ".encode()
        if (bad.returncode != 1 or bad.stdout or expected not in bad.stderr
                or b"private-value" in bad.stderr):
            raise SystemExit("Unexpected final JSON Lines error")
    print(f"Both interpreters processed {count} orders and located the next invalid quantity.")


def json_round_trip(binary, folder):
    """Compare actual bytes with an independent JSON writer on a nested schema."""
    app = folder / "normalize.qw"
    app.write_bytes(b"""type Row:
    label: str
    count: int
    enabled: bool
    limits: List[Option[int]]

type Table = Dict[str, List[Row]]

fn main() -> Result[Unit, IoError] uses [files.read, files.save]:
    let text = runtime.files.read_text("sample table.json") else return
    let table = Table.from_json(text) else return
    return runtime.files.save("sample table.json", table.to_json())
""")
    path = folder / "sample table.json"
    grants = ("--allow-read", path.name, "--allow-save", path.name)
    bounds = [-(1 << 63), -1, 0, 1, (1 << 63) - 1]
    strings = ["", "e\u0301", "é", "茶🍵", '"\\/{user}', "".join(map(chr, range(32)))]
    rows = {
        key: [
            dict(label=value, count=n, enabled=n > 0, limits=[None, n])
            for value in strings for n in bounds
        ] for key in reversed(strings)
    }
    # Force escape decoding and declaration order even when the file disagrees.
    reversed_fields = {key: [dict(reversed(item.items())) for item in items]
                       for key, items in rows.items()}
    incoming = json.dumps(reversed_fields, ensure_ascii=True, indent=2).replace("\n", "\r\n").encode()
    expected = json.dumps(rows, ensure_ascii=False, separators=(",", ":")).encode()
    for payload in (incoming, expected):
        budgets = []
        for typed in (False, True):
            path.write_bytes(payload)
            result = run(binary, folder, app, typed, "--budget", *grants)
            if path.read_bytes() != expected or (folder / f".qwain-{path.name}.pending").exists():
                raise SystemExit("Incorrect JSON normalization or incomplete save")
            budgets.append(json.loads(result.stderr))
        if budgets[0] != budgets[1]:
            raise SystemExit("Interpreters disagree on JSON round-trip budgets")
    for payload, reason in [
        (b'{"private":[],"pr\\u0069vate":[]}', b"json.duplicate $.*"),
        (b'{"private":[{"label":"private","count":1e0}]}', b"json.type $.*[0].count"),
        (b'{"private":[{"label":"private","count":9223372036854775808}]}', b"json.range $.*[0].count"),
        (b'{"private":[{"label":"private"}]}', b"json.missing $.*[0].count"),
        (b'{"private":[{"private":1}]}', b"json.unknown $.*[0]"),
        (b'{"private":[{"label":"\\ud800"}]}', b"json.syntax $.*[0].label"),
    ]:
        path.write_bytes(payload)
        for flags in ([], ["--typed"]):
            result = subprocess.run([binary, "run", app.name, *flags, *grants], cwd=folder,
                                    capture_output=True, timeout=30, stdin=subprocess.DEVNULL)
            if (result.returncode != 1 or result.stdout or reason not in result.stderr
                    or b"private" in result.stderr or path.read_bytes() != payload
                    or (folder / f".qwain-{path.name}.pending").exists()):
                raise SystemExit(f"Failed to preserve rejected JSON on {reason!r}")
    print("Both interpreters preserved nested JSON and rejected invalid rewrites.")


def shipments(binary, folder, examples):
    """Replay the same batch across processes. A rejected batch must leave no trace."""
    app = examples / "ship.qw"
    paid = (examples / "paid.json").read_bytes()
    incoming = folder / "incoming.json"
    state = folder / "shipped.json"
    grants = ("--allow-read", state.name, "--allow-read", incoming.name)
    write = ("--allow-save", state.name)
    args = ("--", incoming.name)
    reports = []
    for typed in (False, True):
        def reject(*flags, reason):
            mode = ["--typed"] if typed else []
            before = state.read_bytes()
            bad = subprocess.run([binary, "run", app, *mode, *flags], cwd=folder,
                                 stdin=subprocess.DEVNULL, capture_output=True, timeout=30)
            if (bad.returncode != 1 or bad.stdout or reason not in bad.stderr
                    or state.read_bytes() != before or (folder / ".qwain-shipped.json.pending").exists()):
                raise SystemExit(f"Unexpected shipment refusal: {bad!r}")

        run(binary, folder, app, typed, *write, "--", "init")
        if state.read_bytes() != b"{}":
            raise SystemExit("Expected an empty shipment journal")
        reject(*write, "--", "init", reason=b"save.read_required")
        incoming.write_bytes(paid)
        reject(*grants, *args, reason=b"effect.save_denied")
        result = run(binary, folder, app, typed, "--budget", "--profile", *grants, *write, *args,
                     expected=b"Ship 5 units\n")
        report = json.loads(result.stderr)
        check_profile(report)
        reports.append(report)
        first = state.read_bytes()
        if first != b'{"A":[{"sku":"tea","qty":2},{"sku":"cup","qty":3}]}':
            raise SystemExit(f"Incorrect first shipment: {first!r}")
        # A replay succeeds without a save grant. A duplicate with different
        # quantities must discard even a valid earlier item from this batch.
        run(binary, folder, app, typed, *grants, *args, expected=b"No new shipments\n")
        old, new = json.loads(paid)
        new["paid"] = True
        old["items"][0]["qty"] += 1
        incoming.write_text(json.dumps([new, old]), encoding="utf-8")
        reject(*grants, *write, *args, reason=b"Order 2: shipment conflict")
        if state.read_bytes() != first:
            raise SystemExit("A conflict changed the original shipment")
        incoming.write_text(json.dumps([new, new]), encoding="utf-8")
        run(binary, folder, app, typed, *grants, *write, *args, expected=b"Ship 4 units\n")
        if json.loads(state.read_bytes()) != {**json.loads(first), "B": new["items"]}:
            raise SystemExit("A repeated order in one batch must be shipped exactly once")
        state.unlink()
    if reports[0] != reports[1]:
        raise SystemExit("Shipment budget or profile differed between interpreters")
    print("Both interpreters agreed on atomic saves, shipment replays and conflicting orders.")


def orders(binary, folder, examples):
    # Keep program output, budget accounting and line attribution connected.
    # The repeated call to std.stats.sum must point back to the user's loop.
    root = examples
    costs = []
    for version in ("before", "after"):
        source = root / f"{version}.qw"
        first = None
        larger = None
        for mode in ([], ["--typed"]):
            def measure(*flags, count=512):
                return subprocess.run(
                    [binary, "run", source, *mode, *flags, "--", str(count)], cwd=folder, timeout=30,
                    env=dict(os.environ, PATH=""), stdin=subprocess.DEVNULL, capture_output=True
                )
            plain = measure("--budget")
            detailed = measure("--budget", "--profile")
            report = json.loads(detailed.stderr)
            check_profile(report)
            if (plain.returncode or detailed.returncode
                    or plain.stdout != b"257 of 512 orders above average\n" or detailed.stdout != plain.stdout
                    or json.loads(plain.stderr) != {k: v for k, v in report.items() if k != "profile"}
                    or (first is not None and report != first)):
                raise SystemExit(f"Inconsistent budget for {version} {mode}")
            first = report
            # At 640 orders the first version stops inside std.stats.sum.
            # The user's call site must still lead the profile on failure.
            big = measure("--budget", "--profile", count=640)
            headline, _, detail = big.stderr.partition(b"\n")
            profile = json.loads(headline)
            check_profile(profile)
            if larger is not None and profile != larger:
                raise SystemExit(f"Inconsistent budget for 640 orders ({version})")
            larger = profile
            if version == "before":
                failure = profile.get("memory_failure", {})
                top = report["profile"]["main"]["lines"][0]["line"]
                if (big.returncode != 2 or big.stdout or b"limit.memory" not in detail
                        or failure.get("library") != "std.stats" or failure.get("caller_line") != top
                        or profile["profile"]["main"]["lines"][0]["line"] != top):
                    raise SystemExit(f"Unexpected failure location for 640 orders: {big!r}")
            elif big.returncode or detail or big.stdout != b"323 of 640 orders above average\n":
                raise SystemExit(f"Expected the revised loop to finish: {big!r}")
        if version == "before":
            top = first["profile"]["main"]["lines"][0]
            statement = source.read_text(encoding="utf-8").splitlines()[top["line"] - 1]
            if top["module"] != 0 or "sum(orders)" not in statement or top["bytes"] * 10 < first["main_bytes"] * 9:
                raise SystemExit(f"Missed the repeated sum: {top}")
        costs.append(first["main_bytes"])
    if costs[1] * 10 > costs[0]:
        raise SystemExit(f"Moving the sum outside the loop did not save enough work: {costs}")
    print("Both interpreters identified the repeated sum and agreed at 512 and 640 orders.")


def dictionary_growth(binary, folder):
    source = r"""fn main() -> Result[Unit, IoError] uses [console.write]:
	let raw = runtime.args.get(0) else "8000"
	let n = raw -> int else return Err("n")
	var ids: Dict[str,int] = {}
	for i in 0..n:
		let key = i -> str
		ids[key] = i
	let last = (n - 1) -> str
	let value = ids.get(last) else return Err("missing")
	return runtime.out.write("{value}\n")
"""
    source = source.expandtabs(4)
    update = source.replace("let last =", """for i in 0..n:
        let key = (n - 1 - i) -> str
        ids[key] = ids[key] + 1
    var expected = 0
    for key, value in ids:
        if key != (expected -> str) or value != expected + 1:
            return Err("wrong order or value")
        expected = expected + 1
    if expected != n:
        return Err("wrong count")
    let last =""")
    steps = []
    for label, text, n in [("grow", source, n) for n in (1000, 2000, 4000, 8000, 16000)] + [
            ("update", update, 8000)]:
        path = folder / (label + ".qw")
        path.write_bytes(text.encode())
        previous = None
        for typed in (False, True):
            expected = n if label == "update" else n - 1
            r = run(binary, folder, path.name, typed, "--budget", "--profile", "--", str(n),
                    expected=f"{expected}\n".encode())
            budget = json.loads(r.stderr)
            check_profile(budget)
            lookups = (3 if label == "update" else 1) * n + 1
            if (budget["dict_lookups"] != lookups or not 0 < budget["dict_steps"] < budget["steps"]
                    or (previous is not None and previous != budget)):
                raise SystemExit(f"Inconsistent dictionary profile for {label} {n}: {budget}")
            previous = budget
        if label == "grow":
            steps.append(previous["steps"])
    if any(b * 2 > a * 5 for a, b in zip(steps, steps[1:])):
        raise SystemExit(f"Superlinear lookup regression: {steps}")
    print("Dictionary steps from 1000 to 16000 keys:", steps)


def record_loops(binary, folder):
    """Keep immutable parameter snapshots cheap, including the failing run."""
    source = r"""type Miner:
	work: int
	cost: int

fn total(group: List[Miner]) -> int:
	examples:
		[Miner(7,1),Miner(6,1)] => 13
	var amount = 0
	for m in group:
		amount = amount + m.work
	return amount

fn main() -> Result[Unit, IoError] uses [console.write]:
	let raw = runtime.args.get(0) else "8000"
	let rounds = raw -> int else return Err("Expected rounds")
	var group: List[Miner] = []
	for i in 0..16:
		group.push!(Miner(6,1))
	var result = 0
	for j in 0..rounds:
		result = result + total(group)
	return runtime.out.write("{result}\n")
"""
    once = source.replace("var result", "let one = total(group)\n\tvar result").replace(
        "result + total(group)", "result + one")
    costs = []
    for label, text, count in [("repeat", source, 1000), ("repeat", source, 8000),
                               ("once", once, 8000), ("exhaust", source, 12000)]:
        path = folder / (label + ".qw")
        path.write_bytes(text.encode())
        previous = None
        for mode in ([], ["--typed"]):
            result = subprocess.run([binary, "run", path.name, *mode, "--budget", "--profile", "--", str(count)],
                                    cwd=folder, capture_output=True, timeout=30, env=dict(os.environ, PATH=""))
            head, _, detail = result.stderr.partition(b"\n")
            budget = json.loads(head)
            check_profile(budget)
            if previous is not None and previous != budget:
                raise SystemExit(f"Record snapshot charges differ: {previous} vs {budget}")
            previous = budget
            if label == "exhaust":
                failure = budget.get("memory_failure", {})
                if (result.returncode != 2 or b"limit.memory" not in detail or result.stdout
                        or budget["main_bytes"] + failure["remaining_bytes"] != 64 * 2**20):
                    raise SystemExit(f"Expected a cumulative refusal: {result!r}")
                continue
            calls = 1 if label == "once" else count
            if (result.returncode or detail or result.stdout != f"{96 * count}\n".encode()
                    or budget["list_bindings"] != calls or budget["detach_bytes"] != 0
                    or not 0 < budget["shared_read_bytes"] < budget["main_bytes"]):
                raise SystemExit(f"Wrong result or snapshot cost: {result!r}")
            if label == "repeat":
                by_line = {r["line"]: r["operations"] for r in budget["profile"]["main"]["lines"]}
                if not (by_line[9]["iterate"] and by_line[9]["read"] > by_line[21]["read"]
                        and by_line[10]["read"] > 0):
                    raise SystemExit(f"Expected the loop to remain visible: {by_line}")
        costs.append(previous["main_bytes"])
    if costs[2] * 10 >= costs[1]:
        raise SystemExit(f"Hoisting should save most of the work: {costs}")
    print("Record loop bytes (1000, 8000, hoisted 8000, refused 12000):", costs)


def cumulative_budget(binary, folder):
    # Repeatedly reading one large string exhausts cumulative charges even
    # though only a handful of strings are live. Retaining 16 copies fits.
    start = """fn main() -> Result[Unit, IoError] uses [console.write]:
	var text = "x"
	for k in 0..19:
		text = text + text
"""
    hold = start + """	var rows: List[str] = []
	for i in 0..16:
		rows.push!(text)
	if rows[15] != text:
		return Err("Lost value")
	return runtime.out.write("ok")
"""
    repeat = start + """	for i in 0..160:
		let copy = text
	return runtime.out.write("unexpected")
"""
    (folder / "hold.qw").write_bytes(hold.encode())
    for typed in (False, True):
        run(binary, folder, "hold.qw", typed, expected=b"ok")

    detach = """fn main() -> Result[Unit, IoError] uses [console.write]:
	var xs: List[int] = []
	for i in 0..1024:
		xs.push!(i)
	for i in 0..40000:
		var copy = xs
		copy[1] = 77
	return runtime.out.write("unexpected")
"""
    loop = """fn main() -> Result[Unit, IoError] uses [console.write]:
	for outer in 0..24:
		for i, j in 0..65536, 0..65536:
			break
	return runtime.out.write("unexpected")
"""
    for file, source, op, part, line in [
        ("repeat.qw", repeat, "read", "str", 6),
        ("detach.qw", detach, "detach", "pages", 7),
        ("loop.qw", loop, "iterate", "bindings", 3),
    ]:
        (folder / file).write_bytes(source.encode())
        first = None
        for mode in ([], ["--typed"]):
            result = subprocess.run(
                [binary, "run", file, *mode, "--budget", "--profile"], cwd=folder, timeout=30,
                stdin=subprocess.DEVNULL, capture_output=True, env=dict(os.environ, PATH="")
            )
            where = f"{file}:{line} limit.memory".encode()
            if result.returncode != 2 or result.stdout or where not in result.stderr.splitlines():
                raise SystemExit(f"Expected {where!r} for {mode}, got {result.stderr[:600]!r}")
            report = json.loads(result.stderr.splitlines()[0])
            check_profile(report)
            failure = report["memory_failure"]
            left = failure["remaining_bytes"]
            if (report["schema"] != "qwain.budget.v1"
                    or report["main_bytes"] + left != 64 * 2**20
                    or not 0 <= left < failure["requested_bytes"]
                    or failure["scope"] != "main" or failure["input_line"] is not None
                    or (failure["operation"], failure["component"], failure["line"]) != (op, part, line)
                    or (first is not None and report != first)):
                raise SystemExit(f"Unexpected charge for {file} {mode}: {report}, previous: {first}")
            first = report
    print("Both interpreters agreed on the first unpaid read, page copy and loop allocation.")


def list_constraints(binary, folder):
    def reject(source, commands, diagnostic):
        (folder / "items.qw").write_bytes(source.encode())
        for command in commands:
            for flags in ([[]] if command == "check" else [[], ["--typed"]]):
                result = subprocess.run(
                    [binary, command, "items.qw", *flags], cwd=folder, stdin=subprocess.DEVNULL,
                    capture_output=True, timeout=30, env=dict(os.environ, PATH="")
                )
                if result.returncode != 2 or diagnostic not in result.stderr + result.stdout:
                    raise SystemExit(f"{command} {flags} failed to reject the list write: "
                                     f"{result.returncode} {result.stderr[:200]!r} {result.stdout[:200]!r}")

    for init in ('[1, 2]\n    xs[1] = "bad"', '[1, "bad"]',
                 '[]\n    xs.push!(1)\n    xs.push!("bad")'):
        reject(f"""fn main() -> Result[Unit, IoError] uses [console.write]:
    var xs = {init}
    return runtime.out.write(xs.to_json())
""", ["check", "test", "run"], b"type.expected int")

    source = """type Score = int in 0..=9
fn load() -> Option[List[Score]]:
    return Some([1, 2])
fn updated(n: int) -> int:
    examples:
        11 => 11
    let original: List[Score] = [1, 2]
    var copyANNOTATION = SOURCE
    copy[1] = n
    return copy[1]

fn main() -> Result[Unit, IoError] uses [console.write]:
    return runtime.out.write(updated(11) -> str)
"""
    for annotation, origin in [("", "original"), (": List[Score]", "original"),
                               ("", "original.sort()"), ("", "load() else original"),
                               ("", "original.get(0..2) else return 0")]:
        code = source.replace("ANNOTATION", annotation).replace("SOURCE", origin)
        reject(code, ["test", "run"], b"type.expected List[Score]")
        (folder / "items.qw").write_bytes(code.replace("11", "9").encode())
        for typed in (False, True):
            run(binary, folder, "items.qw", typed, expected=b"9")
    for binding in ("var ..copy = original", "var copy, _ = (original, [])",
                    "let _, row = [original, original]\n    var copy = row",
                    "var ..copy = Some(original) else original",
                    "let part = original.get(0..2)\n    var copy = part else original"):
        code = source.replace("var copyANNOTATION = SOURCE", binding)
        reject(code, ["test", "run"], b"type.expected List[Score]")
    dictionary = """type Score = int in 0..=9
fn main() -> Result[Unit, IoError] uses [console.write]:
    let scores: Dict[str, Score] = {}
    var copy = scores
    copy["a"] = 11
    return runtime.out.write(copy.to_json())
"""
    reject(dictionary, ["run"], b"type.expected Dict[str, Score]")
    (folder / "items.qw").write_bytes(b'''fn main() -> Result[Unit, IoError] uses [console.write]:
    var left, right: int = [1, 2]
    left = left + right
    return runtime.out.write("{left}")
''')
    for typed in (False, True):
        run(binary, folder, "items.qw", typed, expected=b"3")
    print("Both interpreters preserved list and dictionary constraints through copies and unpacking.")


def audit_rules(binary, folder):
    """Compare two calls the user did not write. Keep failures distinct from missing evidence."""
    file = folder / "properties.qw"
    body = """fn rate(n: int, fast: bool) -> int:
    examples where nondecreasing(n):
        (0, false) => 0
    if fast and n == 37:
        return 0
    return n
"""
    for source, code, status in [
        (body, 1, "counterexample"),
        (body.replace("return 0", "return n"), 0, "no_counterexample"),
        ("fn f(n: int) -> int where result >= 0:\n    return 1 // n", 2, "incomplete"),
        ("fn f(n: int) -> int:\n    return n", 2, "no_rules"),
    ]:
        file.write_bytes(source.encode())
        r = subprocess.run([binary, "audit", file.name, "--json"], cwd=folder, capture_output=True,
                           timeout=30, env=dict(os.environ, PATH=""))
        data = json.loads(r.stdout)
        if (r.returncode != code or data["schema"] != "qwain.audit.v1" or data["status"] != status
                or file.read_bytes() != source.encode() or len(r.stdout.splitlines()) != 1):
            raise SystemExit(f"Misleading audit: {r!r}")
        if code == 1:
            finding = data["functions"][0]["finding"]
            rows = sorted(finding["observations"], key=lambda row: row["inputs"][0])
            a, b = rows
            if (finding["rule"] != "nondecreasing(n)" or a["inputs"][1] is not True
                    or b["inputs"] != [37, True] or not 0 < a["inputs"][0] < 37
                    or a["actual"] != a["inputs"][0] or b["actual"] != 0):
                raise SystemExit(f"Invalid witnesses: {rows}")
        if status == "no_counterexample" and data["functions"][0]["exhaustive"]:
            raise SystemExit("A sample of integers cannot cover this domain")
    print("Both engines confirmed the broken rule. Incomplete searches and missing rules failed closed.")


def semantic_diagnostics(binary, folder):
    """The same invalid line must stop every front end before code can run."""
    file = folder / "diagnostics.qw"
    commands = [
        ["check"], ["check", "--json"], ["test"], ["test", "--typed"],
        ["test", "--json"], ["test", "--typed", "--json"],
        ["run"], ["run", "--typed"], ["why", "f(4)"], ["why", "f(4)", "--json"], ["ide", "inspect"],
        ["audit"], ["audit", "--json"]
    ]
    for body, expected in [
        ("let bad = 'abc'.bytes()[false]\n    return n", "type.expected int or range"),
        ("let bad = 'abc'.bytes() -> str\n    return n", "type.cast Bytes -> str"),
        ("return n / 2", "operator.unsupported / (use // for integer division)"),
        ("return n + 'abc'", "type.arithmetic int + str"),
        ("return true -> int", "type.cast bool -> int"),
        ("let bad = 1 < n < true\n    return n", "type.comparison int < bool"),
        ("let bad = n in 2\n    return n", "type.membership "),
        ("let x, _ = (n, None)\n    return x", "type.option_annotation "),
        ("let x, ..rest = Some([n]) else return\n    return x", "type.pattern_fallback "),
    ]:
        source = ("fn f(n: int) -> int:\n    examples:\n        4 => 2\n    " + body + "\n"
                  "fn main() -> Result[Unit, IoError] uses [console.write]:\n"
                  '    return runtime.out.write("must not run")\n').encode()
        file.write_bytes(source)
        first = None
        for cmd, *args in commands:
            argv = [binary, cmd, *([] if cmd == "ide" else [file.name]), *args]
            r = subprocess.run(argv, cwd=folder, input=source if cmd == "ide" else b"",
                               capture_output=True, timeout=30, env=dict(os.environ, PATH=""))
            problem = r.stderr.decode().strip().removeprefix(file.name + ":")
            if r.returncode != 2 or not problem.startswith("4 " + expected) or (first and first != problem):
                raise SystemExit(f"{cmd} {args} gave {r.returncode}, {r.stderr[:240]!r}, {r.stdout[:240]!r}")
            first = problem
            if cmd == "ide" or "--json" in args:
                message = json.loads(r.stdout)["error"].removeprefix(file.name + ":")
                if message != problem:
                    raise SystemExit(f"{cmd} {args} JSON disagrees with stderr: {message!r}")
            elif r.stdout:
                raise SystemExit(f"{cmd} {args} unexpected output: {r.stdout[:240]!r}")
        if file.read_bytes() != source:
            raise SystemExit("Checking a diagnostic changed the file")


def binary_files(binary, folder, sample):
    """Exercise all three file operations on unpacked examples with fresh destinations."""
    profiles = []
    for typed in (False, True):
        root = folder / ("packet-typed" if typed else "packet")
        root.mkdir()
        (root / "packet.qw").write_bytes(sample.read_bytes())
        run(binary, root, "packet.qw", typed, "--out", "demo")
        packet = root / "demo/packet.bin"
        if packet.read_bytes() != b"QW\x00\xff\r\n":
            raise SystemExit("create_bytes changed the sample")
        results = []
        for n in (0, 4, 65534):
            raw = (bytes(range(256)) * 256)[:n] if n != 4 else b"\x00\xff\r\n"
            packet.write_bytes(b"QW" + raw)
            result = run(binary, root, "packet.qw", typed, "--budget", "--profile",
                         "--allow-read", "demo/packet.bin", "--allow-save", "payload.bin",
                         "--", "demo/packet.bin")
            data = json.loads(result.stderr)
            check_profile(data)
            results.append(data)
            output = root / "payload.bin"
            if output.read_bytes() != raw or packet.read_bytes() != b"QW" + raw:
                raise SystemExit(f"Packet changed in transit at {n} bytes")
            output.unlink()
        profiles.append(results)
        packet.write_bytes(b"QW" + bytes(65535))
        for args, code, error in [(["demo/packet.bin"], 1, b"effect.read_denied"),
                                  (["--allow-read", "demo/packet.bin", "--allow-save", "payload.bin",
                                    "--", "demo/packet.bin"], 2, b"limit.input")]:
            result = subprocess.run([binary, "run", "packet.qw", *(["--typed"] if typed else []), *args],
                                    cwd=root, capture_output=True, timeout=30, env=dict(os.environ, PATH=""))
            if result.returncode != code or error not in result.stderr or result.stdout or output.exists():
                raise SystemExit(f"Unexpected binary file result: {result!r}")
    if profiles[0] != profiles[1]:
        raise SystemExit("The interpreters charged different budgets for binary files")
    print("Binary file grants, byte limits, exact payloads and profiles passed in both interpreters.")


def binary_data(binary, folder):
    """Check all octets against Python and catch full copies on repeated byte slices."""
    raw = bytes(range(256)) * 32
    file = folder / "binary.qw"
    file.write_text("""fn main() -> Result[Unit, IoError] uses [console.write]:
    let data = Bytes.from_hex("%s") else return
    let small = Bytes.from_list([0, 255]) else return
    var sum = 0
    for i in 0..512:
        let view = data[1..]
        let part = view.get(0..8190) else return Err("view")
        sum = sum + part[i]
    let head = small.to_hex()
    let hex = data.to_hex()
    let n = data.len()
    return runtime.out.write("{n}/{sum}/{head}/{hex}")
""" % raw.hex().upper(), encoding="utf-8")
    expected = f"{len(raw)}/{sum(raw[1:513])}/00ff/{raw.hex()}".encode()
    budgets = []
    for typed in (False, True):
        result = run(binary, folder, file.name, typed, "--budget", "--profile", expected=expected)
        budget = json.loads(result.stderr)
        check_profile(budget)
        budgets.append(budget)
    if budgets[0] != budgets[1] or budgets[0]["main_bytes"] > 1_000_000:
        raise SystemExit(f"Byte views disagree or copy the backing data: {budgets}")


def text_growth(binary, folder):
    source = """import std.text.join
fn main() -> Result[Unit, IoError] uses [console.write]:
	var text = ""
	var parts: List[str] = []
	let part = "Яя"
	for i in 0..SIZE:
		text = text + part
		parts.push!(part)
	let saved = text
	text = text + "!"
	if text == saved or join(parts, "") != saved:
		return Err("Lost snapshot")
	return runtime.out.write(saved)
"""
    costs = []
    for count in (10000, 20000):
        first = None
        for operation in ("text + part", '"{text}{part}"'):
            code = source.replace("SIZE", str(count)).replace("text + part", operation)
            (folder / "growth.qw").write_bytes(code.encode())
            for typed in (False, True):
                output = run(binary, folder, "growth.qw", typed, "--budget", "--profile",
                             expected="Яя".encode() * count)
                report = json.loads(output.stderr)
                if first is not None and report != first:
                    raise SystemExit(f"String budgets differ for {operation}, typed={typed}")
                first = report
        line = next(r for r in first["profile"]["main"]["lines"] if r["line"] == 7)
        if line["charges"] != count * 3:
            raise SystemExit("Missing string operand or result charges")
        costs.append(line["bytes"])
    if costs[1] != 2 * costs[0]:
        raise SystemExit("Doubling the number of appends should double the line's cost")
    print("Both interpreters kept the original text, matched join and charged linear growth.")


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


def short_writes(binary, folder):
    if not sys.platform.startswith("linux"):
        return
    # Cap only the child process. The filesystem itself has ample free space.
    # A 16-byte partial write must never appear under the requested name.
    launcher = """import os, resource, signal, sys
signal.signal(signal.SIGXFSZ, signal.SIG_IGN)
resource.setrlimit(resource.RLIMIT_FSIZE, (16, 16))
os.execv(sys.argv[1], sys.argv[1:])
"""
    header = "fn main() -> Result[Unit, IoError] uses [files.create]:\n"
    first = '\tlet saved = runtime.files.create("first.txt", "42") else return\n'
    last = '\treturn runtime.files.create("last.txt", "abcdefghijklmnopqrstuvwxyz")\n'
    for mode in ([], ["--typed"]):
        for earlier in ("", first):
            (folder / "short.qw").write_bytes((header + earlier + last).encode())
            dest = folder / f"short-{len(mode)}-{int(bool(earlier))}"
            p = subprocess.run(
                [sys.executable, "-I", "-B", "-c", launcher, binary, "run", "short.qw",
                 *mode, "--out", dest], cwd=folder, stdin=subprocess.DEVNULL,
                capture_output=True, timeout=30, env=dict(os.environ, PATH="")
            )
            if p.returncode != 1 or p.stdout or f"os error {errno.EFBIG}".encode() not in p.stderr:
                raise SystemExit(f"Expected a file size error, got {p.returncode} {p.stderr[:250]!r}")
            if earlier:
                if list(dest.iterdir()) != [dest / "first.txt"] or (dest / "first.txt").read_bytes() != b"42":
                    raise SystemExit("A short write changed a completed checkpoint or left a partial file")
            elif dest.exists():
                raise SystemExit("A short first write left an output directory")
        for existing in (False, True):
            state = folder / "saved.txt"
            program = "fn main() -> Result[Unit, IoError] uses [files.read, files.save]:\n"
            if existing:
                state.write_bytes(b"keep")
                program += '\tlet prior = runtime.files.read_text("saved.txt") else return\n'
            program += '\treturn runtime.files.save("saved.txt", "abcdefghijklmnopqrstuvwxyz")\n'
            (folder / "save.qw").write_bytes(program.encode())
            p = subprocess.run(
                [sys.executable, "-I", "-B", "-c", launcher, binary, "run", "save.qw",
                 *mode, "--allow-save", state.name, "--allow-read", state.name],
                cwd=folder, stdin=subprocess.DEVNULL, capture_output=True, timeout=30,
                env=dict(os.environ, PATH="")
            )
            if (p.returncode != 1 or p.stdout or b"main.error save.write" not in p.stderr
                    or state.exists() != existing or (existing and state.read_bytes() != b"keep")
                    or (folder / ".qwain-saved.txt.pending").exists()):
                raise SystemExit(f"Unexpected interrupted save: {p!r}")
            if existing:
                state.unlink()
    print("Short writes preserved complete checkpoints and saved files in both interpreters.")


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


def verify_workloads(binary, orders_dir=None):
    binary = Path(binary).resolve()
    examples = (orders_dir or Path(__file__).resolve().parents[1] / "examples/orders").resolve()
    if os.name == "nt" and not binary.suffix:
        binary = binary.with_suffix(".exe")
    if not binary.is_file():
        raise SystemExit(f"Missing Qwain CLI: {binary}")
    with TemporaryDirectory(prefix="qwain workloads ") as tmp:
        isolation(binary, Path(tmp))
        dictionaries(binary, Path(tmp))
        dictionary_growth(binary, Path(tmp))
        indices(binary, Path(tmp))
        orders(binary, Path(tmp), examples)
        json_orders(binary, Path(tmp), examples)
        json_round_trip(binary, Path(tmp))
        shipments(binary, Path(tmp), examples)
        cumulative_budget(binary, Path(tmp))
        record_loops(binary, Path(tmp))
        list_constraints(binary, Path(tmp))
        semantic_diagnostics(binary, Path(tmp))
        audit_rules(binary, Path(tmp))
        binary_files(binary, Path(tmp), examples.parent / 'packet.qw')
        binary_data(binary, Path(tmp))
        text_growth(binary, Path(tmp))
        snapshots(binary, Path(tmp))
        matrices(binary, Path(tmp))
        matrix_writes(binary, Path(tmp))
        checkpoints(binary, Path(tmp))
        short_writes(binary, Path(tmp))
        why(binary, Path(tmp))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--orders-dir", type=Path, help="Test the orders examples from an unpacked kit")
    args = parser.parse_args()
    verify_workloads(args.binary, args.orders_dir)
