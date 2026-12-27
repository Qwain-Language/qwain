# What does it cost to read a list?

Start with the integers from 0 to 999. Read items 1 through 999 ten times. These two lines should both give a total of **4,995,000**.

```qwain
total = total + xs[j]
total = total + xs[i + 1]
```

Try one line at a time, with `j = i + 1`. The preview.6 CLI exhausted its cumulative memory budget on both versions. Preview.7 shares the list storage on reads. Saving a copy still gives you a value you can rely on, even if the original changes later.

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

Use `--baseline path/to/older/qwain` to alternate two builds on identical inputs. Compare each row across builds. The rows use different amounts of work. Reusing an append buffer saves copying, but the memory budget still charges each intermediate string in full.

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
