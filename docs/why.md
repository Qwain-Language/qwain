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

Watch the running total reach 30, 75 and 105. The [checkout](../examples/receipts/receipts.qw) puts that total in a `Receipt`. [The caller](../examples/receipts/main.qw) checks whether the cart is empty before formatting the line. Supply each local module explicitly. Multi-file traces show the module, function and line. Edits currently work on single files only.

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
- The report keeps at most 128 events. A missing intermediate `value` means its preview was omitted. A present `null` means `Unit`. Full arguments, results, short strings and source expressions can contain private information. Review a trace before sharing it.
- A failed call with a complete trace can trigger up to eight trials. Each trial toggles equality in an executed integer comparison whose operands were equal. An edit must type-check and pass every local example in both engines, preserving each example's inputs, expected answer and expected state. No suggestions means this search found no verified candidate.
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

Append `--json` to any of these commands. Calls with `--graph`, `--focus` or a mutating method produce `qwain.why.graph.v1`. Each step has an event `id`, a `call` number and arrays of earlier event IDs in `data` and `control`. A comparison produces `qwain.why.compare.v1` with `left` and `right` graphs, `changed` and a nullable `decision` pair. A comparison exits 1 if either example fails. Different outcomes alone are allowed. Request errors use the original `qwain.why.v1` error envelope and exit 2.

Graph queries skip edit search. A `block_value` step points to the value selected by a block, including a one-line match arm. It can have a source line without an editable target. Postconditions still run, but their internal calculations do not consume graph events. A failed contract ends the request before any state is committed.

If the run exceeds 128 events, graph queries return `why.incomplete_trace`. Collections can share one source, and some decisions have no counterpart when execution paths differ. Graphs show recorded dependencies. They cannot establish that a given line is the only possible cause.

**Check the full report before sharing.** Focusing filters the steps. JSON still contains arguments, the full result and, for methods, the receiver before and after the call.

See [Your first Qwain program](quickstart.md) for setup and project creation.
