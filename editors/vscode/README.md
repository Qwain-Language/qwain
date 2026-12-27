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
4. Use **Apply Fix** (the check mark) in the diff toolbar or close the diff to discard it. Applying changes the buffer. You can undo it, run the examples again and save when ready. Editing the original invalidates the preview.

**Qwain: Why?** in the Command Palette follows the example under the cursor. Elsewhere you can choose an example or type a call such as `shipping(51)`. A call without an example shows what happened without declaring the result correct.

## Compare two calls

Open `examples/why-xor/xor.qw` from the preview.7 kit. Click **Why?** above the first example in `predict`. Choose **Compare…**, then the last example of the same function. The inputs are still 1 and 1. The weights changed, and the answer went from 1 to 0.

Select **Try only a**, then **Try only b**. Each button runs the first call with one input from the second. Changing just `a` leaves the class at 1. Changing just `b` flips it to 0. Trials are available for pure functions with fully supplied integer or Boolean arguments and at least two changed inputs. Methods, strings, collections and omitted defaults stay available for comparison without trials.

**Summary** links the result to the decisions behind it. **Layers** groups named values by dependency. **Trace** shows all recorded events. Long views show 100 events or values per page. Choose **Last** to see how a loop ended. A numbered link opens the page containing that event. **Only show the result path** filters the whole trace.

Switching pages and tabs reuses the recording. **Qwain: Compare Two Calls…** starts a fresh comparison from the current buffers. Editing a source closes the old panel.

## Check a list edit

Open `examples/list-values.qw` and run the examples in `repeated` and `update`. In `repeated`, both rows start as `[1, 2]`. Writing `m[0][1] = 8` changes the first row. The second row and the saved copy still contain 2.

In `update`, compare `update(1)` with `update(2)`. The first call finds a row to edit. The second takes the `else` branch and returns the original matrix. Put the cursor on `row` in `row[0] = 7` and use **Go to Definition** to find the `edit` that selected it.

## Test one line before reading a file

Open `examples/stream.qw`. Run the two examples in `add`. The line `"2"` brings the total to 42. The line `"two"` returns an error. Neither example reads a file.

In `main`, put the cursor on `add` inside `runtime.files.fold_lines` and use **Go to Definition**. Hover over `fold_lines` and `create` to see which effects they require. To read the sample amounts and create `sum.txt`, follow [Read one line at a time](https://github.com/Qwain-Language/qwain/blob/v0.1.0-preview.7/docs/quickstart.md#read-one-line-at-a-time) in the terminal.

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

Choose **Qwain: Select Project Entry…** to switch between `default` and `history`. The local CLI reads the selected entry and all declared modules. Unsaved source buffers take precedence until you close them. Save changes to the manifest to reload the file list. Changes to closed modules also refresh the index. The extension uses the full local project, including files outside `agent.read`.

Choose **Qwain: Return to Single Files** to leave project mode. To work without a manifest, open the relevant files and choose **Qwain: Use Active File as Project Entry** on the entry file. This manual mode uses only open buffers under its directory. Closing an imported file removes it from the next analysis.

Rename stays local and rechecks the project. Public declarations, cross-file rename and automatic fix previews are unavailable in project mode. **Run all examples** runs the current file. For the whole project choose **Qwain: Run Project Examples**. Run it once before changing the threshold, then again with your unsaved edit. Four examples run again and three keep their previous passing results. Pick a failure from the list to visit its source. Use `qwain project --test` for a fresh check of the saved project.

The extension keeps separate local CLI processes for project analysis and explicit test runs. A session closes after two minutes of inactivity. Cancelling an active request discards its process. The next request starts from the complete current set of sources.

## Connect the CLI

**Preview.7 editor kits** include a matching CLI. From the unpacked folder run `.\qwain.exe install --vscode` in PowerShell or `./qwain install --vscode` on Linux. Open a `.qw` file in a trusted folder, click **Use installed Qwain…** above the first line and check the path before you accept. The extension stores your choice in your user settings.

**For a standalone VSIX**, choose the executable yourself.

1. Install the local `qwain-vscode-0.7.0.vsix` through **Extensions: Install from VSIX…**.
2. Use the Qwain executable from the same preview.7 editor kit. If building from source, run `cargo build --release --frozen --bin qwain` at the repository root. The executable is `target/release/qwain` (`qwain.exe` on Windows).
3. In a trusted workspace, run **Qwain: Select CLI…** and select that executable. Selecting a file runs it to check compatibility. Choose only a binary you trust. To disconnect, clear `qwain.cliPath` in user settings.

The extension ignores workspace overrides for the executable. It sends the current text to that local process over standard input, including unsaved edits. Typing triggers analysis after a short pause. Core can check a missing `+` during that analysis. Running examples, tracing calls and searching for changes that pass examples each require a command. The extension never invokes the program entry point. Keep untrusted projects in Restricted Mode to disable the CLI. It creates no temporary copies of the source on disk.

The preview accepts up to 32 UTF-8 documents of 64 KiB each in project mode. Single-file mode supports built-in standard modules. Type hints cover function signatures and unambiguous local names where Core can lower the function. Fix search considers at most 64 examples and 24 trials. A failed search leaves the document alone.

Why can [record up to 8,192 events](https://github.com/Qwain-Language/qwain/blob/v0.1.0-preview.7/docs/why.md#why-did-recording-stop) per call. The editor accepts up to 4 MiB for one recording or 8 MiB for a comparison. If a call exceeds a limit, run its example separately and try inspecting a helper function.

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
npm run package -- --out qwain-vscode-0.7.0.vsix
```

Set `QWAIN_BIN` to the absolute path of a matching executable to run the CLI integration tests. The two npm packages in the lockfile are test dependencies. The VSIX contains the extension's JavaScript and no bundled compiler.

The optional extension-host test in `test/host.cjs` changes the test profile's CLI setting. Run it with an isolated user data directory, an empty extensions directory and a fresh log path in `QWAIN_TEST_LOG`. It checks an unsaved document, the Why panel, both diff decisions, undo and rejection of an outdated edit. It also checks cross-file navigation and an unsaved change to a dependency.
