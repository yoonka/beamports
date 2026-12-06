//! Protocol mode (`--etf`): the beamports protocol on standard input and
//! output. The demonstration mode is unchanged.
use beamports_etf::{
    Term, json,
    message::Outcome,
    payload,
    serve::{self, Program},
};
use std::ffi::OsString;
use tantivy::schema::Value as TantivyValue;
use tantivy::{
    Index, IndexReader, IndexWriter, Term as Key,
    collector::TopDocs,
    doc,
    query::{AllQuery, BooleanQuery, Occur, Query, QueryParser, TermQuery},
    schema::*,
};

const PROGRAM: Program = Program {
    name: "tantiport",
    version: env!("CARGO_PKG_VERSION"),
    operations: &["upsert", "delete", "search", "list", "get"],
    durable: true,
};

struct Store {
    index: Index,
    writer: IndexWriter,
    reader: IndexReader,
    id: Field,
    hierarchy: Field,
    title: Field,
    body: Field,
    payload: Field,
}

pub fn run(path: OsString) -> ! {
    serve::run(&PROGRAM, || open(path).map_err(|e| e.to_string()), handle)
}

fn open(path: OsString) -> tantivy::Result<Store> {
    std::fs::create_dir_all(&path)?;
    let mut schema = Schema::builder();
    let id = schema.add_text_field("id", STRING | STORED);
    let hierarchy = schema.add_text_field("hierarchy", STRING | STORED);
    let title = schema.add_text_field("title", TEXT | STORED);
    let body = schema.add_text_field("body", TEXT);
    let payload = schema.add_text_field("payload", STORED);
    let index = Index::open_or_create(
        tantivy::directory::MmapDirectory::open(&path)?,
        schema.build(),
    )?;
    let writer = index.writer_with_num_threads(1, 50_000_000)?;
    let reader = index.reader()?;
    Ok(Store {
        index,
        writer,
        reader,
        id,
        hierarchy,
        title,
        body,
        payload,
    })
}

fn handle(store: &mut Store, operation: &str, p: &Term) -> Outcome {
    match answer(store, operation, p) {
        Ok(data) => Outcome::Ok(data),
        Err(outcome) => outcome,
    }
}

fn engine(e: impl std::fmt::Display) -> Outcome {
    Outcome::error(e.to_string())
}

fn committed(store: &mut Store) -> Result<Term, Outcome> {
    store.writer.commit().map_err(engine)?;
    store.reader.reload().map_err(engine)?;
    Ok(Term::map([("committed", Term::Bool(true))]))
}

fn answer(store: &mut Store, operation: &str, p: &Term) -> Result<Term, Outcome> {
    match operation {
        "upsert" => {
            let key = payload::text(p, "id")?;
            let hierarchy = payload::text(p, "hierarchy")?;
            let title = payload::optional_text(p, "title")?.unwrap_or("");
            let text = payload::optional_text(p, "text")?.unwrap_or("");
            // The metadata is stored as JSON, which keeps every term of the
            // subset (bytes as {"$base64": ...}) and reads indexes that
            // 1.x wrote.
            let metadata = match p.get("metadata") {
                None | Some(Term::Nil) => Term::map::<&str>([]),
                Some(m @ Term::Map(_)) => m.clone(),
                Some(_) => return Err(Outcome::error("invalid_metadata")),
            };
            let stored =
                json::to_json(&metadata).map_err(|_| Outcome::error("invalid_metadata"))?;
            store
                .writer
                .delete_term(Key::from_field_text(store.id, key));
            store
                .writer
                .add_document(doc!(
                    store.id => key,
                    store.hierarchy => hierarchy,
                    store.title => title,
                    store.body => text,
                    store.payload => stored
                ))
                .map_err(engine)?;
            committed(store)
        }
        "delete" => {
            let key = payload::text(p, "id")?;
            store
                .writer
                .delete_term(Key::from_field_text(store.id, key));
            committed(store)
        }
        "search" | "list" | "get" => {
            let limit = payload::optional_uint(p, "limit")?
                .unwrap_or(100)
                .clamp(1, 100) as usize;
            let offset = payload::optional_uint(p, "offset")?
                .unwrap_or(0)
                .min(1_000_000_000) as usize;
            let base: Box<dyn Query> = if operation == "search" {
                let text = payload::text(p, "query")?;
                if text.len() > 1024 {
                    return Err(Outcome::fail(
                        "query_limit",
                        "the query is longer than 1024 bytes",
                    ));
                }
                // The text is searched as one phrase.
                let phrase = json::to_json(&Term::from(text)).map_err(engine)?;
                Box::new(
                    QueryParser::for_index(&store.index, vec![store.title, store.body])
                        .parse_query(&phrase)
                        .map_err(|e| Outcome::fail("invalid_query", e.to_string()))?,
                )
            } else {
                Box::new(AllQuery)
            };
            let mut clauses = vec![(Occur::Must, base)];
            if operation == "get" {
                let key = payload::text(p, "id")?;
                clauses.push((
                    Occur::Must,
                    Box::new(TermQuery::new(
                        Key::from_field_text(store.id, key),
                        IndexRecordOption::Basic,
                    )),
                ));
            }
            if let Some(h) = payload::optional_text(p, "hierarchy")? {
                clauses.push((
                    Occur::Must,
                    Box::new(TermQuery::new(
                        Key::from_field_text(store.hierarchy, h),
                        IndexRecordOption::Basic,
                    )),
                ));
            }
            let searcher = store.reader.searcher();
            let found = searcher
                .search(
                    &BooleanQuery::new(clauses),
                    &TopDocs::with_limit(limit)
                        .and_offset(offset)
                        .order_by_score(),
                )
                .map_err(engine)?;
            let mut results = Vec::with_capacity(found.len());
            for (_, address) in found {
                let d = searcher.doc::<TantivyDocument>(address).map_err(engine)?;
                let stored = d
                    .get_first(store.payload)
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| Outcome::error("missing_payload"))?;
                let Term::Map(mut metadata) = json::from_json(stored).map_err(engine)? else {
                    return Err(Outcome::error("invalid_payload"));
                };
                let key = d.get_first(store.id).and_then(|v| v.as_str()).unwrap_or("");
                metadata.insert(b"id".to_vec(), Term::from(key));
                results.push(Term::Map(metadata));
            }
            Ok(Term::map([("results", Term::List(results))]))
        }
        _ => Err(Outcome::error("unknown_operation")),
    }
}
