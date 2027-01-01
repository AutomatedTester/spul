//! Deleting the documents whose time is over by the session's clock, as
//! MongoDB does by the machine's: those that an index with
//! `expireAfterSeconds` says have a date at least that long ago.

use std::time::{Duration, Instant};

use async_trait::async_trait;
use bson::{doc, Bson, DateTime, Document};
use spul_protocol::tool::ToolResult;

use super::{ask, ask_unless, internal, ANSWER};
use crate::engine::Clock;

/// How long a delete may take before it is looked at why. What a transaction
/// holds cannot go until that ends, which may itself wait for the clock: it
/// goes at a later stop.
const LOOK: Duration = Duration::from_millis(500);
/// As `LOOK`, for what a transaction held at the last stop.
const LOOK_AGAIN: Duration = Duration::from_millis(50);
/// The error that says a command took longer than it may.
const TOO_LONG: i32 = 50;
/// The errors that say a collection is no longer there: it is not found, a
/// view now, dropped meanwhile, or its database is being dropped.
const GONE: [i32; 4] = [26, 166, 175, 215];
/// More collections than any app has, as an answer has only the first 101 if
/// it is not told otherwise.
const ALL: i32 = 1_000_000;

/// The clock of a server's documents.
#[derive(Debug)]
pub(super) struct Expiry {
    port: u16,
    /// What a transaction held at the last stop.
    held: Vec<Rule>,
}

/// What one index says about the documents of a collection.
#[derive(Debug, Clone, PartialEq)]
struct Rule {
    database: String,
    collection: String,
    field: String,
    after_s: f64,
    /// The documents that the index has, if not all.
    only: Option<Document>,
    /// How the index compares the words in `only`.
    collation: Document,
}

impl Expiry {
    pub(super) fn of(port: u16) -> Expiry {
        Expiry {
            port,
            held: Vec::new(),
        }
    }

    /// What every index says that is there now.
    async fn rules(&self) -> ToolResult<Vec<Rule>> {
        let expires = doc! {"md.indexes.spec.expireAfterSeconds": {"$exists": true}};
        let about = doc! {"db": 1, "name": 1, "type": 1, "md.indexes": 1};
        let list = doc! {
            "aggregate": 1,
            "pipeline": [{"$listCatalog": {}}, {"$match": expires}, {"$project": about}],
            "cursor": {"batchSize": ALL},
        };
        let listed = ask(self.port, "admin", list).await?;
        let cursor = listed.get_document("cursor");
        let collections = cursor.and_then(|cursor| cursor.get_array("firstBatch"));
        let collections = collections
            .map_err(|e| internal(format!("what MongoDB says of its collections: {e}")))?;
        let collections = collections.iter().filter_map(Bson::as_document);
        Ok(collections.flat_map(rules_of).collect())
    }

    /// Deletes the documents that are over by `now_ms`, or as many of them as
    /// can go now. Gives whether that is all.
    async fn delete(&self, rule: &Rule, now_ms: f64) -> ToolResult<bool> {
        // A date is whole milliseconds.
        let until = (now_ms - rule.after_s * 1000.0).floor();
        let over = doc! {&rule.field: {"$lte": DateTime::from_millis(until as i64)}};
        let over = match &rule.only {
            Some(only) => doc! {"$and": [over, only.clone()]},
            None => over,
        };
        let again = self.held.contains(rule);
        let look = if again { LOOK_AGAIN } else { LOOK };
        let delete = doc! {
            "delete": &rule.collection,
            "deletes": [{"q": &over, "limit": 0, "collation": &rule.collation}],
            "maxTimeMS": look.as_millis() as i64,
        };
        let count = doc! {
            "count": &rule.collection,
            "query": &over,
            "collation": &rule.collation,
        };
        let fine = |answer: &Document| says(answer, &[TOO_LONG]) || says(answer, &GONE);
        let begun = Instant::now();
        let mut left = i32::MAX;
        loop {
            let deleted = ask_unless(self.port, &rule.database, delete.clone(), fine).await?;
            if !says(&deleted, &[TOO_LONG]) {
                return Ok(true);
            }
            // There may just be many of them, which takes its time.
            if self.in_transaction().await? {
                let counted = ask(self.port, &rule.database, count.clone()).await?;
                let now = counted.get_i32("n").unwrap_or_default();
                if again || now >= left {
                    return Ok(false);
                }
                left = now;
            } else if begun.elapsed() > ANSWER {
                let (database, collection) = (&rule.database, &rule.collection);
                return Err(internal(format!(
                    "MongoDB database {database}: what expired in {collection} was not deleted \
                     in {} s",
                    ANSWER.as_secs()
                )));
            }
        }
    }

    /// Whether anyone has a transaction open.
    async fn in_transaction(&self) -> ToolResult<bool> {
        let status = ask(self.port, "admin", doc! {"serverStatus": 1}).await?;
        let transactions = status.get_document("transactions").ok();
        let open = transactions.and_then(|of| of.get("currentOpen"));
        Ok(open.and_then(number).is_some_and(|open| open > 0.0))
    }
}

