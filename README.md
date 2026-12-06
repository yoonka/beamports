# beamports

Programs that Erlang and Elixir applications run as
[ports](https://www.erlang.org/doc/system/ports.html), and Elixir clients
for them. Each program is a Rust project of its own, with its own
`Cargo.lock`, so each one builds, updates its dependencies and is packaged
independently of the others; the protocol's crate, `etf/`, is inside the
same source tree, and the programs use it by path.

| Directory | What it is |
|---|---|
| [`knotify/`](knotify/) | File system watcher (Rust's notify crate) reporting changes as JSON or Erlang terms |
| [`knotify_ex/`](knotify_ex/) | Elixir client for knotify, the Hex package [knotify_ex](https://hex.pm/packages/knotify_ex) |
| [`duckport/`](duckport/) | SQL on a [DuckDB](https://duckdb.org) database |
| [`oxiport/`](oxiport/) | SPARQL on an [Oxigraph](https://github.com/oxigraph/oxigraph) RDF store |
| [`tantiport/`](tantiport/) | Full-text search with [Tantivy](https://github.com/quickwit-oss/tantivy) |
| [`etf/`](etf/) | The protocol below, the Rust crate `beamports_etf` the three programs are built with |
| [`beamports/`](beamports/) | The `beamports` tool: drives a program that speaks the protocol from a shell, in JSON lines |
| [`etf_port/`](etf_port/) | Elixir client for programs that speak the protocol, the Hex package etf_port |
| [`jsonl_port/`](jsonl_port/) | Elixir client for programs that speak JSON lines, the Hex package jsonl_port (the programs here spoke them until 2.0.0) |

## Programs for programs

duckport, oxiport and tantiport each have their database engine compiled
in: DuckDB, Oxigraph with its RocksDB storage, and Tantivy run inside the
program's own process. Nothing else has to be installed. The programs do
not call the engines' own shells or servers (such as `duckdb` or
`oxigraph serve`) and do not need them.

The engines' command-line tools are made for people: results are
formatted for reading, errors are messages to read, values have to be
written into the query text, and nothing ties an answer to the input that
produced it. These programs are made for another program to drive through
standard input and output. Started with `--etf`, each speaks the protocol
below: Erlang terms, each after its length, in both directions.

- every reply carries its call's `id`, with the data, a failure the
  program declares (`fail`, a port and its details) or an `error`;
- values travel in `params`, apart from the SQL, so nothing has to be
  quoted or escaped, and they keep their types: integers of any size,
  floats, text and bytes;
- a change is answered only once it is durable.

They are meant above all for Erlang and Elixir applications, which run them
as [ports](https://www.erlang.org/doc/system/ports.html). A port is a
separate operating system process: if the program crashes, the port closes
and the application is told, while the Erlang VM keeps running, which a NIF
linking the same C++ code into the VM could not offer. A long query also
runs in the program, not on one of the VM's schedulers. From Erlang, with
`{packet, 4}` doing the framing:

```erlang
Port = open_port({spawn_executable, "/usr/local/bin/duckport"},
                 [{args, ["--etf", "--database", "notes.duckdb"]},
                  {packet, 4}, binary, exit_status, use_stdio]),
Read = fun() -> receive {Port, {data, B}} -> binary_to_term(B, [safe]) end end,
#{<<"type">> := <<"hello">>} = Read(),
#{<<"type">> := <<"state">>, <<"state">> := <<"running">>} = Read(),
port_command(Port, term_to_binary(
    #{<<"type">> => <<"call">>, <<"id">> => 1, <<"operation">> => <<"query">>,
      <<"payload">> => #{<<"sql">> => <<"SELECT 42 AS answer">>, <<"params">> => []}})),
#{<<"type">> := <<"reply">>, <<"id">> := 1,
  <<"ok">> := #{<<"rows">> := [#{<<"answer">> := 42}]}} = Read().
```

From Elixir, [`etf_port`](etf_port/) does this for you: it starts the
program, waits until it runs, matches replies to calls, cancels a call
whose time is up and starts the program again after it exits.

```elixir
{:ok, pid} =
  EtfPort.start_link(
    executable: "/usr/local/bin/duckport",
    args: ["--etf", "--database", "notes.duckdb"]
  )

{:ok, %{"rows" => [%{"answer" => 42}]}} =
  EtfPort.call(pid, "query", %{sql: "SELECT 42 AS answer", params: []})
```

From a shell, the [`beamports`](beamports/) tool turns JSON lines into
calls and the program's messages into JSON lines:

```sh
printf '%s\n' \
  '{"operation":"batch","payload":{"statements":[{"sql":"CREATE TABLE notes (id INTEGER, body VARCHAR)","params":[]},{"sql":"INSERT INTO notes VALUES (?, ?)","params":[1,"first note"]}]}}' \
  '{"operation":"query","payload":{"sql":"SELECT id, body FROM notes WHERE id = ?","params":[1]}}' \
  | beamports jsonl -- duckport --etf --database notes.duckdb
```

```json
{"concurrency":1,"operations":["query","batch"],"program":"duckport","protocol":2,"type":"hello","version":"2.0.0"}
{"dimension":"life","state":"running","type":"state"}
{"id":1,"ok":{"committed":true}}
{"id":2,"ok":{"rows":[{"body":"first note","id":1}]}}
```

knotify is a program of the same kind: a file system watcher that an
application runs as a port, reporting changes as JSON lines or as Erlang
terms, with [`knotify_ex`](knotify_ex/) as its Elixir client.

## Building

Build a program in its own directory, for example:

```sh
cd duckport
cargo build --release
```

The binary is then in that directory's `target/release/`. Each program's
README lists what its build needs besides Rust.

## The protocol

duckport, oxiport and tantiport started with `--etf` speak one protocol on
standard input and output (protocol 2; the `--jsonl` lines of 1.x are
gone, and `beamports jsonl` speaks them for a shell). The crate
[`etf/`](etf/) implements it for a program, [`etf_port`](etf_port/) for an
Elixir caller.

**Framing.** Each message is a 4-byte big-endian length, then that many
bytes: Erlang's `{packet, 4}`. At most 16 MiB a message.

**Terms.** One term per message, in Erlang's external term format (version
131, never compressed), from a bounded subset, the same both ways:
integers of any size, floats, binaries, lists, maps whose keys are
binaries, and the atoms `true`, `false` and `nil`, at most 64 levels
deep. Nothing else is accepted: no other atom, no tuple, pid, reference or
function. Text and bytes are both binaries. A value the subset has no type
for travels as text: a date or a timestamp in ISO 8601, a decimal in its
decimal notation. Erlang reads the terms with `binary_to_term(B, [safe])`.

**Messages**, each a map with `"type"`:

| Type | From | Fields | What |
|---|---|---|---|
| `hello` | program, first | `protocol` (2), `program`, `version`, `operations`, `concurrency` | What the program is, and how many calls it takes at once (1 for the three) |
| `state` | program | `dimension` (`"life"`), `state`, and `reason` where there is one | Life `"running"` once it takes calls: the database is open. `"failed"` before it exits for good |
| `call` | caller | `id` (an integer), `operation`, `payload` (a map) | A call; ids are the caller's, unique while the call lasts |
| `reply` | program | `id`, and one of `ok` (the data), `fail` (`{"port", "details"}`) or `error` (a message) | The answer to a call |
| `cancel` | caller | `id` | The call's time is up; a program that can't stop a call may ignore it |

- `fail` is a failure the program declares, named by a port: duckport's
  `query_failed` (DuckDB refused or couldn't run the SQL),
  `result_limit` and `unsupported_type`, oxiport's `invalid_query`,
  `query_failed` and `result_limit`, tantiport's `invalid_query` and
  `query_limit`. Its details are a map with a `message`.
- `error` is a defect, or a call refused: `unknown_operation`, a payload
  field that is missing or of the wrong type (`missing_sql`,
  `invalid_limit`), `packet_limit` for a reply larger than 16 MiB.
- Every program answers `health` with the protocol, its name, version and
  operations, and `durable`.
- A reply reports success only once the change is durable: committed by
  DuckDB or Tantivy, or flushed by Oxigraph.
- A message a program can't read is answered with an `error` where it
  has an id; otherwise the program writes the reason on standard error and
  exits with status 2. It exits with status 1 when its database doesn't
  open, after the state `"failed"`, and with 0 when its input ends.

Each program's README lists its operations. knotify has a protocol of its
own, described in [`knotify/docs/protocol.md`](knotify/docs/protocol.md).

## Versions and releases

Every project in this repository has the same version, and a release is a
tag `vX.Y.Z` of the whole repository.

- The release workflow builds knotify and the `beamports` tool for
  Linux, macOS, Windows and FreeBSD (15.0 or later), and duckport, oxiport
  and tantiport for Windows, and attaches the archives and their checksums
  to the GitHub release. A run started by hand on a branch builds the same archives
  without publishing them.
- The Windows programs are built for x86_64 and ARM64 with the C runtime
  linked statically: each is one `.exe`, zipped with `LICENSE` and
  `THIRD-PARTY-NOTICES.txt` (generated by cargo-about from
  `.github/release/`). Keep both with the `.exe` when you redistribute it.
- On FreeBSD, the programs are ports in
  [yoonka/freebsd-ports-overlay](https://github.com/yoonka/freebsd-ports-overlay):
  `sysutils/knotify`, `databases/duckport`, `databases/oxiport` and
  `databases/tantiport`. Elsewhere, build duckport, oxiport and tantiport
  from source as described above.
- The Elixir packages (`etf_port`, `knotify_ex`, `jsonl_port`) are
  published to Hex from their directories with `mix hex.publish`.

## License

BSD 3-Clause License, see [LICENSE](LICENSE). It covers everything in this
repository.
