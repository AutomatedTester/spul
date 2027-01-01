//! Deleting the documents whose time is over by the session's clock, as
//! MongoDB does by the machine's: those that an index with
//! `expireAfterSeconds` says have a date at least that long ago.

use async_trait::async_trait;
use bson::{doc, Bson, DateTime, Document};
use spul_protocol::tool::ToolResult;

use super::{ask, ask_unless, internal};
use crate::engine::Clock;

/// How long the documents of one index may take to delete, in milliseconds.
/// Those that a transaction holds cannot go until it ends, which may itself
/// wait for the clock: they go at a later stop.
const HELD: i32 = 1000;
/// The error that says a command took longer than it may.
const TOO_LONG: i32 = 50;
/// More collections than any app has, as an answer has only the first 101 if
/// it is not told otherwise.
const ALL: i32 = 1_000_000;

/// The clock of a server's documents.
#[derive(Debug)]
pub(super) struct Expiry {
    port: u16,
}

/// What one index says about the documents of a collection.
#[derive(Debug, PartialEq)]
struct Rule {
    database: String,
    collection: String,
    field: String,
    after_s: f64,
    /// The documents that the index has, if not all.
    only: Option<Document>,
}

impl Expiry {
    pub(super) fn of(port: u16) -> Expiry {
        Expiry { port }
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

    /// Deletes the documents that are over by `now_ms`.
    async fn delete(&self, rule: &Rule, now_ms: f64) -> ToolResult<()> {
        // The index has whole milliseconds.
        let until = (now_ms - rule.after_s * 1000.0).floor();
        let over = doc! {&rule.field: {"$lte": DateTime::from_millis(until as i64)}};
        let over = match &rule.only {
            Some(only) => doc! {"$and": [over, only.clone()]},
            None => over,
        };
        let delete = doc! {
            "delete": &rule.collection,
            "deletes": [{"q": over, "limit": 0}],
            "maxTimeMS": HELD,
        };
        ask_unless(self.port, &rule.database, delete, took_too_long)
            .await
            .map(drop)
    }
}

/// Whether a command was given up as it took longer than it may.
fn took_too_long(answer: &Document) -> bool {
    let writes = answer.get_array("writeErrors").ok();
    let write = writes.and_then(|writes| writes.first()?.as_document());
    let mut codes = [Some(answer), write].into_iter().flatten();
    codes.any(|of| of.get_i32("code").is_ok_and(|code| code == TOO_LONG))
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
        let after_s = match spec.get("expireAfterSeconds")? {
            Bson::Int32(s) => f64::from(*s),
            Bson::Int64(s) => *s as f64,
            Bson::Double(s) => *s,
            _ => return None,
        };
        // One that is being built has not all documents yet. Not a number is
        // never.
        if !index.get_bool("ready").unwrap_or(false) || after_s.is_nan() {
            return None;
        }
        Some(Rule {
            database: database.to_owned(),
            collection: name.to_owned(),
            field: spec.get_document("key").ok()?.keys().next()?.clone(),
            after_s,
            only: spec.get_document("partialFilterExpression").ok().cloned(),
        })
    };
    indexes.filter_map(rule).collect()
}

#[async_trait]
impl Clock for Expiry {
    async fn set(&mut self, now_ms: f64) -> ToolResult<()> {
        for rule in self.rules().await? {
            self.delete(&rule, now_ms).await?;
        }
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
        };
        for after in [Bson::Int32(60), Bson::Int64(60), Bson::Double(60.0)] {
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
}
