"""Build a native Qwain CLI, test the extracted archive and write a SHA-256 file."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory


ROOT = Path(__file__).resolve().parents[1]

# Both archives should let readers follow the same guides offline. Keep the
# inventory explicit, so an unrelated file in a checkout never enters a kit.
BUNDLE_FILES = (
    "LICENSE", "NOTICE", "TRADEMARKS.md", "docs/quickstart.md", "docs/why.md",
    "docs/projects.md", "docs/benchmarks.md", "docs/repair.md", "examples/README.md",
    "examples/packing/order.qw", "examples/packing/packing.qw", "examples/packing/qwain.toml",
    "examples/shop/boundary.qw", "examples/shop/cart.qw", "examples/shop/checkout.qw",
    "examples/shop/distance.qw", "examples/shop/edit.qw", "examples/shop/freight.qw",
    "examples/shop/factory.qw", "examples/shop/supply.qw", "examples/shop/rental.qw",
    "examples/shop/trays.qw", "examples/shop/queue.qw", "examples/tabs.qw",
    "examples/shop/gaps.qw", "examples/shop/pair.qw", "examples/signed.qw", "docs/host.md",
    "tools/channel_host.cjs", "tools/check_channel.cjs", "tools/ml-dsa-65-public.json",
    "tools/channel_tls.cjs", "tools/check_tls.cjs", "examples/forward.qw",
    "tools/test_identity.cjs", "tools/block_host.cjs", "tools/check_blocks.cjs", "examples/block.qw",
    "examples/shop/properties.qw", "examples/receipts/main.qw", "examples/receipts/receipts.qw",
    "examples/league/main.qw", "examples/league/history.qw", "examples/league/qwain.toml",
    "examples/league/cup/round.qwain", "examples/league/cup/rules.qw",
    "docs/dependencies.md", "examples/postage/main.qw", "examples/postage/offer.qw",
    "examples/postage/qwain.toml", "examples/postage/qwain.lock",
    "examples/postage/packages/original/price.qwain", "examples/postage/packages/original/rates.qw",
    "examples/postage/packages/higher/price.qwain", "examples/postage/packages/higher/rates.qw",
    "examples/postage/packages/strict/price.qwain", "examples/postage/packages/strict/rates.qw",
    "examples/postage/packages/capped/price.qwain", "examples/postage/packages/capped/rates.qw",
    "examples/bytes.qw", "examples/chunks.qw", "examples/packet.qw", "examples/why-xor/xor.qw", "examples/countdown.qw", "examples/podium.qw",
    "examples/bracket.qw", "examples/warehouse.qw", "examples/records.qw",
    "examples/total.qw", "examples/stream.qw", "examples/amounts.txt",
    "examples/orders/before.qw", "examples/orders/after.qw",
    "examples/orders/pick.qw", "examples/orders/paid.json", "examples/orders/delivery.jsonl",
    "examples/orders/ship.qw", "docs/json.md",
    "examples/list-values.qw", "examples/impact/main.qw", "examples/impact/graph.qw",
    "examples/quasimodo/tournament.qwain", "examples/quasimodo/cup.txt",
    "examples/quasimodo/expected.txt", "std/stats.qw", "std/text.qw",
)


def require_checkout(commit):
    def git(*args):
        return subprocess.check_output(["git", *args], cwd=ROOT, text=True).strip()
    if (not re.fullmatch(r"[a-f0-9]{40}", commit) or git("rev-parse", "HEAD") != commit
            or Path(git("rev-parse", "--show-toplevel")).resolve() != ROOT
            or git("status", "--porcelain", "--untracked-files=normal")):
        raise SystemExit("Package from a clean checkout of the specified commit")


def build():
    info = subprocess.check_output(["rustc", "-vV"], cwd=ROOT, text=True)
    host = next(line[6:] for line in info.splitlines() if line.startswith("host: "))
    if host not in ("x86_64-pc-windows-msvc", "x86_64-unknown-linux-gnu"):
        raise SystemExit(f"No CLI package recipe for {host}")
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--no-deps", "--format-version", "1", "--frozen"], cwd=ROOT
    ))
    cli = next(p for p in metadata["packages"] if p["name"] == "qwain")
    # Keep local paths out of panic messages and the MSVC debug record.
    flags = [
        f"--remap-path-prefix={Path.home()}=/home/builder",
        f"--remap-path-prefix={ROOT}=.",
        "-Cstrip=symbols",
    ]
    if host.endswith("msvc"):
        flags.append("-Clink-arg=/PDBALTPATH:%_PDB%")
    env = dict(os.environ, CARGO_ENCODED_RUSTFLAGS="\x1f".join(flags))
    # Exercise the exact Core and compiler flags that will go into the kit.
    # A failed run writes its reduced pair outside the package and exits nonzero.
    audit_args = []
    if os.environ.get("GITHUB_ACTIONS") == "true":
        audit_args = ["--out", str(ROOT / "target" / "generated")]
    subprocess.run(
        ["cargo", "run", "--frozen", "--release", "--target", host, "-p", "qwain-core",
         "--example", "audit_programs", "--", "--seed", "14", "--cases", "100000", *audit_args],
        cwd=ROOT, env=env, check=True,
    )
    messages = subprocess.check_output(
        ["cargo", "build", "--frozen", "--release", "--target", host, "-p", "qwain",
         "--bin", "qwain", "--message-format=json-render-diagnostics"],
        cwd=ROOT, env=env,
    )
    for msg in map(json.loads, messages.splitlines()):
        if (msg["reason"] == "compiler-artifact" and msg["package_id"] == cli["id"]
                and msg["target"]["name"] == "qwain" and msg["executable"]):
            return host, cli["version"], Path(msg["executable"])
    raise SystemExit("Cargo did not report a qwain executable")


def verify_stream(binary):
    folder = binary.parent
    output = folder / "payments"

    def run(*args, expected=0, error=b""):
        result = subprocess.run(
            [binary, "run", "examples/stream.qw", *args], cwd=folder, timeout=30,
            env=dict(os.environ, PATH=""), capture_output=True, stdin=subprocess.DEVNULL,
        )
        if result.returncode != expected or error not in result.stderr or (expected and result.stdout):
            raise SystemExit(f"Unexpected stream result: {result!r}")
        return result

    grants = ("--allow-read", "examples/amounts.txt", "--out", "payments")
    run("--out", "payments", expected=1, error=b"effect.read_denied")
    run("--allow-read", "examples/amounts.txt", expected=1, error=b"effect.create_denied")
    if output.exists():
        raise SystemExit("A denied run created an output directory")
    result = run("--typed", "--profile", "--budget", *grants)
    budget = json.loads(result.stderr)
    if (result.stdout != b"42\n" or budget["schema"] != "qwain.budget.v1"
            or budget["rows"] != 3 or budget["row_bytes"] <= 0
            or budget["profile"]["schema"] != "qwain.profile.v1"
            or not budget["profile"]["rows"]["lines"]):
        raise SystemExit(f"Unexpected stream result or budget: {result!r}")
    run(*grants, expected=2, error=b"output.exists")
    if list(output.iterdir()) != [output / "sum.txt"] or (output / "sum.txt").read_bytes() != b"42\n":
        raise SystemExit("Unexpected output after a second run")


def verify_repair(binary, examples):
    """Run the review walkthroughs on new copies. No model or network is needed."""
    with TemporaryDirectory(prefix="qwain repair ") as folder:
        root = Path(folder)
        for name in ("order.qw", "packing.qw", "qwain.toml"):
            shutil.copyfile(examples / "packing" / name, root / name)
        original = {p.name: p.read_bytes() for p in root.iterdir()}

        def request(*args, expected=0):
            p = subprocess.run([binary, *args], cwd=root, stdin=subprocess.DEVNULL,
                               capture_output=True, timeout=30, env=dict(os.environ, PATH=""))
            if p.returncode != expected:
                raise SystemExit(f"Unexpected result for {args!r}: {p!r}")
            return json.loads(p.stdout)

        public = request("project", "--agent")
        allowed = {"path": "packing.qw", "source": original["packing.qw"].decode()}
        if public != {"schema": "qwain.agent.v1", "files": [allowed]}:
            raise SystemExit("Check the packing example's agent export")
        why = request("why", ".", "@order.qw:9", "--view", "trace", "--json", expected=1)
        args = ["repair", ".", "order.qw:9"]
        report = request(*args, "--sites", "--out", "ask", "--json")
        sites = [s for s in report["sites"] if s["path"] == "packing.qw"]
        if (report["status"] != "inspected" or report["probes"] or report["failures"] != 5
                or report["total"] != 13 or len(sites) != 1 or sites[0]["target"] != "e1"
                or sites[0]["original"] != "count // capacity" or sites[0]["event"] not in why["selected"]):
            raise SystemExit("Packing repair lost its link to Why")

        def check(expr, expected=0):
            return request(*args, "--replace", "packing.qw:e1", expr, "--snapshot", "ask",
                           "--out", "checked", "--json", expected=expected)

        bad = check("(count + capacity - 1) // capacity", 2)
        if "runtime.overflow" not in bad["error"] or (root / "checked").exists():
            raise SystemExit("An overflowing proposal must fail before export")
        expr = "if count == 0: 0 else: (count - 1) // capacity + 1"
        accepted = check(expr)
        candidate = (root / "checked/candidate.qw").read_bytes()
        if (accepted["status"] != "verified" or accepted["probes"] != 1 or accepted["total"] != 13
                or candidate != original["packing.qw"].replace(b"count // capacity", expr.encode())
                or any((root / p).read_bytes() != data for p, data in original.items())):
            raise SystemExit("Unexpected packing edit or write to the original")
        # A caller changed even though the target expression still matches.
        (root / "order.qw").write_bytes(original["order.qw"] + b"\n# edited\n")
        if check(expr, 2)["error"] != "edit.stale_revision":
            raise SystemExit("A changed caller must invalidate the review")

        # Two passing repairs can still disagree on an untested order.
        original_shop = (examples / "shop/boundary.qw").read_bytes()
        shop = root / "boundary.qw"
        shop.write_bytes(original_shop)
        diagnostic = request("repair", shop.name, "4", "--explain", "--json")
        before = set(root.iterdir())
        compared = request("repair", shop.name, "4", "--explain", "--expect", diagnostic["revision"],
                           "--replace", "e3", "0", "--replace", "e1", "total >= 50", "--json")
        rejected, accepted = compared["trials"]
        if (rejected["status"] != "rejected" or rejected["regression"]["inputs"] != [35]
                or rejected["selected"]["after"] != 0 or accepted["status"] != "verified"
                or accepted["fixed"] != 1 or before != set(root.iterdir()) or shop.read_bytes() != original_shop):
            raise SystemExit("Expected a shipping regression and a verified edit without writing files")
        distance = request("repair", str(examples.resolve() / "shop/distance.qw"), "9", "--explain", "--json")
        passed = [t for t in distance["trials"] if t["status"] == "verified"]
        if (len(passed) != 1 or passed[0]["replacement"] != "km < 0"
                or passed[0]["selected"]["before"]["values"][0]["variant"] != "NegativeDistance"):
            raise SystemExit("Expected parse_km to preserve the nested error on the zero boundary")
        first = request("repair", shop.name, "4", "--out", "first", "--json")
        second = request("repair", shop.name, "4", "--replace", "e1", "total >= 49",
                         "--snapshot", "first", "--out", "second", "--json")
        if any(r["status"] != "verified" or r["total"] != 3 for r in (first, second)):
            raise SystemExit("Both shipping edits should pass the initial examples")
        pair = ["first/candidate.qw", "second/candidate.qw"]
        question = request("distinguish", *pair, "shipping", "--out", "fee", "--json")
        if question["args"] != [49]:
            raise SystemExit("Expected shipping(49) to separate the two edits")
        choice = request("confirm", *pair, "fee", "5", "--out", "decided", "--json")
        reviewed = request("test", "decided/candidate.qw", "--typed", "--json")
        if (choice["selected"] != "left" or choice["example"] != "49 => 5"
                or reviewed["passed"] != 4 or shop.read_bytes() != original_shop):
            raise SystemExit("The answer should preserve the original and strengthen the selected copy")

        # The last comparison used to fall outside the six trials per site.
        cup = (examples / "quasimodo/tournament.qwain").read_bytes()
        broken = cup.replace(b"peak > other_peak", b"peak < other_peak")
        (root / "tie.qwain").write_bytes(broken)
        tie = request("repair", "tie.qwain", "200", "--out", "winner", "--json")
        if (tie["total"] != 28 or tie["probes"] > 6 or tie["limited"]
                or (root / "winner/candidate.qw").read_bytes() != cup
                or (root / "tie.qwain").read_bytes() != broken):
            raise SystemExit("Unexpected repair for a tie on points")


def verify(binary, version):
    for name in BUNDLE_FILES:
        if (binary.parent / name).read_bytes() != (ROOT / name).read_bytes():
            raise SystemExit(f"Packaged file differs from source: {name}")

    def run(*args, expected, cwd=binary.parent, data=b""):
        # Users should be able to run this from an empty directory without Cargo.
        output = subprocess.check_output(
            [binary, *args], cwd=cwd, input=data, timeout=30, env=dict(os.environ, PATH="")
        ).decode("utf-8").strip()
        if expected not in output:
            raise SystemExit(f"Unexpected output for {args!r}: {output}")
        return output

    with TemporaryDirectory(prefix="qwain home ") as folder:
        home = Path(folder)
        key, name = (("LOCALAPPDATA", "Qwain/bin/qwain.exe") if os.name == "nt"
                     else ("HOME", ".local/bin/qwain"))
        env = dict(os.environ, PATH="", **{key: folder})
        for _ in range(2):
            subprocess.run([binary, "install", "--no-path"], env=env, cwd=home, timeout=30, check=True)
            if (home / name).read_bytes() != binary.read_bytes():
                raise SystemExit("Installed CLI differs from the archive")
        subprocess.run([home / name, "--version"], env=env, cwd=home, timeout=30, check=True)
        subprocess.run([sys.executable, "-B", ROOT / "tools/check_dependencies.py", home / name,
                        "--project", binary.parent / "examples/postage"], check=True)
    run("test", "examples/bracket.qw", "--typed", expected="9/9 examples passed")
    run("test", "examples/orders/pick.qw", "--typed", expected="6/6 examples passed")
    run("test", "examples/orders/ship.qw", "--typed", expected="8/8 examples passed")
    run("run", "examples/orders/pick.qw", "--typed", "examples/orders/paid.json",
        expected="Pick 5 units")
    run("test", "examples/why-xor/xor.qw", "--typed", expected="8/8 examples passed")
    run("why", "examples/why-xor/xor.qw", "predict(1,1,1,-2,0)", "--view", "layers",
        expected="score = -1")
    run("check", "examples/signed.qw", expected="checked: 1 functions")
    run("check", "examples/forward.qw", expected="checked: 1 functions")
    run("test", "examples/chunks.qw", "--typed", expected="9/9 examples passed")
    run("audit", "examples/shop/rental.qw", "--mutations", "--json",
        expected='"status":"equivalent","probes":24,"compared":24,"domain_size":24,"exhaustive":true')
    run("test", "examples/shop/pair.qw", "--typed", expected="2/2 examples passed")
    run("audit", "examples/shop/pair.qw", "--ask", "qualify", "--json",
        expected="(Player(3, true), Player(7, true)) => ?")
    run("test", "examples/tabs.qw", "--typed", expected="4/4 examples passed")
    suggest = ("audit", "examples/tabs.qw", "--suggest", "restore")
    rules = json.loads(run(*suggest, "--json", expected='"schema":"qwain.suggestions.v1"'))
    if rules["rules"][0] != {"id": 1, "rule": "not private_session or result == 0"}:
        raise SystemExit(f"Unexpected tabs rule: {rules}")
    guard = ("--expect", rules["revision"])
    run(*suggest, *guard, "--probe", "1", "--json", expected='"status":"no_counterexample"')
    run(*suggest, *guard, "--accept", "1", "--out", "tabs-review", "--json",
        expected='"status":"exported"')
    run("test", "tabs-review/requirements.qw", "--typed", expected="4/4 examples passed")
    if (binary.parent / "examples/tabs.qw").read_bytes() != (ROOT / "examples/tabs.qw").read_bytes():
        raise SystemExit("Accepting a rule changed the original example")
    run("test", "examples/packet.qw", "--typed", expected="4/4 examples passed")
    run("test", "examples/bytes.qw", "--typed", expected="8/8 examples passed")
    run("run", "examples/bytes.qw", expected="ff41 (2 bytes, sum 320)")
    run("test", "examples/podium.qw", "--typed", expected="11/11 examples passed")
    run("test", "examples/countdown.qw", "--typed", expected="12/12 examples passed")
    shop = binary.parent / "examples/shop"
    run("test", "factory.qw", "--typed", cwd=shop, expected="6/6 examples passed")
    run("test", "supply.qw", "--typed", cwd=shop, expected="10/10 examples passed")
    run("contracts", "supply.qw", "ambient", "from_warehouse", "--json", cwd=shop,
        expected='"status":"Guaranteed"')
    run("contracts", "factory.qw", "order_b", "fill", "--json", cwd=shop,
        expected='"status":"Guaranteed"')
    conflict = subprocess.run(
        [binary, "contracts", "factory.qw", "order_a", "fill", "--json"], cwd=shop,
        capture_output=True, timeout=30, env=dict(os.environ, PATH="")
    )
    if conflict.returncode != 1 or b'"status":"Impossible"' not in conflict.stdout or b'Order(Milk, 10)' not in conflict.stdout:
        raise SystemExit(f"Unexpected contract report: {conflict}")
    run("check", "properties.qw", "--json", cwd=shop, expected="qwain.check.v1")
    run("test", "properties.qw", "--typed", cwd=shop, expected="5/5 examples passed")
    run("gaps", "properties.qw", "vote", cwd=shop, expected="(3, 7) => ?")
    run("gaps", "freight.qw", "freight", "--ask", "(5, 9)", cwd=shop, data=b"11\n",
        expected="The current code returns 10.")
    helpers = subprocess.run(
        [binary, "audit", "checkout.qw", "--mutations", "--json"], cwd=shop,
        capture_output=True, timeout=30, env=dict(os.environ, PATH="")
    )
    report = json.loads(helpers.stdout)
    if (helpers.returncode != 1 or report["status"] != "uncovered" or report["uncovered"] != 2
            or [(c["function"], c["via"]["function"], c["suggestion"]["example"])
                for c in report["changes"]] != [("shipping", "checkout", "101 => 0"),
                                                ("discount", "checkout", "149 => 0")]):
        raise SystemExit(f"Unexpected helper report: {helpers}")
    rows = [c["callers"][0] for c in report["changes"]]
    if (not all(row["function"] == "checkout" and row["same_input"] for row in rows)
            or [row["suggestion"] for row in rows] != [
                {"example": "(101, 1) => 101", "changed_result": "106"},
                {"example": "(149, 1) => 149", "changed_result": "139"},
            ]):
        raise SystemExit(f"Unexpected checkout examples: {rows}")
    trays = subprocess.run(
        [binary, "audit", "trays.qw", "--mutations", "--function", "tray_setup", "--json"],
        cwd=shop, capture_output=True, timeout=30, env=dict(os.environ, PATH="")
    )
    report = json.loads(trays.stdout)
    caller = report["changes"][0]["callers"][0]
    other = caller["contrast"]
    if (trays.returncode != 1 or report["uncovered"] != 1 or caller["function"] != "packing_minutes"
            or caller["suggestion"] != {"example": "(16, 0, 0) => 21", "changed_result": "25"}
            or other["varied"] != "tag"
            or other["suggestion"] != {"example": "(16, 0, 1) => 22", "changed_result": "26"}):
        raise SystemExit(f"Unexpected tray examples: {trays}")
    pair = subprocess.run(
        [binary, "audit", "trays.qw", "--mutations", "--function", "tray_setup",
         "--ask-pair", "--out", "tray-review"],
        cwd=shop, input=b"21\n26\n", capture_output=True, timeout=30, env=dict(os.environ, PATH="")
    )
    review = shop / "tray-review"
    decision = json.loads((review / "decision.json").read_bytes())
    if (pair.returncode != 1 or decision["schema"] != "qwain.mutation-pair.v1"
            or decision["status"] != "neither" or (review / "candidate.qw").exists()
            or decision["proposal"]["status"] != "verified"
            or decision["proposal"]["replacement"] != "(3 * wide + 2 * narrow) + tag"
            or (shop / "trays.qw").read_bytes() != (ROOT / "examples/shop/trays.qw").read_bytes()):
        raise SystemExit(f"Unexpected decision for tag requirements: {decision}")
    run("test", "tray-review/proposal.qw", "--typed", cwd=shop, expected="5/5 examples passed")
    # Both answers favor a stricter threshold. The independent contract
    # still rejects both implementations for a different order.
    run("test", "queue.qw", "--typed", cwd=shop, expected="3/3 examples passed")
    queue = (shop / "queue.qw").read_bytes()
    (shop / "threshold.qw").write_bytes(queue.replace(b"x <= 7", b"x < 7"))
    shared = subprocess.run(
        [binary, "audit", "queue.qw", "--shared", "threshold.qw", "batch_seconds", "--json"],
        cwd=shop, capture_output=True, timeout=30, env=dict(os.environ, PATH="")
    )
    common = json.loads(shared.stdout)
    if (shared.returncode != 1 or common["status"] != "shared_failure"
            or common["left"] != common["right"] or common["left"]["inputs"] != [1, 3, 2]
            or common["left"]["actual"] != 9 or common["left"]["expected"] != 10):
        raise SystemExit(f"Unexpected shared contract result: {common}")
    votes = subprocess.run(
        [binary, "audit", "queue.qw", "--mutations", "--function", "setup_time",
         "--ask-pair", "--out", "queue-review"],
        cwd=shop, input=b"25\n32\n", capture_output=True, timeout=30, env=dict(os.environ, PATH="")
    )
    review = shop / "queue-review"
    decision = json.loads((review / "decision.json").read_bytes())
    if (votes.returncode != 1 or decision["status"] != "neither"
            or [r["changed_pass"] for r in decision["rows"]] != [True, True]
            or decision["contracts"]["left"] != common["left"]
            or decision["contracts"]["status"] != "shared_failure"
            or (review / "candidate.qw").exists() or (review / "proposal.qw").exists()
            or (shop / "queue.qw").read_bytes() != queue):
        raise SystemExit(f"Unexpected contract decision: {decision}")
    run("gaps", "cart.qw", "shipping", cwd=shop, expected="50 => ?")
    run("gaps", "gaps.qw", "discount", cwd=shop, expected="(69, true) => ?")
    run("gaps", "gaps.qw", "vote", cwd=shop, expected="(3, 7) => ?")
    run("distinguish", "cart.qw", "edit.qw", "shipping", "--out", "ask",
        cwd=shop, expected="shipping(50) => ?")
    run("confirm", "cart.qw", "edit.qw", "ask", "0", "--out", "review",
        cwd=shop, expected="50 => 0")
    run("test", "review/candidate.qw", "--typed", cwd=shop, expected="3/3 examples passed")
    league = ("project", "examples/league/main.qw", "--module", "examples/league/cup/round.qwain",
              "--module", "examples/league/cup/rules.qw")
    run(*league, "--test", expected="7/7 examples passed")
    run("project", "examples/league", "--test", expected="7/7 examples passed")
    run("run", "examples/league", "--entry", "history", expected="Qualified last year")
    run("project", "examples/league", "--agent", expected='"schema":"qwain.agent.v1"')
    run(*league, "--impact", "cup.rules.qualifies", "--default", "passing",
        expected="main.invitation -> cup.round.current -> cup.rules.qualifies")
    run("run", "examples/total.qw", expected="45")
    run("run", "examples/total.qw", "--typed", expected="45")
    run("test", "examples/total.qw", "--typed", expected="3/3 examples passed")
    run("test", "examples/list-values.qw", "--typed", expected="8/8 examples passed")
    for example in ("before", "after"):
        run("test", f"examples/orders/{example}.qw", "--typed", expected="4/4 examples passed")
    run("why", "examples/list-values.qw", "update(1)", "vs", "update(2)", "--view", "trace",
        expected="edit found row => false")
    run("test", "examples/stream.qw", "--typed", expected="2/2 examples passed")
    verify_stream(binary)
    verify_repair(binary, binary.parent / "examples")
    reported = subprocess.check_output(
        [binary, "--version"], cwd=binary.parent, timeout=30, env=dict(os.environ, PATH="")
    ).decode("utf-8").strip()
    if reported != f"qwain {version}":
        raise SystemExit(f"Expected qwain {version}, got {reported!r}")
    run("new", "hello", expected="main.qw")
    project = binary.parent / "hello"
    run("run", expected="Hello, Qwain!", cwd=project)
    run("test", "--typed", expected="1/1 examples passed", cwd=project)
    run("demo", "--out", "review", expected="shipping(50) => ?", data=b"0\n")
    run("test", "review/candidate.qw", "--typed", expected="3/3 examples passed")
    run("why", "review/candidate.qw", "shipping(50)", expected="shipping(50) => 0")
    run("why", "examples/shop/checkout.qw", "checkout(25,4)", "--focus", "delivery",
        expected="delivery = shipping(subtotal) => 5")
    run("why", "examples/shop/edit.qw", "shipping(50)", "vs", "shipping(51)",
        expected="51 > 50 => true")
    run("why", "examples/warehouse.qw", "Stock(free: 10, held: 2).reserve!(11)",
        "--focus", "after.held", expected="after.held (retained) 2 => 2")
    check = subprocess.run(
        [binary, "why", "examples/shop/boundary.qw", "shipping(50)", "--json"],
        cwd=binary.parent, timeout=30, env=dict(os.environ, PATH=""), capture_output=True,
    )
    if check.returncode != 1 or json.loads(check.stdout)["suggestions"] != [
        {"target": "e1", "line": 7, "replacement": "total >= 50", "examples": 3}
    ]:
        raise SystemExit(f"Unexpected boundary explanation: {check!r}")
    # Both the CLI and editor packagers call verify on the unpacked executable.
    subprocess.run([sys.executable, "-B", ROOT / "tools/check_workloads.py", binary,
                    "--orders-dir", binary.parent / "examples/orders"], check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True, help="new output directory")
    parser.add_argument("--commit", help="verify a clean checkout and include its full Git SHA")
    args = parser.parse_args()
    out = args.out.resolve()
    if out.exists():
        parser.error(f"{out} already exists. Choose a new directory.")
    if args.commit:
        require_checkout(args.commit)
    host, version, binary = build()
    package(out, args.commit, host, version, binary)


def package(out, commit, host, version, binary):
    """Package one already-built binary. Only build() selects the executable."""
    with TemporaryDirectory() as working:
        temp = Path(working)
        staging = temp / "bundle"
        staging.mkdir()
        if commit:
            (staging / "SOURCE_COMMIT").write_bytes((commit + "\n").encode("ascii"))
        shutil.copyfile(binary, staging / binary.name)
        for path in BUNDLE_FILES:
            (staging / path).parent.mkdir(exist_ok=True, parents=True)
            shutil.copyfile(ROOT / path, staging / path)
        if os.name == "posix":
            # A checkout on a Windows mount can report 0777 for every file.
            for path in staging.rglob("*"):
                path.chmod(0o755 if path.is_dir() or path.name == binary.name else 0o644)
        archive = Path(shutil.make_archive(
            str(temp / f"qwain-{version}-{host}"),
            "zip" if host.endswith("msvc") else "gztar",
            root_dir=staging,
            owner="root", group="root",
        ))
        extracted = temp / "extracted"
        shutil.unpack_archive(archive, extracted)
        verify(extracted / binary.name, version)
        if commit:
            require_checkout(commit)
        checksum = hashlib.sha256(archive.read_bytes()).hexdigest()
        out.mkdir(parents=True)
        shutil.copyfile(archive, out / archive.name)
        (out / (archive.name + ".sha256")).write_bytes(
            f"{checksum}  {archive.name}\n".encode("ascii")
        )
        print(f"Verified {out / archive.name}\nSHA-256 {checksum}")


if __name__ == "__main__":
    main()
