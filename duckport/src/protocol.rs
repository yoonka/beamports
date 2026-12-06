//! Protocol mode (`--etf`): the beamports protocol on standard input and
//! output; correlated parameterized queries and atomic mutation batches.
//! The line mode is unchanged.
use beamports_etf::{
    Term,
    message::Outcome,
    payload,
    serve::{self, Program},
};
use duckdb::{
    Connection,
    arrow::datatypes::DataType,
    params_from_iter,
    types::{TimeUnit, Value, ValueRef},
};
use std::ffi::OsString;

const PROGRAM: Program = Program {
    name: "duckport",
    version: env!("CARGO_PKG_VERSION"),
    operations: &["query", "batch"],
    durable: true,
};

/// The most rows a query answers.
const ROW_LIMIT: usize = 1000;

pub fn run(path: OsString) -> ! {
    serve::run(
        &PROGRAM,
        || Connection::open(path).map_err(|e| e.to_string()),
        |conn, operation, p| match answer(conn, operation, p) {
            Ok(data) => Outcome::Ok(data),
            Err(outcome) => outcome,
        },
    )
}

// DuckDB refused the statement or couldn't run it.
fn refused(e: duckdb::Error) -> Outcome {
    Outcome::fail("query_failed", e.to_string())
}

fn answer(conn: &mut Connection, operation: &str, p: &Term) -> Result<Term, Outcome> {
    match operation {
        "query" => query(conn, p),
        "batch" => {
            let statements = payload::list(p, "statements")?;
            let tx = conn.transaction().map_err(refused)?;
            for statement in statements {
                let sql = payload::text(statement, "sql")?;
                let args = parameters(statement)?;
                tx.execute(sql, params_from_iter(args.iter()))
                    .map_err(refused)?;
            }
            tx.commit().map_err(refused)?;
            Ok(Term::map([("committed", Term::Bool(true))]))
        }
        _ => Err(Outcome::error("unknown_operation")),
    }
}

/// A statement's `params`: nil, booleans, integers (to 128 bits), floats,
/// and binaries, as VARCHAR when they are UTF-8 and as BLOB otherwise.
fn parameters(statement: &Term) -> Result<Vec<Value>, Outcome> {
    payload::list(statement, "params")?
        .iter()
        .map(|t| {
            Ok(match t {
                Term::Nil => Value::Null,
                Term::Bool(b) => Value::Boolean(*b),
                Term::Int(n) => match i64::try_from(*n) {
                    Ok(n) => Value::BigInt(n),
                    Err(_) => Value::HugeInt(*n),
                },
                Term::Float(f) => Value::Double(*f),
                Term::Binary(b) => match std::str::from_utf8(b) {
                    Ok(s) => Value::Text(s.to_string()),
                    Err(_) => Value::Blob(b.clone()),
                },
                _ => return Err(Outcome::error("invalid_parameter")),
            })
        })
        .collect()
}

fn query(conn: &Connection, p: &Term) -> Result<Term, Outcome> {
    let sql = payload::text(p, "sql")?;
    let args = parameters(p)?;
    let mut stmt = conn.prepare(sql).map_err(refused)?;
    let mut rows = stmt.query(params_from_iter(args.iter())).map_err(refused)?;
    let statement = rows
        .as_ref()
        .ok_or_else(|| Outcome::error("missing_result_statement"))?;
    let names = statement.column_names();
    // A TIMESTAMP WITH TIME ZONE is an instant: its text ends in Z.
    let zoned: Vec<bool> = (0..names.len())
        .map(|i| matches!(statement.column_type(i), DataType::Timestamp(_, Some(_))))
        .collect();
    let mut result = Vec::new();
    while let Some(row) = rows.next().map_err(refused)? {
        if result.len() >= ROW_LIMIT {
            return Err(Outcome::fail(
                "result_limit",
                format!("more than {ROW_LIMIT} rows"),
            ));
        }
        let mut columns = Vec::with_capacity(names.len());
        for (i, name) in names.iter().enumerate() {
            let value = row.get_ref(i).map_err(refused)?;
            columns.push((name.as_str(), cell(value, zoned[i], name)?));
        }
        result.push(Term::map(columns));
    }
    Ok(Term::map([("rows", Term::List(result))]))
}

