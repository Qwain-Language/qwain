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

Add `--json` last for a machine-readable report. The terminal groups overlapping paths. `impact` keeps a separate chain and example lines for each affected function. `tests` is `null` until you opt in with `--test`. Then `tests.before` and `tests.after` show which examples passed, failed or reused a result. Both interpreters must agree. `changed_examples` flags edited or moved examples. Check those expectations before drawing conclusions from the counts.

`unreachable` lists package files outside this entry's imports. `other_entries` names programs still to check. A structural change, such as a new signature, can prevent precise analysis. Qwain marks the comparison incomplete and can still run the full examples when both versions parse. A failed or incomplete review returns 1. Invalid inputs and unreadable projects return 2. Neither result writes a review.

## Who gets the files?

The project loader verifies the exact installed bytes it passes to the compiler. Restoring a package grants no program I/O. Use `--allow-read` and `--allow-save` separately. `qwain project --agent` exports only the saved files in `agent.read`. Here that is `offer.qw`. A full local editor snapshot includes private modules.

The matching editor checks saved pins and refuses a different buffer for a pinned module. Open a separate copy to work on an update. Restricted Mode keeps highlighting and snippets available without starting the CLI. Running examples executes code. Qwain has no sandbox.
