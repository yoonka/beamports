# beamports

Programs that Erlang and Elixir applications run as
[ports](https://www.erlang.org/doc/system/ports.html), and Elixir clients
for them. Each program is a Rust project of its own, with its own
`Cargo.lock`, so each one builds, updates its dependencies and is packaged
independently of the others.

| Directory | What it is |
|---|---|
| [`knotify/`](knotify/) | File system watcher (Rust's notify crate) reporting changes as JSON or Erlang terms |
| [`knotify_ex/`](knotify_ex/) | Elixir client for knotify, the Hex package [knotify_ex](https://hex.pm/packages/knotify_ex) |
| [`jsonl_port/`](jsonl_port/) | Elixir client for programs that speak the `--jsonl` protocol below, the Hex package jsonl_port |
| [`duckport/`](duckport/) | SQL on a [DuckDB](https://duckdb.org) database |
| [`oxiport/`](oxiport/) | SPARQL on an [Oxigraph](https://github.com/oxigraph/oxigraph) RDF store |
| [`tantiport/`](tantiport/) | Full-text search with [Tantivy](https://github.com/quickwit-oss/tantivy) |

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
standard input and output. Started with `--jsonl`, the protocol below,
each reads one JSON request per line and writes one JSON reply per line:

- every reply carries the request's `request_id` and `ok`, with either
  `data` or an `error`;
- values travel in `params`, apart from the SQL, so nothing has to be
  quoted or escaped;
- a change is answered only once it is durable.

Anything that can start a process and exchange lines with it can use them,
a shell included:

```sh
printf '%s\n' \
  '{"version":1,"request_id":1,"operation":"batch","payload":{"statements":[{"sql":"CREATE TABLE notes (id INTEGER, body VARCHAR)","params":[]},{"sql":"INSERT INTO notes VALUES (?, ?)","params":[1,"first note"]}]}}' \
  '{"version":1,"request_id":2,"operation":"query","payload":{"sql":"SELECT id, body FROM notes WHERE id = ?","params":[1]}}' \
  | duckport --jsonl --database notes.duckdb
```

```json
{"data":{"committed":true},"ok":true,"request_id":1,"version":1}
{"data":{"rows":[{"body":"first note","id":1}]},"ok":true,"request_id":2,"version":1}
```

They are meant above all for Erlang and Elixir applications, which run them
as [ports](https://www.erlang.org/doc/system/ports.html). A port is a
separate operating system process: if the program crashes, the port closes
and the application is told, while the Erlang VM keeps running, which a NIF
linking the same C++ code into the VM could not offer. A long query also
runs in the program, not on one of the VM's schedulers. From Erlang:

```erlang
Port = open_port({spawn_executable, "/usr/local/bin/duckport"},
                 [{args, ["--jsonl", "--database", "notes.duckdb"]},
                  {line, 16#1000000}, binary, exit_status, use_stdio]),
port_command(Port, [<<"{\"version\":1,\"request_id\":1,\"operation\":\"query\","
                      "\"payload\":{\"sql\":\"SELECT 42 AS answer\",\"params\":[]}}">>, $\n]),
receive
    {Port, {data, {eol, Reply}}} -> Reply
end.
```

From Elixir, [`jsonl_port`](jsonl_port/) does this for you: it starts the
program, matches replies to requests, restarts the program after it exits
and decodes the JSON.

```elixir
{:ok, pid} =
  JsonlPort.start_link(
    executable: "/usr/local/bin/duckport",
    args: ["--jsonl", "--database", "notes.duckdb"]
  )

{:ok, %{"rows" => [%{"answer" => 42}]}} =
  JsonlPort.request(pid, "query", %{sql: "SELECT 42 AS answer", params: []})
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

## The `--jsonl` protocol

duckport, oxiport and tantiport started with `--jsonl` share one request
protocol on standard input and output: one JSON object per line in each
direction, at most 16 MiB per line, answered one at a time in the order
received.

```json
{"version":1,"request_id":7,"operation":"query","payload":{"sql":"SELECT 42 AS answer","params":[]}}
```

```json
{"data":{"rows":[{"answer":42}]},"ok":true,"request_id":7,"version":1}
{"error":"missing_sql","ok":false,"request_id":7,"version":1}
```

- `request_id` is copied into the reply, so a client can match replies to
  requests.
- A request with a `version` other than 1 is answered with the error
  `incompatible_protocol`.
- Every program answers `health` with the protocol version and its list of
  operations.
- A reply reports success only once the change is durable: committed by
  DuckDB or Tantivy, or flushed by Oxigraph.
- A line that is not JSON ends the program.

Each program's README lists its operations. [`jsonl_port`](jsonl_port/) is
the Elixir client for the protocol. knotify has a protocol of its
own, described in [`knotify/docs/protocol.md`](knotify/docs/protocol.md).

## Versions and releases

Every project in this repository has the same version, and a release is a
tag `vX.Y.Z` of the whole repository.

- The release workflow builds knotify for Linux, macOS, Windows and
  FreeBSD (15.0 or later), and duckport, oxiport and tantiport for
  Windows, and attaches the archives and their checksums to the GitHub
  release. A run started by hand on a branch builds the same archives
  without publishing them.
- The Windows programs are built for x86_64 and ARM64 with the C runtime
  linked statically: each is one `.exe`, zipped with `LICENSE` and
  `THIRD-PARTY-NOTICES.txt` (generated by cargo-about from
  `.github/release/`). Keep both with the `.exe` when you redistribute it.
- On FreeBSD, all four programs are ports in
  [yoonka/freebsd-ports-overlay](https://github.com/yoonka/freebsd-ports-overlay):
  `sysutils/knotify`, `databases/duckport`, `databases/oxiport` and
  `databases/tantiport`. Elsewhere, build duckport, oxiport and tantiport
  from source as described above.
- The Elixir packages are published to Hex from their directories with
  `mix hex.publish`.

## License

BSD 3-Clause License, see [LICENSE](LICENSE). It covers everything in this
repository.
