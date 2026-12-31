# Why did shipping cost $5?

The shop promises free shipping on a $50 order. [The example](../examples/shop/boundary.qw) says `50 => 0`. The checkout still charges $5.

Run these commands from the repository root or the extracted CLI archive with `qwain` on your path. Quote the call so the shell passes it to Qwain as one argument.

```sh
qwain why examples/shop/boundary.qw 'shipping(50)'
```

```text
shipping(50) => 5
  Expected 0 (example line 4, failed)
  7  e1 if total > 50  50 > 50 => false
  9  e3 return 5
  e1  total >= 50 passes all 3 file examples in both interpreters.
  Source unchanged.
```

Line 7 excludes the exact amount the example promises to include. Execution skips line 8. Qwain tried changing the condition on a copy. Both interpreters agreed on all three examples. You still decide if the change fits the store's policy.

Use `qwain why examples/shop/boundary.qw '@4' --view summary` to select the exact row. This matters when two examples supply the same arguments. Inside a project, use `qwain why examples/packing '@order.qw:9' --view trace`. Select a different entry with `--entry NAME`. You can compare two rows of the same function in one module, for example `qwain why examples/packing '@packing.qw:6' vs '@packing.qw:7' --view summary`.

[Review a repair](repair.md) to check one expression against every reachable example for that entry. A skipped assignment can explain a retained value. For a direct assignment to a local name in the other arm of an `if`, the graph keeps the previous value as a data edge and the condition as a control edge. A fresh assignment discards that link. The graph does not explore nested skipped branches, field writes or calls that never ran.

## How much of the run do I need?

Start with a call. You can leave out the view even for a long loop.

```sh
qwain why examples/why-xor/xor.qw 'train(6)'
```

Training takes 701 events. The first line gives the final weights and bias, `[1,-2,0]`. Below it, Why shows the last steps that contributed to that answer. Use `--focus '#696'` to investigate the last threshold decision or `--view trace` to see every iteration.

Why lists short calls step by step. Above 128 recorded events it shows the outputs, up to five recent steps on their dependency paths and the last relevant decision, if any. This choice uses one recording. Event numbers stay the same across views of that run. Each CLI command starts a new run. Switching views in VS Code uses the recording already open.

| View | What you see |
| --- | --- |
| `--view summary` | The selected outcome and the nearest recorded decisions on its incoming paths. Arithmetic alone may give you a result with no branch. |
| `--view layers` | Inputs, named values and selected outputs grouped by dependency depth. Repeated assignments keep separate event numbers. |
| `--view trace` | All recorded events in execution order. An asterisk marks events in the selected slice. |

Try a [small network that learns XOR](../examples/why-xor/xor.qw). The two hidden units have fixed thresholds. Training adjusts the two output weights and a bias. Each line from `run` gives the epoch, both weights and the bias.

```sh
qwain run examples/why-xor/xor.qw --typed
qwain why examples/why-xor/xor.qw 'predict(1,1,1,-2,0)' --view layers
```

```text
predict(1,1,1,-2,0) => 0  [passed]
  Layer 1   #1 x = 1, #2 y = 1, #3 a = 1, #4 b = -2, #5 bias = 0
  Layer 2   #9 either = 1, #14 both = 1
  Layer 3   #18 score = -1
  Layer 4   #21 result = 0
```

Both hidden units fire. Their votes add up to −1, below the threshold of 1. Compare this with the initial weights.

```sh
qwain why examples/why-xor/xor.qw 'predict(1,1,0,1,0)' vs 'predict(1,1,1,-2,0)' --view summary
qwain why examples/why-xor/xor.qw 'predict(1,1,1,-2,0)' --focus '#18' --view trace
```

The output test on line 3 changes from true to false. To check one weight in isolation, call `predict(1,1,0,-2,0)` or click **Try only b** in the editor comparison. That one change gives class 0 for this input. Try the same weight on another input before drawing a wider conclusion.

The same grouping works at checkout. Run `qwain why examples/shop/checkout.qw 'checkout(25,4)' --view layers`. The subtotal feeds both the discount and the shipping fee, so they share a layer.

## Which line should I check first?