fn cell(value: ValueRef<'_>, zoned: bool, column: &str) -> Result<Term, Outcome> {
    Ok(match value {
        ValueRef::Timestamp(unit, t) => Term::from(timestamp(unit, t, zoned)),
        ValueRef::Text(b) => Term::Binary(b.to_vec()),
        ValueRef::Blob(b) | ValueRef::Geometry(b) => Term::Binary(b.to_vec()),
        other => term(other.to_owned()).ok_or_else(|| {
            Outcome::fail(
                "unsupported_type",
                format!("column {column} has a type with no term"),
            )
        })?,
    })
}

/// A DuckDB value as a term: integers as integers of any size, BLOB as
/// bytes, DECIMAL, dates, times and intervals as ISO 8601 or decimal text,
/// LIST and ARRAY as lists, STRUCT as maps, MAP as a list of `key` and
/// `value` maps, ENUM as its text, UNION as its member's value.
fn term(value: Value) -> Option<Term> {
    Some(match value {
        Value::Null => Term::Nil,
        Value::Boolean(b) => Term::Bool(b),
        Value::TinyInt(n) => Term::from(n),
        Value::SmallInt(n) => Term::from(n),
        Value::Int(n) => Term::from(n),
        Value::BigInt(n) => Term::from(n),
        Value::HugeInt(n) => Term::from(n),
        Value::UHugeInt(n) => Term::from(n),
        Value::UTinyInt(n) => Term::from(n),
        Value::USmallInt(n) => Term::from(n),
        Value::UInt(n) => Term::from(n),
        Value::UBigInt(n) => Term::from(n),
        Value::Float(f) => Term::float(f64::from(f)),
        Value::Double(f) => Term::float(f),
        Value::Decimal(d) => Term::from(d.to_string()),
        Value::Timestamp(unit, t) => Term::from(timestamp(unit, t, false)),
        Value::Text(s) | Value::Enum(s) => Term::from(s),
        Value::Blob(b) | Value::Geometry(b) => Term::Binary(b),
        Value::Date32(days) => Term::from(date(days)),
        Value::Time64(unit, t) => Term::from(time_of_day(unit, t)),
        Value::Interval {
            months,
            days,
            nanos,
        } => Term::from(interval(months, days, nanos)),
        Value::List(v) | Value::Array(v) => {
            Term::List(v.into_iter().map(term).collect::<Option<_>>()?)
        }
        Value::Struct(fields) => Term::Map(
            fields
                .iter()
                .map(|(k, v)| Some((k.as_bytes().to_vec(), term(v.clone())?)))
                .collect::<Option<_>>()?,
        ),
        Value::Map(entries) => Term::List(
            entries
                .iter()
                .map(|(k, v)| {
                    Some(Term::map([
                        ("key", term(k.clone())?),
                        ("value", term(v.clone())?),
                    ]))
                })
                .collect::<Option<_>>()?,
        ),
        Value::Union(v) => term(*v)?,
        _ => return None,
    })
}

// Days since 1970-01-01 as a proleptic Gregorian date (H. Hinnant's
// civil_from_days).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

fn ymd(days: i64) -> String {
    let (y, m, d) = civil(days);
    if (0..=9999).contains(&y) {
        format!("{y:04}-{m:02}-{d:02}")
    } else {
        format!("{y:+05}-{m:02}-{d:02}")
    }
}

/// DuckDB keeps `infinity` and `-infinity` at the ends of the range.
fn date(days: i32) -> String {
    match days {
        i32::MAX => "infinity".into(),
        d if d == -i32::MAX => "-infinity".into(),
        d => ymd(i64::from(d)),
    }
}

