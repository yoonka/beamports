# duckport

Runs SQL against a [DuckDB](https://duckdb.org) database file. It reads
calls on standard input and answers on standard output, so that an Erlang
or Elixir application can run it as a port.

## Building

```sh
cargo build --release
```

DuckDB 2.0 is compiled from source (the duckdb crate's `bundled` feature),
which needs a C++ compiler and takes a while. The crate's default features
are off: they would only download a prebuilt library, which the bundled
build does not use.

DuckDB 2.0 opens database files written by DuckDB 1.x and keeps their
format, so they stay readable by 1.x. New files get the 2.0 format, which
DuckDB 1.x cannot read.

## Line mode

```sh
duckport --database analytics.duckdb
```

Each line on standard input is one SQL statement, executed once. Each
answer is one line, `{"rows":[{"column":value,...},...]}` or
`{"error":"message"}`. The database file is created if it does not exist.

## Protocol mode

```sh
duckport --etf --database analytics.duckdb
```

The protocol is described in the [repository README](../README.md#the-protocol);
`beamports jsonl -- duckport --etf --database analytics.duckdb` drives it
with JSON lines. Operations:

| Operation | Payload | Data in the reply |
|---|---|---|
| `health` | none | `{"protocol":2,"program":"duckport","version":...,"operations":["query","batch"],"durable":true}` |
| `query` | `{"sql":"...","params":[...]}` | `{"rows":[...]}`, at most 1000 rows |
| `batch` | `{"statements":[{"sql":"...","params":[...]},...]}` | `{"committed":true}`, after all statements ran in one transaction |

- `params` is required (it may be empty) and binds the statement's `?`
  placeholders: `nil`, booleans, integers (up to 128 bits, as BIGINT or
  HUGEINT), floats (DOUBLE), and binaries, as VARCHAR when they are UTF-8
  and as BLOB otherwise (cast in SQL where another type is meant).
- Result values keep their types: integers of every width (HUGEINT and
  UHUGEINT included) are integers, FLOAT and DOUBLE floats, VARCHAR and
  ENUM text, BLOB bytes. DECIMAL comes as its decimal text; DATE, TIME and
  TIMESTAMP as ISO 8601 text (a TIMESTAMP WITH TIME ZONE ends in `Z`, in
  UTC), an INTERVAL as an ISO 8601 duration (`P14M3DT1.5S`). LIST and
  ARRAY are lists, STRUCT a map, MAP a list of `{"key", "value"}` maps,
  UNION its member's value. NaN and the infinities are the text `NaN`,
  `Infinity` and `-Infinity`.
- DuckDB refusing a statement fails the call with the port
  `query_failed`, more than 1000 rows with `result_limit`, a column of a
  type with no term with `unsupported_type`; the details carry DuckDB's
  message.

## License

BSD 3-Clause License, see [LICENSE](../LICENSE).
