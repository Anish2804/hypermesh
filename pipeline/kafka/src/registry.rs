//! Client for a Confluent-compatible schema registry (Karapace here, ADR-0026).

use std::collections::HashSet;
use std::time::Duration;

use serde_json::{Value, json};

use crate::proto::ChainRecord;
use crate::{Result, SCHEMA, StreamError, wire};

/// Registry subject. All chain topics share one schema.
pub const SUBJECT: &str = "hypermesh.v1.ChainRecord";

/// Client for one registry.
#[derive(Debug, Clone)]
pub struct Registry {
    url: String,
    http: reqwest::Client,
}

fn failed(error: impl std::fmt::Display) -> StreamError {
    StreamError::Registry(error.to_string())
}

impl Registry {
    /// Client for the registry at `url`.
    pub fn new(url: &str) -> Self {
        Self {
            url: url.trim_end_matches('/').to_owned(),
            http: reqwest::Client::new(),
        }
    }

    async fn call(&self, request: reqwest::RequestBuilder) -> Result<Value> {
        let reply = request
            .timeout(Duration::from_secs(20))
            .send()
            .await
            .map_err(|e| failed(e.without_url()))?;
        let status = reply.status();
        let body: Value = reply.json().await.map_err(|e| failed(e.without_url()))?;
        if status.is_success() {
            Ok(body)
        } else {
            Err(failed(format!("{status}: {body}")))
        }
    }

    /// Registers this build's schema and returns its id. Fails if it would break a reader of the
    /// registered versions, so an incompatible indexer can't start.
    pub async fn register(&self) -> Result<u32> {
        let config = format!("{}/config/{SUBJECT}", self.url);
        let level = json!({"compatibility": "FULL_TRANSITIVE"});
        self.call(self.http.put(config).json(&level)).await?;
        let versions = format!("{}/subjects/{SUBJECT}/versions", self.url);
        let schema = json!({"schemaType": "PROTOBUF", "schema": SCHEMA});
        let reply = self.call(self.http.post(versions).json(&schema)).await?;
        reply["id"]
            .as_u64()
            .and_then(|id| u32::try_from(id).ok())
            .ok_or_else(|| failed("no id in the reply"))
    }

    /// Whether schema `id` is a version of [`SUBJECT`].
    async fn is_ours(&self, id: u32) -> Result<bool> {
        let url = format!("{}/schemas/ids/{id}/versions", self.url);
        let reply = self
            .http
            .get(url)
            .timeout(Duration::from_secs(20))
            .send()
            .await
            .map_err(|e| failed(e.without_url()))?;
        if reply.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(false);
        }
        let reply = reply
            .error_for_status()
            .map_err(|e| failed(e.without_url()))?;
        let body: Value = reply.json().await.map_err(|e| failed(e.without_url()))?;
        let ours = |v: &Value| v["subject"] == SUBJECT;
        Ok(body
            .as_array()
            .is_some_and(|versions| versions.iter().any(ours)))
    }
}

/// Schema ids a consumer has checked.
#[derive(Debug)]
pub struct KnownSchemas {
    registry: Registry,
    good: HashSet<u32>,
}

impl KnownSchemas {
    /// Nothing checked yet.
    pub fn new(registry: Registry) -> Self {
        Self {
            registry,
            good: HashSet::new(),
        }
    }

    /// [`StreamError::Bad`] if `id` is not a version of our schema. Good ids are asked for once.
    pub async fn check(&mut self, id: u32) -> Result<()> {
        if self.good.contains(&id) {
            return Ok(());
        }
        if !self.registry.is_ours(id).await? {
            return Err(StreamError::Bad(format!("unknown schema {id}")));
        }
        self.good.insert(id);
        Ok(())
    }

    /// Decodes and checks a message of `chain`'s topic. Every reader must use this one function: a
    /// message that one of them applies and another rejects would split their states.
    ///
    /// [`StreamError::Bad`] means that nobody can use the message, other errors say nothing about it.
    pub async fn read(&mut self, payload: &[u8], chain: &str) -> Result<ChainRecord> {
        let (schema, record) = wire::decode(payload)?;
        self.check(schema).await?;
        if record.chain == chain {
            Ok(record)
        } else {
            Err(StreamError::Bad(format!("record of {}", record.chain)))
        }
    }
}
