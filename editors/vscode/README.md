# Qwain for VS Code

An order costs $50. Shipping should be free. Why did the program charge $5?

```qwain
fn shipping(total: int) -> int:
	examples:
		35 => 5
		50 => 0
		80 => 0

	if total > 50:
		return 0
	return 5
```

Paste this into a `.qw` or `.qwain` file. Once you've [connected the CLI](#connect-the-cli), try the following steps.

1. Click **Run all examples**. The middle example fails. Hover over `total` to see its type.
2. Click **Why?** above `50 => 0`. The panel shows that `50 > 50` evaluated to `false`. Click the event number to open **Trace**, then the line number to visit the condition. Follow a data or control link to see which earlier value or branch shaped a step.
3. Click **Preview fix…**. The diff changes `>` to `>=`. Core tried this edit on a copy and checked all three examples in both interpreters. Other inputs can still reveal a mistake.
4. Choose **Apply Fix** (the check mark) in the diff toolbar or close the diff to discard it. The editor changes the buffer and checks all three examples again. Undo restores the previous condition. The extension never calls Save. Your Auto Save setting still applies.

**Qwain: Why?** in the Command Palette follows the example under the cursor. Elsewhere you can choose an example or type a call such as `shipping(51)`. A call without an example shows what happened without declaring the result correct.

## Which example broke the contract?

```qwain
fn restore(n: int) -> int where (result >= 0, result <= 8):
	examples:
		4 => 4
		9 => 8
	return n
```

Run all examples. The second row gets a diagnostic, **Result 9 violates
where condition 2.** Expand the problem to jump to the contract. The first
condition allows 9, but the second caps the result at 8. Try
`return if n > 8: 8 else: n` and rerun the examples.

This detail comes from an explicit test run. The matching CLI can report a
rejected integer or Boolean from the function under test. If a helper
fails, the diagnostic names the helper. Older CLIs may only report the
declaration line.

## Find a missing example

Remove the `50 => 0` row from the shipping example at the top. Run **Qwain: Find Missing Examples…** and choose `shipping`. The remaining orders pass, but the fee changes between 50 and 51. What should the shop charge at 50?

Select `50 => ?` and enter the fee. Qwain checks your answer against the other examples and shows what the code does. Choose **Add Example** to insert just that row in the current buffer. Undo removes it. If the example fails, use **Qwain: Explain Fixes…** to review possible changes. You can keep the example even if you reject every fix.

Use **Enter another input…** to check your own case, or **Copy a question…** to take it elsewhere. Pinned dependencies and full blocks of 64 examples allow copying only. Escape cancels. An edit during review invalidates the answer.

You can answer a question about a flat record such as `Bill(6, true)`. Supply every field in declaration order. If a function returns `bool`, enter `true` or `false` when you compare two fixes.

Run this on trusted code. The search runs the selected function's examples and tries up to 256 additional inputs. Checking an answer runs the examples again in both interpreters. Nothing goes to a model.

## When two examples disagree

Try `examples where nonincreasing(total):` in the shipping example. Change the fee on the $80 order to 5. The $50 order already ships free. That price increase breaks the rule even before you run the function.

The diagnostic names both rows. In a single file you can follow the links to the earlier example and the rule. Decide whether the price or the rule needs to change. **Find Missing Examples…** can also try nearby order totals once all the written examples pass.

## Which other orders change?

Choose **Explain fixes…** above the failed example. Each row describes an independent edit. Changing the final fee from 5 to 4 would charge the $35 customer less and still overcharge the $50 customer. Select that row to see both orders.

Choose a passing row to check the expression again and open its diff. Closing the list leaves your buffer untouched. This command runs local examples and proposed expressions. It sends nothing to a model.

## Ask models for a fix

Use extension 0.18.0 with the preview.18 CLI. After an upgrade or rollback, run `code --list-extensions --show-versions` and check the version beside `qwain-language.qwain`. Reload the window after switching versions. If VS Code still points to an earlier download, run **Qwain: Select CLI…** and choose the executable from the new kit.

Undo the change above, save the file, and run the examples. Click **Ask models…** above the failing order or run **Qwain: Ask Models for Fixes…**. Pick `e1`, the expression `total > 50`.

