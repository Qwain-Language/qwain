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
2. Click **Why?** above `50 => 0`. The panel shows that `50 > 50` evaluated to `false`. Click a line number to visit the condition or the return statement. Follow a numbered link to see which earlier value or branch shaped a step.
3. Click **Preview fix…**. The diff changes `>` to `>=`. Core tried this edit on a copy and checked all three examples in both interpreters. Other inputs can still reveal a mistake.
4. Use **Apply Fix** (the check mark) in the diff toolbar or close the diff to discard it. Applying changes the buffer. You can undo it, run the examples again and save when ready. Editing the original invalidates the preview.

**Qwain: Why?** in the Command Palette follows the example under the cursor. Elsewhere you can choose an example or type a call such as `shipping(51)`. A call without an example shows what happened without declaring the result correct.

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

**Find All References** and **Rename Symbol** work within the open document. Rename requires a fully typed document and an unambiguous local, private function or private function parameter. The extension asks Core to check the edited text before it returns any changes. Rename can be unavailable for shadowed names, named arguments or methods.

## Connect the CLI

1. Install the local `qwain-vscode-0.3.0.vsix` through **Extensions: Install from VSIX…**.
2. Use the Qwain executable from the same build. If building from source, run `cargo build --release --frozen --bin qwain` at the repository root. The executable is `target/release/qwain` (`qwain.exe` on Windows). The public preview.2 CLI lacks the editor protocol.
3. In a trusted workspace, run **Qwain: Select CLI…** and select that executable. Selecting a file runs it to check compatibility. Choose only a binary you trust. To disconnect, clear `qwain.cliPath` in user settings.

The extension ignores workspace overrides for the executable. It sends the current text to that local process over standard input, including unsaved edits. Typing triggers analysis after a short pause. Core can check a missing `+` during that analysis. Running examples, tracing calls and searching for changes that pass examples each require a command. The extension never invokes the program entry point or requests access to user files. It creates no temporary copies of the source on disk.

The preview handles one UTF-8 document up to 64 KiB with built-in standard modules. Imports from other project files require the regular CLI. Type hints cover function signatures and unambiguous local names where Core can lower the function. Graphs are limited to 128 events. Fix search considers at most 64 examples and 24 trials. A failed search leaves the document alone.

## Write code without a CLI

Highlighting, comments, indentation and snippets work in Restricted Mode. Type `fn` and select **Function with examples**. Press Tab to move between fields. As you rename `value`, the snippet updates the return line too.

Use `main` for a runnable program, `examples` for a test case, `type` for a record and `agg` for an aggregate. Run aggregate examples with **Run Examples**. The typed interpreter doesn't support user aggregates yet.

New files use tabs with a width of four columns. VS Code detects indentation in existing files. **Toggle Line Comment** uses `#`. In Qwain, `//` is integer division.

## Build from source

Use Node.js 22 or later and the `vsce` command from `@vscode/vsce`. Run these commands in `editors/vscode`.

```sh
npm ci
npm test
npm run package -- --out qwain-vscode-0.3.0.vsix
```

Set `QWAIN_BIN` to the absolute path of a matching executable to run the CLI integration tests. The two npm packages in the lockfile are test dependencies. The VSIX contains the extension's JavaScript and no bundled compiler.

The optional extension-host test in `test/host.cjs` changes the test profile's CLI setting. Run it with an isolated user data directory, an empty extensions directory and a fresh log path in `QWAIN_TEST_LOG`. It checks an unsaved document, the Why panel, both diff decisions, undo and rejection of an outdated edit.