If you don't know which call to inspect, start with the whole file.

```sh
qwain why examples/shop/boundary.qw --rank
qwain why examples/shop/boundary.qw --rank --probe --out fee-map --json
```

Both commands exit 1 because the original example fails. The first puts `return 5` on line 9 ahead of the condition. Every order reaches the condition, but fewer passing orders reach that return. The second tries small changes on copies. Changing the comparison on line 7 to `total >= 50` passes all three examples in both interpreters. Line 7 moves to first place.

Only `--out` writes a snapshot. Use a fresh directory. The report's `target` has the same meaning as the ID from `targets`, the source address in a `why` step and the optional `target` on a `diagnose FILE --targets --json` predicate. The predicate ID refers to the whole returned expression. A comparison's ordinal identifies an operator inside it. Pass the snapshot back to `replace` to try the change.

```sh
qwain replace examples/shop/boundary.qw e1 'total >= 50' --snapshot fee-map --out fee-fix
qwain test fee-fix/candidate.qw --typed
```

An ID belongs to one source snapshot. Start again if the file changed. An event ID such as `#3` belongs to one call and cannot address an edit.

### Reading `qwain.why.rank.v1`

- `status` is `empty` or `passed` (exit 0), `failed` (exit 1) or `error` (exit 2). A success with no failing examples has no ranked locations.
- `sites` counts each location once per example, even inside a loop. A failed call contributes the dependencies of its wrong result or fields. A passing call contributes the whole result and final state. A site with `failing = f` and `passing = p` ranks by `f² / (f + p)`, highest first. The common factor of the squared Ochiai score cancels. An inclusive `rank` of `[1, 3]` means three sites share first place.
- A `target` of `null` marks an observation without an editable expression, such as a selected match arm. Keep it for review. Avoid guessing an ID from the line number.
- `--probe` tries nearby integers and variations of arithmetic, range, comparison and logical operators. A non-null `witness` is the first trial expression at that site that passes every example without changing the inputs, expected values or expected state. These sites come first. The examples can still miss a bug. Review the change before keeping it.
- `tried` counts trials at one site and `probes` counts them across the file. The limits are six per site and 24 overall. A round runs only if there is room for every participating site. `limited` flags a round skipped for budget reasons. A missing witness gives no guarantee that the expression is correct.

The order of trials can matter. In the [tournament](../examples/quasimodo/tournament.qwain), two players tie on 183 points. Their best rounds are 94 and 92. If a change turns `peak > other_peak` into `peak < other_peak`, adding equality cannot fix that comparison. Why has already seen that the two peaks differ. It tries reversing the direction before trying `<=`. The same rule guides `repair`. It applies to integer comparisons when the operator occurs once in the expression. Mixed observations keep the usual order.

Ranking accepts a single file with up to 64 examples on pure local functions and methods. It stops on unsupported calls or incomplete traces. It never writes a candidate or invokes a model. Keep trial replacements out of prompts when evaluating whether a model can generate its own fix.

## Who decides what should happen?

```sh
qwain why examples/shop/edit.qw 'shipping(50)'
```

