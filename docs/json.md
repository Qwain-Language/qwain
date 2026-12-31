# Which order stopped the shipment?

The first order is paid. The second is still waiting for payment. The third has a quantity of zero. Should a program print the subtotal before reporting the error?

Run the [picking list](../examples/orders/pick.qw) from the root of the repository or the unpacked preview.19 archive.

```sh
qwain test examples/orders/pick.qw --typed
qwain run examples/orders/pick.qw examples/orders/paid.json
qwain run examples/orders/pick.qw --typed examples/orders/delivery.jsonl lines
```

The [first file](../examples/orders/paid.json) contains an array of orders. Only order A is paid. Its two packets of tea and three cups give `Pick 5 units`.

The [second file](../examples/orders/delivery.jsonl) contains one order per line. The final command exits with status 1 and leaves stdout empty. On stderr, look for this message.

```text
line 3 json.range $.items[0].qty at 1:52 expected int in 1..=999
```

Open line 3. The first item has `"qty":0`. Change it to `"qty":1` in a copy and run the same command with the new path. You should get `Pick 6 units`. The program prints a total only after the whole file passes.

## Use a type as the schema

```qwain
type Quantity = int in 1..=999

type Item:
	sku: str
	qty: Quantity

type Order:
	id: str
	paid: bool
	items: List[Item]

type Orders = List[Order]

fn read_orders(text: str) -> Result[Orders, str]:
	return Orders.from_json(text)
```

`Order.from_json(text)` reads one object. `Orders.from_json(text)` reads an array. Both calls are pure, so an inline example can check the same data as a file import. Use `else return` to propagate an error or match the `Result` to handle it locally.

Qwain string literals use doubled braces for literal braces. File contents use ordinary JSON, including single braces. Decoded strings stay data even if they contain interpolation syntax.

The example on line 36 expects a missing `paid` field. Ask Qwain to explain it without opening an orders file.

```sh
qwain why examples/orders/pick.qw '@36' --view summary
```

Look for `json.missing $[0].paid`. The example passes because the program rejected the incomplete order as expected.

## What can I decode?

| Qwain type | JSON input |
| --- | --- |
| `int` or a bounded integer | A signed 64-bit integer within the declared range. Quoted digits, fractions and exponents are rejected. |
| `str`, `bool` | A string or a boolean of the corresponding type. |
| `Option[T]` | `null` becomes `None`. A value of type `T` becomes `Some(value)`. |
| `List[T]` | An array. Each element must satisfy `T`. |
| `Dict[str, T]` | An object whose values satisfy `T`. Keys retain their input order. |
| A record | An object with every declared field exactly once, in any order. |

Fields with defaults and fields of type `Option` must also appear. Supply `null` explicitly for an absent option. Decoding never runs a default expression. Records retain declaration order. Duplicate keys are checked after decoding escapes, so `"qty"` and `"q\u0074y"` refer to the same field. Use a named alias for a collection at the root. A local variable with the same name as a type still takes precedence.

## Write JSON from a value

Call `value.to_json()` for a compact UTF-8 string. Here the second call to `from_json` would recover the same order even if the original text had different spacing or field order.

```qwain
fn normalize(text: str) -> Result[str, str]:
	let order = Order.from_json(text) else return
	return Ok(order.to_json())
```

Records use declaration order, dictionaries keep insertion order, and lists keep element order. Keys and strings are escaped, including newlines, so each document fits on one physical line. The encoder adds no final newline. The 1 MiB text limit applies **after** escaping.

`None` becomes `null`. `Some(value)` writes the inner value. Encoding `Some(None)` would lose a level of information, so execution stops with `json.ambiguous_null`. Handle a `Result` before encoding it. Tuples, ranges and user-defined variants have no built-in JSON representation.

An explicit `fn Order.to_json()` takes precedence on a direct call to that method. Encoding a list or record visits its values without calling any methods, including those on nested records.

## Pick a reader

Inside `main`, declare `uses [files.read]` along with any other effects. A positional input path after the source grants permission to that file. For explicit access use `qwain run examples/orders/pick.qw --allow-read examples/orders/paid.json -- examples/orders/paid.json`. Putting a path after `--` alone grants no permission.

For a single document, including a formatted array, read the original UTF-8 text with all its line endings.

```qwain
let text = runtime.files.read_text(path) else return
let orders = Orders.from_json(text) else return
```

