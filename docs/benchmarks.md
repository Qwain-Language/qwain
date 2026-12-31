# What does it cost to read a list?

Start with the integers from 0 to 999. Read items 1 through 999 ten times. These two lines should both give a total of **4,995,000**.

```qwain
total = total + xs[j]
total = total + xs[i + 1]
```

Try one line at a time, with `j = i + 1`. The preview.6 CLI exhausted its cumulative memory budget on both versions. Preview.7 shares the list storage on reads. Saving a copy still gives you a value you can rely on, even if the original changes later.

## Measure loops without starting the CLI

From a source checkout, run the result check first. The second command writes
one JSON object per sample to standard output.

```sh
cargo run --release --frozen -p qwain-core --example measure_loops -- --check
cargo run --release --frozen -p qwain-core --example measure_loops
```

[The Rust driver](../crates/core/examples/measure_loops.rs) parses each
function and prepares its typed plan before timing begins. Each engine runs
one warm-up and three timed calls on the same worker. Every call starts with
fresh locals and budgets. The timer includes VM setup and the function body.
The answer check and JSON output happen after the timer stops. With
`--check`, the driver checks one call per function and engine without
printing timings.

- `index` reads `xs[i + 1]` 24,975 times. `index_local` saves the position
  in a local variable first. Both return `12487500`.
- `sum` and `sum_local` build the same list and add the positions directly.
  If these slow down too, look beyond indexing.
- `literal` adds `i + 1`. In `lookup`, the same loop reads the 1 from an
  outer variable named `step`. In `shadow`, `let step = i + step` must read
  the outer value on every iteration.
- `discard`, `unused` and `local` add a declaration to the literal case.
  The first discards 1, the second names it and the third reads that name
  in the sum. Compare these with `branch` and `branch_local` to see what
  changes when the declaration lives inside an always-taken branch.
- `convert` formats the integers from 0 to 31,999. `dictionary` also stores
  each key and looks up the last one.

Each `ns` value covers one call. Alternate builds and compare several runs
on an idle machine before attributing a difference to a code change.

## Replay a generated pair

Does sorting a list change which values you can put in it? In a reduced test case, `xs` has type `List[Score]` and `Score` covers 0 through 4. Try the two declarations separately. Both should leave you with a list that rejects 5.

```qwain
var row = xs.sort()
var row: List[Score] = xs.sort()
```

To see the original, larger values, run case 28 from a source checkout. The command prints both programs, their expected outcome and the result of the check. It uses Rust and Cargo.

```sh
cargo run --frozen --release -p qwain-core --example audit_programs -- --seed 14 --case 28
```

On preview.13 both interpreters accepted the out-of-range write when the annotation was missing. A separate calculation in the generator caught the mistake. To run the same sample as the archive builder, choose a new output directory.

```sh
cargo run --frozen --release -p qwain-core --example audit_programs -- --seed 14 --cases 100000 --out target/my-audit
```

One case is a pair of source files. Each pair gets an expected output, a runtime error or a rejection before execution. Both programs go through the common checker. For runnable programs the harness compares the two interpreters' results, simulated file operations, steps, cumulative memory charges and line profiles. Only pairs with a specific cost rule compare budgets across different spellings. The Why cases also check the answer and the inputs that contributed to it.

The sample covers 16 families, including list updates, dictionary copies, short-circuit evaluation, integer overflow and cancellation after a staged save. File operations use an in-memory host. A passing run covers these generated cases only.

`summary.txt` gives the counts. A failure exits nonzero and keeps the first example for each family, side and failure category. Look in `case-N` for the two original files, a smaller pair and `failure.txt`. The reducer tries simpler inputs and expressions while preserving that category. It can stop before it finds the shortest possible program. Use the same checkout, `--seed` and zero-based `--case N` to replay the original. For a slice of the run, use `--start N --cases COUNT`.

## Compare two releases