// A count of `unit` as whole seconds and nanoseconds.
fn split(unit: TimeUnit, t: i64) -> (i64, u32, usize) {
    let (per_second, digits) = match unit {
        TimeUnit::Second => (1, 0),
        TimeUnit::Millisecond => (1_000, 3),
        TimeUnit::Microsecond => (1_000_000, 6),
        TimeUnit::Nanosecond => (1_000_000_000, 9),
    };
    let seconds = t.div_euclid(per_second);
    let fraction = t.rem_euclid(per_second);
    let nanos = (fraction * (1_000_000_000 / per_second)) as u32;
    (seconds, nanos, digits)
}

fn clock(seconds_of_day: i64, nanos: u32, digits: usize) -> String {
    let (h, m, s) = (
        seconds_of_day / 3600,
        seconds_of_day / 60 % 60,
        seconds_of_day % 60,
    );
    let mut text = format!("{h:02}:{m:02}:{s:02}");
    if nanos > 0 && digits > 0 {
        let fraction = format!("{nanos:09}");
        text.push('.');
        text.push_str(&fraction[..digits]);
    }
    text
}

fn timestamp(unit: TimeUnit, t: i64, zoned: bool) -> String {
    match t {
        i64::MAX => return "infinity".into(),
        t if t == -i64::MAX => return "-infinity".into(),
        _ => {}
    }
    let (seconds, nanos, digits) = split(unit, t);
    let mut text = format!(
        "{}T{}",
        ymd(seconds.div_euclid(86_400)),
        clock(seconds.rem_euclid(86_400), nanos, digits)
    );
    if zoned {
        text.push('Z');
    }
    text
}

fn time_of_day(unit: TimeUnit, t: i64) -> String {
    let (seconds, nanos, digits) = split(unit, t);
    clock(seconds, nanos, digits)
}

