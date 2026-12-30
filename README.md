<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/brand/Qwain-on-dark.svg">
    <img alt="Qwain" src="assets/brand/Qwain-on-light.svg" width="246">
  </picture>
</p>

**Qwain** is an experimental programming language that looks for inputs where two versions of a function disagree and turns your answer into a test.

A shop charges $5 for shipping. An AI agent deletes one character in [cart.qw](examples/shop/cart.qw).

```text
fn shipping(total: int) -> int:
	examples:
		35 => 5
		80 => 0

	if total >= 50:
		return 0
	return 5
```

```diff
-    if total >= 50:
+    if total > 50:
```

**Both versions pass. Would you merge it?**

From `examples/shop`, compare the original with [the proposed edit](examples/shop/edit.qw).

```console
$ qwain distinguish cart.qw edit.qw shipping --out ask
shipping(50) => ?
```

The sign in the window says **“Free shipping on orders of $50 or more.”** The fee is `0`.

```sh
qwain confirm cart.qw edit.qw ask 0 --out review
```

Qwain keeps `>=` and adds **`50 => 0`** to the examples in `review/candidate.qw`.

## Try it

[Download the CLI or editor kit](https://github.com/Qwain-Language/qwain/releases) and unpack it. Both include `examples/shop`. To try the whole review offline, run `.\qwain.exe demo` on Windows or `./qwain demo` on Linux. Enter `0` at the prompt.

To install the CLI and VS Code extension together, run one command from the unpacked **editor kit**.

| Windows PowerShell | Linux |
| --- | --- |
| `.\qwain.exe install --vscode` | `./qwain install --vscode` |

For the CLI alone, leave off `--vscode`. [Check your PATH and connect the editor](docs/quickstart.md#install-a-local-build). Then open `examples/shop` and run `distinguish` and `confirm` as shown above.

Use a fresh directory for each `--out`. Both input files stay untouched. Check the saved candidate with both interpreters.

```sh
qwain test review/candidate.qw --typed
```

```text
3/3 examples passed
```

### What if both versions are wrong?

Suppose a $50 order costs **$3** to ship. Neither rule fits. Qwain saves `50 => 3` in `reduced/requirements.qw`, writes no candidate and exits with status 1. Try it with the same question.

```sh
qwain confirm cart.qw edit.qw ask 3 --out reduced
```

### What if you only have one version?

From `examples/shop`, ask Qwain to [try the edit itself](docs/repair.md#which-changes-would-the-examples-miss).

```sh
qwain audit cart.qw --mutations
```

Qwain changes `>=` to `>` in memory and reruns the examples. Neither catches the edit. The report shows the missing order, `50 => 0`, and the changed fee, `5`. Exit code 1 means there's a gap to review. The file stays untouched.

What if both versions give the same wrong answer? [Two schedulers agree on nine seconds](docs/repair.md#when-both-versions-return-nine). A rule about idle workers shows why the job takes ten.

In [properties.qw](examples/shop/properties.qw), two players qualify as a team. Does it matter who goes first?

```qwain
examples where symmetric(x, y):
	(7, 3) => 1
	(6, 6) => 0
```

Run `qwain gaps properties.qw vote`. The first question is `(3, 7) => ?`. Add `(3, 7) => 0` and both orders match the code, but [the examples contradict each other](docs/repair.md#can-two-passing-examples-contradict-each-other). Change the answer to `1` and the examples agree. Now the test catches the bug.

Try `qwain gaps properties.qw vote --ask "(3, 7)" --out team`. You can [keep the failing example and review several fixes](docs/repair.md#keep-the-example-while-you-review-a-fix) without editing the original.

## Where the agent fits

From `examples/shop`, take a snapshot and list the expressions an editor or agent can change.

```sh
qwain targets cart.qw --out map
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
qwain replace cart.qw e1 "total > 50" --snapshot map --out patch
```

`patch/candidate.qw` now matches `edit.qw`. For this snapshot, `e1` has to be a `bool`. Change the source and Qwain will reject the stale edit. Both commands accept `--json`.

Already have a failing example? Run `qwain repair boundary.qw 4 --explain` to see which edits fix it and which orders they break. [Follow the $5 back to the condition](docs/repair.md). If two fixes pass, [compare them in VS Code](docs/repair.md#ask-in-vs-code) and turn your answer into a fourth example.

[Ask several models for a fix in VS Code](docs/repair.md#ask-models-from-vs-code). Review one message, choose the recipients and decide which replies to run. If a formula overflows, [give its author a second try](docs/repair.md#can-the-model-try-again). When several pass, Qwain asks about an input where they disagree.

What if the agent only sees one module? [Let the shop choose between two packing rules](docs/repair.md#ask-the-caller). The agent can see the box count. The price and its new example stay with the shop.

## Explore Qwain

Now the shipping rule lives in a library. An update passes all four examples. [Which order gets a different price?](docs/dependencies.md#what-if-both-versions-pass) From `examples/postage`, try both versions locally.

```sh
qwain deps restore
qwain deps preview postage 0.3.0 packages/capped --probe 'checkout(0..121)'
```

Answer with the text you want on the receipt. Qwain tests your answer against both versions. Add `--out decision` to keep the one that passes in a new project with your example.

Write [your first program](docs/quickstart.md), [trace a shipping charge](docs/why.md) or [follow a prediction through an XOR network](docs/why.md#how-much-of-the-run-do-i-need). For [VS Code](editors/vscode/README.md) or the [language server](editors/lsp/README.md), download the editor kit and open `examples/league`. The [league walkthrough](docs/projects.md#check-only-what-changed) shows why raising this season’s passing score reruns four of seven examples. Both `.qw` and `.qwain` are Qwain source files.

What if the warehouse receives the same order twice? [Save a shipment and replay the batch](docs/json.md#ship-an-order-once). Change the quantity on a paid order and Qwain reports a conflict. The saved order stays intact.

[Add up a file one line at a time](docs/quickstart.md#read-one-line-at-a-time) and save a checkpoint. If a run stops at `limit.memory`, [`--budget`](docs/quickstart.md#find-the-operation-that-ran-out-of-budget) shows which operation ran out of room. [`--profile`](docs/quickstart.md#which-line-spent-the-budget) shows where the budget went. [Browse the examples](examples/README.md).

What happens when a packet ends in `00 ff 0d 0a`? [Strip the header and keep all four bytes](docs/quickstart.md#read-and-write-a-binary-file), including the zero and the original line ending.

## Preview limits

- Start with `qwain run` and `qwain test`. Use `test --typed` to compare results and receiver state across both interpreters. `run --typed` runs only the typed interpreter, which [supports a subset](docs/quickstart.md#which-command-should-i-use).
- `gaps` and `distinguish` each try up to 256 new inputs. [A search can miss a real difference](docs/quickstart.md#what-can-the-search-miss). Agents can replace selected single-line expressions. The syntax and JSON formats can change.

**Review agent code before running it.** Qwain has no sandbox. `qwain run FILE PATH` grants text access to that file. Binary reads always require `--allow-read PATH`. Pass arguments after `--` and grant access explicitly with `--allow-read PATH`. [`--out NEW_DIR`](docs/quickstart.md#read-one-line-at-a-time) lets a program create checkpoints. [`--allow-save PATH`](docs/json.md#save-one-file) permits one file to be saved and can replace a file the program has read. Check JSON reports for private inputs and object state before sharing them.

## License and credits

Created by [@skvipers](https://github.com/skvipers) · [Qwain Language](https://github.com/Qwain-Language)

The [Apache License 2.0](LICENSE) covers the code, examples and documentation. See [NOTICE](NOTICE) for attribution.

The logo artwork is licensed separately. See [Using the Qwain name and logo](TRADEMARKS.md).