1. Read the message in the new tab. It includes the full file and its comments. Close the tab to stop here.
2. Choose **Send to Models…**. Select VS Code models, Ollama or both. Choose up to eight models, check the recipients and confirm. Each gets the same message once. A provider may process the message remotely, keep a copy or charge for the request.
3. Read the proposed expressions. Choose **Check Proposals…** and select only the ones you trust. This step runs code on local copies. Qwain has no sandbox.
4. If a proposal fails, choose **Retry with feedback** to check the shared file on its own. This may run extra calls with large integers. Read the next message and confirm before sending it to the same model. Each review allows two retries in total. You decide which expressions to run each time.
5. If one passes, review its diff. If several pass, answer the question in the comparison. **Apply Fix** is the only step that edits your buffers.

If the model supplied a whole `return` statement where Qwain asked for its expression, read both lines in the proposal tab. Only the expression goes through the usual checks. A retry can show which examples the last proposal fixed, broke or left failing in the shared file. Choose **Why?** for the execution trace. It stays local.

A passing fix can leave a gap. If the examples include `(7, 3)` and both values appear in conditions, Qwain may suggest `(3, 7) => ?`. Decide whether the order matters before adding an example. The suggestion leaves the buffer untouched.

For example, a formula can pass all three packing examples and still overflow on a large order. Qwain can show the model a generated call such as `boxes(9223372036854775807, 5)`. If only a private example reveals the problem, Qwain stops without preparing a new message. Choose **Review Passing Proposals** to return to earlier fixes without sending another request.

For a project, open the folder containing `qwain.toml`. Only targets in a saved file listed in `agent.read` are available. Qwain sends the selected file. It keeps the other modules, test report and your answers local. For a standalone file, review the entire saved file or untitled buffer before sending.

The VS Code option uses the editor's [Language Model API](https://code.visualstudio.com/api/extension-guides/ai/language-model) when available. For [Ollama](https://docs.ollama.com/api/chat), start a local service with an installed model before choosing it. Qwain reads `OLLAMA_HOST` from the extension host or tries `127.0.0.1:11434`. Use a local IPv4 address or `localhost`. Check the displayed address and trust the service before sending. Qwain never downloads a model.

## Two fixes pass. Which one would you keep?

To try the same review offline, start from the original failing order and open **Preview fix…**. Choose **Compare Fixes…** in the diff toolbar, then **Paste a proposal…**.

```json
{"target":"e1","replace":"total >= 49"}
```

Inspect the second edit before choosing **Check Proposal**. It runs the examples on a copy. Qwain has no sandbox. Both versions pass all three examples. Qwain finds an order that tells them apart.

```text
shipping(49) => ?
```

Choose **Answer Question…**. Enter `5`. The final diff keeps `total >= 50` and adds `49 => 5`. **Apply Fix** reruns all four examples. One Undo removes both edits.

Try `0` to pick the other fix. Try `6` to reject both and copy the new example. Qwain looks near existing examples and can miss a difference.

## Add a third fix

Repeat the comparison above. Before answering, choose **Add Fix… → Paste a proposal…**.

```json
{"target":"e1","replace":"total >= 48"}
```

Review the change and choose **Check Proposal**. The diff lists the three guards. Answer `0` for `shipping(49)`. Two guards remain. Answer `5` for `shipping(48)`. Review `total >= 49` and both new examples together. **Apply Fix** checks all five examples. One Undo removes the entire change.

Add up to eight fixes before the first answer. With a fourth threshold of $47, Qwain starts at $48 to split the four fixes evenly. **Reject All Fixes** stops the comparison. If the search runs out of questions, the remaining fixes stay open for review. Only a single matching fix can reach **Apply Fix**.

## Check an agent's proposal

Open `examples/packing` as a trusted folder and open `order.qw`. Eight items need two boxes, but the quote charges for one. Click **Why?** above `(8, 7) => 8`, then **Trace**. In the terminal, run `qwain repair . order.qw:9 --sites --out ask`. Keep `ask` private. It contains every source in this project, including the caller outside `agent.read`.

Choose **Qwain: Review Saved Repair…**, open `ask/review.json` and paste this proposal.

```json
{"target":"packing.qw:e1","replace":"if count == 0: 0 else: (count - 1) // capacity + 1"}
```

