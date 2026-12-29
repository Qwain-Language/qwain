# Your first Qwain program

How much should shipping cost on a $50 order? A one-character edit can change the answer and still pass every example. Try the edit with `qwain demo`, then write a program of your own.

The demo and your program run offline. All you need is the Qwain executable.

## Get the CLI

If you already have `qwain` on your path, skip to [the shipping example](#who-pays-for-shipping).

The [Qwain downloads](https://github.com/Qwain-Language/qwain/releases) include a standalone CLI and an editor kit for each platform. The kit includes the same CLI plus the VS Code extension and a language server. Unpack one ZIP on Windows or one tarball on Linux into an empty directory.

**Upgrading from preview.7?** Rerun any typed code that built a dictionary in a parameter's default expression. In preview.7 the loop variable could take a parameter's place. A call could read the wrong argument and still exit successfully. Preview.8 reserves each parameter's place before compiling its default.

To try Qwain without installing anything, open a terminal in the unpacked directory. Run `.\qwain.exe demo` on Windows or `./qwain demo` on Linux. For a permanent setup, [install the CLI](#install-a-local-build). To check the exact source revision, see `SOURCE_COMMIT` in the CLI archive or `build.json` in the kit.

### Build from source

Run `cargo build --release --frozen --bin qwain` in the repository root. Add the build directory to your path for the current terminal session.

PowerShell

```powershell
$env:Path = "$(Resolve-Path .\target\release);$env:Path"
```

Linux

```sh
export PATH="$PWD/target/release:$PATH"
```

Run `qwain --version` to check your setup.

Run trusted programs locally. To pass an argument without granting file access, write `qwain run FILE -- ARG`. The shorthand `qwain run FILE PATH` also grants read access to that path.

## Install a local build

Choose one command to run from the unpacked directory. To install both tools, use the editor kit and make sure the VS Code `code` command is available. If you're upgrading, move your existing Qwain executable aside first. The installer will leave a different binary untouched.

| Platform | CLI only | CLI and VS Code |
| --- | --- | --- |
| Windows PowerShell | `.\qwain.exe install` | `.\qwain.exe install --vscode` |
| Linux | `./qwain install` | `./qwain install --vscode` |

Windows installs `qwain.exe` in `%LOCALAPPDATA%\Qwain\bin` and appends the folder to your user Path. Use `--no-path` to skip that change. Open a new terminal. If your Windows account uses an expandable Path, you may need to sign out and back in. On Linux, add `$HOME/.local/bin` to your PATH if needed. Run `qwain --version` and `qwain demo`.

Open `examples/shop/boundary.qw` in a trusted VS Code window. Select **Use installed Qwain…** and confirm the executable path. If you already selected a CLI from an older kit, run **Qwain: Select CLI…** to switch to the new executable. The file has one failing example. Click **Run all examples**, then **Why?** to see how the order at $50 took the paid shipping branch.

For a portable setup, use **Extensions: Install from VSIX…** to select `qwain-vscode-0.16.0.vsix` and then **Qwain: Select CLI…** to select the executable in the same folder.

After `install --vscode`, look for `VS Code reports Qwain 0.16.0.` The installer checks the profile that the `code` command uses. If it reports another version or cannot confirm the installation, the CLI stays installed and the command exits with an error. Check the version in the Extensions view of the profile you use and reload any open windows.

**Rolling back to preview.15?** Move the new executable aside and restore the old one. From the unpacked preview.15 editor kit, run `code --install-extension qwain-vscode-0.15.0.vsix --force` to replace the extension. Run `code --list-extensions --show-versions` and look for `qwain-language.qwain@0.15.0`. Reload VS Code and select the restored CLI.

To remove Qwain, uninstall the extension, clear `qwain.cliPath` and remove the installed executable. On Windows remove the Qwain directory from your user Path if the installer added it.

## Which command should I use?

For everyday work, start with `qwain run` and `qwain test`. Run only code you trust, including edits from agents. The CLI has execution limits and file permissions but no sandbox.

| Goal | Command | What it does |
| --- | --- | --- |
| Check a file without running its examples or entry point | `qwain check FILE` | Parses declarations and checks names and supported rules. |
| Can one function accept what another promises? | `qwain contracts FILE PRODUCER CONSUMER` | [Compare their declarations](repair.md#can-this-factory-fill-the-order) even before writing their bodies. |
| Find conflicting requirements in one script | `qwain check FILE --json` | Checks [example properties](repair.md#can-two-passing-examples-contradict-each-other) without running code. |
| Find counterexamples | `qwain audit .` | [Probe contracts and example properties](repair.md#find-a-counterexample-to-a-rule) in both interpreters. |
| Run a program | `qwain run FILE` | Runs `main` in the source interpreter. |
| Check examples | `qwain test FILE` | Runs the examples against their expected results in the source interpreter. |
| Cross-check examples | `qwain test FILE --typed` | Compares both interpreters, including the receiver after a method call. |
| Check an answer before changing code | `qwain gaps FILE FUNCTION --ask INPUT` | [Keep a new example](repair.md#keep-the-example-while-you-review-a-fix) with `--out NEW_DIR`. |
| Find an input the examples missed | `qwain gaps FILE FUNCTION` | Probes one trusted function and [asks for the expected result](repair.md#which-examples-are-missing). |
| Run the typed plan alone | `qwain run FILE --typed` | Checks reachable code and runs `main` once. An unsupported construct can stop the run before the first instruction. |

Both modes check conversions and string templates before running your code. For example, `[true] -> int` now fails at `qwain check`, even in a branch that no example visits. The same check runs before `main` can open a file.

Both `run` and `host` start `main` once. With `--typed`, Qwain builds a plan for every reachable function before the program can read a file or send a message. If the plan fails or the program stops with an error, Qwain never retries it in source mode.

If `test --typed` reports `typed.disagreement`, the interpreters produced different outcomes. Keep the smallest example that shows the difference and report the CLI version.

Upgrading? Check the changes since [preview.11](#moving-a-program-from-preview11), [preview.10](#moving-a-program-from-preview10), [preview.9](#moving-a-program-from-preview9) or [preview.8](#moving-a-program-from-preview8).

## Who pays for shipping?

Run this in a directory where `review` doesn't exist yet.

```sh
qwain demo --out review
```

The store charges $5 on a $35 order and ships an $80 order for free. Qwain changes one condition and runs both versions against those two examples.

```diff
- total >= 50
+ total > 50
```

Both versions pass. Qwain finds an order where they disagree and asks you to supply the missing example.

```text
shipping(50) => ?
Shipping fee in whole dollars (q to quit): 0
```

Enter `0` for free shipping. Qwain adds your answer to the examples and checks both versions again.

```text
New example: 50 => 0
The original rule matches your answer.
3/3 examples passed
```

Open `review/candidate.qw` to see the new example next to the rule it protects. You can run all three examples again or follow the call that decided the fee.

```sh
qwain test review/candidate.qw --typed
qwain why review/candidate.qw 'shipping(50)'
```

Look for `50 >= 50 => true` in the trace. That comparison takes the branch that returns zero.

Try `qwain demo` without `--out` to explore other answers in memory. Enter `5` and the proposed rule wins. Enter `3` and both rules fail. In that case the command exits with status 1. If you requested an output directory, it contains `requirements.qw` with the failing example. Enter `q` to cancel without writing anything.

What if the shipping rule lives in a library? In the [shop project](dependencies.md#what-if-both-versions-pass), both versions pass four examples. Ask Qwain to compare orders up to $120 and decide which library to keep in a separate copy.

## What can the search miss?

With `shipping`, Qwain can try the literal `50` in the condition. Now imagine the only example is `0 => 0` and the two versions differ inside `if n * n == 49:`. The search tries nearby integers and the literal `49`. It can miss both `7` and `-7`.

Qwain also reads comparisons returned directly, such as `return x + y >= 33`. For functions with two bounded integer inputs, it can vary both together. The search considers up to 256 probes. `behavior.no_witness` means it found no distinguishing input in that search. The versions can still disagree. Add an example at `7` and test each version directly.

## Create a program

```sh
qwain new hello
cd hello
qwain run
qwain test
```

The program prints `Hello, Qwain!`. The test reports `1/1 examples passed`. Both come from a single file, `main.qw`.

```qwain
fn greeting(name: str) -> str:
	examples:
		"Qwain" => "Hello, Qwain!"

	return "Hello, {name}!"

fn main() -> Result[Unit, IoError] uses [console.write]:
	let message = greeting("Qwain")
	return runtime.out.write("{message}\n")
```

Indent each level with one tab or four spaces. Keep one style throughout the file. The parser accepts up to 32 indentation levels. The VS Code extension uses tabs in new files.

The arrow in `fn greeting(name: str) -> str:` declares the result type. Inside an expression, `42 -> str` converts the number to text. A trailing arrow on an addition applies to its terms, so `1 + 2 -> str` yields `"12"` and `(1 + 2) -> str` yields `"3"`.

Change `greeting("Qwain")` in `main` to `greeting("Ada")` and run the program again. You'll see `Hello, Ada!`. The example still passes because it calls `greeting` with its own input. Now change the greeting itself and run `qwain test` to see the difference.

`qwain new` only creates a fresh directory. In your current directory, `run`, `check`, `test` and `why` look for `main.qw` or `main.qwain`. If both exist, choose one explicitly, for example `qwain run main.qwain`. Use `qwain --help` for the command list or `qwain help run` for one command.

## Can we ship ten bottles at 20 °C?

```sh
qwain test examples/shop/supply.qw --typed
qwain contracts examples/shop/supply.qw ambient from_warehouse
```

The order allows milk or juice. At this temperature the rules leave one possibility, `Order(Juice, 10, 20, Warehouse)`. [Follow the rules for each sender](repair.md#which-orders-can-we-ship) or try `chilled` in place of `ambient` to see two possible orders.

## Trace a wrong answer

What happens if checkout still charges $5 after you promised free shipping on a $50 order? [Follow the failed example](why.md) from the comparison to the return value. The CLI archive includes both versions of the rule.

## Add up a list

In [total.qw](../examples/total.qw), `total` takes a list. Inside `each`, `value` is one integer from that list. An empty list skips the loop, leaving `sum` at zero.

```qwain
agg total(value: int) -> int:
	var sum = 0
	each:
		sum = sum + value
	return sum
```

From the repository root or the extracted archive, run `qwain run examples/total.qw --typed`. The program adds the integers from 1 through 9 and prints `45`. Use `qwain test examples/total.qw --typed` to compare the two interpreters. You can also import a `pub agg` from a project module.

## Work with bytes

The text `"Qé"` takes three bytes in UTF-8. What happens when you keep the first two?

```qwain
let data = "Qé".bytes()        # 51 c3 a9
let prefix = data[0..2]
let hex = prefix.to_hex()      # "51c3"
let text = prefix.to_utf8()    # Err("Invalid UTF-8")
```

Try `qwain test examples/bytes.qw --typed` and `qwain run examples/bytes.qw`. The [example](../examples/bytes.qw) also reads a packet that contains both zero and 255.

A `Bytes` value holds up to 65,536 immutable bytes. Its `.len()`, indices and ranges count bytes. Indexing and iteration yield integers from 0 through 255. Slices share storage with the original. Use `data.get(i)` or `data.get(start..end)` to receive `None` if an index or endpoint falls outside the buffer.

`Bytes.from_hex("00FF")` and `Bytes.from_list([0, 255])` both return `Ok` with the same two bytes. Hex input takes pairs of digits in either case, without spaces or a prefix. Invalid digits, an odd digit count and out-of-range integers return `Err`. Exceeding the size limit stops execution with `limit.collection`. Choose `.to_hex()` for lowercase hex or `.to_utf8()` for checked text before using a value in a string or JSON.

## Receive a signed message

A [trusted parent process](host.md) can supply a channel and an ML-DSA-65 verifier to [a Qwain program](../examples/signed.qw). This optional example uses Node.js. Ordinary `run` does not grant channel or verification access.

To try a real connection on loopback, [send one signed batch over TLS](host.md#send-a-batch-over-tls). The trusted parent chooses the peer and opens the socket. For a signed message larger than one frame, [commit a block in chunks](host.md#commit-one-signed-block). That exercise also retries a delivery after losing the receipt.

## Read and write a binary file

The [packet example](../examples/packet.qw) writes a six-byte sample. Its first two bytes spell `QW`. The remaining four include a zero, an invalid UTF-8 byte and a CRLF line ending.

Run these commands from the archive root with a fresh `demo` directory name and no existing `payload.bin`.

```sh
qwain test examples/packet.qw --typed
qwain run examples/packet.qw --out demo
qwain run examples/packet.qw --allow-read demo/packet.bin --allow-save payload.bin -- demo/packet.bin
```

The last command leaves `00 ff 0d 0a` in `payload.bin`. It reads the path after `--` as a program argument. The separate `--allow-read` grants permission to open that exact path. Omit the grant and the call returns `Err("effect.read_denied")`.

| Call in `main` | Effect | Permission and timing |
| --- | --- | --- |
| `runtime.files.read_bytes(path)` | `files.read` | Requires `--allow-read PATH`. Returns `Result[Bytes, IoError]`. A file larger than 65,536 bytes stops execution with `limit.input`. |
| `runtime.files.create_bytes(name, data)` | `files.create` | Creates a new file under `--out NEW_DIR` immediately. A later error leaves the checkpoint in place. |
| `runtime.files.save_bytes(path, data)` | `files.save` | Publishes to `--allow-save PATH` after a successful run. Read an existing destination in full before saving. Qwain checks its bytes again before replacement. |

Both writers take a `Bytes` value and return `Result[Unit, IoError]`. Text and binary writes share a limit of 128 files and 4 MiB per run, including at most one deferred save. Use a trusted directory. [Save one file](json.md#save-one-file) explains how concurrent changes and failed writes are handled.

## Read JSON

The [picking list](json.md) checks an array of orders against the record types in the program. Try the same rules on a file with one order per line. When a quantity is out of range, Qwain reports the line, the item index and the field.

## Read a binary file in chunks

A 65,537-byte file is too large for one `Bytes` value. Count its bytes in two calls to a reducer. Save this as `size.qw`.

```qwain
fn count_bytes(total: int, chunk: Bytes) -> Result[int, IoError]:
	return Ok(total + chunk.len())

fn main() -> Result[Unit, IoError] uses [files.read, console.write]:
	let path = runtime.args.get(0) else return Err("Expected a file")
	let size = runtime.files.fold_bytes(path, 0, count_bytes) else return
	return runtime.out.write("{size}\n")
```

Run `qwain run size.qw --typed --budget --allow-read data.bin -- data.bin` with your own input. For 65,537 bytes the reducer sees 65,536 bytes and then one byte. Short system reads do not end a chunk. Empty input returns the seed. EOF never calls the reducer with an empty value. A read error discards the partial chunk and returns an error with the chunk number. Bytes read before the error still count against the input limit.

A chunk boundary can split a frame. [The journal reader](../examples/chunks.qw) carries the number of bytes still needed. Each frame has a four-byte big-endian length and up to 614,400 payload bytes. This example checks lengths and skips payloads. At EOF it distinguishes a complete journal from a truncated header or payload. Try `qwain test examples/chunks.qw --typed`.

The same [stream limits](#read-one-line-at-a-time) apply to both folds. The budget reports the combined input size as `stream_input_bytes` when nonzero. Each chunk counts as one row. `fold_bytes` never authorizes replacement of the input file. For a complete snapshot up to 65,536 bytes use `read_bytes`.

## Read one line at a time

The [payments example](../examples/stream.qw) reads [three amounts](../examples/amounts.txt). Run it from the root of either archive or the repository. Choose a directory name that doesn't exist yet.

```sh
qwain run examples/stream.qw --typed --allow-read examples/amounts.txt --out payments
```

The program prints `42` and creates `payments/sum.txt`. It reads the three amounts in order, starting at zero. Only the running total passes from one row to the next.

```qwain
let total = runtime.files.fold_lines("examples/amounts.txt", 0, add) else return
let saved = runtime.files.create("sum.txt", "{total}\n") else return
```

Try changing the second line to `two` and running again with a different output directory. The first `Err` stops the fold at `line 2 Expected an integer`. The program returns before creating a file. An empty input returns the initial value.

The last argument names a function. It takes the current state and a UTF-8 line without its LF or CRLF and returns `Result[State, IoError]` or `Result[State, str]`. It has no access to the caller's files or console. Declare `files.read` in `main` and repeat `--allow-read PATH` for each input. Put program arguments after `--`. For a filename starting with `--`, use a path such as `./--sample` in the grant.

Writing checkpoints requires `files.create` and `--out NEW_DIR`. Choose a trusted parent directory on a filesystem that supports hard links. For example, on Windows you can read from an exFAT drive and write to an NTFS directory with `--out "$env:LOCALAPPDATA\qwain-payments"` in PowerShell.

The CLI creates the directory on the first write and keeps it open until the run ends. You need permission to read and write that directory. Keep its parent path stable throughout the run. The CLI accepts simple filenames only and refuses overwrites.

Each completed file survives a later error. Killing the process during a write can leave a temporary `.qwain-partial` file. To resume, grant read access to a completed checkpoint and choose a fresh `--out` directory.

To [save a single file when the whole run succeeds](json.md#save-one-file), use `files.save` with `--allow-save PATH`. Updating an existing file also requires `--allow-read PATH` and a successful `read_text` or `read_bytes` of that exact path.

Across all folds, one run can attempt 128 opens and read up to 65,536 lines and chunks combined or 64 MiB, whichever comes first. Each line can hold 64 KiB of UTF-8 text. Line endings count towards the total. Qwain budgets up to 4 MiB for the carried value, including its nested values.

Each row gets up to two million steps and 64 MiB of cumulative value charges. All rows together share a budget of one billion steps and 64 GiB of charges. These counters add up the sizes of values as Qwain evaluates them. Peak memory use can be much lower. Writes share a limit of 128 attempts and 4 MiB in total, with at most 1 MiB per string.

Both `text = text + part` and `text = "{text}{part}"` can reuse the existing string buffer. See [what an append costs](benchmarks.md#what-does-an-append-cost) for the exact rule and a runnable example.

## Inspect a list update

With `let scores = [8, 5, 3]`, `scores[1]` gives `5` and `scores[1..2]` gives `[5]`. If the position might be missing, use `scores.get(9) else 0`. A string such as `"1"` is an invalid index in both forms. `qwain check` catches it even in a branch the examples skip.

All items in a list share one type. In `[8, [false][0]]`, the second item is a `bool`. Taking a slice later cannot fix the mismatch. Use a tuple such as `(8, false)` to keep both values. An empty row is fine in `[[], [8]]` because the second row supplies the missing element type.

After `let before = m`, writes to `m` leave `before` unchanged, even if two rows started as copies of the same list. A direct assignment such as `m[y][x] = 8` checks both indices. Use `edit m[y] as row:` with an `else:` branch when the row might be missing. See [eight examples](../examples/list-values.qw) and [compare the cost of list operations](benchmarks.md).

Use `n // 2` for integer division. When Qwain knows both operands are integers, `qwain check` flags `n / 2` before the program runs. For negative inputs, `-3 // 2` gives `-2` and `-3 % 2` gives `1`.

`None` needs a type. Write `let missing: Option[int] = None` before using `(scores, missing)`, or give the whole tuple a type with `let pair: (List[int], Option[int]) = (scores, None)`. In `[None, Some(1)]`, the second item supplies the type. The two fields of a tuple can have different types, so one field cannot supply the type of the other.

The common checker rejects list literals with conflicting known scalar types, such as `[1, "bad"]`. Older versions accepted this in source mode. For expressions whose types the common checker cannot establish, `--typed` can still catch more errors.

A mutable copy keeps the element type Qwain can infer from its initializer. For example, if `scores` has type `List[Score]` and `Score` covers 0 through 9, `var copy = scores` keeps that range. The range also survives sorting, taking a slice and extracting a list from an `Option` or a `Result` with `else`. Writing 11 fails in both interpreters. For `var xs = [1, 2]`, even `qwain check` rejects `xs[1] = "bad"`. For `var xs = []`, a `push!` or `insert!` with a known item type can supply the missing type. Write `var xs: List[Score] = []` when you need that constraint from the start.

Run `qwain run examples/total.qw --typed --budget` to see the program's answer on stdout and a JSON report on stderr. Put `--budget` before the first program argument or `--`. If execution fails, stderr can also contain a diagnostic.

| Counter | What it measures |
|---|---|
| `main_bytes` | Cumulative charges in the main interpreter, including its function calls |
| `row_bytes`, `rows` | Cumulative charges in line reducers and the number of input rows encountered |
| `steps` | Interpreter steps across the run |
| `shared_read_bytes`, `shared_return_bytes` | Shared numeric list and matrix reads and returns, plus direct reads of eligible record list arguments |
| `list_bindings` | List parameters bound by ordinary functions, counted in bindings |
| `detach_bytes` | Charges for copying shared numeric pages and page references on writes |

When you pass a local list of records directly to a function, Qwain can share its pages if every field is an integer or boolean. The read pays for the snapshot and for checking the record names, field names and scalar references. Iteration still charges for the rows. If neither the data nor the calculation changes, computing the sum once before the loop saves that work too.

The last three rows explain parts of the work already counted above. Adding their byte counts to the first two would count the same charges twice. A `limit.memory` failure can occur while the process has a small working set. Read the OS counters separately to measure peak RAM.

For Rust embedders, `script::Value::List` now holds `script::Items`. Construct it with `Value::List(values.into())` from a `Vec<Value>`, or collect an iterator directly. Calling `.iter()` borrows the elements. Cloning the list shares its storage until a write.

## Which line spent the budget?

How many of 512 orders were above average? Both programs say **257**.

```sh
qwain run examples/orders/before.qw --profile -- 512
qwain run examples/orders/after.qw --profile -- 512
```

In the [first version](../examples/orders/before.qw#L14), line 14 accounts for 99.1% of all bytes charged in the main budget. Here's the top of the table on a 64-bit build.

```text
main  44715881 bytes
       bytes   share      charges  top operation  source
    44298240   99.1%       791040  read           line 14
```

Look at the right side of the comparison.

```qwain
for amount in orders:
	if amount * size > sum(orders):
		hits = hits + 1
```

The sum stays the same for every order. [Compute it once](../examples/orders/after.qw#L12) and the charge for the whole run drops from 44,715,881 to 647,297 bytes. Try 640 orders. The first version stops at `limit.memory`. The second prints `323 of 640 orders above average`.

The program writes its answer to stdout. The table on stderr shows the eight costliest lines in each budget. The main table covers ordinary calls. A second table combines all rows processed by `fold_lines` or `fold_bytes`. Each percentage uses the amount spent in its own table. A line calling `std.stats.sum` includes the work inside `sum`. Project functions keep their own module and line numbers.

Each charge counts one piece of interpreter work. Reading a record can charge its header, keys and values separately. The `charges` column counts those pieces. The `top operation` column names the operation that spent the most bytes on that line. Use a clock to measure time and the OS to measure peak RAM.

### Read a profile from a tool

```sh
qwain run examples/orders/before.qw --typed --budget --profile -- 512
```

Read the first stderr line as JSON. `--budget` alone keeps its original format. Adding `--profile` puts one `profile` object (schema `qwain.profile.v1`) inside the same `qwain.budget.v1` record. Later stderr lines can contain diagnostics. Parse errors and rejected typed plans happen before the interpreter starts and produce no budget.

For a program with explicit imports, put `--typed` first if you use it, then any `--module FILE` options. Put `--profile` and `--budget` before the program arguments. Use `--` to pass a literal flag to the program.

| Field | Meaning |
| --- | --- |
| `profile.main` and `profile.rows` | Each holds `lines`, `other_lines` and `other_bytes`. Add the listed byte counts to `other_bytes` to recover `main_bytes` or `row_bytes`. |
| `lines` | Up to 16 entries, largest cost first. Equal costs sort by module, then line. |
| `module`, `line` | The entry module is 0. Number reachable project imports from 1 in sorted dotted-name order. Source lines start at 1. The JSON profile omits names, paths, source text and program values. |
| `bytes`, `charges` | Total bytes and count of paid, nonzero charges. A refused operation can leave earlier charges on the same line. |
| `operations` | Byte counts by operation. Their sum equals `bytes`. Zero entries are omitted. |

`read` and `return` cover snapshots. `iterate` reserves loop bindings, `materialize` charges a full numeric list, a matrix or work done by the JSON decoder, and `detach` covers copies made by a write. `carry` and `input` belong to the line that called `fold_lines` or `fold_bytes`, in the row budget. `value` covers other evaluated values. The [first unpaid charge](#find-the-operation-that-ran-out-of-budget) stays separate.

Rust hosts can return `Some(&mut self.profile)` from `FileHost::memory_profile`. Qwain fills the `MemoryProfile` before calling `report_run`. Use `Script::profile_modules()` to look up module numbers.

## Find the operation that ran out of budget

On `limit.memory`, the first stderr line from `qwain run FILE --budget` includes a `memory_failure` object. The next line locates the failure. For example, `main.qw:7 std.text:15 limit.memory` means line 7 called a library function that ran out of budget on line 15 of [std.text](../std/text.qw).

```json
{
  "scope": "main", "operation": "read", "component": "str",
  "line": 15, "library": "std.text", "caller_line": 7, "input_line": null,
  "requested_bytes": 23499, "remaining_bytes": 18405
}
```

Here a string read cost 23,499 bytes and the interpreter had 18,405 left. The counters include all earlier charges. The failed read cost nothing. Look for repeated work leading up to that line. The final read alone tells you little about which operation spent the most or how much the rest of the run would cost.

- `scope` identifies the exhausted budget. `main` covers ordinary calls, `row` covers a single reducer invocation and `stream` covers the shared limit across rows. For a reducer, `input_line` counts from 1 in the current file. `rows` counts across all folds.
- `operation` describes a value evaluation, read, return, list materialization, page copy, loop setup or a reducer's incoming state or text (`value`, `read`, `return`, `materialize`, `detach`, `iterate`, `carry` or `input`). `component` names the part that did not fit. For example, copying the pages for a matrix write gives `detach` and `pages`.
- `line` uses the source file shown in the diagnostic. Only a standard library failure adds `library` and `caller_line`. The JSON contains no file paths, names from the program or input values.

Successful runs and other errors omit `memory_failure`. Rust hosts can inspect the same detail in `FileHost::report_run`. Its default implementation forwards the totals to `report_usage`.

## Pick a winner

A definition in `std/stats.qw` can describe a planned operation before the CLI can import it.

| Feature | Preview.4 | Preview.7 |
| --- | --- | --- |
| User-defined aggregate with one concrete item type | Yes | Yes |
| User-defined `agg size[T]` in typed mode | No | Yes |
| `else None` and `first` in aggregates | No | Yes |
| `import std.stats.count`, `sum`, `product`, `any` or `all` | Yes | Yes |
| `import std.stats.minimum` or `import std.stats.maximum` | No | Yes |
| `std.stats.average` or `std.stats.median` returning `bigfrac` | No | No |

Import each function by its full name. For example, `import std.stats.minimum` makes `minimum([9, 3])` return `Some(3)` and `minimum([])` return `None`.

```qwain
agg champion[T @Scored](participant: T) -> T else None:
	var best = first
	each:
		best = better(best, participant)
	return best
```

The [complete program](../examples/podium.qw) defines `Scored`, `Team`, `Player` and `better`. Both record types declare `@Scored` and provide a `score` field. A list of players gives you an `Option[Player]`. On an empty list Qwain returns `None` before it evaluates the body. Otherwise `first` is the first player, `each` visits every player including the first, and Qwain wraps the winner in `Some`. The `>=` in `better` keeps the earlier player on a tie.

Run `qwain test examples/podium.qw --typed`. Then try `qwain test examples/countdown.qw --typed`. In [the search loop](../examples/countdown.qw), `limit` counts entries into the body. A `continue` uses an attempt. A `break` on the last attempt still wins over `else`.

## Count the rounds in a tournament

The [bracket example](../examples/bracket.qw) runs a knockout tournament with five players. Two winners and one player with a bye advance to the next round. From there, three players become two, then one. That takes three rounds.

```qwain
type Draw:
	players: List[str]
	entrants: int = size(players)
	rounds: int = rounds_needed(entrants)
```

`size[T]` counts items of any one type. Here `T` is `str`. The constructor fills in missing fields in declaration order. The recursive call in `rounds_needed` stops when at most one player remains.

At the repository root, run `qwain run examples/bracket.qw --typed`. Expect `3`. To compare both interpreters on all nine examples, run `qwain test examples/bracket.qw --typed --json`.

## Check a rule used by several files

`qwain new demo --project` creates `main.qw` and `qwain.toml`. Inside `demo`, run `qwain check`, `qwain test` and `qwain run`. The manifest starts with an empty agent export.

For a project with two entry points, open [the league example](projects.md). The current round takes the default passing score. Last year's archive still uses 70. Predict which functions need review, then run all seven examples with one command.

## Moving a program from preview.11

Projects without a `[dependencies]` section need no new files. When you [pin a local library](dependencies.md#pin-your-own-package), keep `qwain.lock` and the package sources with `qwain.toml`. Qwain reserves `vendor/` for the installed copies in that project. Move any of your own modules out of that directory before adding the section.

To try an update, open `examples/postage` and run `qwain deps restore`. Both versions pass all four examples. [Ask the shop which order changes](dependencies.md#what-if-both-versions-pass) with the preview.16 CLI or **Qwain: Review Dependency Update…** in extension 0.16.0. The comparison runs local code. Review both libraries first.

If you parse diagnostics, match the `save.access` or `save.replace` token. The message can now include the OS error number and a hint. Close readers before replacing a file on Windows and reopen it to read the new contents. [Check what was saved](json.md#save-one-file) before repeating a run.

## Moving a program from preview.10

Programs that only read files can keep their existing commands. To [update a file](json.md#save-one-file), add `files.save` to `main` and grant `--allow-save PATH`. Once you use this flag, grant each input separately with `--allow-read PATH`. A save takes effect after a successful return from `main`. An earlier checkpoint created with `files.create` stays on disk even if the run fails.

An explicit method named `to_json` still takes precedence on a record. The built-in encoder visits nested records as data. Check [the supported types and nulls](json.md#write-json-from-a-value) before relying on a round trip.

Reading or updating a single key in a local dictionary now charges for the search and the values involved. If a loop does many lookups, check `steps` as well as `main_bytes` in [the budget report](#find-the-operation-that-ran-out-of-budget). Dictionary order and earlier copies stay intact.

At 32 keys a dictionary builds a tree index. Iteration and JSON output keep the original insertion order. Updating a key leaves its position unchanged. An indexed search spends steps based on the dictionary size and the byte length of the key. A new key also pays for index storage and insertion. These charges are deterministic estimates of work.

When a local dictionary lookup runs, `--budget` includes `dict_lookups` (attempts) and `dict_steps` (paid steps for these searches and index maintenance). The latter is part of `steps`. A rejected step reservation adds `step_failure`, including the line, operation, requested steps and steps left. The label `dict_lookup` identifies an index operation. The report omits key text.

In Rust, `Value::Dict` now holds `script::Entries`. Use `Value::Dict(pairs.into())` with a `Vec<(String, Value)>`. Reading the entries as a slice keeps the insertion order.

## Moving a program from preview.9

Check assignments to record fields with a restricted range. Both interpreters now enforce the field's declared bounds even when you let Qwain infer the type of the record variable. A write outside the range fails on the assignment.

An empty local dictionary can take its value type from later writes. If different branches assign incompatible values, checking can fail before the function runs. The diagnostic points to both writes.

If you track `--budget` totals, expect smaller charges for [direct string appends](benchmarks.md#what-does-an-append-cost). Repeated calls and optimized loops still check the same limits. To see the individual operations in a loop, use [Why](why.md).

## Moving a program from preview.8

These changes apply to a build from this checkout.

**Does the loop produce an item?** The last expression in a collecting `for` contributes a value, even `()`. A declaration, assignment or skipped branch contributes nothing. This loop yields `[2, 4]` in both interpreters.

```qwain
let evens: List[int]
	for n in 1..5:
		if n % 2 == 0:
			n
```

In a single-value binding such as `let price: int`, every path that reaches the next statement must supply a value. A final `if` needs an `else` branch. Either branch can use `return` to leave the function. A `break` inside a loop exits that loop. A completed list is charged to its `for` line.

**What does the annotation cover?** In `var left, right: int = [1, 2]`, both names hold integers. This works in both interpreters. When you unpack a list, the rest keeps the list's element type.

```qwain
type Score = int in 0..=4

fn main() -> Result[Unit, IoError] uses [console.write]:
	let scores: List[Score] = [1, 2, 3]
	var first, ..rest = scores
	rest[0] = 4
	return runtime.out.write(rest.to_json())
```

The program prints `[4,3]`. Change the 4 on the assignment line to 5. Both interpreters report `type.expected List[Score]` at that line. A row taken from a matrix or a tuple keeps its own list bounds too. A mutable copy of a `Dict[str, Score]` still checks every new score.

**Which errors can I forward?** With `let value = read(n) else return`, the caller forwards the original `Err`. The caller must return a `Result` with the same error type. It may have a different success type. For example, to turn a text error into an integer code, write `let value = read(n) else return Err(4)`. To forward `None`, the caller must return an `Option`. Qwain reports `type.propagation` when it can prove that the two types disagree, even in a branch the examples skip.

A method that returns `Err` cannot attach field changes to that return. A successful call commits its changes after the result and the contract pass. A later failed call leaves those earlier changes in place.

**Can the list be too short?** Both interpreters accept `let first, ..middle, last = scores`. With two scores, `middle` is empty. With fewer than two you get `pattern.arity`. Use `else return 0` if a short list should return zero. For `Option[List[int]]` in a function returning an option, `let ..items = input else return` passes `None` through. A present list always matches.

**Can I read a tuple by position?** With `let order = (42, "tea")`, `order[0]` gives `42` and `order[1]` gives `"tea"`. A literal index tells Qwain which field type to use. For a computed index such as `pair[i]`, the fields must share a type. Use `let id, drink = order` if you want to name two different types. To change a field, build a new tuple.

```qwain
fn score(i: int) -> int:
	examples:
		0 => 8
		1 => 5
		2 => 0
	let pair = (8, 5)
	let value = pair.get(i) else 0
	return value
```

The third example reads past the end. `get` returns `None`, so the fallback supplies zero. A direct read of `pair[2]` raises `bounds.index` when it runs. The number of fields is fixed, so `let a, b, c = pair` fails during `qwain check`, even inside a skipped branch.

**Which tuple fields need the same type when unpacking?** Only the fields captured by `..` go into the list.

```qwain
let label, ..prices, active = ("tea", 2, 4, true)
```

Here `prices` is `[2, 4]`. Change `4` to `"large"` and both modes report `type.rest_type` at field 3 before running the program. If that field describes a size, write `let label, price, size, active = ("tea", 2, "large", true)`.

If you also need a first element, write an explicit fallback such as `let first, ..items = input else return None`. A successful `Some([])` contains no failure to propagate. When the payload is a known list, `qwain check` reports `type.pattern_fallback` on this pattern with a bare `else return`. The same rule applies to `Ok([])`. For a `Result`, you can write `else return Err("empty list")` if the error type is `str`.

**What if my examples cover only one branch?** In `let scores = if ready: [8] else: []`, the first branch supplies the element type for the empty list. Replacing `[]` with `[false]` gives `type.branch`. Only the selected branch runs.

Every function needs a return on every path. A loop can run zero times. If you return from inside the loop, add a fallback after it for the empty input. A missing return points to the function declaration.

**How many names does a loop need?** Each list, range or `Bytes` input gives you one value per step. A dictionary gives you its key and its value. This loop numbers the entries and stops when the dictionary runs out.

```qwain
fn numbered() -> List[str]:
	examples:
		() => ["1. tea = 4", "2. coffee = 7"]
	var prices: Dict[str, int] = {}
	prices["tea"] = 4
	prices["coffee"] = 7
	let lines: List[str]
		for i, key, price in 1.., prices:
			"{i}. {key} = {price}"
	return lines
```

The header needs three names. With just `for i, price in 1.., prices:`, `qwain check` reports `loop.arity expected 3 got 2`, even if the dictionary is empty. A list of pairs still gives you one pair per step. Unpack it inside the loop.

**When does a match need an else?** For an integer, a few literal patterns leave other numbers unhandled. A guard can also fail. Here the last arm covers all positive scores.

```qwain
fn rating(score: int) -> str:
	examples:
		-1 => "invalid"
		0 => "unrated"
		4 => "rated"
	let label: str
		match score:
			let n if n < 0 => "invalid"
			0 => "unrated"
			else => "rated"
	return label
```

Remove the last arm and both modes report `match.else` on the `match` line. For a boolean, `true` and `false` cover both outcomes. For an option, `Some(let value)` and `None` cover both cases. Add a guard to `Some` and you need another arm for values that fail the guard.

**How does Qwain know the error type of `Ok(7)`?** On its own, `Ok(7)` tells Qwain only that the success value is an integer. Here the other branch supplies the error type. Swapping the branches and reversing the condition gives the same `Result[int, str]`.

```qwain
fn quote(stock: int) -> Result[int, str]:
	examples:
		3 => Ok(9)
		0 => Err("sold out")
	let price = Ok(7)
	let offer = if stock > 0: price else: Err("sold out")
	let amount = offer else return
	return Ok(amount + 2)
```

`else return` passes the original error to the caller. The function must accept that error type. With an `Option`, the same clause forwards `None` to a function that returns an `Option`. To handle the missing value locally, write a fallback such as `let amount = offer else 0`.

Compare values at the same level. Use `offer == Ok(7)` or `amount == 7`. Both `7 == Some(7)` and `Some(7) == 7` fail during checking. The same rule applies inside a list or a nested result.

If a variable starts with `Ok(7)` and a later assignment can store an error, declare both types up front with `var offer: Result[int, str] = Ok(7)`. A standalone `None` also needs a type, as in `let missing: Option[int] = None`.

**Does the order of the items matter?** Yes. Two lists match when they have the same length and the same values at each position.

```qwain
fn matches_order(items: List[str]) -> bool:
	examples:
		[] => false
		["tea", "coffee"] => true
		["coffee", "tea"] => false
	return items == ["tea", "coffee"]
```

For a single item, write `"tea" in items`. Comparing `"tea" == items` fails during checking, even if the list has one element.

An empty list can take its element type from either side. Both `[] == ["tea"]` and `["tea"] == []` are false. In a chain, the type must work for every pair. In `[1] == [] == [false]` the empty list cannot reconcile integers and booleans.

Tuples need the same number of fields and compatible types at each position. Dictionaries compare entries in insertion order. Two empty dictionary literals compare equal, so `{} == {}` is true. An empty list and an empty dictionary have different types. Qwain rejects `[] == {}`.

**Should one error stop the whole mapping?** Suppose `head[T]` returns the first item of a nonempty list and `rows` has type `List[List[Result[int, str]]]`. Choose the behavior you want.

| Binding | What happens |
| --- | --- |
| `let saved = each head in rows` | Keep each `Ok` or `Err` in the list. |
| `let values = each head in rows else return` | Collect integers. On the first `Err`, return it from the function and skip the remaining rows. |
| `let a, b = (each head in rows) else return 0` | Keep each result. Return zero if the list has fewer or more than two items. |

Look at the item type where you write `each`. With `List[List[Result[int, str]]]`, a direct `each head in rows else …` handles the first error, even if you also unpack the list into `a, b`. The type determines this behavior before the first iteration.

Inside `agg pair[T](item: T)`, a list declared as `List[List[T]]` keeps `T` opaque. Here `let a, b = each head in rows else return []` checks the list length and keeps both items intact. This holds even when a caller passes `Err("bad")` as data. For a single binding, `let values = each head in rows else …` has no length check. If Qwain reports `type.each_source`, give the items a concrete `Result` type to handle errors, or omit `else` to collect the values.

**Which declaration owns a name?** A record, variant and function or aggregate can no longer compete for the same constructor name. This check also covers built-in tags such as `Ok` and declarations the program never calls. Rename one of the declarations. In a module that defines or imports an aggregate with `[T]`, use a different name for a concrete type or alias called `T`.

**How does Qwain type an empty dictionary?** For a local `var`, Qwain checks writes in the whole scope before running the function. Save this as `prices.qw` and run `qwain test prices.qw --typed`.

```qwain
fn price(drink: str) -> int:
	examples:
		"coffee" => 150
		"tea" => 90
	var prices = {}
	prices["coffee"] = 150
	prices["tea"] = 90
	return prices[drink]
```

Both writes tell Qwain that `prices` holds integers under string keys. Change `90` on line 7 to `"90"`. Both modes report `type.dict_conflict` on line 7 and point back to the integer on line 6. Writes in separate branches must agree, even when the examples take only one branch. A nested declaration with the same name starts a separate dictionary.

An immutable empty dictionary can take its type from the function that returns it.

```qwain
fn labels() -> Dict[str, List[str]]:
	let data = {}
	return data
```

The same rule works for `let data = []` in a function returning `List[str]`. A parameter or a local with a declared type can also supply the missing type. An empty `let` can supply both `Dict[str, int]` and `Dict[str, str]`. Each use gets an empty value. No existing elements change type.

For `var data = {}` or `var data = []`, Qwain checks writes in all branches, including whole-variable assignments. When the writes leave the element type open, the return type or a parameter can supply it. For example, the function above also works with `var data = {}`. A new declaration inside a branch has its own type. If you start with `var count = 0` and later assign `count = "one"`, the checker points to both lines, even in a branch the examples skip.

An empty row can wait for its first item. The following code returns `["oak"]`. The copy taken before the edit still contains an empty list.

```qwain
fn first_label() -> List[str]:
	var data = {}
	data["items"] = []
	let saved = data
	edit data["items"] as row:
		row.push!("oak")
	else:
		return []
	if saved["items"] != []:
		return []
	return data["items"]
```

An empty list and an empty dictionary have different shapes. When another row supplies a type, all the empty rows must fit it. For instance, both `[[], ["oak"]]` and `[["oak"], []]` are lists of string lists.

When you unpack a tuple, each empty collection gets its own type from what you put into it. The original keeps its empty collections.

```qwain
fn main() -> Result[Unit, IoError] uses [console.write]:
	let original = ({}, [], 7)
	var counts, words, n = original
	counts["x"] = n
	words.push!("open")
	let saved, _, _ = original
	let before = saved.get("x") else 0
	let after = counts["x"]
	let word = words[0]
	return runtime.out.write("{word} {before} {after}")
```

Both modes print `open 0 7`. Try adding `counts["y"] = "closed"` after the first write. Qwain reports `type.dict_conflict` before it runs the program.

Dictionary keys are strings. For a dictionary named `counts`, `counts.get("7")` can return `None` if the key is missing. With `counts.get(7)`, Qwain reports `type.dict_key` before execution, even in a branch the program would skip. Use `counts.get(n -> str)` if your keys are decimal text. The same rule applies to indexing, writes, membership and keys in dictionary comprehensions.

Use `var prices: Dict[str, int] = {}` to specify the value type directly. Typed mode reports `typed.dict_annotation` if it still needs that information. An explicit type also lets you restrict values to a narrower range, such as `Dict[str, Score]` with `type Score = int in 0..=9`. At an aggregate call, each element must satisfy the declared item type, including any integer range.

Rust tools that inspect the typed plan should read the rest position from `Action::Unpack`. Statement loops use `Action::While`. A value loop now appears as `Node::While` inside its initializer, with the binding in `Action::Store`. `Loop::otherwise` holds the matching kind of fallback and the old `destination` field is gone. `Node::Statements` represents a branch that ends without a value or transfers control.

## Build a binary archive

From the repository root on x86-64 Windows (MSVC) or Linux (GNU), run the packaging script with Python 3 and Cargo.

```sh
python -B tools/package_cli.py --out target/cli-bundle
```

The script builds for the host and tests the unpacked executable with an empty `PATH`. It checks the shipping example, list indexing, checkpoint resume and a long Why trace. Once the checks pass, it writes the archive and a SHA-256 checksum to a new directory. Choose a fresh directory for each build.

To run the workload checks on an existing build, use `python -B tools/check_workloads.py target/release/qwain` from the checkout. The script generates inputs in a temporary directory and compares both interpreters with known answers under their execution limits. It needs no training data.
