# Verify a signed message before forwarding it

[The sample](../examples/signed.qw) receives two frames. The first is a message. The second is its signature. Changing the context in the parent stops the same message from reaching the receiver.

```qwain
fn main() -> Result[Unit, IoError] uses [channel.read, crypto.verify, channel.write]:
	let message = runtime.channel.receive() else return
	let signature = runtime.channel.receive() else return
	let valid = runtime.crypto.verify_ml_dsa_65(message, signature) else return
	if not valid:
		return Err("Invalid signature")
	return runtime.channel.send(message)
```

## Try the offline example

Use Node.js 24.8 or later with ML-DSA support. From the unpacked kit, run `node tools/check_channel.cjs ./qwain` on Linux or `node tools/check_channel.cjs .\qwain.exe` on Windows. From a source checkout, build with `cargo build --frozen --release` and pass the binary under `target/release` instead.

[The check](../tools/check_channel.cjs) uses a [public verification vector](../tools/ml-dsa-65-public.json) from [NIST ACVP](https://github.com/usnistgov/ACVP-Server/tree/3adf0837732eab0f801b387692b2db2166687208/gen-val/json-files/ML-DSA-sigVer-FIPS204) (group 3, case 32). It also connects two Qwain processes through an in-memory stream. No listener, private key or network connection is needed.

## Who decides what to trust?

The parent chooses the trusted public key, context, code and peer. Keep its private pipes separate from the peer's messages. A peer with access to the reply pipe could supply its own verification result. Review the Qwain program too. A program granted write access can send bytes without verifying them. Qwain has no sandbox.

[The Node adapter](../tools/channel_host.cjs) uses [Node's crypto.verify](https://nodejs.org/api/crypto.html#cryptoverifyalgorithm-data-key-signature-callback) on the exact bytes with the external, pure ML-DSA-65 interface. Give `mlDsa65(publicKey, context)` a 1,952-byte raw public key and a context of 0–255 bytes as Buffers. Use an empty Buffer for the empty context. The adapter supplies the [RFC 9881](https://www.rfc-editor.org/rfc/rfc9881.html) public key wrapper. The signature is 3,309 bytes. See [FIPS 204](https://csrc.nist.gov/pubs/fips/204/final) for the formats. There is no signing operation.

| Qwain call | Declaration | Parent option | Result |
| --- | --- | --- | --- |
| `runtime.channel.receive()` | `channel.read` | `receive(signal)` | `Result[Bytes, IoError]` |
| `runtime.channel.send(data)` | `channel.write` | `send(data, signal)` | `Result[Unit, IoError]` |
| `runtime.crypto.verify_ml_dsa_65(data, signature)` | `crypto.verify` | `verifier` from `mlDsa65` | `Result[bool, IoError]` |

Only `main` can use these calls. Ordinary `qwain run` denies them. The parent starts `qwain host FILE` for a standalone source or `qwain host DIR --entry NAME` for a project. It grants each callback separately. File and console effects stay unavailable. The adapter requires absolute paths to the CLI and the program.

A successful check gives `Ok(true)` or `Ok(false)`. A wrong signature size gives `Err("crypto.signature_length")` before calling the verifier. A provider failure gives `Err("crypto.provider")` and the Node adapter rejects the run. The adapter reports a closed or truncated channel separately from a length error. A broken exchange closes the bridge. No automatic retry occurs.

## Give each role its own permissions

The parent chooses the role before the first read. Put the two `main` functions in separate files. Both can import pure functions from `shared.qw`. For example, a sender can forward frames while only the receiver checks signatures.

```toml
[project]
entry = "sender.qw"
modules = ["shared.qw"]

[entries]
receiver = "receiver.qw"
```

These are the commands the trusted parent starts on private pipes.

```sh
qwain host . --entry default --channel-read --channel-write
qwain host . --entry receiver --channel-read --channel-write --verify-ml-dsa-65
```

Put `--entry` immediately after the project directory or `qwain.toml`. Use `default` for the file under `[project]`. In the Node adapter, set `source` to the project directory and pass `entry: 'default'` or `entry: 'receiver'` to `run` or `compare`.

Each process checks every effect declared by its selected `main`. A missing grant stops it with exit code 2 before it reads any frame. Choosing a branch inside a single `main` still requires all its declared grants. The manifest selects source files and grants no callbacks.

## Locate a refusal

When `main` returns `Err`, the child exits with code 1 and keeps the error text private. Add `--refusal-line` to get one JSON record on the parent's stderr pipe. With `--budget` the counters appear first, on their own line.

```json
{"schema":"qwain.host.refusal.v1","line":8}
```

The line counts from 1 in the selected entry file. It points to the `return` or propagating `else return` in `main`. If two failures leave through the same statement they share a line. Success and execution traps produce no refusal record. The diagnostic uses no channel operation.

Pass `refusalLine: true` to `run` or `compare` to read `result.refusalLine` on refusal. With that option, `compare` also checks that the two runs declined at the same line. Keep the line local to the trusted parent. It can reveal a branch and can move between revisions.

## Run once or compare

Use `run({cli, source, receive, send, verifier})` to execute once. Add `typed: true` for the typed interpreter. A successful send has already happened if a later call fails. Wait for the write to finish in the callback. A pending callback gets an AbortSignal when the child is stopped.

Use `compare({cli, source, receive, verifier, allowWrite: true})` for a bounded batch with deferred output. It records reads, writes and verification requests in memory, then checks the typed interpreter against that transcript. The second pass never calls the live receiver or the verifier. It must request the same operations on the same bytes and return the same exit status. Only a successful pair returns frames in `output`. Deliver them once from the parent. Keep the source unchanged for both calls. This mode cannot handle a peer waiting for a reply before sending its next message.

`frames(stream)` reads a four-byte unsigned big-endian size followed by exactly that many bytes. Zero means an empty message. The largest frame is 65,536 bytes. Each run allows 16 reads and writes combined, plus 16 verification attempts. These limits include failed host calls. The VM also charges steps against the program's existing budget. The adapter sets a five-second deadline per run by default (`timeoutMs`, 1–30,000). A timeout stops the child. Keep callbacks asynchronous and handle cancellation. The deadline cannot interrupt a blocked parent event loop.

## Leave room for an acknowledgement

`runtime.channel.remaining()` returns the number of reads and writes left in this run as an `int`. Check it **before** receiving the next item. This loop handles one frame per item and sends one receipt. It leaves the next frame with the parent when fewer than two operations remain.

```qwain
fn main() -> Result[Unit, IoError] uses [channel.read, channel.write]:
	let batch = runtime.channel.receive() else return
	let plan = runtime.channel.receive() else return
	let ready = runtime.channel.send(batch) else return
	for i in 0..plan.len():
		if runtime.channel.remaining() < 2:
			break
		let item = runtime.channel.receive() else return
		let ack = runtime.channel.send(item) else return
	return Ok(())
```

Here each byte of `plan` requests one item. Setup costs three operations. Six items use twelve more. With one operation left, the seventh item waits for another run. The parent can count receipts and supply the unsent items with a fresh plan. In an interactive exchange use `run` and wait for each callback to finish. A receipt in this example only echoes the frame. If the receipt promises durable storage, persist the item before acknowledging it.

The query reads a local counter in `main`. It sends no request, grants no access and uses no frame. A failed read or write still counts. Verification has its own counter. If an item spans multiple frames, include all its reads and the receipt in the check. The query cannot reserve capacity or predict other limits, cancellation or a transport failure. A seventeenth operation still fails with `limit.channel`.

## Embedding

Rust embedders can implement the three optional methods on `FileHost` and set their own deadlines. All three default to denial. For the CLI bridge, use private binary pipes with the parent supervising the child's lifetime. Never pass raw socket traffic to stdin.

- Requests contain ASCII `QH1`, one operation byte and a four-byte big-endian payload length. `R` requests a frame with length zero. `W` sends the stated payload. `V` sends the message followed by exactly 3,309 signature bytes outside the stated length.
- Replies contain ASCII `QA1`, one status byte and a four-byte big-endian length. Status zero carries a frame for `R`, no body for `W` or one byte (0 or 1) for `V`. Statuses 1–5 mean denied, closed, timeout, length or provider error and carry no body.
- The flags are `--channel-read`, `--channel-write` and `--verify-ml-dsa-65`. Use `--budget` for counters on stderr. The parent must enforce its own capabilities and quotas. Reject a bad length before allocating a body.

## Send a batch over TLS

[The sender](../examples/forward.qw) forwards two frames. [The receiver](../examples/signed.qw) returns the message only when its signature matches. Both programs run in separate Qwain processes. Their trusted parents own the TCP connection.

Try [the loopback exercise](../tools/check_tls.cjs) from an unpacked kit. It needs Node.js 24.8 or later with ML-DSA support and OpenSSL 3 on PATH. The exercise creates two temporary TLS identities in memory and binds an ephemeral port on `127.0.0.1`. No keys are written to disk.

```sh
node tools/check_tls.cjs ./qwain
```

On Windows use `node tools/check_tls.cjs .\qwain.exe`. The first message arrives once. Changing the message keeps the TLS connection valid but fails the signature check. The exercise also closes a connection after reading both frames without acknowledging them.

### Choose the peer in the parent

[The transport](../tools/channel_tls.cjs) has two entry points. Call each once in its own trusted parent. In these examples `cli`, `sink` and `source` are absolute paths to the CLI, `examples/signed.qw` and `examples/forward.qw`. Supply the credentials and data from your application.

```js
const { acceptOnce } = require('./tools/channel_tls.cjs')
const { mlDsa65 } = require('./tools/channel_host.cjs')

const result = await acceptOnce(
  { address, port, cert: receiverCert, key: receiverKey, peer: senderCert, signal },
  { cli, source: sink, verifier: mlDsa65(publicKey, context), allowWrite: true }
)
if (result.accepted) await handle(result.output[0])
```

```js
const { sendOnce } = require('./tools/channel_tls.cjs')

const inputs = [message, signature]
const receipt = await sendOnce(
  { address, port, cert: senderCert, key: senderKey, peer: receiverCert, signal },
  { cli, source, receive: () => inputs.shift(), allowWrite: true }
)
```

Run the snippets inside async functions. The parent supplies an optional `AbortSignal` and chooses the endpoint. Use a literal IPv4 address on loopback (`127.0.0.1`) or a private network (`10/8`, `172.16/12`, `192.168/16`). Hostnames, wildcard binds and public IPs are refused. Only a listener can set `port: 0`. It can take a third argument, a synchronous callback that receives the assigned port. The listener closes to new connections on the first TCP connection, even if authentication later fails. A stray connection can consume the attempt.

Give each parent its own PEM certificate and private key as Buffers. Exchange the exact peer certificates through a trusted channel in advance. Use distinct self-signed certificates. The listener certificate must list its IP in the subject alternative names. [Node TLS](https://nodejs.org/api/tls.html) checks the certificates in both directions. Each side also matches the exact peer certificate and negotiates `qwain-batch/1` over TLS 1.3. Changing either certificate requires updating the corresponding peer configuration. Keep the ML-DSA verification key and context separate from TLS credentials.

### What does a receipt promise?

The receiver sends a one-byte ready frame (`R`). The sender replies with a one-byte frame count (1–16) and that many data frames. Each frame has the four-byte length described above. The sender waits for each write before starting the next. Each side calls `compare` and also checks both budgets for equality. Only one batch can be consumed on the connection. Further input is discarded on close.

- `accepted: true` (`A`) means the receiver consumed the declared batch and both executions succeeded. The acknowledgement precedes the application's call to `handle`. It cannot confirm durable storage.
- `accepted: false` (`N`) means the receiver rejected the batch. It returns no output to the parent.
- `transport.unconfirmed` means a send began and no valid receipt arrived. The receiver may have accepted the data. There is no automatic retry or duplicate detection across connections. If a repeat could charge a customer twice, use a durable application-level request ID before allowing retries.

One deadline covers connection setup, the two runs on that endpoint and the receipt. Set `timeoutMs` to 1–30,000 milliseconds. The default is 5,000. Cancelling closes the connection and stops the running child. Local callbacks must observe their abort signals. A blocked event loop delays timer delivery. The optional transport grants no socket access to Qwain source.

## Commit one signed block

The receiver saved a block and the connection broke before the receipt arrived. Should you send it again? With the same ledger, you can. The receiver checks the signature again and returns the original position. [Try dropping the receipt](../tools/check_blocks.cjs) and restarting the receiver.

```sh
node tools/check_blocks.cjs ./qwain
```

On Windows use `node tools/check_blocks.cjs .\qwain.exe`. The exercise needs the same Node.js and OpenSSL versions as the TLS example, plus [Node's built-in SQLite module](https://nodejs.org/api/sqlite.html). Node 24 may print an experimental feature warning.

### Set up the receiver

Use one ledger for one application. Choose an absolute path in a private local directory. Provision it once. An existing file causes an error. On restart, open the same ledger by passing the job to `acceptBlock` again. Losing or rolling back this file loses replay protection.

```js
const { createLedger, applyBlock } = require('./tools/block_host.cjs')
const { acceptBlock, sendBlock } = require('./tools/channel_tls.cjs')

const job = {
  cli, source, database, publicKey,
  context: Buffer.from('inventory/events/v1'),
  capacity: 10000
}
createLedger(job)  // Run once during setup.
```

Use absolute paths to the CLI and [block.qw](../examples/block.qw). The example adds the number of bytes in each new message to a running total. The initial state defaults to an empty Buffer. You can pass another Buffer of up to 65,536 bytes as the second argument to `createLedger`.

In separate async functions, use the same endpoint options as the batch example.

```js
// Receiver
const result = await acceptBlock(receiverEndpoint, job)

// Sender
const receipt = await sendBlock(senderEndpoint, { message, signature })
```

For offline replay use `await applyBlock(job, { message, signature })`. It runs the same checks without opening a socket. Its optional third argument takes `signal` and `timeoutMs`.

### What gets committed?

The parent verifies one detached ML-DSA-65 signature over the exact message bytes with the configured 1,952-byte public key. Choose a distinct nonempty context of up to 255 bytes and use it in [Node's signature API](https://nodejs.org/api/crypto.html#cryptoverifyalgorithm-data-key-signature-callback) on both sides. A ledger is bound to that key and context. Neither can come from the peer. Keep the application and its validation rules consistent across restarts.

A successful receipt has `accepted: true`, a one-based `position`, a 32-byte `id` and a `duplicate` flag. The ID is SHA-256 of the message. Signing it again leaves the ID unchanged. If two identical orders should both count, include distinct order IDs **inside the signed bytes**. Arrival order determines position. To require a particular order or check embedded proofs, supply a trusted, side-effect-free `job.validate(message, nextPosition, signal)`. It receives a private copy for each new message and must return or resolve to `true`. Concurrent deliveries can run this check more than once. Callbacks must honour cancellation.

The host passes the previous state to Qwain, then the message in parts and an empty end frame. It grants only channel reads and writes. Both interpreters must consume the entire input, succeed, agree on the transcript and budgets, and return exactly one state frame. The parent records that state and the message ID together in a short [SQLite transaction](https://www.sqlite.org/lang_transaction.html). It checks the current position again before committing. A concurrent duplicate gets the original position. A different block computed against an old state gets `accepted: false`. Database errors can leave the sender without a receipt. A full ledger still acknowledges duplicates and refuses new IDs. There is no automatic eviction.

This guarantee covers the local checkpoint and replay index. It does not extend to an external payment, a second database, or code run by a callback. The ledger retains the latest state and the ID and position of every accepted message. Keep the original messages separately if you need to rebuild it.

### Wire limits

Each TLS connection negotiates `qwain-block/1` and carries one block. The receiver sends a framed `R`. The sender returns a framed four-byte big-endian message length (1–614,400), then frames of exactly 65,536 bytes except for the final part, then a 3,309-byte signature frame. The parent buffers one bounded message for verification. The Qwain frame limit stays at 65,536 bytes.

A refusal is a framed `N`. A successful reply is one frame containing `A` for a new commit or `D` for a duplicate, a four-byte big-endian position and the 32-byte ID. A lost or mismatched reply after sending starts yields `transport.unconfirmed`. There is no automatic retry. A timeout or disconnect cannot undo a commit that already finished.
