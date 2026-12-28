# Would you change last week's order?

The shop promised free shipping on orders of $50 or more. Today's quote uses the threshold in a local library. An archived order uses the threshold the customer saw at checkout.

```qwain
pub fn shipping(total: int) -> int:
	if free(total):
		return 0
	return 5

pub fn archived(total: int) -> bool:
	return free(total, threshold: 50)
```

The library author sends two possible updates. Both charge $5 for a new $50 order. Only one changes the archive.

## Restore the shop

Start in [examples/postage](../examples/postage/qwain.toml) with the CLI from this build. The project includes the [original rule](../examples/postage/packages/original/rates.qw) and its [lock file](../examples/postage/qwain.lock). The first command reports the two missing files and exits with status 1 on a fresh copy.

```sh
qwain deps
qwain deps restore
qwain run
```

The shop prints `Fee 0`. Try `qwain deps restore` again. Qwain reuses the installed modules even if the package directory is now offline.

## Follow the new price

The [first update](../examples/postage/packages/higher/rates.qw) raises the default threshold to 60. Ask which calls rely on that default.

```sh
qwain deps preview postage 0.2.0 packages/higher
```

One chain runs from the entry point to the changed parameter.

```text
main.main -> main.checkout -> offer.quote -> vendor.postage.price.shipping -> vendor.postage.rates.free (default threshold)
```

`archived` supplies its own threshold. It stays out of this list.

The [second update](../examples/postage/packages/strict/rates.qw) keeps 50 and changes `>=` to `>`. Compare both proposals against the installed version. Run the commands separately. Both exit with status 1 because examples fail.

```sh
qwain deps preview postage 0.2.0 packages/higher --test
qwain deps preview postage 0.2.0 packages/strict --test
```

| Proposal | `quote(50)` | `earlier(50)` | Passing examples | Run again |
| --- | --- | --- | ---: | ---: |
| Raise the default | `"Fee 5"` | `true` | 2 of 4 | 3 |
| Require more than 50 | `"Fee 5"` | `false` | 1 of 4 | 4 |

In both cases the shop still expects `"Fee 0"`. With the second proposal, even last week's customer loses free shipping. Run `qwain run` again. The installed version still prints `Fee 0`.

## What if both versions pass?

A [third update](../examples/postage/packages/capped/rates.qw) passes all four shop examples. You want to know whether a customer can still lose free shipping. Try the shop's own `checkout` function on orders from $0 through $120.

Run this in a terminal in `examples/postage` after `qwain deps restore`. Only run code you trust. The comparison executes both versions locally.

```sh
qwain deps preview postage 0.3.0 packages/capped --probe 'checkout(0..121)' --out decision
```

Qwain checks the examples, then calls the shop with each total in order. It stops at the first difference.

```text
main.qw  101 pairs checked. Enter text without quotes.
checkout(100) => ?
```

What should a customer see on a $100 order? Type the receipt text you expect. Qwain turns it into an example in `checkout` and tests that example against both libraries. Neither price appears in the question.

| Your answer | Installed | Proposed | What goes into `decision/` |
| --- | ---: | ---: | --- |
| `Fee 0` | 5/5 | 4/5 | Original library and `100 => "Fee 0"` |
| `Fee 5` | 4/5 | 5/5 | Proposed library and `100 => "Fee 5"` |
| `Fee 3` | 4/5 | 4/5 | No directory. Keep `100 => "Fee 3"` for the next change. |

If one version passed, open `decision/main.qw` and run `qwain test decision --typed`. The [new condition](../examples/postage/packages/capped/rates.qw) ends free shipping at $100. An answer of `Fee 0` protects the shop's original promise even if the package changes again.

Drop `--out decision` to try other answers in memory. Each saved decision needs a new, private folder. The original source, lock and installed modules stay in place. In VS Code, choose **Qwain: Review Dependency Update…** to make the same decision.

### Which inputs did Qwain check?

- `checkout(0..100)` covers 0 through 99. The versions agree there. `checkout(0..=100)` checks 100 as well. A match across a range says nothing about other inputs.
- Choose one pure function in the selected entry or a reachable application module, such as `offer.earlier(99..=100)`. It must take one `int` and return `int`, `bool` or `str`. A saved example goes into that function. You cannot target `main` or a pinned module.
- Use two literal signed integer bounds in ascending order. Qwain checks up to 256 pairs. Each interpreter on each side shares one execution budget across the range. A failure at an input stops the search there. The failing pair does not count towards `checked`.
- If 256 pairs agree and the range continues, `probe.remaining` gives the exact unchecked suffix. For `checkout(-156..121)` that is `checkout(100..=120)`. Run it separately to check the rest. Qwain never skips a failed input to suggest a continuation.
- Both interpreters must agree within each version. Failing examples, edited assertions, a changed value used as the expected answer or an incomplete check block the question. A function without examples can gain its first one here.
- Answer with one UTF-8 line of at most 4,096 bytes. Use `true` or `false`, a decimal integer or the exact text. Quotes in text are literal characters. A blank line means an empty string. End of input before the first byte leaves the question open.

### Pass the question to a person

For a tool that asks before executing code, append `--plan --json` to the probe. This reads the saved project and identifies possible callers without running examples. Show the plan, then pass `--expect REVISION --json` with `probe.revision` once the reviewer approves. A direct `--probe … --json` requests execution immediately. JSON mode never prompts.

```sh
qwain deps preview postage 0.3.0 packages/capped --probe 'checkout(0..121)' --json
```

