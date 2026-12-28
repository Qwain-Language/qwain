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

Only `main` can use these calls. Ordinary `qwain run` denies them. Neither a project manifest nor a test, editor request or audit grants access. The parent starts `qwain host FILE` with a separate flag for each supplied callback. This command accepts one self-contained source file. File and console effects are unavailable. The adapter requires absolute paths to the CLI and the program.

A successful check gives `Ok(true)` or `Ok(false)`. A wrong signature size gives `Err("crypto.signature_length")` before calling the verifier. A provider failure gives `Err("crypto.provider")` and the Node adapter rejects the run. The adapter reports a closed or truncated channel separately from a length error. A broken exchange closes the bridge. No automatic retry occurs.

## Run once or compare

Use `run({cli, source, receive, send, verifier})` to execute once. Add `typed: true` for the typed interpreter. A successful send has already happened if a later call fails. Wait for the write to finish in the callback. A pending callback gets an AbortSignal when the child is stopped.

Use `compare({cli, source, receive, verifier, allowWrite: true})` for a bounded batch with deferred output. It records reads, writes and verification requests in memory, then checks the typed interpreter against that transcript. The second pass never calls the live receiver or the verifier. It must request the same operations on the same bytes and return the same exit status. Only a successful pair returns frames in `output`. Deliver them once from the parent. Keep the source unchanged for both calls. This mode cannot handle a peer waiting for a reply before sending its next message.

`frames(stream)` reads a four-byte unsigned big-endian size followed by exactly that many bytes. Zero means an empty message. The largest frame is 65,536 bytes. Each run allows 16 reads and writes combined, plus 16 verification attempts. These limits include failed host calls. The VM also charges steps against the program's existing budget. The adapter sets a five-second deadline per run by default (`timeoutMs`, 1–30,000). A timeout stops the child. Keep callbacks asynchronous and handle cancellation. The deadline cannot interrupt a blocked parent event loop.

## Embedding

Rust embedders can implement the three optional methods on `FileHost` and set their own deadlines. All three default to denial. For the CLI bridge, use private binary pipes with the parent supervising the child's lifetime. Never pass raw socket traffic to stdin.

- Requests contain ASCII `QH1`, one operation byte and a four-byte big-endian payload length. `R` requests a frame with length zero. `W` sends the stated payload. `V` sends the message followed by exactly 3,309 signature bytes outside the stated length.
- Replies contain ASCII `QA1`, one status byte and a four-byte big-endian length. Status zero carries a frame for `R`, no body for `W` or one byte (0 or 1) for `V`. Statuses 1–5 mean denied, closed, timeout, length or provider error and carry no body.
- The flags are `--channel-read`, `--channel-write` and `--verify-ml-dsa-65`. Use `--budget` for counters on stderr. The parent must enforce its own capabilities and quotas. Reject a bad length before allocating a body.