/// An interval as an ISO 8601 duration: `P<months>M<days>DT<seconds>S`.
fn interval(months: i32, days: i32, nanos: i64) -> String {
    let seconds = nanos / 1_000_000_000;
    let fraction = (nanos % 1_000_000_000).unsigned_abs();
    let mut text = format!("P{months}M{days}DT{seconds}");
    if fraction > 0 {
        if seconds == 0 && nanos < 0 {
            text = format!("P{months}M{days}DT-0");
        }
        let digits = format!("{fraction:09}");
        text.push('.');
        text.push_str(digits.trim_end_matches('0'));
    }
    text.push('S');
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_and_times_as_iso_8601() {
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(date(-1), "1969-12-31");
        assert_eq!(date(19_723), "2024-01-01");
        assert_eq!(date(i32::MAX), "infinity");
        assert_eq!(
            timestamp(TimeUnit::Microsecond, 1_704_067_200_123_456, false),
            "2024-01-01T00:00:00.123456"
        );
        assert_eq!(
            timestamp(TimeUnit::Microsecond, -1, true),
            "1969-12-31T23:59:59.999999Z"
        );
        assert_eq!(timestamp(TimeUnit::Second, 0, true), "1970-01-01T00:00:00Z");
        assert_eq!(
            time_of_day(TimeUnit::Microsecond, 3_723_000_500),
            "01:02:03.000500"
        );
        assert_eq!(interval(14, 3, 1_500_000_000), "P14M3DT1.5S");
        assert_eq!(interval(0, 0, 0), "P0M0DT0S");
        assert_eq!(interval(0, 0, -500_000_000), "P0M0DT-0.5S");
    }

    fn rows(conn: &Connection, sql: &str, params: Vec<Term>) -> Result<Term, Outcome> {
        query(
            conn,
            &Term::map([("sql", Term::from(sql)), ("params", Term::List(params))]),
        )
    }

    #[test]
    fn values_keep_their_types() {
        let conn = Connection::open_in_memory().unwrap();
        let data = rows(
            &conn,
            "SELECT 9223372036854775807::BIGINT AS big, 170141183460469231731687303715884105727::HUGEINT AS huge,
                    '\\xFF\\x00'::BLOB AS bytes, 1.25::DECIMAL(10,2) AS dec, DATE '2024-02-29' AS day,
                    TIMESTAMPTZ '2024-01-01 00:00:00+00' AS at, [1, 2] AS list, {'a': 1} AS st,
                    MAP {'k': 'v'} AS m, NULL AS nothing, ? AS echoed, ? AS blob",
            vec![Term::Int(1 << 70), Term::Binary(vec![0xff])],
        )
        .unwrap();
        let row = &data.get("rows").unwrap().as_list().unwrap()[0];
        assert_eq!(row.get("big"), Some(&Term::Int(i64::MAX as i128)));
        assert_eq!(row.get("huge"), Some(&Term::Int(i128::MAX)));
        assert_eq!(row.get("bytes"), Some(&Term::Binary(vec![0xff, 0])));
        assert_eq!(row.get("dec"), Some(&Term::from("1.25")));
        assert_eq!(row.get("day"), Some(&Term::from("2024-02-29")));
        assert_eq!(row.get("at"), Some(&Term::from("2024-01-01T00:00:00Z")));
        assert_eq!(
            row.get("list"),
            Some(&Term::List(vec![Term::Int(1), Term::Int(2)]))
        );
        assert_eq!(row.get("st"), Some(&Term::map([("a", Term::Int(1))])));
        assert_eq!(
            row.get("m"),
            Some(&Term::List(vec![Term::map([
                ("key", Term::from("k")),
                ("value", Term::from("v"))
            ])]))
        );
        assert_eq!(row.get("nothing"), Some(&Term::Nil));
        assert_eq!(row.get("echoed"), Some(&Term::Int(1 << 70)));
        assert_eq!(row.get("blob"), Some(&Term::Binary(vec![0xff])));
    }

    #[test]
    fn a_refused_statement_and_too_many_rows_are_declared_failures() {
        let conn = Connection::open_in_memory().unwrap();
        assert!(matches!(
            rows(&conn, "SELEKT 1", vec![]),
            Err(Outcome::Fail { port, .. }) if port == "query_failed"
        ));
        assert!(matches!(
            rows(&conn, "SELECT * FROM range(1001)", vec![]),
            Err(Outcome::Fail { port, .. }) if port == "result_limit"
        ));
        assert_eq!(
            query(&conn, &Term::map([("sql", Term::from("SELECT 1"))])),
            Err(Outcome::error("missing_params"))
        );
    }

    #[test]
    fn a_batch_is_one_transaction() {
        let mut conn = Connection::open_in_memory().unwrap();
        let statement = |sql: &str, params: Vec<Term>| {
            Term::map([("sql", Term::from(sql)), ("params", Term::List(params))])
        };
        let batch = |statements: Vec<Term>| Term::map([("statements", Term::List(statements))]);
        answer(
            &mut conn,
            "batch",
            &batch(vec![statement(
                "CREATE TABLE t (n INTEGER PRIMARY KEY)",
                vec![],
            )]),
        )
        .unwrap();
        let failed = answer(
            &mut conn,
            "batch",
            &batch(vec![
                statement("INSERT INTO t VALUES (?)", vec![Term::Int(1)]),
                statement("INSERT INTO t VALUES (?)", vec![Term::Int(1)]),
            ]),
        );
        assert!(matches!(failed, Err(Outcome::Fail { .. })));
        let count = rows(&conn, "SELECT count(*) AS n FROM t", vec![]).unwrap();
        assert_eq!(
            count.get("rows").unwrap().as_list().unwrap()[0].get("n"),
            Some(&Term::Int(0))
        );
    }
}
