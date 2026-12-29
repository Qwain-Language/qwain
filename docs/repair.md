# From a failed example to a reviewed edit

The shop promises free shipping at $50. An order for exactly $50 still costs $5 to ship. Which expression would you change, and what else would you check before accepting the edit?

Use the preview.16 CLI with version 0.16.0 of the VS Code extension. If you have an older CLI selected, run **Qwain: Select CLI…** and pick the executable from the new kit. Run the commands from the root of the repository or the unpacked kit. Use `.\qwain.exe` in PowerShell or `./qwain` on Linux if the executable is in the current directory.

## Follow the $5

Run these commands individually. The first two exit with code 1 because [the example on line 4](../examples/shop/boundary.qw) fails.

```sh
qwain test examples/shop/boundary.qw --json
qwain why examples/shop/boundary.qw '@4' --view summary
qwain repair examples/shop/boundary.qw 4 --out shipping-review
```

```text
shipping(50) => 5  [failed]
  Expected 0 (example line 4)
#2     7  e1 if total > 50  50 > 50 => false  <- #1
#3     9  e3 return 5  if #2
```

There are three numbers to keep straight. Line **4** records the promise. Event **#2** records what the comparison did on this call. Target **e1** identifies the expression you can change on line **7** of this snapshot.

The search tries `total >= 50`. Both interpreters now agree on all three orders. Replacing `5` with `0` would fix this order too, but the $35 order would fail. You can run `qwain test shipping-review/candidate.qw --typed` to check the copy.

In VS Code, open the original `boundary.qw`. Click **Why?** above `50 => 0`, then **Preview fix…**. Inspect the diff and choose **Apply Fix**. The editor changes the buffer and checks all three examples again. Undo restores the original condition. Closing the diff discards the suggestion.

## Which example would break?

Changing the last `return 5` to `return 0` fixes the $50 order. What happens to the customer who spent $35?

```sh
qwain repair examples/shop/boundary.qw 4 --explain
```

Qwain shows the observed comparison, `50 > 50 => false`, then tries small edits on separate copies. Two conditions pass all three examples, `total >= 50` and `total > 49`. They describe the same threshold for integers. A pass alone cannot tell you whether two expressions agree on every input.

To compare your own proposals, read the current revision and the two target IDs first. The following PowerShell session keeps the review in memory.

```powershell
$file = 'examples/shop/boundary.qw'
$info = qwain repair $file 4 --sites --json | ConvertFrom-Json
$info.sites | Select-Object target, original, type
qwain repair $file 4 --explain --expect $info.revision --replace e3 '0' --replace e1 'total >= 50'
```

```text
  e3  0  [rejected]  1 fixed, 1 regressed, 0 still failing
    Fixed  4  shipping(50)  5 -> 0  (expected 0)
    Regression  3  shipping(35)  5 -> 0  (expected 5)
  e1  total >= 50  [verified]  1 fixed, 0 regressed, 0 still failing
    Fixed  4  shipping(50)  5 -> 0  (expected 0)
```

In VS Code, choose **Explain fixes…** above a failed example. The list shows the built-in trials. Choose a rejected edit to inspect its evidence. Choosing a passing edit runs it again against the current buffers and opens a diff. The source stays untouched until **Apply Fix**.

Try [a distance of zero](../examples/shop/distance.qw) for a failure inside a `Result`.

```sh
qwain repair examples/shop/distance.qw 9 --explain
```

Here `km <= 0` sends `"0 км"` down the error branch. With `km < 0`, the result changes from `Err(NegativeDistance)` to `Ok(0)`. Negative distances still fail.

### Read the trials from a tool