The question returns exit status 1. Show `probe.question.call` and `probe.question.type`. Keep `probe.question.ticket`, including the input after the dot. To try the answer, use the same arguments with `--answer TICKET` before `--json`. Send the line on standard input. For example, with the ticket in a shell variable named `ticket`, a reviewer who wants free shipping can run this in Bash.

```sh
printf '%s\n' 'Fee 0' | qwain deps preview postage 0.3.0 packages/capped --probe 'checkout(0..121)' --answer "$ticket" --json
```

The CLI rebuilds the comparison from disk. A different range, entry, manifest, lock, declared source or proposed package invalidates the question. Start again if you see `question.stale_revision`. The ticket identifies saved inputs and a question. It grants no access to private code.

| `probe.status` | Meaning |
| --- | --- |
| `ready` | Static plan only. No examples or calls ran. |
| `question` | The first differing input needs an answer. Neither version has been chosen. |
| `answered` | Inspect `probe.decision.example`, `before`, `after` and `selected`. The selection is `installed`, `candidate` or `null` if both failed. |
| `no_difference` | Every pair in this range matched. No copy was made. |
| `incomplete` | Read `incomplete` and `tests`. A partial comparison cannot certify agreement. |

Check `selected` before proposing an update. A successful answer can mean **keep the installed version**. With `--probe`, only a confirmed match and an explicit `--out DIR` can create a copy. To force a prompt through a pipe, use `--ask` in place of `--json`. An unanswered question, an incomplete search or two failing versions return 1. Invalid arguments and stale tickets return 2.

## Keep a separate copy for review

Use `--out` to try the new policy in a fresh directory. This static review copies the proposed code without executing it. You can edit the shop's expectations there.

```sh
qwain deps preview postage 0.2.0 packages/higher --out review
qwain run review
qwain test review --typed
```

The copy prints `Fee 5`. Two examples fail. If the shop intends to raise the threshold, update the expectations in the copy of `offer.qw` and `main.qw` and rerun the tests. The original expectations stay in place.

Add `--test` **before** `--out` to require passing examples in both versions before making the copy. A review includes every declared entry, the modules, a new lock and the exact package files needed to restore it. Keep the directory private. It can contain code outside `agent.read`. Extra files such as customer data and build scripts stay behind. Qwain never applies a review in place.

## Pin your own package

List the files you want to import in `qwain.toml`. Names under `[dependencies]` become local module prefixes. The two files below are available as `vendor.postage.price` and `vendor.postage.rates`.

```toml
[project]
entry = "main.qw"
modules = ["offer.qw"]

[dependencies]
postage = ["price.qwain", "rates.qw"]

[agent]
read = ["offer.qw"]
```

For the **first** lock, place the reviewed sources under `packages/original` and run the following commands. The example already has this lock.

```sh
qwain deps pin postage 0.1.0 packages/original
qwain deps restore
qwain deps --json
```

- Give `pin` one `NAME VERSION SOURCE` group per declared package. The version is an exact label beginning with a digit. Each source must be a separate directory inside the project. Use forward slashes. The CLI reads only the listed files. It never searches a registry, fetches Git repositories or runs install scripts.
- Save `qwain.toml`, `qwain.lock` and those source files together. Keep their line endings intact. The lock records SHA-256 over the exact bytes of each UTF-8 module. It can detect drift from a lock you trust. Review the initial files and any changes to the lock yourself.
- `restore` checks all missing sources before writing. It leaves local edits alone. Move a modified file aside if you want to restore the pinned one. Keep the project in a trusted directory. If a copy stops halfway, Qwain can reuse verified files. A leftover `.qwain-….pending` file blocks that destination. Check for an active writer before moving it aside.
- With dependencies declared, reserve `vendor/` for pinned modules. Projects without dependencies can still use it as an ordinary folder. Each entry and module counts toward the 32-file manifest limit. A source may be at most 65,536 bytes.

On Windows drives without hard links, such as exFAT, `deps` opens each new file exclusively for the duration of the write. A power loss can leave a partial file. Check `qwain deps`, move any incomplete files aside and restore again. If the lock itself is incomplete, recover it from your trusted copy. Discard an interrupted review and export to a fresh directory.

## What the report covers

`qwain deps preview` compares one package with the same module list. It follows calls reachable from the default entry. Pass `--entry NAME` after the source directory to choose another. Changed inputs can affect results even when all examples pass.

Add `--json` last for a machine-readable report. The terminal groups overlapping paths. `impact` keeps a separate chain and example lines for each affected function. A static report sets `tests` to `null`. With `--test` or an executing `--probe`, `tests.before` and `tests.after` show which examples passed, failed or reused a result. Both interpreters must agree. `changed_examples` flags edited or moved examples. Check those expectations before drawing conclusions from the counts.

`unreachable` lists package files outside this entry's imports. `other_entries` names programs still to check. A structural change, such as a new signature, can prevent precise analysis. Qwain marks the comparison incomplete. In this case `--test` can still run examples if both versions parse. A probe stops before execution when the static plan is incomplete. A failed or incomplete review returns 1. Invalid inputs and unreadable projects return 2. Neither result writes a review.

## Who gets the files?

The project loader verifies the exact installed bytes it passes to the compiler. Restoring a package grants no program I/O. Use `--allow-read` and `--allow-save` separately. `qwain project --agent` exports only the saved files in `agent.read`. Here that is `offer.qw`. A full local editor snapshot includes private modules.

The matching editor checks saved pins and refuses a different buffer for a pinned module. Open a separate copy to work on an update. Restricted Mode keeps highlighting and snippets available without starting the CLI. Running examples executes code. Qwain has no sandbox.
