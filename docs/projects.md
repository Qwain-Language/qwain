# Who still uses last year's passing score?

The league raises the passing score from 70 to 75. A player with 70 points should lose this year's invitation. Should the archive change too?

Open [the two rounds](../examples/league/cup/round.qwain). Both call the [same rule](../examples/league/cup/rules.qw).

```qwain
pub fn current(player: Player) -> bool:
	return qualifies(player)

pub fn previous(player: Player) -> bool:
	return qualifies(player, passing: 70)
```

Only `current` relies on the default. Let's follow that call from the rule back to the invitation.

## Open a project folder

Start in `examples/league` from the [Qwain download](https://github.com/Qwain-Language/qwain/releases) or the repository. The [manifest](../examples/league/qwain.toml) names two programs that share the same rules.

```toml
[project]
entry = "main.qw"
modules = [
    "cup/round.qwain",
    "cup/rules.qw",
]

[entries]
history = "history.qw"

[agent]
read = ["cup/rules.qw"]
```

Run `qwain project --list` to see the entries and modules without loading their source. Try `qwain run` for this year's invitation, then `qwain run --entry history` for the archive. The second program prints `Qualified last year`. To trace the decision, run `qwain why 'outcome(70)' --entry history`.

From another directory, pass the project folder or its `qwain.toml`, for example `qwain check examples/league` from the repository root. Without a path, the CLI checks the current directory only. To start a new project, run `qwain new demo --project`. A single file still works on its own.

## Which calls rely on the default?

If the rule lives in a library, you can [review a local update](dependencies.md) and [compare the same call across both versions](dependencies.md#what-if-both-versions-pass).

Return to `examples/league` and use the default entry.

```sh
qwain project --impact cup.rules.qualifies --default passing
```

```text
Default parameter: passing
cup/rules.qw:4  cup.rules.qualifies  (2 examples)
cup/round.qwain:4  cup.round.current -> cup.rules.qualifies  (1 example)
main.qw:5  main.invitation -> cup.round.current -> cup.rules.qualifies  (2 examples)
main.qw:20  main.main -> main.invitation -> cup.round.current -> cup.rules.qualifies  (0 examples)
```

The first row is the declaration. Each subsequent row gives one shortest call chain back to it. Remove `--default passing` to see all callers, including `previous` and `archive`. Omit `--impact` as well to list the imports and direct calls.

## Check the prediction

```sh
qwain project --test
```

All seven examples pass. In a working copy, change `passing: int = 70` to `passing: int = 75` in `cup/rules.qw`. Repeat the command. Three examples fail, one in each file. The archive still passes. Restore 70 before moving on.

Impact is a static review list. It includes branches that might never run. One omitted argument in any call puts that caller on the list, even if another call in the same function supplies the value. Only direct callers of the selected declaration get the default filter. The counts cover all examples attached to each listed function. The `--test` command runs all examples in every reachable module once through each interpreter. A shared module contributes its examples once. It never invokes `main`. For trusted programs only.

## Check only what changed

Start `qwain project --test --session` in `examples/league`. Leave it running. Press Enter once without editing anything. Now set the default to 75 in `cup/rules.qw`, save and press Enter again. These are the three summaries on stdout.

```text
7/7 examples passed (7 executed, 0 reused)
7/7 examples passed (0 executed, 7 reused)
4/7 examples passed (4 executed, 3 reused)
```

Which three results survived? The second example of `qualifies` supplies 75 explicitly. Both `previous` and `archive` use the historical threshold of 70. All three still have the same inputs and rules. The two examples in `invitation` both ran again. Only the player with 70 points got a different answer.

Restore the default and press Enter. Type `q` and press Enter to finish. Each request reads the saved manifest and source files again. Saving alone never runs a test. To start over, run `qwain project --test` in a new process.

The session makes three decisions.

- **Which modules need analysis?** A module can keep its parsed form and editor index if its path, exact source and entire import tree are unchanged.
- **Which functions need type checking?** A successful check depends on all functions in the typed plan, even calls in branches the example skipped. A change to a declaration, import, type or parameter list can force a full check.
- **Which examples need to run?** An example depends on the functions and defaults it actually used, including calls inside arguments, receiver setup and expected values. A changed example or a previous failure runs again. Both interpreters check each executed example.

The session keeps the previous snapshot and a bounded record of successful checks in memory. It never writes a cache to the project. Moving code can cause extra checks because line numbers are part of the parsed representation. A cold run always checks every example.

## Follow it in an editor

In VS Code, open `examples/league` as a trusted folder and [select the matching CLI](https://github.com/Qwain-Language/qwain/blob/main/editors/vscode/README.md#connect-the-cli). Open just `main.qw`. Follow `current` to its definition, then `qualifies`. On `qualifies` choose **Qwain: Show Project Impact** and **Change default for passing**. Select a row to visit that declaration. To see the effect without saving, edit the threshold and run the first example in `invitation`. Why lets you follow the result back to the rule.

Choose **Qwain: Run Project Examples** twice to see how many examples ran again. After a failure, pick a file and line to open the example. Choose **Qwain: Select Project Entry…** to switch to `history`. For [other editors](https://github.com/Qwain-Language/qwain/blob/main/editors/lsp/README.md#follow-project-imports), start the LSP server with `--project` and an absolute directory. Both integrations overlay unsaved Qwain buffers on the sources listed in the saved manifest. Close a buffer to use the file on disk again. Without a manifest you can still group open buffers manually.

Try [the packing example](repair.md#give-an-agent-one-module). Follow a wrong quote in `order.qw` to the expression in `packing.qw`. The editor can check a change to that module against the caller's examples before applying it.

## Decide what an agent sees

Run `qwain project --agent`. In this example you get the path and full text of `cup/rules.qw`, including its comments. The invitation, history and callers stay out of the result. The command writes JSON to stdout and sends nothing over the network. Review the saved manifest and the output before handing it to a model.

| Command | JSON schema | Contents |
| --- | --- | --- |
| `qwain project --agent` | `qwain.agent.v1` | Only `files[].path` and `files[].source` for files named in `agent.read`. Omit the list to export zero files |
| `qwain project --list --json` | `qwain.manifest.v1` | All entries, module paths and the export list |
| `qwain project --sources --json` | `qwain.workspace.v1` | Private editor input with all entry names and paths, plus the full text of the selected entry and every listed module |

The export reads only the listed files and never follows imports. It cannot be combined with testing or indexing. Give a model the reviewed export if it needs only that view. Keep `repair --out` directories local. Their snapshots contain all the sources for the selected entry, including every declared module. An agent with shell or filesystem access can read other files independently. The manifest provides no sandbox.

Program input has a separate permission. In a project, `qwain run --allow-read scores.txt -- scores.txt` grants access to the named input and passes its path as the first argument. Supplying the argument alone grants no access. Neither `modules` nor `agent.read` grants the program permission to read data.

## Manifest rules

- Only `[project]` and its `entry` are required. The name `default` selects this entry. Each other entry has a unique name under `[entries]`. The selected entry can import the modules listed in `project.modules`. Each path in `agent.read` must name a declared entry or module.
- Use this small TOML subset with bare keys, single- or double-quoted paths without escapes, arrays of paths and `#` comments. Unknown keys and duplicate declarations fail. Use forward slashes relative to the manifest. For example, `cup/rules.qw` defines `cup.rules`. Imports determine which modules participate in the graph and tests.
- Declare up to 32 sources across all entries and modules. Each source and the manifest must be UTF-8 and at most 64 KiB. Paths cannot escape the root, contain parent segments or use both extensions for the same module. There is no directory scan or package download.
- Work in a trusted directory. The CLI rejects symbolic links and Windows reparse points below the project root, including the manifest itself. It cannot protect against hard links or files being swapped during a read.

## Read the index from a tool

Append `--json` to the CLI commands. Indexing and querying impact run no examples. Treat this index as private. It covers the selected entry and its reachable modules, regardless of the export list.

| Field in `qwain.project.v1` | Meaning |
| --- | --- |
| `entry`, `files[].path` | Paths relative to the project root with forward slashes |
| `files[].module`, `imports[]` | Module name and direct project bindings as `{name, module}` |
| `functions[].id` | Qualified declaration name within this snapshot, including the entry module |
| `functions[].calls[]` | One direct edge per local or imported function, with `to` and the union of `omitted` default parameter names. Standard library calls are excluded |
| `complete`, `functions[].unavailable` | A partial graph carries the reason a function could not be lowered. Impact refuses a partial graph with `project.incomplete` |
| `impact[]` | Relative path, declaration line, example lines and `chain` of qualified IDs, caller first |
| `files[].symbols` | Local positions in the [editor format](why.md#editor-requests). An import binds at its final identifier. Follow its matching `imports` entry to find the defining module |

Each file also carries signatures, typed slots, diagnostics and record origins. Lines start at 1. Offsets count UTF-8 bytes from 0 in the exact buffer. Discard the whole result when any member changes. A qualified name can be reused in a later revision. It grants no right to edit. The JSON can contain expressions, input values and results. Review it before sharing.

`--test --json` returns `qwain.project.tests.v1` with totals, passing lines and failures per path. The CLI exits 0 for a completed index or passing examples, 1 for failed examples and 2 for a request error. JSON request errors have `schema: "qwain.project.v1"` and `error`.

With `--test --session --json` each line is a separate test report. Counts in `executed` and `reused` sum to `total`. Inside each file, those fields list example lines. `checked` lists the local test functions whose typed plans Core rebuilt. No report from an earlier request can be supplied as proof of a pass.

## Send unsaved files

`qwain ide project` accepts a sequence of UTF-8 frames on stdin. Each starts with a relative path, one ASCII space, a decimal byte length and LF. The next bytes are the exact source. The next header follows immediately. Send the entry first and close stdin after the last file. This Python example runs in `examples/league`.

```python
import json
import subprocess
from pathlib import Path

def frame(path):
    data = Path(path).read_bytes()
    return f"{path} {len(data)}\n".encode() + data

snapshot = b"".join(frame(p) for p in ("main.qw", "cup/round.qwain", "cup/rules.qw"))
report = subprocess.check_output(
    ["qwain", "ide", "project", "--impact", "cup.rules.qualifies", "--default", "passing"],
    input=snapshot,
)
for row in json.loads(report)["impact"]:
    print(row["path"], row["line"], row["chain"][0])
```

Use `qwain ide project test PATH [LINE]` or `qwain ide project why PATH LINE` with the same frames. For `qwain ide project call PATH`, prepend one line containing the call. PATH must name a reachable member. These explicit actions return the corresponding [single-document report](why.md#editor-requests). An editor test report exits 0 even if an example failed.

### Keep a local session open

Launch `qwain ide project session` for analysis, or a separate `qwain ide project session --test` for explicit test requests. For each request, send `str(len(snapshot)).encode() + b"\n" + snapshot` with the complete byte string from the Python example. Flush stdin and read one line of JSON before sending the next request. Close stdin to exit. There is no filesystem lookup in this protocol.

Analysis returns `qwain.project.v1` with a `reused` array of module paths. Testing returns `qwain.project.tests.v1` with the counts and lines described above. An invalid snapshot clears the session cache and returns a project error. A broken outer length or truncated frame ends the process. The editor discards cancelled replies and closes idle sessions after two minutes. Session replies are limited to 4 MiB. Keep each session private to a single project.

`qwain ide project session --delta` accepts the same complete inputs. The first `qwain.project.delta.v1` reply covers every reachable file. On each later reply, take `files` as the new or changed modules and copy only the paths in `reused` from the previous successful reply on that pipe. Drop all other entries. Rebuild links between callers and definitions. The limit still covers the expanded index. After an error, cancellation or restart discard the whole cache. Test results are separate.

A snapshot accepts up to 32 files including the entry, each up to 64 KiB. Use `.qw` or `.qwain` and module identifiers for path segments. Supplying both extensions for one module is an error. For a manual CLI invocation such as `qwain project main.qw --module cup/round.qwain --module cup/rules.qw`, the entry directory is the default root. Core reads only supplied text. Unused sources stay out of the graph.

To test a nested file that imports `sim.price.price`, run `qwain test sim/total.qw --typed --module-root . --module sim/price.qw` from the directory above `sim`. Without `--module-root .`, Qwain registers the supplied module as `price`. Put the root before the first `--module`. It sets the base for module names and never discovers files or grants runtime access. Every supplied path, including the entry, must resolve inside that directory. For a manifest project, use `qwain test . --typed` to keep the module list from `qwain.toml`.

## Import a record with defaults

Put this declaration in `rules.qw` and list the file in the project's modules.

```qwain
pub type Policy:
	enabled: bool = false
```

In the importing file you can leave the field out.

```qwain
import rules.Policy

fn allow() -> bool:
	examples:
		() => false
	let p = Policy()
	return p.enabled
```

Use `Policy(false)` to keep that choice even if the default changes. Public records in imported modules accept boolean and integer literals, including negative integers, and plain string literals without braces. A default that names a field or calls a function would need the declaring module's scope. For that case expose a factory function, or remove the default and pass the field explicitly. [JSON input](json.md) must still supply every field.
