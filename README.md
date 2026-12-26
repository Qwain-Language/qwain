<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/brand/Qwain-on-dark.svg">
    <img alt="Qwain" src="assets/brand/Qwain-on-light.svg" width="246">
  </picture>
  <br>
  <em>Quiet by design.</em>
</p>

<p align="center">
  <a href="#try-it">Try it</a> &nbsp;·&nbsp;
  <a href="docs/quickstart.md">First program</a> &nbsp;·&nbsp;
  <a href="docs/why.md">Why did it cost $5?</a> &nbsp;·&nbsp;
  <a href="editors/vscode/README.md">VS Code</a> &nbsp;·&nbsp;
  <a href="editors/lsp/README.md">Language server</a> &nbsp;·&nbsp;
  <a href="#where-the-agent-fits">Agent edits</a> &nbsp;·&nbsp;
  <a href="#read-a-program">Programs</a> &nbsp;·&nbsp;
  <a href="#preview-notes">Preview notes</a>
</p>

**Qwain** (pronounced *kwayn*) is an experimental programming language. When an AI agent proposes a change that passes every test, Qwain can look for a case the tests missed. You decide what should happen, and your answer becomes the next test.

## Who pays for shipping?

A shop charges five dollars for shipping and waives the fee on large orders. Two orders double as tests in [cart.qw](examples/shop/cart.qw).

```text
fn shipping(total: int) -> int:
	examples:
		35 => 5
		80 => 0

	if total >= 50:
		return 0
	return 5
```

Here's the [entire patch](examples/shop/edit.qw).

```diff
-    if total >= 50:
+    if total > 50:
```

Both versions pass. Would you merge it?

## Try it