/// Whether an answer, or what it says of a write or of saving it, has one of
/// these errors.
fn says(answer: &Document, errors: &[i32]) -> bool {
    let writes = answer.get_array("writeErrors").ok();
    let write = writes.and_then(|writes| writes.first()?.as_document());
    let saving = answer.get_document("writeConcernError").ok();
    let mut codes = [Some(answer), write, saving].into_iter().flatten();
    codes.any(|of| of.get_i32("code").is_ok_and(|code| errors.contains(&code)))
}

fn number(it: &Bson) -> Option<f64> {
    match it {
        Bson::Int32(n) => Some(f64::from(*n)),
        Bson::Int64(n) => Some(*n as f64),
        Bson::Double(n) => Some(*n),
        _ => None,
    }
}

/// What the indexes of `collection` say, as `$listCatalog` has it. MongoDB's
/// own collections, and those of a time series, go by rules of their own.
fn rules_of(collection: &Document) -> Vec<Rule> {
    let text = |key: &str| collection.get_str(key).unwrap_or_default();
    let (database, name) = (text("db"), text("name"));
    let own = ["admin", "config", "local"].contains(&database) || name.starts_with("system.");
    if own || text("type") != "collection" {
        return Vec::new();
    }
    let indexes = collection
        .get_document("md")
        .and_then(|md| md.get_array("indexes"));
    let indexes = indexes.into_iter().flatten().filter_map(Bson::as_document);
    let rule = |index: &Document| {
        let spec = index.get_document("spec").ok()?;
        // MongoDB goes by whole seconds.
        let after_s = number(spec.get("expireAfterSeconds")?)?.trunc();
        // Of a hashed index, say, it is a word, and MongoDB deletes nothing.
        let (field, order) = spec.get_document("key").ok()?.iter().next()?;
        number(order)?;
        // One that is being built has not all documents yet. Not a number is
        // never.
        if !index.get_bool("ready").unwrap_or(false) || after_s.is_nan() {
            return None;
        }
        Some(Rule {
            database: database.to_owned(),
            collection: name.to_owned(),
            field: field.clone(),
            after_s,
            only: spec.get_document("partialFilterExpression").ok().cloned(),
            // Else the delete would go by the collection's.
            collation: match spec.get_document("collation") {
                Ok(collation) => collation.clone(),
                Err(_) => doc! {"locale": "simple"},
            },
        })
    };
    indexes.filter_map(rule).collect()
}

#[async_trait]
impl Clock for Expiry {
    async fn set(&mut self, now_ms: f64) -> ToolResult<()> {
        let mut held = Vec::new();
        for rule in self.rules().await? {
            if !self.delete(&rule, now_ms).await? {
                held.push(rule);
            }
        }
        self.held = held;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_index_of_the_apps_own_that_is_ready_deletes() {
        let collection = |db: &str, name: &str, kind: &str, after: Bson, ready: bool| {
            let spec = doc! {"key": {"at": 1}, "name": "at_1", "expireAfterSeconds": after};
            let id = doc! {"spec": {"key": {"_id": 1}, "name": "_id_"}, "ready": true};
            let indexes = vec![id, doc! {"spec": spec, "ready": ready}];
            rules_of(&doc! {"db": db, "name": name, "type": kind, "md": {"indexes": indexes}})
        };
        let rule = Rule {
            database: "shop".into(),
            collection: "orders".into(),
            field: "at".into(),
            after_s: 60.0,
            only: None,
            collation: doc! {"locale": "simple"},
        };
        for after in [Bson::Int32(60), Bson::Int64(60), Bson::Double(60.9)] {
            let rules = collection("shop", "orders", "collection", after, true);
            assert_eq!(rules, std::slice::from_ref(&rule));
        }
        let s = || Bson::Int32(60);
        for none in [
            collection("config", "orders", "collection", s(), true),
            collection("shop", "system.buckets.orders", "collection", s(), true),
            collection("shop", "orders", "timeseries", s(), true),
            collection("shop", "orders", "collection", s(), false),
            collection("shop", "orders", "collection", f64::NAN.into(), true),
        ] {
            assert_eq!(none, []);
        }
    }

    #[test]
    fn a_delete_whose_time_is_over_as_it_is_saved_is_tried_again() {
        // As MongoDB 7.0 says it.
        let saving = doc! {"n": 300, "ok": 1.0, "writeConcernError": {
            "code": 50, "codeName": "MaxTimeMSExpired", "errmsg": "operation exceeded time limit",
        }};
        assert!(says(&saving, &[TOO_LONG]));
    }

    #[test]
    fn a_collection_that_goes_meanwhile_is_told_from_what_fails() {
        // As MongoDB 8.0 says it.
        let dropped = doc! {"ok": 1.0, "writeErrors": [{"index": 0, "code": 175, "errmsg": "collection dropped"}]};
        assert!(says(&dropped, &GONE) && !says(&dropped, &[TOO_LONG]));
        assert!(!says(&doc! {"ok": 0.0, "code": 13, "errmsg": "no"}, &GONE));
        assert!(!says(&doc! {"ok": 1.0, "n": 1}, &GONE));
    }
}