- Start with `--sites --json` to run the original examples or `--explain --json` to try the built-in alternatives too. Both CLI reports include `revision`. It binds the command's version, example path and line, entry and loaded source bytes. Even a comment in a helper changes it. Read a fresh report after `edit.stale_revision`.
- Use `--explain --expect REV` followed by one to eight `--replace ID EXPR` pairs. Each expression is checked independently at a contributing target. Use `module.qw:e1` for a project. No trial sees the edits from another. The CLI rejects `--out` in this mode.
- `trials[]` holds the outcome for each proposal in request order. A `verified` trial passed every example. For a `rejected` trial, `fixed` and `remaining` split the original failures. `regressed` counts previous passes that now fail. An `error` trial carries a diagnostic instead of partial counts. A type error in one trial leaves the others available. A stale revision or an address outside the failure path rejects the request.
- `selected` shows the chosen example. `regression` shows the first lost pass and `unresolved` the first other failure that remains, when present. Each observation identifies the file and line, with small previews of the inputs, original value, new value and expectation. If `field` is present the values describe that receiver field. Large values may be absent. Verified trials include the [path comparison](#could-a-constant-pass) when recording fits.
- Keep the report local. It can contain private caller examples, arguments and results, even for an edit to a shared module. Review proposals before running them. Qwain has no sandbox. Only export information you have permission to share.

## Ask models from VS Code

Open the folder `examples/packing` in a trusted VS Code window. Open `order.qw` and run the examples. The order on line 9 needs two boxes. Qwain traces the undercharge to `count // capacity` in `packing.qw`.

1. Click **Ask models…** above the failing example. The [manifest](../examples/packing/qwain.toml) lists only `packing.qw` under `agent.read`. The message includes the full saved module, its comments, the target `packing.qw:e1` and instructions for returning one expression. Check that you can share all of it.
2. Choose **Send to Models…**, pick up to eight models and confirm the recipients. Each gets the same message once, without tools. A service can store the request, use a remote model or charge for it.
3. Review the replies. **Check Proposals…** runs only the expressions you select, on local copies. Qwain has no sandbox. This step can reject a plausible formula even when it passes every example the model saw.
4. If several edits pass, [ask the caller](#ask-the-caller) to tell them apart. If one passes, review its diff. You can still compare it with another proposal. Only **Apply Fix** edits the buffers.

For example, one local model returned

```json
{"target":"packing.qw:e1","replace":"if count == 0: 0 else: (count + capacity - 1) // capacity"}
```

All three examples in `packing.qw` pass. An order for `9223372036854775807` items overflows during the addition. The private example in `order.qw` catches it.

### Can the model try again?

Choose **Retry with feedback** for the rejected formula. This runs the shared file on its own. Qwain checks its examples and tries a fixed boundary input. Here the original division works, but the proposed addition overflows on `boxes(9223372036854775807, 5)`. The new message includes that generated call, the shared source and the model's own formula. The order, price and other models' replies stay local.

When the failing example is in the shared file, Qwain can explain how the last proposal changed the results. Suppose a function returns the sign of a number. The proposal `if x == 0: 0 else: 1` fixes zero but breaks negative inputs. The retry can include these two observations.

```text
1 fixed, 1 regressed, 0 still failing.
The example on line 4 now passes. Expected 0, got 0 (was 1). Inputs [0].
The example on line 3 now fails. Expected -1, got 1 (was -1). Inputs [-4].
```

The editor sends counts and line numbers, with numeric evidence only for safe integers. A third observation can show another example that still fails. The full Why trace stays local. Review the exact message before sending it.

If a model writes `elif` inside a one-line expression, the parser can reject it before any example runs. When Qwain recognizes this pattern, the retry shows how to nest the second condition.

```qwain
if total >= 35: 10 else: if total >= 20: 6 else: 0
```

For `a if test else b`, Qwain can suggest `if test: a else: b`. It skips both conditional rewrites when the expression contains quotes or `#`. A word like `if` could be part of a string or a comment, so you may see **Check Qwain syntax** instead.

When `and` and `or` share an expression, the retry suggests grouping them with parentheses. If a dictionary write changes the value type, the hint asks for a value that matches the other entries. Qwain selects a fixed hint locally. The raw diagnostic stays on your machine.

Read the new tab before choosing **Send to Models…** again. The recipient stays the same. You can make two more requests after the first round, one model per retry. Each new reply needs your approval to run. Choose **Review Passing Proposals** to return to the fixes that already passed, even if you decide against sending the next request. Close the tab to stop.

The boundary check covers eligible functions with one or two integer parameters. It tries the largest signed integer in each position and uses `5` for the other argument. The checker skips inputs that fail on the original. If the file needs private imports or Qwain cannot reproduce a problem, it prepares no feedback from the project report. An unchanged or malformed reply can get a reminder without running code.

Qwain checks the export again before sending. Save the selected module first. If you changed the manifest, reopen the request. A manual project made from open buffers has no export list. Open the manifest folder to use this command. A standalone file outside a manifest project can be sent in full, including a new untitled buffer.

The editor accepts a single JSON object with the selected target and a one-line `replace` string. It groups identical proposals, ignores malformed replies and stops waiting after 90 seconds per model. Closing a request or canceling a pending comparison cannot recall a message already sent. [Model selection and local Ollama setup](https://github.com/Qwain-Language/qwain/blob/v0.1.0-preview.14/editors/vscode/README.md#ask-models-for-a-fix).

If a model returns `return x + 1` for the whole expression in `return x`, the proposal tab shows the supplied text and the expression `x + 1` that Qwain will check. This adjustment only applies to a whole returned expression. A condition, an index or a manually pasted proposal keeps its usual rules. Reviewing a proposal never applies it.

## Which examples are missing?

You have one implementation and all its examples pass. A $35 order pays for shipping. An $80 order ships free. Who pays at $50?

```sh
qwain gaps examples/shop/cart.qw shipping
```

The first question is `50 => ?`. Core compared orders of $49 and $50. The fee changed, and neither order had an example. If the shop promises free shipping **from** $50, add `50 => 0` to `examples:`. Ask again and you'll see `49 => ?`. Once both rows are covered, the question disappears. The command never writes to the file.

Try a rule with two inputs in [gaps.qw](../examples/shop/gaps.qw).

```sh
qwain gaps examples/shop/gaps.qw discount
qwain gaps examples/shop/gaps.qw vote --json
```

The discount examples change the order total and the membership card together. Core holds one input fixed, changes the other, then repeats the experiment on the other side of the threshold. A card matters at $70 and makes no difference at $69. What discount should a member get at $69? The first missing row is `(69, true) => ?`.

Run this only on trusted code. Choose a local, pure function with 1–64 passing examples and at least one required parameter. Leave out parameter defaults. Inputs can be integers (including ranges), booleans or flat records of those types. Each scalar parameter and each record field counts toward the limit of 32. The result must be `int` or `bool`. Both interpreters must support the function. An existing failure stops the search. Other functions' examples do not run.

The JSON report `qwain.gaps.v1` counts `examples`, new inputs tried (`probes`) and invalid calls among them (`skipped`). Each question gives the input, a row with `?`, the line that suggested the probe and a reason. The kinds are `boundary`, `combination`, `equality`, `argument_order` and `property`. The two interpreters must agree on every result used as evidence. Only you supply the expected value.

Suppose a payment is valid when `bill.recipient == 7`. The only example says `Bill(7) => true`. What should happen if the recipient changes? Qwain can ask `Bill(6) => ?` and `Bill(8) => ?`. Use `--ask "Bill(6)"` to answer. In a record with more fields, write every value in declaration order.

A fee of `(bytes + 6143) // 6144` changes between 6144 and 6145 bytes. Even when the examples use 5500 and 6500, Qwain can find that pair. For `x // d` and `(x + c) // d`, it looks near each example for a step where the quotient changes. Here `x` is a parameter or a field, `c` is an integer literal and `d` is a positive integer literal. The two sides must fit the declared range and produce different results for the function.

The search also examines direct comparisons and flags, including pairs in the same condition. It can miss a threshold computed in a helper or a rule missing from the code entirely. It considers up to 32 pairs of points, 4,096 lookups including repeats and 256 distinct new inputs. It returns up to six questions. `limited` tells you if a bound cut the search short. `no_strategy: true` means Qwain found no search rule for this function. Zero new probes can also mean all the inputs it considered already have examples. An empty list leaves coverage open.

## Keep the example while you review a fix

A courier charges full price for the heavier parcel and half price for the other, rounded down. The [four examples](../examples/shop/freight.qw) pass. A pair weighing 9 and 5 costs 11. How much does it cost if you hand over the lighter parcel first?

```sh
qwain gaps examples/shop/freight.qw freight
qwain gaps examples/shop/freight.qw freight --ask "(5, 9)" --out order
```

Try `10` first. The code agrees, but the price now depends on the order of the parcels. Qwain reports `example.conflict` and creates no directory. Run the second command again and enter `11`. You now have a failing example on line 8 of `order/requirements.qw`. The original file and both copies of the calculation are unchanged.

Check two fixes against that copy in PowerShell.

```powershell
$file = "order/requirements.qw"
$sites = qwain repair $file 8 --sites --json | ConvertFrom-Json
qwain repair $file 8 --explain --expect $sites.revision `
    --replace e1 "11" `
    --replace e1 "if x >= y: x + y // 2 else: y + x // 2"
```

The flat price fixes line 8 and breaks three earlier examples. Changing the divisor passes all five. Both trials leave your copy intact. Even a change to the new example invalidates the repair revision.

You can supply an input the search missed. Use a single value like `50` or comma-separated arguments like `"35, false"`. Use decimal integers, lowercase booleans or flat records with literal fields such as `Bill(6, true)`. Qwain never evaluates an expression from `--ask`. The same limits as `gaps` apply. Leave one slot free in the block of 64 rows. A repeated input, a value outside its declared range or a conflict stops the operation.

Press Enter on a blank line to cancel. Without `--out`, you get a preview. With it, Qwain creates a fresh directory and writes only `requirements.qw`. A passing row can protect existing behavior. A failing row records a bug. Both outcomes exit 0 because the answer was checked. Errors exit 2. Run `qwain test order/requirements.qw --typed` to test the whole copy.

### Ask from a tool

Run these commands on a trusted file. The examples execute locally. The first call returns a `qwain.requirement.v1` question. Display the function and `example` to the reviewer. Keep any predictions and proposed fixes out of the prompt.

```powershell
$file = "examples/shop/freight.qw"
$q = qwain gaps $file freight --ask "(5, 9)" --json | ConvertFrom-Json
$q.example
$answer = Read-Host "Expected price"
if ($answer) {
    qwain gaps $file freight --ask "(5, 9)" --expect $q.revision --answer $answer --json
}
```

Repeat the exact input text. The revision covers the CLI version, source bytes, function and input. Only the host knows who answered. Keep the revision and the decision to export under host control. Add `--out NEW_DIR` before `--json` on the second call to save the answer. Read `status` (`passes` or `fails`), `exported`, the one-based `line` and the complete row in `insert`. The observed value in `actual` is a string to preserve 64-bit integers. Obtain a fresh repair revision from the exported file.

If a model also predicted a value, you can pass `--prediction VALUE` on the first JSON call. A disagreement returns `question`. A match returns `agrees` with the same unanswered example and revision. The model and the code may share a mistake. Keep the input available for review. A conflicting prediction raises `example.conflict`. Omit the prediction to ask about that input independently. Predictions cannot be exported or combined with an answer.

## Find a counterexample to a rule

The five examples in [properties.qw](../examples/shop/properties.qw) pass. The author also says that swapping the two players cannot change the vote. What happens when the second player has the higher score?

```sh
qwain test examples/shop/properties.qw --typed
qwain audit examples/shop/properties.qw
```

The audit exits with code 1. Both interpreters observed this pair of results.

```text
examples/shop/properties.qw:4 vote  symmetric(x, y)
    vote(7, 3) => 1
    vote(3, 7) => 0
```

If the two players have the same role, keep the rule and fix the implementation. Otherwise, describe the difference in the requirements. The audit never edits a file or chooses a winner.

Use `qwain audit . --json` in a project with a `qwain.toml` manifest. To select a different entry, use `qwain audit . --entry history --json`. Each reachable module is checked once. A single file works too. Run only trusted code. The auditor calls functions, without running `main` or granting file access.

- A function contract such as `where result >= 0` applies to every call, even without examples.
- An `examples where` block checks the literal rows first. The search also compares observed answers on new inputs. For an ordering rule, all arguments except the named coordinate must match. Run `qwain test` separately to check ordinary examples.
- The search covers pure functions with required inputs. Use integers, bounded integers, booleans or flat records of these types. Count one slot per scalar input or record field, up to 32 slots. Return an integer or a boolean. It tries every combination when there are at most 256. Larger domains get a deterministic sample including nearby inputs, swapped pairs and boundaries from the code. It can miss a violation.
- Each function stops at its first finding. A project can have up to 64 annotated functions and 4,096 probes. Both interpreters share their respective execution limits across the project. Every probe uses fresh local state.

The JSON report uses `qwain.audit.v1`. Look at each function's `probes`, `exhaustive` and `finding`. The top-level `unannotated` count shows how many functions had no rules to check.

| Exit | Status | Meaning |
| --- | --- | --- |
| 0 | `no_counterexample` | All probes passed. Only `exhaustive: true` covers the entire input domain. |
| 1 | `counterexample` | The report includes an observed violation of a property, a literal row or a contract. |
| 2 | `incomplete`, `no_rules` or `error` | A signature was unsupported, evaluation stopped, the interpreters disagreed, no rules were declared or the request failed. Check for findings even when another function was incomplete. |

## Keep a counterexample

[Two players](../examples/shop/pair.qw) have 7 and 3 points. Both are active. Swapping them changes the result even though the function declares `symmetric(a, b)`.

```sh
qwain test examples/shop/pair.qw --typed
qwain audit examples/shop/pair.qw
qwain audit examples/shop/pair.qw --ask qualify --out review
```

The first command passes. The second exits with code 1. The last asks about the second call in the pair.

```text
qualify · (Player(3, true), Player(7, true)) => ?
```

Type `true`. Qwain adds a failing example to `review/requirements.qw` and leaves the original alone. Answering `false` conflicts with the written rule and the existing example. A blank answer cancels. Leave off `--out` for a preview.

Run `qwain test review/requirements.qw --typed` to see the failure. In that copy, replace the return line with the following expression.

```qwain
	return a.active and b.active and ((a.points >= 7 and b.points >= 3) or (b.points >= 7 and a.points >= 3))
```

Repeat the test, then run `qwain audit review/requirements.qw`. All three examples pass. This function has 484 possible inputs, so the audit samples them.

For a tool, request `qwain audit examples/shop/pair.qw --ask qualify --json`. Pass the returned `revision` back with `--expect REV --answer true --out NEW_DIR --json`. The token binds the source, function and proposed input. A stale token or existing destination stops the export. Inspect `status` in the `qwain.requirement.v1` reply. A successful export can contain a test that still fails.

Use `--ask` on a single file with a violated relation and passing written examples. A contract failure alone supplies no pair to ask about. Project audits remain read-only.

## Can two passing examples contradict each other?

Either player can supply the higher score. Should swapping players change the decision?

```qwain
fn vote(x: int, y: int) -> int:
	examples where symmetric(x, y):
		(7, 3) => 1
		(3, 7) => 0
	return if x >= 7 and y >= 3: 1 else: 0
```

With a plain `examples:` block, both rows pass. With `symmetric(x, y)`, the two expected answers contradict each other. Save this as `vote.qw` and run `qwain check vote.qw --json`. Core reports `example.conflict` on line 4 and points back to the row on line 3 and the property on line 2. It reaches that conclusion without executing the program.

If the rule is right, change the second answer to 1. Now `check` succeeds and `qwain test vote.qw --typed` exposes the bug in the code. If the players have different roles, reconsider the symmetry requirement instead. Qwain never chooses which requirement to drop.

With just one of the two rows, there is no contradiction in the examples. Try [properties.qw](../examples/shop/properties.qw) on a trusted machine.

```sh
qwain check examples/shop/properties.qw --json
qwain test examples/shop/properties.qw --typed
qwain gaps examples/shop/properties.qw vote
```

All five rows pass. The first question is `(3, 7) => ?`. A `property` question means the implementation disagreed with a written row under the declared rule. For symmetry, `gaps` swaps the two named arguments. For ordering, it tries adjacent integers. These probes count against the same search budget.

| Property | What the examples must agree on |
| --- | --- |
| `symmetric(x, y)` | Exchanging two distinct parameters of the same type preserves the result. |
| `nondecreasing(score)` | A higher score cannot lower the result. |
| `nonincreasing(total)` | A larger order cannot raise the fee. |

All other arguments must match. In `fee`, an express order can cost more than a smaller standard order. Equal results are fine. To require more than one rule, write `examples where (nondecreasing(quantity), nonincreasing(coupons)):`. A repeated input with different answers conflicts under any of these headers.

The static check compares every written pair against each property independently and reports the first conflict. It makes no claim about unseen inputs or combinations of properties. Use up to eight properties, 64 rows and 32 scalar slots on a pure function. Write literal `int` or `bool` values. A flat record input needs its full positional constructor. For example, `Player(7, true)` uses two slots. Swapping record arguments moves every field together. Ordering requires integers for the named input and result. Ranges and aliases work. Ordinary `examples:` still allows expressions. Function-level `where` continues to check individual calls.

Single-file `check --json` (`qwain.check.v1`), `test --json`, `gaps --json` and `ide inspect` include a `conflict` object on this error (exit 2). It gives the function, property, one-based `propertyLine`, both `lines`, the corresponding `examples` and a reason. A changed property counts as a requirement change when comparing implementations.

## Can this factory fill the order?

Two orders ask for ten bottles each. The factory only bottles juice.

```sh
qwain test examples/shop/factory.qw --typed
qwain contracts examples/shop/factory.qw order_a fill
```

All six examples pass. The second command exits with 1.

```text
Impossible  order_a -> fill
  L10  order_a returns Order where (result.product == Milk, result.bottles == 10)
  L26  fill requires order: Order where order.product == Juice
  Rejected by fill    Order(Milk, 10)
```

In [factory.qw](../examples/shop/factory.qw), change the last line to `return fill(order_a())`. Run `qwain check examples/shop/factory.qw`. The diagnostic `contract.incompatible` points to the call and names both declarations. In VS Code, expand the problem to jump to either declaration. The same check runs before either interpreter can send a message or write output. Restore `order_b()` to get a working program.

Try `qwain contracts examples/shop/factory.qw choose fill --json`. The report gives two values allowed by the output contract. The factory accepts `Order(Juice, 10)` and rejects `Order(Milk, 10)`. These are examples derived from the declarations. The command never calls `choose`.

| Status | Meaning | Exit |
| --- | --- | --- |
| `Guaranteed` | Every value admitted by the output contract meets the input contract. | 0 |
| `Impossible` | The output contract admits values, but the input contract rejects every one of them. | 1 |
| `Conditional` | At least one value fits and at least one fails. | 1 |
| `Unknown` | The rules exceed the supported subset or the output contract admits no values. See `reason`. | 1 |

Use `--json` for `qwain.contracts.v1`. The `accepted` and `rejected` fields hold Qwain literals or `null`. Invalid declarations and command errors exit with 2. The command reads a single file, checks signatures and skips bodies and examples. A draft can have an indented `?` in each body. Use `check` on the complete program and `test` to check what the functions actually do.

The comparison covers a local function's `result` and another local function's single parameter. Use `int` with optional ranges, `bool`, enums with no payloads, aliases and flat records of these types. Compare a field or scalar against a literal, combine clauses with `and`, `or`, `not` or comma-separated conditions, or use a chain such as `2 <= result.temperature <= 6`. Integer membership supports `in` and `not in`. A predicate involving arithmetic, a helper call or a relationship between the input and result yields `Unknown`.

The checker splits integer ranges at each boundary where a comparison can change. One value represents each part because all supported predicates have the same truth value throughout that part. It combines the parts across fields, up to 16 fields and 4,096 combinations per pair. A pair that exceeds the analysis limits yields `Unknown`. Exhausting the shared module budget stops checking with `limit.contract_analysis`.

For example, the clause `result.sender != Plant or result.product == Concentrate` says that every shipment from Plant carries concentrate. Add `result.product == Milk` and the sender must differ from Plant. A shipment of concentrate alone leaves the sender open. This describes valid records. Authenticating the sender is a separate step.

In function bodies, `check` rejects proven impossible direct calls, including those through plain immutable `let` bindings and in unvisited branches. It does not track reassignment, reason from branch conditions or follow the value through other functions. A successful `check` alone leaves compatibility open. Runtime checks still run, even for a guaranteed pair.

## Which orders can we ship?

An order for ten bottles can be well formed and still be too warm for milk. In [supply.qw](../examples/shop/supply.qw), `Order` describes what a customer can send. `Supply` names the subset we can ship.

```qwain
rules Supply for Order:
	product == Milk => temperature in 2..=6
	product == Juice => temperature in 4..=25
	sender == ConcentratePlant => product == Concentrate
	sender == Dairy => product == Milk

type Shipment = Order in Supply
```

Every line must hold. Read `=>` as “if the left side holds, require the right side”. The dairy only sends milk. A warehouse can send milk too.

```qwain
fn receive(order: Order) -> int where Supply(order):
	return order.bottles

fn accept(order: Order) -> Result[Shipment, str]:
	if order not in Supply:
		return Err("Check product, temperature and sender")
	return Ok(order)
```

Use `order: Shipment` or `order: Order in Supply` when the caller must provide a valid shipment. The same constraint works on a return type or an annotated local. Assignments and mutating methods must preserve it. For a raw order, `Supply(order)` and `order in Supply` return the same boolean.

A standalone `where Supply(order)`, `where order in Supply` or `where order not in Supply` on a parameter runs before the body. This also applies to a separate entry in a comma-separated list. Other `where` conditions, including `Supply(result)` and compound expressions, run after the body.

```sh
qwain test examples/shop/supply.qw --typed
qwain contracts examples/shop/supply.qw chilled fill_juice
qwain contracts examples/shop/supply.qw ambient fill_milk
qwain contracts examples/shop/supply.qw ambient from_warehouse
```

At 5 °C either milk or juice fits. At 20 °C only juice fits **because both declarations exclude concentrate**. The sender field must then say `Warehouse`. Remove the product choice from `ambient` and the conclusion changes. Try changing the final call to `fill_milk(order)` and run `qwain check` to see the conflicting declarations.

Declare rules in the entry file on a concrete flat record of up to 16 fields. Use integer fields, booleans and enums without payloads. Each of up to 64 lines holds a predicate or one implication. Use the same literal comparisons and boolean operators as the contract checker. A definition outside this subset fails at declaration time. Combining valid rules can still exceed the proof budget and yield `Unknown`.

## What if the inputs trade places?

Both scores must reach 3, and at least one must reach 7. This proposed fix passes all four examples.

```qwain
fn vote(x: int, y: int) -> int:
	examples:
		(2, 8) => 0
		(7, 3) => 1
		(6, 6) => 0
		(9, 1) => 0
	return if x >= 7 and y >= 3 and (x >= 7 or y >= 7): 1 else: 0
```

The first question from `qwain gaps examples/shop/gaps.qw vote` is `(3, 7) => ?`. What should `vote(3, 7)` return? The expression gives 0. The rule requires 1. Adding `(3, 7) => 1` catches the mistake.

A passing repair can suggest `(3, 7) => ?` in its trace as `missing_swap`. The hint uses two distinct integer arguments from an example when both values occur in conditions and the reverse order is missing. It runs no extra code. You supply the answer. Many functions depend on argument order.

When comparing versions, `distinguish` and the editor's group review try these reversals first, then local neighbors, other reversed integer pairs and guard literals. A comparison in a return value or local binding supplies boundaries just like a condition in an `if`. For example, changing `return x + y >= 33` to `return x + y > 33` can prompt a question at `(33, 0)` even when the only example is `(0, 0)`.

For functions whose inputs all have explicit lower and upper integer bounds, Qwain also tries joint inputs. It enumerates small domains of up to 256 combinations. For larger domains with one or two inputs it samples the interior in a deterministic order. These extra probes share the original 256-probe limit. A question requires an actual difference on a valid input. Methods keep their original receiver and skip the joint search.

## What if two fixes pass?

An agent proposes `total >= 49`. All three orders still cost the right amount. Both fixes use `total`, so looking for a dropped input won't tell them apart.

### Ask in VS Code

1. Start with the original `boundary.qw`. Undo the previous fix if you applied it. Run the examples and choose **Preview fix…** above `50 => 0`.
2. In the checked diff, choose **Compare Fixes…**, then **Paste a proposal…**. Paste `{"target":"e1","replace":"total >= 49"}`. You can also open a saved `review.json` for the same failing example.
3. Read the second diff. **Check Proposal** runs the edited program on a copy. Inspect it first. Qwain has no sandbox.
4. The two versions appear side by side. Qwain asks `shipping(49) => ?`. Choose **Answer Question…** and enter what the shop should charge.

Enter `5` to keep free shipping at $50. The final diff changes the condition and adds `49 => 5`. **Apply Fix** makes both edits and runs all four examples again. One Undo restores the original file.

Enter `0` instead and the threshold moves to $49. Enter `6` and both fixes fail. **Copy Example** lets you keep `49 => 6` for a new attempt. The file stays untouched.

If the built-in search finds exactly two passing fixes, choose **Compare both fixes on a new input**. The editor looks for a difference in the file with the failing example. Choose a function or method if several qualify. The search accepts scalar inputs and asks for one result or field value. Enter an integer for `int` and `true` or `false` for `bool`. Qwain tries up to 256 probes. An unsuccessful search leaves the choice open.

### Three agents, three free shipping thresholds

Start with the same two fixes. Before answering the question, choose **Add Fix… → Paste a proposal…** and paste `{"target":"e1","replace":"total >= 48"}`. Review the expression and choose **Check Proposal**. All three versions pass the shop's examples.

| What the shop decides | Thresholds still possible |
| --- | --- |
| Free shipping on a $49 order | $48, $49 |
| A $48 order costs $5 to ship | $49 |

Enter `0` for `shipping(49)` and `5` for `shipping(48)`. The final diff changes the guard to `total >= 49` and adds both examples. **Apply Fix** runs all five examples. One Undo restores the original file.

Try a fourth threshold, `total >= 47`, before answering. This time Qwain asks about $48 first. Either price leaves two fixes. Asking about $49 could leave three.

Qwain accepts up to eight fixes for the same failing example. You can paste expressions or open saved reviews. The first answer closes the list. Each new question minimizes the largest group that could survive an answer among the inputs Qwain tried. For ties it prefers a smaller sum of squared group sizes, then the first input in search order. A runtime error on a probe rules out that question for the current round. Exhausting a VM budget stops the request.

**Reject All Fixes** ends the comparison at any question. An answer that no fix satisfies also ends it. If several fixes remain and the search finds no further question, Qwain shows them without picking a winner. In all three cases your files stay untouched. You can copy any examples you confirmed.

### Replay a comparison from an editor

The editor uses `qwain ide narrow LINE` or `qwain ide project narrow PATH LINE`. Send UTF-8 on standard input. Each request includes the original snapshot, all local proposals in their original order and the full sequence of answered questions. For example, to replay the first answer from the shop, send these bytes followed immediately by the original contents of `examples/shop/boundary.qw`. There is **no newline** between the question mark and `fn shipping`.

```text
shipping
3 1
e1 total >= 50
e1 total >= 49
e1 total >= 48
0 7
49 => ?
```

The second line counts proposals and answers. Each proposal occupies one line. Each answer gives a signed integer or a lowercase boolean and the UTF-8 byte length of the exact question, then LF and those bytes. For a project, qualify each target (e.g. `packing.qw:e1`) and append the usual project frame instead of a single source file. Keep this request local. It can contain private modules.

```json
{"schema":"qwain.ide.selection.v1","function":"shipping","remaining":[1,2],"examples":["49 => 0"],"question":"48 => ?","source":null,"total":4}
```

Positions start at zero. `total` counts the original examples plus confirmed answers. Only one remaining position permits a preview. Then `source` contains the file with the new examples. If the winning expression lives in another file, preview its checked edit alongside that file. Core recomputes the questions and checks the answers on both interpreters. The client must still check that the original snapshot is current before applying anything.

### Ask in a terminal

Use the unchanged `boundary.qw` and the `shipping-review` directory from the previous step. Ask Qwain to compare the two checked copies.

```sh
qwain repair examples/shop/boundary.qw 4 --replace e1 "total >= 49" --snapshot shipping-review --out other-review
qwain distinguish shipping-review/candidate.qw other-review/candidate.qw shipping --out question
```

Qwain asks `shipping(49) => ?`. The sign says free shipping starts at $50. An order for $49 costs $5 to ship.

```sh
qwain confirm shipping-review/candidate.qw other-review/candidate.qw question 5 --out decided
qwain test decided/candidate.qw --typed
```

The new copy keeps `total >= 50` and adds `49 => 5`. All four examples pass. This comparison searches a bounded set of inputs. It can miss a difference. If you change the original examples, start a new review.

What if both versions return a boolean? Suppose `active(age)` uses `age < 60` in one file and `age <= 60` in the other. When `distinguish` asks about 60, answering `false` keeps the first version and adds `60 => false`. Answering `true` keeps the second. The CLI rejects `0` and `1` for a boolean result.

## Give an agent one module

An order contains eight items. A box holds seven and costs $4 to ship. [The quote](../examples/packing/order.qw) charges $4 for one box. [The packing rule](../examples/packing/packing.qw) dropped the last item.

```sh
qwain why examples/packing '@order.qw:9' --view trace
qwain repair examples/packing order.qw:9 --sites --out box-review
qwain project examples/packing --agent
```

Why follows the call to `packing.boxes`. Event #4 shows `8 // 7 => 1`. The `--sites` report names `packing.qw:e1` and `order.qw:e1`. Each module numbers its targets independently. This run checks the original project and skips the search.

**Keep the review directory private.** It contains the selected entry and every declared module, including files outside `agent.read`. The JSON report can also reveal inputs, values and locations. Only `project --agent` reads the [export list](../examples/packing/qwain.toml). Here its entire output contains just `packing.qw` and the export schema. Inspect that output before sharing it. None of these commands contacts a model.

Give the agent the reviewed export and a short request.

> Replace only `count // capacity` at `packing.qw:e1`. Count a partial box as one. An empty order needs zero boxes. Inputs can reach the maximum signed 64-bit integer. Return one JSON object with keys `target` and `replace`. Supply a single Qwain expression.

A tempting answer is `(count + capacity - 1) // capacity`. It passes the three examples in the exported module. The caller also checks what happens when `count` is 9,223,372,036,854,775,807. The addition overflows before the division runs. The local check rejects that proposal with `runtime.overflow`.

Here is a version that handles zero separately and counts the first box before dividing the remaining items.

```json
{"target":"packing.qw:e1","replace":"if count == 0: 0 else: (count - 1) // capacity + 1"}
```

### Review in VS Code

1. Open `examples/packing` as a trusted folder. Select the matching CLI and open `order.qw`, where the failing example lives.
2. Choose **Qwain: Review Saved Repair…** and select `box-review/review.json`. Paste the JSON above. A review that already contains a proposal goes straight to the diff.
3. Read the **Unchecked proposal** diff. Close it to discard the edit or choose **Check Proposal** to execute the examples on a copy. Inspect agent code before this step. Qwain has no sandbox.
4. The checked diff reports **13 passed in both interpreters**. Keep it open to compare a second proposal below. To accept this fix alone, choose **Apply Fix**. The editor changes `packing.qw` and reruns the examples using the current buffers. The extension never calls Save. Your editor's Auto Save setting still applies.

The editor ignores `candidate.qw` and any claimed pass count. It reconstructs the diff from the open project and replays the expression through Core. Changing another module can invalidate the preview even if the target text still matches. Start a new review after an edit. If you cancel the recheck after Apply, the edit stays in the buffer and you can undo it.

### Ask the caller

The agent can see how many boxes an order needs. Only the shop knows what it charges per box. Can we tell two packing rules apart by asking for a price?

In the checked diff choose **Compare Fixes… → Paste a proposal…**. Paste this second rule.

```json
{"target":"packing.qw:e1","replace":"if count in 0..capacity: count else: (count - 1) // capacity + 1"}
```

Read the diff and choose **Check Proposal**. Both versions pass all 13 examples. Qwain runs the local caller with each version of the imported module and asks a question in `order.qw`.

```text
quote(2, 7) => ?
```

Two items fit in one box. The default price is $4 per box. Choose **Answer Question…** and enter `4`. The second rule would put each item in its own box for small orders.

Review both changes before choosing **Apply Fix**. The first rule goes into `packing.qw`. The new example `(2, 7) => 4` goes into `quote` in `order.qw`. Both interpreters check all 14 examples. One Undo restores both buffers. Entering `8` would select the second rule. Entering `6` rejects both and leaves the buffers untouched.

Both proposals must address the same failing example in the same project snapshot. They can change different modules. Qwain checks all reachable modules for the selected entry. A change to an open buffer or a closed dependency can invalidate the comparison.

The question and the new example stay local. After saving, `qwain project examples/packing --agent` still exports only `packing.qw`. The export includes the chosen formula. Keep the review directory, the combined diff and the caller's examples private. The manifest controls this export only. Other tools with filesystem access can read the files.

### Check from a terminal

To check the first proposal on its own, start from the original files. After reading the proposed code, pass the target and expression as separate arguments. The CLI runs the check immediately. When building a tool, pass an argument array without a shell. Never interpolate a model's answer into a command string.

```sh
qwain repair examples/packing order.qw:9 --replace packing.qw:e1 'if count == 0: 0 else: (count - 1) // capacity + 1' --snapshot box-review --out box-checked --json
```

The initial project passes 8 of 13 examples. The edit passes all 13 in both interpreters. `box-checked/candidate.qw` contains just the revised `packing.qw`. Open `box-checked/review.json` in the editor to review it with its caller. The original source files stay untouched.

## Read a repair report

Add `--json` last. For a named project entry put `--entry NAME` immediately after the directory. All example and source lines start at 1. Offsets count UTF-8 bytes from 0. For a single source, paths in the report are empty and targets look like `e1`.

| `qwain.repair.v1` status | Exit | Meaning |
| --- | ---: | --- |
| `inspected` | 0 | `--sites` returned the expressions connected to the failing result or changed fields. No speculative edits ran. |
| `explained` | 0 or 1 | At least one trial passed (0), or none passed (1). See each trial for details. |
| `verified` | 0 | Each site with a `replacement` passed the full check independently. Choose one. |
| `no_match` | 1 | The bounded search found no passing edit. Read `sites` and `limited` before proposing a change. |
| `error` | 2 | The request failed. Examples include a passing row, unsupported typed code, stale input and a rejected proposal. |

`failure.line` identifies the selected example even when two rows have identical arguments. `failure.fields` lists mismatched receiver fields. `failures` counts **original** failures. The optional `expected` and `actual` previews can include small values such as `Ok(8)`. For a large list, the text diagnostic points to the first differing index or length. Use `test --json` to inspect the full values.

A site's `event` refers to the first contributing event in the matching Why trace. `hits` counts occurrences, `tried` counts trials and `parent` links an editable index to its enclosing expression. Use `path` and `target` to propose the edit. The preview value can be omitted for large results.

Only `--out` writes a new directory. `snapshot.json` and `sites.txt` bind the inputs and target locations. `review.json` describes the result. Exactly one verified edit also produces `candidate.qw`. Use a fresh directory each time. The CLI refuses to overwrite an existing one.

## Could a constant pass?

Suppose the only example for `guess(x)` is `8 => 8`. Replacing `return x - 1` with `return 8` would pass. Why can tell you something the green check misses. On this run, the result no longer depends on `x`. Try `9 => 9` before you accept the change.

For each verified edit, `sites[].trace` compares the original and revised paths to the same result or mismatched receiver fields. `before_events` and `after_events` count the events on those paths. `removed_inputs` and `added_inputs` name the arguments or initial fields that left or joined the path. The CLI and editor flag a lost input for review. A legitimate change can also skip an input, for example when it takes a different branch. The comparison describes one execution. It cannot prove that the argument is unused on every input.

## What does a pass guarantee?

Core reparses the edited program and checks the expression's type and position. Both interpreters must agree on every reachable example for the selected entry. Changing an example's arguments, initial receiver, expected value or expected final receiver through a helper invalidates the proposal. A change that fixes one failure and leaves another fails the check. Other entries and untested inputs still need review.

The search tries small operator and integer changes, at most six per expression and 24 in total. It can miss a good edit. It considers at most 64 contributing targets, 256 examples, [32 source files](projects.md#manifest-rules) and [8,192 trace events](why.md#why-did-recording-stop). A proposed expression fits on one line of at most 4,096 UTF-8 bytes. Exceeding the original recording or suite limit stops the check. If only the edited trace exceeds its limit, `trace` is `null` and the comparison is unavailable. A verified edit still requires the complete test run.