Download the [preview.6](https://github.com/Qwain-Language/qwain/releases/tag/v0.1.0-preview.6) and [preview.8](https://github.com/Qwain-Language/qwain/releases/tag/v0.1.0-preview.8) archives for your system. Extract them into separate directories called `v6` and `v8` in the source checkout. Run this command from the checkout root with Python 3.11 or later. The script uses only the standard library.

```sh
python -B tools/benchmark.py v8/qwain --baseline v6/qwain --rounds 21 --out timings.json
```

Use `python3` if needed. On Windows the script adds `.exe`. Use a new filename for each report. To check a single build, omit `--baseline v6/qwain`.

Each case runs once to warm up each binary, then once per round in a fresh process. The script varies the order and verifies every answer against a separately computed result. It reports the median time from process launch through exit, including parsing, type checking where applicable and writing the result. The JSON file retains every timed sample in nanoseconds, plus the CLI versions and SHA-256 hashes.

| Case | Work per process |
| --- | --- |
| `scalar` | Sum 25,000 integers without a list. This gives a comparison point for ordinary loop overhead. |
| `named`, `computed` | Build a list of 512 integers and read it 1,200 times using `xs[j]` or `xs[i + 1]`. Both loops calculate `j`. |
| `copy`, `lookup` | Build the same list. Read 500 elements through a fresh local binding or a function parameter. |
| `matrix` | Build a 32 × 32 matrix and pass it to a function 256 times to read a cell. |
| `named-9990`, `computed-9990` | Read the 1,000-item list from the opening example. A baseline that hits `limit.memory` gets a status and no time. |
| `zipped` | Score 35 inputs with 36 weights, 1,024 times. The final weight supplies the bias. The paired loop stops after the 35th input. |

The [script tagged preview.8](https://github.com/Qwain-Language/qwain/blob/v0.1.0-preview.8/tools/benchmark.py) predates the `zipped` case. Use the script from this checkout to include it. Both preview.6 and preview.8 should print `664576` in either mode.

Use the same machine and power settings for both programs. A run that stops before producing the answer cannot establish a speedup. Short runs include a substantial share of startup time. The [preview.7 measurements](https://github.com/Qwain-Language/qwain/releases/tag/v0.1.0-preview.7) include the hardware, sample sizes and results for the first version with shared numeric lists.

## How much work does a replay take?

Build the CLI in release mode. From the repository root, run

```sh
python -B tools/benchmark_json.py target/release/qwain --rounds 12 --out orders.json
```

The script generates orders with Unicode, quotes and control characters. It checks a 1,024-order document, a round trip back to compact JSON, and a 20,000-line stream. Then it runs the [shipment journal](json.md#ship-an-order-once) with batches of 64, 256, 512 and 2,048 orders. Four of every five are paid. Each save starts from an empty journal. Each replay starts from an already processed batch.

The timer covers a full CLI process, including startup, parsing and file operations. Preparing inputs and checking answers happen outside the timer. The script runs both interpreters, checks their budget reports separately, warms each configuration and rotates their order. It verifies the journal bytes after every save and replay. The budget counts cumulative work, so use a system profiler to measure peak RAM.

To compare two builds that support `files.save`, add `--baseline PATH`. If the older build exhausts its memory budget on a journal, the report records the refusal only after checking that the original file is intact. That run supplies no timing sample.

## Follow a weight through a training loop

With preview.9 or later, add `--training` to run two more cases. Both use generated integers. You can run them without a model or a dataset.

```sh
python -B tools/benchmark.py target/release/qwain --training --rounds 24 --out training.json
```

`sparse` uses the same 35 inputs and bias as `zipped`. Only 15 inputs are one. Given their positions, the inner loop reads just those weights.

```qwain
var score = weights[35]
for pixel in active:
	score = score + weights[pixel]
```

Both cases must print `664576`. The timing for `sparse` assumes the caller already knows the active positions.

`state` carries a 40 × 36 matrix through 1,024 calls to a line reducer. Each call looks up one weight and passes the matrix on with an updated count and sum. The script grants read access to a temporary file containing 1,024 lines. The final sum must be `729696`. This measures the cost of passing state and reading a cell together. It leaves the weights unchanged.

## Compare string operations

How much does appending a four-byte string cost? Try four ASCII letters (`code`), two Cyrillic letters (`Яя`) and one emoji (`🙂`). Each case builds the same 12,800 bytes of output before the newline.

```sh
python -B tools/benchmark.py target/release/qwain --strings --rounds 12 --out strings.json
```

Each process reads 32 identical lines. For each line the append cases start with an empty string and add the input 3,200 times. The benchmark checks the last result byte for byte. It also times three other tasks separately.

- `text-join` builds a list of 1,500 strings and calls `std.text.join` with a separator.
- `text-template` formats `"{part}/{i}/{part}"` 3,200 times, keeping just the last value.
- `text-split` splits a line into 1,024 fields and prints the first and last together.

Use `--baseline path/to/older/qwain` to alternate two builds on identical inputs. Compare each row across builds. The rows use different amounts of work.

## What does an append cost?

In this checkout a direct append can keep the string's buffer. Save this as `append.qw` and run `qwain run append.qw --budget --profile`.

```qwain
fn main() -> Result[Unit, IoError] uses [console.write]:
	var text = ""
	let part = "Яя"
	for i in 0..20000:
		text = text + part
	let saved = text
	text = text + "!"
	return runtime.out.write(if text == saved: "same" else: "changed")
```

The program prints `changed`. Line 5 charges three value headers per iteration and the four bytes of `part` twice, once to read them and once to append them. The prefix already lives in `text`. Doubling the number of additions doubles that line's charge. Line 6 makes an independent copy and pays for the full 80,000 bytes plus a header.

Replace line 5 with `text = "{text}{part}"`. You should see the same charges. Both forms can reuse an unannotated or explicitly `str` local. With `+`, the right operand must be a string local or a plain literal. With interpolation, the first placeholder must be the destination itself, with no text before it. Every subsequent field still reads its full value, including a second `{text}`. So `text = "{text}{text}"` pays for one full copy of the old text. Each string still has a 1 MiB limit. Earlier builds charged both the read and the result for the entire prefix and can stop with `limit.memory` on this example.

## Counting elements

For an aggregate whose entire `each` body is `n = n + 1`, both interpreters can add the item count in one checked operation. They still check the input and charge the original steps and values. With a range constraint, a possible overflow, a tight budget or an active Why trace, the interpreter visits the elements individually. This applies to user aggregates as well as `std.stats.count`.

## Compare Qwain, Python and Rust

From the checkout root, use Python 3.11 or later and the Rust toolchain you use to build Qwain. Choose a fresh output file.

```sh
python -B tools/languages/benchmark.py --rounds 12 --out languages.json
python -B tools/languages/benchmark.py --rounds 12 --reuse-worker --out reused.json
```

The Qwain functions, Python driver and Rust worker live in `tools/languages` in the source checkout. They share the same inputs and expected answers. Each batch checks the full result outside the timer. Read a row by dividing the median of `batch_ns` by `calls_per_sample` for that engine. The driver warms up each case, sizes each batch independently and rotates the order over groups of four rounds.

| Case | Work per call |
| --- | --- |
| `empty` | Return zero. This shows the overhead of calling through each interface. |
| `count_many` | Add the length of a 256-item list 1,024 times using `count` or `len`. |
| `dot` | Multiply and sum 60,000 integer pairs. |
| `sparse` | Read 30,000 positions from 60,000 weights and sum them. |
| `branch` | Visit 60,000 integers. Add each positive number and subtract one for each other number. |
| `positives` | Use `continue` to skip nonpositive values. This exercises the general loop even when `branch` can use a specialized sum. |
| `append_text` | Append `"Яя"` 30,000 times, returning 120,000 UTF-8 bytes. |
| `join_text` | Join 4,096 strings with a vertical bar, including empty strings and emoji. |

The driver prepares code and inputs before timing. By default each Qwain call includes creating a worker thread. With `--reuse-worker`, the timer starts inside a worker that handles the whole batch. Both runs include passing arguments through the public API and enforcing runtime limits. Python calls a function in the running interpreter. Rust uses optimized native code with `black_box` on inputs and results. The loops use integer arithmetic within the signed 64-bit range.

Both Qwain interpreters can combine a loop's repeated operations. One example is an integer sum with a comparison and a single addition or subtraction in each arm. Another is the separator loop in `std.text.join`. The interpreter checks the loop body, so the same code in your own function qualifies. Each operation still counts against its original line. A trace, a possible overflow or a tight budget sends execution through the ordinary loop to preserve event order and the location of the first error.

The separate `startup_ns` series times a fresh process through exit. Qwain loads an empty program in each mode, Python runs `-I -S -c pass` and the compiled Rust worker exits before loading a program. Keep both controls separate from the task times. Subtracting them can hide the cost of running short functions.

## Call a Qwain function repeatedly from Rust

When you already have the inputs, put the host loop inside `with_caller`. The callback runs on a worker with space for the interpreter stack. Each call starts with fresh variables, step and memory limits, and no host permissions.

```rust
use qwain_core::script::{Script, Value::Int};

fn main() -> Result<(), String> {
    let script = Script::parse("fn next(n: int) -> int:\n    return n + 1")?;
    let plan = script.typed("next")?;
    let values = plan.with_caller(|call| {
        (0..3).map(|n| call(vec![Int(n)])).collect::<Result<Vec<_>, _>>()
    })?;
    assert_eq!(values, [Int(1), Int(2), Int(3)]);
    Ok(())
}
```

For the source interpreter use `script.with_caller("next", |call| ...)`. The callback controls how many inputs it processes and which results it keeps. A host handling untrusted requests should bound the whole batch as well. Calls between Qwain functions already share a worker and a single budget.

## Switch between rules on one worker

An event loop may need a count for one event and a yes or no for the next. Pass the names to `Script::with_typed_functions` once. The worker links the rules and their shared helpers before the first event. The callback can call only the names you selected.

```rust
use qwain_core::script::{Script, Value::{Bool, Int}};

fn main() -> Result<(), String> {
    let rules = Script::parse(concat!(
        "fn restore(saved: int in 0..=32, slots: int in 0..=16) -> int:\n",
        "    return if saved < slots: saved else: slots\n",
        "fn load_now(index: int in 0..=31, opening: int) -> bool:\n",
        "    return index < opening",
    ))?;
    rules.with_typed_functions(&["restore", "load_now"], |call| {
        let opening = call("restore", vec![Int(9), Int(3)])?;
        assert!(call("load_now", vec![Int(-1), opening.clone()]).is_err());
        assert_eq!(call("load_now", vec![Int(2), opening])?, Bool(true));
        Ok(())
    })
}
```

Each call starts with fresh limits and no host permissions. Here the host handles an invalid index and continues. Use `?` to stop the loop on an error. The calling thread waits until the callback returns, so keep a long-running loop off the UI thread and bound the queue in the host.

## Measure the cost of profiling

Use the benchmark script and a [CLI built from the same checkout](quickstart.md#build-from-source).

```sh
python -B tools/benchmark.py target/release/qwain --profile --rounds 24 --out profile-timings.json
```

The `candidate` and `profile` columns use the same executable. The second includes collecting the [line profile](quickstart.md#which-line-spent-the-budget) and printing the table to stderr. Add `--baseline v8/qwain` to measure preview.8 alongside them. Only the new CLI receives `--profile`. The script rotates the order so each column goes first equally often over these 24 rounds.

## Check what gets copied

Run `qwain test examples/list-values.qw --typed`. The [eight examples](../examples/list-values.qw) check what happens to a saved list, a slice, a dictionary entry and a record field after a write. In `repeated`, both rows start out equal. Updating one cell leaves the other row and the saved matrix alone.

For a reproducible check of larger inputs, build the CLI and run the workload suite from the same source checkout. This also checks the [orders profile](quickstart.md#which-line-spent-the-budget) in both interpreters. To check a published binary, use the matching Git tag.

```sh
cargo build --release --frozen --bin qwain
python -B tools/check_workloads.py target/release/qwain
```

The suite makes 12,000 writes to one cell in a 128 × 128 matrix. It checks the new value, the original and a neighbour, then verifies that copying stays bounded even when each iteration saves a local snapshot. It also checks checkpoint recovery and long Why recordings. CI checks results and resource limits on both platforms. Timing varies by machine, so it has no pass mark.

To inspect your own program, use [`qwain run FILE --budget`](quickstart.md#inspect-a-list-update). `detach_bytes` counts the charge for copying shared numeric storage. The counters accumulate across the run. On `limit.memory`, [`memory_failure`](quickstart.md#find-the-operation-that-ran-out-of-budget) describes the first charge that did not fit. Use the operating system's peak working set or resident set size to measure physical memory.

## How long does a repair take?

Build the CLI from this checkout. From the repository root, run `python -B tools/benchmark_repair.py target/release/qwain --rounds 6`. The script first checks that the [packing example](repair.md) rejects an overflow. It then measures the shipping example, a broken league rule and a generated project with 32 files, 256 examples and 48,000 additions.

Each timed cycle starts four fresh CLI processes. It runs the failing examples in the active file, reads the Why recording, looks for a repair and checks the edited buffers in both interpreters. `cycle_median_ms` is the median of those four-step totals, including process startup and pipe traffic. `samples` gives each step's wall time in nanoseconds and its input and output sizes in bytes. `proposal` times a supplied expression separately. The benchmark excludes VS Code rendering and the time a person spends reading the diff.

The `index` section measures the full and incremental analysis replies on opening the project, submitting it unchanged and fixing the broken rule. It checks every reconstructed module against the full reply. For a paired timing run, add `--baseline PATH` pointing to another trusted CLI with the same repair protocol. The script alternates their order. CI checks the answers without a speed threshold.

## Time a signature check or a property search

From a source checkout, run these separately on an idle machine. Add `--check` to the Node command or `-- --check` to the Cargo command for a short correctness check.

```sh
node tools/benchmark_verify.cjs
cargo run --frozen --release -p qwain-core --example measure_audit
```

Each command warms up once, rotates the order of four cases and reports 15 JSON lines per case. The `ns` field is the mean time per operation within a batch. Take the median of those 15 means. Keep the raw lines when comparing builds.

- The verifier checks 200 signatures per batch, one at a time through the asynchronous Node adapter. It imports the public keys before timing. The inputs come from [NIST ACVP](https://github.com/usnistgov/ACVP-Server/tree/3adf0837732eab0f801b387692b2db2166687208/gen-val/json-files/ML-DSA-sigVer-FIPS204), group 3, cases 32 and 43. The two rejection cases change the first message byte. No socket or CLI process participates.
- Each search batch calls `Script::audit` 20 times on already parsed code. This includes worker setup, building the typed plan, generating candidates, checking both interpreters and validating the report. The [team rule](../examples/shop/pair.qw) fails after three probes. The fixed rule samples 96 of 484 pairs. Restricting points to 0–7 gives 256 possible pairs. Two integer inputs in 0–15 also give 256 pairs. Both small domains are explored in full. The record rule also checks whether both players are active.

Neither measurement includes compilation, file loading or process startup. A probe runs a candidate through both interpreters. Fewer probes can mean an early counterexample or an incomplete search.