For a stream, pass a reducer to [`runtime.files.fold_lines`](quickstart.md#read-one-line-at-a-time). Only the running count needs to survive each order.

```qwain
fn add_order(total: int, line: str) -> Result[int, str]:
	let order = Order.from_json(line) else return
	return Ok(total + units(order))
```

Each row must contain one complete value. A blank row is an error. The first line number in a stream error refers to the file. The coordinates after `at` refer to the JSON text passed to the decoder. Lines and columns start at one, columns count Unicode scalar values, and array indices start at zero.

## Ship an order once

The picking list counts five units. If someone sends the same batch again tomorrow, should the warehouse pack another five?

The [shipment journal](../examples/orders/ship.qw) remembers the items in every paid order. Start in the root of the archive or repository, in a trusted directory where `shipped.json` does not yet exist.

```sh
qwain test examples/orders/ship.qw --typed
qwain run examples/orders/ship.qw --allow-save shipped.json -- init
qwain run examples/orders/ship.qw --allow-read shipped.json --allow-save shipped.json --allow-read examples/orders/paid.json -- examples/orders/paid.json
```

The last command prints `Ship 5 units`. Open `shipped.json`. Order B has no entry because it is still unpaid.

```json
{"A":[{"sku":"tea","qty":2},{"sku":"cup","qty":3}]}
```

Run the last command again. You get `No new shipments`. The replay works even if you remove `--allow-save shipped.json`. No write is needed.

Try a conflict. In a copy of the input, change the tea quantity from 2 to 3. Use that copy's path in both places on the command line. The error says `Order 1: shipment conflict`. No order from the changed batch reaches the journal. You can also inspect the same decision without any files apart from the source.

```sh
qwain why examples/orders/ship.qw '@23' --view summary
```

The program compares item lists in order. A different sequence or a switch from paid to unpaid on a shipped order needs human review. For a separate journal, give its path as the second program argument and use that same path in the grants. The journal and batch are each bounded by the document and execution limits below.

## Save one file

Declare `files.save` in `main` and grant `--allow-save PATH` on the command line. The path passed to `runtime.files.save(path, text)` must match that argument exactly. A positional argument, an import, `--out` or a read grant alone can never authorize a save. With `--allow-save`, grant every input explicitly.

For a new file, Qwain checks that the name is still free when it publishes. For an existing file, also grant `--allow-read PATH` and call `runtime.files.read_text(path)` or [`runtime.files.read_bytes(path)`](quickstart.md#read-and-write-a-binary-file) before saving. Qwain compares the first successful read byte for byte with the file at publication. A second read cannot refresh that snapshot. If the file changed or disappeared, expect `save.changed`. Read it again in a new run before deciding what to keep.

`save` stages the text in memory. An `Ok` from the call means the request was accepted. The CLI writes only after `main` and its contracts succeed. A second save after an accepted request stops the run with `limit.save` and discards both. Until the run finishes, reads still see the file on disk. A failure during publication makes the command fail and withholds stdout. [Checkpoints](quickstart.md#read-one-line-at-a-time) written earlier with `create` survive independently.

The CLI delivers stdout after publication. If delivery fails with `io.stdout`, the file stays saved. Check it before retrying. In this example you can safely replay the same batch to check the journal.

Use an existing, trusted directory on a local filesystem. Choose a regular file with a name of at most 200 UTF-8 bytes. Start with a letter or digit. Letters, digits, spaces, dots, underscores and hyphens are allowed, except for reserved device names and a final space or dot. The target and its immediate parent must not be symbolic links.

Qwain reserves a sibling named `.qwain-<name>.pending`, writes and syncs it, then links it to a new name or replaces the old file by rename. New files require hard link support. If the process stops mid-write, a pending file can remain. On `save.busy`, check for another writer and inspect any leftover file before removing it. Qwain will never reuse that file.

The sibling coordinates Qwain writers. Keep other programs from changing the directory or file between the comparison and rename. This is a new file on disk, with private creation permissions on Unix and directory inheritance on Windows. Do not rely on preservation of the old file's metadata or links, or on recovery after power loss.

### When an open reader blocks a save

On Windows, a process can allow reads and writes while preventing a file from being replaced. The CLI keeps the operation name and reports the OS error number and kind when available.

| Diagnostic | Which step failed? |
| --- | --- |
| `save.read_only` | The destination is marked read-only. Qwain rejects the save before running the program. |
| `save.access os_error=32 kind=Uncategorized` | Qwain could not reopen the file for comparison with read and write access. Check write permissions and sharing settings. |
| `save.replace os_error=5 kind=PermissionDenied` | The contents matched, but Windows refused the rename. Check directory permissions and open readers. |

These are examples. The number and kind depend on the OS and filesystem. Error 5 alone cannot identify the cause. Close all readers before saving. If a reader must stay open, test this on the drive you use. On our Windows NTFS volume, a .NET reader opened with `FileShare.ReadWrite | FileShare.Delete` could keep reading the old bytes while Qwain replaced the file. On our exFAT volume the same reader still blocked replacement. Reopen the path to see the new version.

Qwain does not delete the destination first or retry a failed replacement. Before starting a new run, check for other writers and inspect the current file. A new run must read the state again. If a program trains a model or processes orders, make sure repeating the run will not apply the same work twice.

## Read a diagnostic

The decoder stops at the first problem it encounters. `json.syntax` marks invalid syntax, `json.type` a mismatched kind and `json.range` an integer outside its bounds. Object errors distinguish `json.missing`, `json.duplicate` and `json.unknown`. An unknown key points to its opening quote. Dictionary keys appear as `.*` in paths. These messages omit raw input keys and values. A trace of an example can still include its input.

A document may occupy up to 1 MiB. A stream may contain up to 65,536 lines of at most 65,536 bytes each and up to 64 MiB in total. Arrays and objects stop at 65,536 entries. Decoding allows up to 40 levels below the root, including option payloads. Runtime limits interrupt execution even when the program handles `Err`. The [memory profile](quickstart.md#which-line-spent-the-budget) counts decoder work under `materialize`, including work on a rejected record.
