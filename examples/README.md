# Qwain examples

Start in the root of the archive or the repository with `qwain` on your PATH.

| Program | Try changing one rule |
| --- | --- |
| [Ten bottles](shop/factory.qw) | Change `order_b()` to `order_a()` in `request`. [Which contract rules out the shipment?](../docs/repair.md#can-this-factory-fill-the-order) |
| [Checkout](shop/checkout.qw) | Three orders pass. Would they catch a shipping fee on an order of 101? [Find the order that changes](../docs/repair.md#which-helpers-did-an-example-exercise). |
| [Packing trays](shop/trays.qw) | Sixteen parts fill the tray. Where does the tag go? [Check the same edit twice](../docs/repair.md#does-the-tag-fit). |
| [Restoring tabs](tabs.qw) | Should private sessions reopen tabs? [Review a proposed contract](../docs/repair.md#should-private-sessions-restore-tabs). |
| [Job queues](shop/queue.qw) | Two answers support the edit. [Why do both versions fail?](../docs/repair.md#when-both-versions-return-nine) |
| [Studio rental](shop/rental.qw) | Does changing `<=` to `<` change the bill at exactly one hour? [Check every booking](../docs/repair.md#when-do-two-versions-agree). |
| [Two players](shop/pair.qw) | [Ask about a counterexample](../docs/repair.md#keep-a-counterexample) and save your answer as a test. |
| [Read a binary journal](chunks.qw) | [Read in chunks](../docs/quickstart.md#read-a-binary-file-in-chunks) and distinguish a short last chunk from a truncated frame. |
| [Count a block once](block.qw) | [Drop the receipt](../docs/host.md#commit-one-signed-block) and resend the same bytes after a restart. |
| [Forward two frames](forward.qw) | [Try the TLS exchange](../docs/host.md#send-a-batch-over-tls). What can you conclude when the receipt never arrives? |
| [Signed message](signed.qw) | [Run two interpreters on one message](../docs/host.md) with a local Node.js host. What reaches the receiver if the context changes? |
| [Two parcels](shop/freight.qw) | Does it matter which one you hand over first? [Keep your answer and compare two fixes](../docs/repair.md#keep-the-example-while-you-review-a-fix). |
| [Shipping library](postage/qwain.toml) | [Review two updates](../docs/dependencies.md). Which one changes an archived order? [Try a third](../docs/dependencies.md#what-if-both-versions-pass) that passes every example. |
| [Bytes](bytes.qw) | What happens when a prefix ends halfway through a UTF-8 character? |
| [Binary packet](packet.qw) | [Save the payload](../docs/quickstart.md#read-and-write-a-binary-file). Which bytes remain when you strip the header? |
| [Picking list](orders/pick.qw) | [Read JSON orders](../docs/json.md) as an array or one per line. What happens when the last order requests zero units? |
| [Shipment journal](orders/ship.qw) | [Run a batch twice](../docs/json.md#ship-an-order-once). Then change one quantity on a paid order. What should happen to the file? |
| [Boxes per order](packing/order.qw) | Eight items, seven per box. Why does the quote charge for one box? [Check the agent's formula](../docs/repair.md#give-an-agent-one-module) against all 13 examples. Five fail in the original. |
| [Orders above average](orders/before.qw) | [Profile the loop](../docs/quickstart.md#which-line-spent-the-budget) with 512 orders, then try 640. How many times does the [second version](orders/after.qw) add up the orders? |
| [A file of payments](stream.qw) | Change the second number in [amounts.txt](amounts.txt) to `two`. [Run it again](../docs/quickstart.md#read-one-line-at-a-time) and see which line stops the fold. |
| [A saved matrix](list-values.qw) | In `repeated`, change the first row and predict the two other rows. Check all eight examples with `qwain test examples/list-values.qw --typed`. |
| [Picking a winner](podium.qw) | Change `>=` to `>` in `better`. Which participant wins a tie? |
| [A search with a budget](countdown.qw) | For `[75, 42, 95]`, compare one attempt with two. The first score uses an attempt even though the loop skips it. |

```sh
qwain test examples/podium.qw --typed
qwain test examples/countdown.qw --typed
```

## Which callers rely on a default?

The league raises its passing score. [This year's invitation](league/main.qw) depends on the new threshold. [Last year's round](league/cup/round.qwain) passes 70 explicitly. Open `examples/league` and run `qwain project --test --session`. Change the default from 70 to 75, save and press Enter. Four examples run again. Three keep their passing results. [Which three?](../docs/projects.md#check-only-what-changed)

## Which functions call this one?

The [call graph analyzer](impact/main.qw) is written in Qwain. Try it on its own source. If you change [`graph.routes`](impact/graph.qw), which functions should you review?

This exercise needs the [source repository](https://github.com/Qwain-Language/qwain) and Cargo. From its root, use the Rust helper to write direct calls to `self.txt`. Qwain follows them backwards. Use a fresh filename for each run.

```sh
cd examples/impact
cargo run -q --frozen --example export_calls -- main.qw self.txt graph.qw
qwain run main.qw --typed --module graph.qw self.txt graph.routes
```

```text
graph.routes calls: -
Review: inspect -> graph.routes
Review: main -> inspect -> graph.routes
Unreachable from main: -
```

Start with `inspect`. It's the only function that calls `graph.routes` directly. Then check what `main` prints.

| Start with | Look for |
| --- | --- |
| [A warehouse](warehouse.qw) | Reserving three items changes two fields. The examples check both balances and the receipt. |
| [Player registration](records.qw) | `Player(..person, +team, +score)` copies a person's details. If `Person` ever gains a `score` field, Qwain flags the conflict at `+score`. |
| [A tournament](quasimodo/tournament.qwain) | Follow an appeal from a [score sheet](quasimodo/cup.txt) to the [final standings](quasimodo/expected.txt). The reports are in Russian. |
| [The standard library](../std) | See how Qwain implements an aggregate in [stats.qw](../std/stats.qw). |

<details>
<summary>Run the warehouse checks and the tournament</summary>

Start at the repository root with `qwain` on your PATH.

```sh
qwain test examples/warehouse.qw --typed
cd examples/quasimodo
qwain run tournament.qwain --typed --allow-read cup.txt -- cup.txt
```

</details>
