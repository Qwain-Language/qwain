"""Compare a built CLI on reviewed examples, without granting file or channel access."""
import argparse
import json
from pathlib import Path
import re
import subprocess


ROOT = Path(__file__).resolve().parents[1]
# Use an explicit list. Drafts are incomplete and downloaded dependencies
# must never become test inputs just because they are present on disk.
SUITES = """
ballot.qw best-two.qw block.qw bracket.qw bytes.qw chunks.qw compare/ballot-101.qw
countdown.qw forward.qw impact/graph.qw impact/main.qw league league.qw league/history
list-values.qw modules/main.qwain modules/tournament/score.qw orders/after.qw
orders/before.qw orders/pick.qw orders/ship.qw packet.qw packing podium.qw
quasimodo/repairs.qw quasimodo/tournament.qwain receipts/main.qw receipts/receipts.qw
records.qw shop/boundary.qw shop/cart.qw shop/checkout.qw shop/distance.qw shop/edit.qw
shop/factory.qw shop/freight.qw shop/gaps.qw shop/pair.qw shop/properties.qw shop/supply.qw
signed.qw stream.qw total.qw
warehouse.qw why-xor/xor.qw
""".split()
MODULES = {
    "impact/main.qw": "impact/graph.qw",
    "modules/main.qwain": "modules/tournament/score.qw",
    "receipts/main.qw": "receipts/receipts.qw",
}
NO_EXAMPLES = {"block.qw", "forward.qw", "impact/graph.qw", "signed.qw"}
# These examples deliberately ask the reader to fix a bug.
MISMATCHES = {"shop/boundary.qw": 1, "shop/distance.qw": 1, "packing": 5}
OUTPUT = {
    "bracket.qw": "3",
    "bytes.qw": "ff41 (2 bytes, sum 320)\n",
    "league": "Welcome",
    "league/history": "Qualified last year",
    "modules/main.qwain": "Анна — прошла отбор",
    "orders/after.qw": "257 of 512 orders above average\n",
    "orders/before.qw": "257 of 512 orders above average\n",
    "receipts/main.qw": "Позиций 3 · Итого 105",
    "total.qw": "45",
    "why-xor/xor.qw": "0 0 1 0\n1 0 0 0\n2 0 -1 0\n3 0 -2 0\n4 1 -2 1\n5 1 -2 0\n6 1 -2 0\n",
}


def compare(binary, command, name, *options):
    entry = ["league", "--entry", "history"] if name == "league/history" else [name]
    modules = ["--module", "examples/" + MODULES[name]] if name in MODULES else []
    results = []
    for mode in ([], ["--typed"]):
        args = [binary, command, "examples/" + entry[0], *entry[1:], *mode, *modules, *options]
        proc = subprocess.run(args, cwd=ROOT, stdin=subprocess.DEVNULL, capture_output=True, timeout=30)
        results.append((proc.returncode, proc.stdout, proc.stderr))
    source, typed = results
    for field, a, b in zip(("exit", "stdout", "stderr"), source, typed):
        if a != b:
            raise SystemExit(f"{command} {name} {field} differs\nsource {a!r}\ntyped  {b!r}")
    return source


def examples(binary, name):
    code, out, err = compare(binary, "test", name)
    if name in NO_EXAMPLES:
        if code == 2 and not out and err.strip() == b"example.none":
            return 0
    else:
        missed = MISMATCHES.get(name, 0)
        counts = re.search(rb"(\d+)/(\d+) examples passed$", out.strip())
        if counts and code == int(missed > 0) and err.count(b"example.mismatch") == missed:
            passed, total = map(int, counts.groups())
            if total > 0 and total - passed == missed:
                return total
    raise SystemExit(f"Unexpected test result for {name} {code} {out!r} {err!r}")


def run(binary, name, answer, *args, error=None):
    code, out, err = compare(binary, "run", name, "--budget", "--profile", *args)
    lines = err.splitlines()
    if code != int(error is not None) or out != answer.encode() or not lines:
        raise SystemExit(f"Unexpected run result for {name} {code} {out!r} {err!r}")
    budget = json.loads(lines[0])
    if (budget["schema"] != "qwain.budget.v1" or budget["steps"] <= 0
            or budget["profile"]["schema"] != "qwain.profile.v1" or not budget["profile"]["main"]):
        raise SystemExit(f"Missing costs for {name} {budget}")
    expected = [f"examples/{name}: main.error {error}".encode()] if error else []
    if lines[1:] != expected:
        raise SystemExit(f"Unexpected diagnostics for {name} {lines[1:]!r}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    binary = parser.parse_args().binary.resolve()
    total = sum(examples(binary, name) for name in SUITES)
    print(f"{len(SUITES)} test commands agree across {total} examples "
          f"({sum(MISMATCHES.values())} intentional mismatches)")
    for name, answer in OUTPUT.items():
        run(binary, name, answer)
    run(binary, "orders/after.qw", "", "--", "-1", error="Expected a nonnegative order count")
    run(binary, "packet.qw", "", error="effect.create_denied")
    print(f"{len(OUTPUT)} successful runs and 2 errors agree, including budgets and line profiles")


if __name__ == "__main__":
    main()