Read the **Unchecked proposal** diff. **Check Proposal** runs the edited code on a copy. Inspect it first. Qwain has no sandbox. The checked diff shows that all 13 examples passed, including the orders the agent never saw. Keep the diff open for the next step. A change to either module can invalidate the preview. If you cancel the recheck after Apply, the edit stays in the buffer until you undo it.

If a review already contains a proposal, the editor opens the unchecked diff directly. It ignores `candidate.qw` and verifies the expression against your buffers. If the built-in search finds no match, choose **Try a proposal…** to paste JSON without creating any files.

**Review inputs** means the result path changed in a way worth checking, or the edited recording exceeded its limit. For example, a function with only `8 => 8` could return 8 for every input. Both interpreters would agree. If the input disappears from the result path, try a second example before applying the edit.

## Ask the shop about a packing rule

Choose **Compare Fixes… → Paste a proposal…**. Try a second rule for the same failing order.

```json
{"target":"packing.qw:e1","replace":"if count in 0..capacity: count else: (count - 1) // capacity + 1"}
```

Read the diff and choose **Check Proposal**. Both rules pass. The question comes from the caller in `order.qw`.

```text
quote(2, 7) => ?
```

Two items fit in a single box at $4. Choose **Answer Question…** and enter `4`. Review the formula in `packing.qw` and the new example in `order.qw`. **Apply Fix** changes both buffers and checks 14 examples. One Undo restores both.

The new example stays in the caller. In this project `qwain project . --agent` exports only `packing.qw`. Keep the review, question and combined diff private.

## Compare two calls

Open `examples/why-xor/xor.qw` from the editor kit. Click **Why?** above the first example in `predict`. Choose **Compare…**, then the last example of the same function. The inputs are still 1 and 1. The weights changed, and the answer went from 1 to 0.

Select **Try only a**, then **Try only b**. Each button runs the first call with one input from the second. Changing just `a` leaves the class at 1. Changing just `b` flips it to 0. Trials are available for pure functions with fully supplied integer or Boolean arguments and at least two changed inputs. Methods, strings, collections and omitted defaults stay available for comparison without trials.

**Summary** links the result to the decisions behind it. For long calls, the result and the last few steps that led to it appear first. Select an event number to jump straight to that step in **Trace**. **Layers** groups named values by dependency. **Trace** shows all recorded events. Long views show 100 events or values per page. Choose **Last** to see how a loop ended. A numbered link opens the page containing that event. **Only show the result path** filters the whole trace.

Switching pages and tabs reuses the recording. **Qwain: Compare Two Calls…** starts a fresh comparison from the current buffers. Editing a source closes the old panel.

## Check a list edit

Open `examples/list-values.qw` and run the examples in `repeated` and `update`. In `repeated`, both rows start as `[1, 2]`. Writing `m[0][1] = 8` changes the first row. The second row and the saved copy still contain 2.

In `update`, compare `update(1)` with `update(2)`. The first call finds a row to edit. The second takes the `else` branch and returns the original matrix. Put the cursor on `row` in `row[0] = 7` and use **Go to Definition** to find the `edit` that selected it.

## Test one line before reading a file

Open `examples/stream.qw`. Run the two examples in `add`. The line `"2"` brings the total to 42. The line `"two"` returns an error. Neither example reads a file.