[Download preview.4 for Windows or Linux](https://github.com/Qwain-Language/qwain/releases/tag/v0.1.0-preview.4). Both the CLI archive and the editor kit include [a league with two seasons](docs/projects.md). Raise this year's passing score from 70 to 75. Which of the seven examples need another run? Qwain reruns four and keeps the other three results.

For VS Code or LSP, choose the editor kit. It includes the CLI and the extension. Open `examples/league` and follow `current` from `main.qw` to the rule in `cup/round.qwain`.

To try the shipping example above, start at the repository root with a recent stable Rust toolchain. Cargo builds the CLI on the first run. This review runs offline, without a model.

```sh
cd examples/shop
cargo run -q --frozen -- distinguish cart.qw edit.qw shipping --out ask
```

```text
shipping(50) => ?
```

The sign in the window says **“Free shipping on orders of $50 or more.”** Tell Qwain the fee is zero.

```sh
cargo run -q --frozen -- confirm cart.qw edit.qw ask 0 --out review
cargo run -q --frozen -- test review/candidate.qw --typed
```

```text
3/3 examples passed
```

Open `review/candidate.qw`. Qwain kept the original comparison. The store's promise is now part of the function.

```diff
     examples:
         35 => 5
         80 => 0
+        50 => 0
```

<details>
<summary><strong>What if both versions are wrong?</strong></summary>

Stay in `examples/shop`. Suppose the shop charges three dollars on a $50 order.

```sh
cargo run -q --frozen -- confirm cart.qw edit.qw ask 3 --out reduced
```

Expect a nonzero exit. Qwain saves `50 => 3` in `reduced/requirements.qw`. Neither version satisfies that rule, so there's no candidate to merge.

</details>

Each `--out` needs a new directory. Your two input files stay untouched.

## Where the agent fits

From `examples/shop`, take a snapshot and list the expressions an editor or agent can change.

```sh
cargo run -q --frozen -- targets cart.qw --out map
```

```text
e1  shipping:6  total >= 50  -> bool
e2  shipping:7  0  -> int
e3  shipping:8  5  -> int
```

An agent can describe the change in one line.

```json
{"target":"e1","replace":"total > 50"}
```

Pass those two values to the CLI to recreate the edit.

```sh
cargo run -q --frozen -- replace cart.qw e1 "total > 50" --snapshot map --out patch
```

`patch/candidate.qw` now matches `edit.qw`. For this snapshot, `e1` has to be a `bool`. Change the source and Qwain will reject the stale edit. Both commands accept `--json`.

## Read a program

The [call graph analyzer](examples/impact/main.qw) is written in Qwain. Try it on its own source. If you change [`graph.routes`](examples/impact/graph.qw), which functions should you review?

Start at the repository root. A Rust helper writes direct calls to `self.txt`. Qwain follows them backwards. Use a fresh filename for each run.

```sh
cd examples/impact
cargo run -q --frozen --example export_calls -- main.qw self.txt graph.qw
cargo run -q --frozen -- run main.qw --typed --module graph.qw self.txt graph.routes
```

```text
graph.routes calls: -
Review: inspect -> graph.routes
Review: main -> inspect -> graph.routes
Unreachable from main: -
```

Start with `inspect`. It's the only function that calls `graph.routes` directly. Then check what `main` prints.

| Start with | Look for |
| --- | --- |
| [A warehouse](examples/warehouse.qw) | Reserving three items changes two fields. The examples check both balances and the receipt. |
| [Player registration](examples/records.qw) | `Player(..person, +team, +score)` copies a person's details. If `Person` ever gains a `score` field, Qwain flags the conflict at `+score`. |
| [A tournament](examples/quasimodo/tournament.qwain) | Follow an appeal from a [score sheet](examples/quasimodo/cup.txt) to the [final standings](examples/quasimodo/expected.txt). The reports are in Russian. |
| [The standard library](std) | See how Qwain implements an aggregate in [stats.qw](std/stats.qw). |

<details>
<summary>Run the warehouse checks and the tournament</summary>

Start at the repository root.

```sh
cargo run -q --frozen -- test examples/warehouse.qw --typed
cd examples/quasimodo
cargo run -q --frozen -- run tournament.qwain --typed --allow-read cup.txt -- cup.txt
```

</details>

### Which callers rely on a default?

The league raises its passing score. [This year's invitation](examples/league/main.qw) depends on the new threshold. [Last year's round](examples/league/cup/round.qwain) passes 70 explicitly. Build the current source and open `examples/league`. Run `qwain project --list` to see the two programs in [qwain.toml](examples/league/qwain.toml). Start `qwain project --test --session`. Change the default from 70 to 75, save and press Enter. Four examples run again. Three keep their passing results. [Which three?](docs/projects.md#check-only-what-changed)

## Preview notes

[Qwain Core](crates/core/src/script.rs) and the [CLI](crates/cli/src/main.rs) are written in Rust. This preview was tested with Rust 1.91.1. Run `cargo test --workspace --frozen` from the repository root to check the build.

- `test --typed` compares results and object state across two interpreters. `run --typed` uses the typed interpreter alone. It supports a subset of Qwain.
- Editing covers selected single-line expressions. The search for a distinguishing input is bounded. It can miss a difference.
- Run trusted programs locally. Execution limits and file permissions do not provide a sandbox. Syntax and tool formats can change.
- `qwain run FILE PATH` passes the path to the program and grants read access to that file. Use `qwain run FILE -- ARG` to pass an argument without granting access. For an explicit grant, use `--allow-read PATH`.
- A focused explanation filters events. JSON can still include the full input, output and receiver state. Check the report before sharing it with an agent.

Found a case Qwain missed? Share the two smallest functions that reproduce it, the command you ran and an input where they disagree. Remove private data first.

## License and credits

Created by [@skvipers](https://github.com/skvipers) · [Qwain Language](https://github.com/Qwain-Language)

The [Apache License 2.0](LICENSE) covers the code, examples and documentation. See [NOTICE](NOTICE) for attribution.

The logo artwork is licensed separately. See [Using the Qwain name and logo](TRADEMARKS.md).