Same calculation, same $5 fee. This file only specifies $35 and $80 orders. Qwain reports the observed result and suggests no changes. The [interactive demo](quickstart.md#who-pays-for-shipping) asks you what the rule should be.

| Status | Exit | Meaning |
|---|---|---|
| `observed` | 0 | No literal example matched these inputs. |
| `passed` | 0 | The result matches the example. |
| `failed` | 1 | The result differs from the example. |
| `error` | 2 | The request failed, for example because two examples disagree. |

## Keep a candidate

```sh
qwain why examples/shop/boundary.qw 'shipping(50)' --review fee-review
```

Press Enter to decline. Answer `y` to save a copy under `fee-review/candidate.qw`. Qwain checks the original file again before saving and requires a fresh directory. The exit code still describes the original call. To test your copy, run `qwain test fee-review/candidate.qw --typed`.

## Follow a value through a module

```sh
qwain why examples/receipts/main.qw 'print_line([30,45,30])' --module examples/receipts/receipts.qw
```

Watch the running total reach 30, 75 and 105. The [checkout](../examples/receipts/receipts.qw) puts that total in a `Receipt`. [The caller](../examples/receipts/main.qw) checks whether the cart is empty before formatting the line. In this example, supply each local module explicitly. In [a project folder](projects.md), try `qwain why 'outcome(70)' --entry history` from `examples/league`. Multi-file traces show the module, function and line. Edits currently work on single files only.

## Read the evidence in an editor

```sh
qwain why examples/shop/boundary.qw 'shipping(50)' --json
```

Read stdout even on exit 1. The `qwain.why.v1` report includes `function`, `inputs`, `actual`, `status`, `example`, `steps`, `truncated` and `suggestions`. A missing example is `null`. Errors carry `status: "error"` and `error`. The first step in this call is

```json
{
  "module": "", "function": "shipping", "depth": 0, "line": 7,
  "action": "branch", "target": "e1", "expression": "total > 50",
  "operation": {"operator": ">", "left": 50, "right": 50},
  "value": false
}
```

- Each step records an event in execution order. Lines and `match` arm numbers start at 1. The outer call has depth 0. `skip_right` means the right operand was never evaluated.
- For supported statement roots, `target` refers to the same expression as `qwain targets` on **this exact source**. Regenerate the map after any change. An ID alone cannot authorize an edit.
- For long calls, plain `--json` includes the full recording with event numbers and dependencies. The terminal prints a shorter selection. The `--view trace --json` report lists those event numbers in `overview` for long calls. A missing intermediate `value` means its preview was omitted. A present `null` means `Unit`. Full arguments, results, short strings and source expressions can contain private information. Review a trace before sharing it.
- A failed direct call with a complete recording of at most 128 events can trigger up to eight trials. Each trial toggles equality in an executed integer comparison whose operands were equal. An edit must type-check and pass every local example in both engines, preserving each example's inputs, expected answer and expected state. Long calls skip this search. An empty list of suggestions does not rule out a fix.
- A request takes a pure local function and positional literals, including lists and tuples. Qwain compares inputs as supplied, before applying defaults. The function runs without file or console access. A runtime error ends the report. Use trusted code locally.

## Where did the extra $5 come from?

Four items at $25 cost $105 at [checkout](../examples/shop/checkout.qw). Ask for the dependencies of the whole result, then narrow the question to the fee.

```sh
qwain why examples/shop/checkout.qw 'checkout(25,4)' --graph
qwain why examples/shop/checkout.qw 'checkout(25,4)' --focus delivery
```

The second command leaves six of the original eleven events. The discount disappears. You can follow the argument values through the multiplication, the decision inside `shipping` and the assignment to `delivery`.

- `#3` identifies an event in this execution. `e7` identifies a source expression in this snapshot. One expression can run many times.
- `<-` lists data sources. `if` followed by event numbers marks control dependencies, including the source of an iteration.
- Use `--focus result`, a local name, a qualified name like `sum.total` or an event such as `--focus '#3'`. Names select the most recent matching event. Event IDs stay local to one execution.

## What changed between orders?

```sh
qwain why examples/shop/edit.qw 'shipping(50)' vs 'shipping(51)'
```

The fee falls from $5 to $0. Both calls reach the same condition. The first comparison is false and the second is true. Both have status `observed` because neither amount has a matching example.

Qwain compares two calls to the same function in one snapshot. It matches decisions by source location, call path and occurrence. It reports the first aligned decision with a different outcome on either selected path. A result can change through arithmetic alone. In that case the comparison has `changed: true` and `decision: null`. A different path to the same selected value also has no reported decision.

## Why did the reservation stay at two?

```sh
qwain why examples/warehouse.qw 'Stock(free: 10, held: 2).reserve!(3)' vs 'Stock(free: 10, held: 2).reserve!(11)' --focus after.held
```

The [warehouse](../examples/warehouse.qw) has ten units free. Reserving three succeeds and raises the hold from two to five. Reserving eleven fails on line 33. The hold stays at two. Use `--focus before.held` for the starting value.

A method query takes a literal record constructor and runs on a private copy. A `write` event shows a proposed field value. An `after` event shows the outcome once the contract has passed. A field can be explicitly written and still equal its original value. Check `written` and `changed` separately. Examples check the entire final record, even when you focus on one field.

## Graph clients

With `--view` and `--json`, read `qwain.why.views.v1`. The `view` field identifies the projection. `recorded` counts all events in the original run. `roots` names the selected outputs by ID. Summary includes `decisions` and just the events needed to show the answer. Layers includes `layers`, an array of rows of event IDs, and their events. References in these two compact replies can lead outside the projection. Trace includes all events, both indexes and the `selected` IDs. Even with `--focus`, trace keeps events outside the selection. Use trace to resolve all links. An incomplete recording fails with `why.incomplete_trace`.

A comparison with `--view` uses `qwain.why.views.compare.v1`. Its `left` and `right` reports have independent event IDs. `changed` and `decision` follow the same rules as the original comparison.

Append `--json` to any of these commands. Calls with `--graph`, `--focus` or a mutating method produce `qwain.why.graph.v1`. Each step has an event `id`, a `call` number and arrays of earlier event IDs in `data` and `control`. A comparison produces `qwain.why.compare.v1` with `left` and `right` graphs, `changed` and a nullable `decision` pair. A comparison exits 1 if either example fails. Different outcomes alone are allowed. Request errors use the original `qwain.why.v1` error envelope and exit 2.

Graph queries skip edit search. A `block_value` step points to the value selected by a block, including a one-line match arm. It can have a source line without an editable target. Postconditions still run, but their internal calculations do not consume graph events. A failed contract ends the request before any state is committed.

### Which row changed?

The [list example](../examples/list-values.qw) has a two-row matrix. What happens when you ask for row 2?

```sh
qwain why examples/list-values.qw 'update(1)' vs 'update(2)' --view trace
```

The first decision is `edit found row`. Index 1 selects the second row, so Why shows `update row` and then `update m` as Qwain saves the change. Index 2 takes the `else` path and returns the original matrix.

In the graph, `edit` records whether the lookup succeeded and `update` records a new version of the collection. Why tracks a list or dictionary as one value. A path can include earlier writes to other cells.

For records, Why can follow a single field through a constructor, a copy and a write. In [`rescore`](../examples/records.qw), `Player(..player, score: points)` gets its new score from `points`. The player's name still comes from `player`. A decision about the new score alone doesn't explain the name.

Some decisions have no counterpart when execution paths differ. Graphs show recorded dependencies. They cannot establish that a given line is the only possible cause.

### Why did recording stop?

`why.incomplete_trace` means Why ran out of room for evidence. Run `qwain test` to check the example itself. Even a small input can produce hundreds of steps when a loop examines every possible match.

The CLI and the editor's Why panel can record up to 8,192 events and 65,536 dependency edges per call. Event names and source labels each have a separate 1 MiB budget. A comparison records each side independently. The same budgets apply to `--graph`, `--focus` and all three views.

If a direct function call exceeds a recording budget, plain `why` still reports the outcome. Its JSON has `"truncated":true`, empty steps and no suggestions. A graph, explicit view, comparison, method or example selector needs complete evidence and reports `why.incomplete_trace` instead.

Fix searches and `--review` retain the 128-event budget. Rust callers can use `Script::why_auto` for automatic reports and `Script::why_selection` for an extended graph. The original `Script::why` and `Script::why_graph` keep their short budgets.

The VS Code extension pages long recordings. A single-file reply can be up to 4 MiB for one call or 8 MiB for a comparison. If a reply is too large for the editor, rerun the call with the CLI.

Summary and Layers display less of the same recording. Selecting a focus also happens after recording. If a call exceeds any limit, try a smaller input or inspect one helper function. Why rejects incomplete graphs instead of drawing conclusions from missing steps.

**Check the full report before sharing.** Focusing filters the steps. JSON still contains arguments, the full result and, for methods, the receiver before and after the call.

## Editor requests

The [VS Code extension](https://github.com/Qwain-Language/qwain/blob/main/editors/vscode/README.md) uses a fresh local CLI process for each single-file request. [Project sessions](projects.md#keep-a-local-session-open) can reuse previous checks. For one document, send the UTF-8 buffer on stdin and close the stream. These commands accept no filename or permission flags. For imported functions, send [a complete project snapshot](projects.md#send-unsaved-files). Lines start at 1. Byte offsets start at 0 and refer to the exact input, including CRLF. Replies use one JSON object on stdout.

| Request | Reply |
| --- | --- |
| `qwain ide inspect` | Function signatures, typed slots, record names, example lines, diagnostics, field origins and symbols. No examples run. |
| `qwain ide test [LINE]` | Passing lines and failed examples, including individual receiver fields. Omit the line to run all examples. |
| `qwain ide why LINE` | Dependency graph for that precise example, including its expected state. |
| `qwain ide call` | Dependency graph for a call. Put the call on a line of its own before the source on stdin. |
| `qwain ide views` | Send a call or an example line such as `@4` before the source. Returns the full trace with view indexes. |
| `qwain ide compare` | Send two selectors on separate lines, then the source. Returns both full traces and the comparison. |
| `qwain ide fixes` | Original expression, byte offset and replacement for each candidate that passes every example in both engines. |
| `qwain ide repair LINE [--sites]` | [A repair report](repair.md#read-a-repair-report) for that failing example. Use `--sites` to skip the search. |
| `qwain ide repair LINE --explain` | [Compare built-in edits](repair.md#which-example-would-break) against every reachable example. The report contains observations only. |
| `qwain ide repair LINE --explain --replace ID` | Explain one proposal against the single source on stdin. Send the expression, LF and the unchanged source. The response has one observation trial and grants no permission to apply the edit. |
| `qwain ide repair LINE --replace ID` | Check one proposal. Send a single expression and LF before the unchanged source. |
| `qwain ide verify` | Run every local example in both interpreters on the supplied buffer. |

For a project, use `qwain ide project views PATH` or `qwain ide project compare PATH`. Put the same selector lines before the project frames. A selector fits in 4,096 bytes. An example line selects its own expectation, even if a different example has identical inputs.

You can also use `qwain ide project repair PATH LINE [--sites|--explain]` and `qwain ide project repair PATH LINE --replace MODULE:ID`. The example's path and the edited module can differ. For `--replace`, send one expression followed by LF before the unchanged frames. These commands return `qwain.repair.v1` and exit 0 for a complete report, including `no_match`. Compare the chosen edit with a fresh reply before enabling Apply. After the edit, pass all current frames to `qwain ide project verify`. It returns `qwain.project.tests.v1` and runs all reachable examples in both interpreters without reusing passes.

The `why` and `call` requests use `qwain.why.graph.v1`. The `views` and `compare` requests use the views schemas above. Inspection, tests and fixes use `qwain.ide.v1`. A completed report exits 0 even when it contains failed examples. A single-file request error exits 2 with an `error` field in `qwain.ide.v1`. Clients must keep the original snapshot, invalidate pending results on edits and ask before applying a replacement.

For `Player(..person, +team, +score: 0)`, find the `origins` entry whose half-open byte range `[offset, end)` covers `..person`. Its `base` is `person` and its `target` is `Player`. The fields follow target declaration order. A `copied` field reads the same name on the base and has `value: null`. An `added` or `updated` field carries the source expression as text. A shorthand such as `+team` has value `team`. Core omits unsupported bodies and limits this index to 4,096 fields and 256 KiB of names and expressions.

An inspection can include `fieldFix` alongside a `call.add_required` diagnostic, including in an error reply. Core checks that a single replacement makes the entire document type check. Verify the byte `offset` and `original` against the unchanged buffer before offering `replacement`. No examples ran during this check. A field with two possible sources gets no automatic choice.

In `symbols`, `definition` is the byte offset of the name, `owner` is the one-based declaration line and each entry in `refs` is a pair of byte offset and spelling (`name`, `dot`, `add` or `colon`). Check `fullyTyped` and the symbol's `rename` flag before preparing a rename. The [editor bridge](https://github.com/Qwain-Language/qwain/blob/main/editors/vscode/src/core.cjs) expands shorthand, rechecks the candidate and compares the number of resolved uses before offering edits.

See [Your first Qwain program](quickstart.md) for setup and project creation.