Open `examples/packet.qw` and hover over `read_bytes`, `create_bytes` or `save_bytes` to see the file grants. [Run the example in a terminal](https://github.com/Qwain-Language/qwain/blob/v0.1.0-preview.14/docs/quickstart.md#read-and-write-a-binary-file) to extract a binary payload.

In `main`, put the cursor on `add` inside `runtime.files.fold_lines` and use **Go to Definition**. Hover over `fold_lines` and `create` to see which effects they require. To read the sample amounts and create `sum.txt`, follow [Read one line at a time](https://github.com/Qwain-Language/qwain/blob/v0.1.0-preview.14/docs/quickstart.md#read-one-line-at-a-time) in the terminal.

## Follow a field

Open `examples/records.qw` from the editor bundle. In `debut`, hover over `..person`. The player inherits two fields, joins the team passed to the function and starts with zero points.

```text
Player
  name  ← person.name
  age   ← person.age
  team  ← team
  score ← 0
```

Delete the plus in `+score: 0`. Open **Quick Fix** on `score` and preview the addition. Core checked the revised document without running the examples. If the person already has a score, the editor reports a conflict and leaves the choice of score to you.

Now put the cursor on `team` in `+team`. **Go to Definition** takes you to the parameter. Rename it to `club` with **F2**. The constructor now reads `+team: club`. The public field is still called `team`.

In single-file mode, **Find All References** and **Rename Symbol** stay within the open document. Rename requires a fully typed document and an unambiguous local, private function or private function parameter. The extension asks Core to check the edited text before it returns any changes. Rename can be unavailable for shadowed names, named arguments or methods.

Open `examples/total.qw` and hover over `total`. The declaration names one integer, while a call takes a list of integers. Run the three examples to see how the aggregate handles an empty list and negative values.

## Trace a change across files

Open the editor kit’s `examples/league` directory as a trusted workspace folder. [Connect the matching CLI](#connect-the-cli). The saved `qwain.toml` at the folder root lists two programs and their shared modules.

1. Open `main.qw`. Leave the two imported files closed.
2. Follow `current` to its definition. In that function, hover over `qualifies` to see its signature and source. **Find All References** includes the import and calls in the other file.
3. On `qualifies` run **Qwain: Show Project Impact**. Choose **Change default for passing**. The previous round passes its own threshold, so it drops out of the list.
4. In `rules.qw` change 70 to 75 in the signature. Leave the file unsaved. Run the first example in `invitation` and use **Why?** to follow the failing condition into `rules.qw`. Undo the change and run it again.

Choose **Qwain: Select Project Entry…** to switch between `default` and `history`. The local CLI reads the selected entry and all declared modules. Unsaved application buffers take precedence until you close them. Save changes to the manifest to reload the file list. Changes to closed modules also refresh the index. The extension uses the full local project, including files outside `agent.read`.

For a project with `[dependencies]`, run `qwain deps restore` in the project folder. The CLI verifies the installed modules against `qwain.lock`. If you move a package out of `vendor`, the editor reports the missing dependency. Put it back or run `qwain deps restore` to resume analysis. A changed file or an unsaved edit in a pinned module blocks analysis until it matches the locked version. The extension never restores packages on its own.

To compare two versions, open `examples/postage` as a trusted folder with the matching CLI and extension. Run `qwain deps restore` in that folder first. Save the project files and the proposed library before you begin.

1. Choose **Qwain: Review Dependency Update…**. Select `packages/capped`, enter `0.3.0` and try `checkout(0..121)`.
2. Read the list of changed files and possible callers. **Run Comparison** runs the examples and then calls the shop in both versions. Continue only if you trust both.
3. At `checkout(100) => ?` enter the text you want on a $100 receipt, without quotes. The editor shows the new example and both test counts.
4. Choose **Save Review Copy…** and name a new private folder. **Open Example** opens the matching copy. If neither version passes, use **Copy Example** to keep the requirement instead.

The original files stay in place. If a saved input changes while you decide, start the comparison again. An unanswered question, a partial search or agreement throughout the range leaves the project untouched.

Choose **Qwain: Return to Single Files** to leave project mode. To work without a manifest, open the relevant files and choose **Qwain: Use Active File as Project Entry** on the entry file. This manual mode uses only open buffers under its directory. Closing an imported file removes it from the next analysis.

Rename stays local and rechecks the project. Public declarations and cross-file rename are unavailable in project mode. **Run all examples** runs the current file. For the whole project choose **Qwain: Run Project Examples**. Run it once before changing the threshold, then again with your unsaved edit. Four examples run again and three keep their previous passing results. Pick a failure from the list to visit its source. Use `qwain project --test` for a fresh check of the saved project.

For a cross-file repair, restore the default to 70 and change `>= passing` to `> passing` in `cup/rules.qw`. Run the first example in `invitation` and choose **Preview fix…**. The diff opens on the imported comparison. Applying the change checks all seven examples again, including earlier passes.

The extension keeps separate local CLI processes for project analysis and explicit test runs. A session closes after two minutes of inactivity. Cancelling an active request discards its process. The next request starts from the complete current set of sources.

## Trace a rejected order

Open `examples/orders/pick.qw` from the editor kit. Use **Go to Definition** on `Orders` in `Orders.from_json(text)` to see the schema. Run the example that expects `json.missing`. The order has an ID, but the file says nothing about payment. Qwain asks for the missing field before the program can count the order.

In `examples/orders/ship.qw`, hover over `save` to see the required permission. Running the examples never opens the shipment journal. To save an order from the CLI, follow [the journal walkthrough](https://github.com/Qwain-Language/qwain/blob/main/docs/json.md#ship-an-order-once).

## Connect the CLI

Editor kits include a matching CLI. From the unpacked folder run `.\qwain.exe install --vscode` in PowerShell or `./qwain install --vscode` on Linux. Open a `.qw` file in a trusted folder, click **Use installed Qwain…** above the first line and check the path before you accept. The extension stores your choice in your user settings.

**For a standalone VSIX**, choose the executable yourself.

1. Install the local `qwain-vscode-0.18.0.vsix` through **Extensions: Install from VSIX…**.
2. Use the Qwain executable from the same editor kit. If building from source, run `cargo build --release --frozen --bin qwain` at the repository root. The executable is `target/release/qwain` (`qwain.exe` on Windows).
3. In a trusted workspace, run **Qwain: Select CLI…** and select that executable. Selecting a file runs it to check compatibility. Choose only a binary you trust. To disconnect, clear `qwain.cliPath` in user settings.

The extension ignores workspace overrides for the executable. It sends the current text to that local process over standard input, including unsaved edits. Typing triggers analysis after a short pause. Core can check a missing `+` during that analysis. Running examples, tracing calls and searching for changes that pass examples each require a command. The extension never invokes the program entry point. Keep untrusted projects in Restricted Mode to disable the CLI. It creates no temporary copies of the source on disk.

The preview accepts up to 32 UTF-8 documents of 64 KiB each in project mode. Single-file mode supports built-in standard modules. Type hints cover function signatures and unambiguous local names where Core can lower the function. Repair accepts up to 256 examples and 64 contributing targets. Search tries up to 24 edits. A failed search leaves the document alone.

Why can [record up to 8,192 events](https://github.com/Qwain-Language/qwain/blob/v0.1.0-preview.14/docs/why.md#why-did-recording-stop) per call. The editor accepts up to 4 MiB for one recording or 8 MiB for a comparison. If a call exceeds a limit, run its example separately and try inspecting a helper function.

`limit.memory` means the cumulative cost of values reached the execution budget. Repeated copies can use up this budget even if the program holds little data at once. For a program with `main`, use `qwain run FILE --budget` in the terminal to see the counters.

## Write code without a CLI

Highlighting, comments, indentation and snippets work in Restricted Mode. Type `fn` and select **Function with examples**. Press Tab to move between fields. As you rename `value`, the snippet updates the return line too.

Use `main` for a runnable program, `examples` for a test case, `type` for a record and `agg` for an aggregate. With the CLI connected, choose **Run Examples**. To check a user aggregate in both interpreters, run `qwain test examples/total.qw --typed` from the kit root.

Type `edit` for a list update with a missing-index example. In a new file, type `fold_lines` for a complete program that reads integer amounts from `amounts.txt` and writes their sum to a new file.

New files use tabs with a width of four columns. VS Code detects indentation in existing files. **Toggle Line Comment** uses `#`. In Qwain, `//` is integer division.

## Build from source

Use Node.js 22 or later and the `vsce` command from `@vscode/vsce`. Run these commands in `editors/vscode`.

```sh
npm ci --ignore-scripts
npm test
npm run package -- --out qwain-vscode-0.18.0.vsix
```

Set `QWAIN_BIN` to the absolute path of a matching executable to run the CLI integration tests. The two npm packages in the lockfile are test dependencies. The VSIX contains the extension's JavaScript and no bundled compiler.

The optional extension-host test in `test/host.cjs` changes the test profile's CLI setting. Run it with an isolated user data directory, an empty extensions directory and a fresh log path in `QWAIN_TEST_LOG`. It checks an unsaved document, the Why panel, both diff decisions, undo and rejection of an outdated edit. It also checks cross-file navigation and an unsaved change to a dependency.
