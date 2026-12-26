# Your first Qwain program

How much should shipping cost on a $50 order? A one-character edit can change the answer and still pass every example. Try the edit with `qwain demo`, then write a program of your own.

These commands use the current source tree. The first public preview (`v0.1.0-preview.1`) predates them. Once you have the executable, you can run the demo and your program offline without a model, Rust or Python.

## Get the CLI

If you already have `qwain` on your path, skip to [the shipping example](#who-pays-for-shipping).

To **build from source**, run `cargo build --release --frozen --bin qwain` in the repository root. Add the build directory to your path for the current terminal session.

PowerShell

```powershell
$env:Path = "$(Resolve-Path .\target\release);$env:Path"
```

Linux

```sh
export PATH="$PWD/target/release:$PATH"
```

If you have a **binary archive**, extract the ZIP on Windows or the tarball on Linux into an empty directory. Use that directory in place of `target/release` above. Run `qwain --version` to check your setup. Release archives include the full source revision in `SOURCE_COMMIT`.

Run trusted programs locally. To pass an argument without granting file access, write `qwain run FILE -- ARG`. The shorthand `qwain run FILE PATH` also grants read access to that path.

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

Change `greeting("Qwain")` in `main` to `greeting("Ada")` and run the program again. You'll see `Hello, Ada!`. The example still passes because it calls `greeting` with its own input. Now change the greeting itself and run `qwain test` to see the difference.

`qwain new` only creates a fresh directory. In your current directory, `run`, `check`, `test` and `why` look for `main.qw` or `main.qwain`. If both exist, choose one explicitly, for example `qwain run main.qwain`. Use `qwain --help` for the command list or `qwain help run` for one command.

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

From the repository root or the extracted archive, run `qwain run examples/total.qw --typed`. The program adds the integers from 1 through 9 and prints `45`. Use `qwain test examples/total.qw --typed` to compare the two interpreters. You can also import a `pub agg` from a project module. Use a single item parameter with a concrete type and no default. User-defined generic aggregates and the `else None` shorthand are outside this preview.

## Check a rule used by several files

With the preview.4 development build, `qwain new demo --project` creates `main.qw` and `qwain.toml`. Inside `demo`, run `qwain check`, `qwain test` and `qwain run`. The manifest starts with an empty agent export.

For a project with two entry points, open [the league example](projects.md). The current round takes the default passing score. Last year's archive still uses 70. Predict which functions need review, then run all seven examples with one command.

## Build a binary archive

From the repository root on x86-64 Windows (MSVC) or Linux (GNU), run the packaging script with Python 3 and Cargo.

```sh
python -B tools/package_cli.py --out target/cli-bundle
```

The script builds for the host, unpacks the archive into a temporary directory and runs the new program and shipping example with an empty `PATH`. After those checks pass, it writes the archive and a SHA-256 checksum into the new output directory. Choose a fresh directory for each build.
