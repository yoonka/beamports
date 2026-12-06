//! Protocol mode (`--etf`): the beamports protocol on standard input and
//! output; a change succeeds only after `Store::flush`. The interactive
//! mode is unchanged.
use beamports_etf::{
    Term, json,
    message::Outcome,
    payload,
    serve::{self, Program},
};
use oxigraph::{
    sparql::results::{QueryResultsFormat, QueryResultsSerializer},
    sparql::{QueryResults, SparqlEvaluator},
    store::Store,
};
use std::ffi::OsString;

const PROGRAM: Program = Program {
    name: "oxiport",
    version: env!("CARGO_PKG_VERSION"),
    operations: &["query", "update"],
    durable: true,
};

/// The most solutions a query answers.
const ROW_LIMIT: usize = 1000;

pub fn run(path: OsString) -> ! {
    serve::run(
        &PROGRAM,
        || Store::open(path).map_err(|e| e.to_string()),
        |store, operation, p| match answer(store, operation, p) {
            Ok(data) => Outcome::Ok(data),
            Err(outcome) => outcome,
        },
    )
}

fn invalid_query(e: impl std::fmt::Display) -> Outcome {
    Outcome::fail("invalid_query", e.to_string())
}

fn failed(e: impl std::fmt::Display) -> Outcome {
    Outcome::fail("query_failed", e.to_string())
}

fn answer(store: &mut Store, operation: &str, p: &Term) -> Result<Term, Outcome> {
    match operation {
        "update" => {
            SparqlEvaluator::new()
                .parse_update(payload::text(p, "sparql")?)
                .map_err(invalid_query)?
                .on_store(store)
                .execute()
                .map_err(failed)?;
            store.flush().map_err(failed)?;
            Ok(Term::map([("committed", Term::Bool(true))]))
        }
        "query" => {
            let results = SparqlEvaluator::new()
                .parse_query(payload::text(p, "sparql")?)
                .map_err(invalid_query)?
                .on_store(store)
                .execute()
                .map_err(failed)?;
            // The SPARQL 1.1 JSON results, as terms: each literal keeps its
            // lexical form, datatype and language.
            let mut bytes = vec![];
            match results {
                QueryResults::Solutions(rows) => {
                    let mut writer = QueryResultsSerializer::from_format(QueryResultsFormat::Json)
                        .serialize_solutions_to_writer(&mut bytes, rows.variables().to_vec())
                        .map_err(failed)?;
                    for (index, row) in rows.enumerate() {
                        if index >= ROW_LIMIT {
                            return Err(Outcome::fail(
                                "result_limit",
                                format!("more than {ROW_LIMIT} solutions"),
                            ));
                        }
                        writer.serialize(&row.map_err(failed)?).map_err(failed)?;
                    }
                    writer.finish().map_err(failed)?;
                }
                QueryResults::Boolean(b) => {
                    QueryResultsSerializer::from_format(QueryResultsFormat::Json)
                        .serialize_boolean_to_writer(&mut bytes, b)
                        .map_err(failed)?;
                }
                _ => return Err(invalid_query("select_or_ask_required")),
            }
            let text = std::str::from_utf8(&bytes).map_err(failed)?;
            json::from_json(text).map_err(failed)
        }
        _ => Err(Outcome::error("unknown_operation")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(store: &mut Store, operation: &str, sparql: &str) -> Result<Term, Outcome> {
        answer(
            store,
            operation,
            &Term::map([("sparql", Term::from(sparql))]),
        )
    }

    #[test]
    fn literals_keep_their_datatype_and_failures_are_declared() {
        let mut store = Store::new().unwrap();
        call(
            &mut store,
            "update",
            r#"INSERT DATA { <http://e/s> <http://e/p> "42"^^<http://www.w3.org/2001/XMLSchema#integer> }"#,
        )
        .unwrap();
        let data = call(&mut store, "query", "SELECT ?o WHERE { ?s ?p ?o }").unwrap();
        let o = &data
            .get("results")
            .and_then(|r| r.get("bindings"))
            .and_then(Term::as_list)
            .unwrap()[0]
            .get("o")
            .cloned()
            .unwrap();
        assert_eq!(o.get("value"), Some(&Term::from("42")));
        assert_eq!(
            o.get("datatype"),
            Some(&Term::from("http://www.w3.org/2001/XMLSchema#integer"))
        );
        let ask = call(&mut store, "query", "ASK { ?s ?p ?o }").unwrap();
        assert_eq!(ask.get("boolean"), Some(&Term::Bool(true)));
        assert!(matches!(
            call(&mut store, "query", "SELEKT"),
            Err(Outcome::Fail { port, .. }) if port == "invalid_query"
        ));
        assert!(matches!(
            call(&mut store, "query", "CONSTRUCT { ?s ?p ?o } WHERE { ?s ?p ?o }"),
            Err(Outcome::Fail { port, .. }) if port == "invalid_query"
        ));
        assert_eq!(
            answer(&mut store, "query", &Term::map::<&str>([])),
            Err(Outcome::error("missing_sparql"))
        );
    }
}
