//! Validate the exact immutable citation consumed by one modeling decision.

use super::{Failure, QueryClient, clean, identifier, project_query, quoted_hits, workspace};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in crate::ai) struct Citation {
    pub(super) record_id: String,
    pub(super) source_revision: String,
    pub(super) record_sha256: String,
    pub(super) span_sha256: String,
    pub(super) snapshot_id: String,
    pub(super) source_category: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) source_family: Option<String>,
    pub(super) source_char_range: [u64; 2],
    pub(super) excerpt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) expires_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    receipt: Option<Authority>,
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in crate::ai) struct Authority {
    snapshot: String,
    request: String,
    publication: String,
}

impl Authority {
    pub(in crate::ai) fn valid(&self) -> bool {
        self.snapshot
            .strip_prefix("urn:newera:snapshot:")
            .is_some_and(|value| value.len() == 64 && value.bytes().all(super::lower_hex))
            && identifier(&self.request)
            && identifier(&self.publication)
    }
}

impl Citation {
    pub(in crate::ai) fn valid(&self) -> bool {
        let digest = |value: &str| value.len() == 64 && value.bytes().all(super::lower_hex);
        self.record_id
            .strip_prefix("urn:newera:record:")
            .is_some_and(digest)
            && self
                .snapshot_id
                .strip_prefix("urn:newera:snapshot:")
                .is_some_and(digest)
            && digest(&self.record_sha256)
            && digest(&self.span_sha256)
            && clean(&json!(self.source_revision), 128).as_deref() == Some(&self.source_revision)
            && clean(&json!(self.source_category), 256).as_deref() == Some(&self.source_category)
            && clean(&json!(self.excerpt), 700).is_some()
            && self.source_char_range[0] < self.source_char_range[1]
            && self.source_char_range[1] - self.source_char_range[0] <= 700
    }

    pub(in crate::ai) fn from_hit(snapshot: &Value, hit: &Value) -> Option<Self> {
        let item: Self = serde_json::from_value(json!({
            "record_id":hit["record_id"],"source_revision":hit["source_revision"],
            "record_sha256":hit["record_sha256"],"span_sha256":hit["span_sha256"],
            "snapshot_id":snapshot,"source_category":hit["source_category"],"source_family":hit["source_family"],
            "source_char_range":hit["source_char_range"],"excerpt":hit["excerpt"],
            "expires_at":hit["experience"]["expires_at"],
        })).ok()?;
        item.valid().then_some(item)
    }

    fn matches(&self, hit: &Value) -> bool {
        hit["record_id"] == self.record_id
            && hit["source_revision"] == self.source_revision
            && hit["record_sha256"] == self.record_sha256
            && hit["span_sha256"] == self.span_sha256
            && hit["source_char_range"] == json!(self.source_char_range)
            && hit["excerpt"] == self.excerpt
    }

    pub(in crate::ai) fn bind_receipt(mut self, request: &Value, publication: &Value) -> Option<Self> {
        let receipt = Authority {
            snapshot: self.snapshot_id.clone(),
            request: request.as_str()?.into(),
            publication: publication.as_str()?.into(),
        };
        if !receipt.valid() {
            return None;
        }
        self.receipt = Some(receipt);
        Some(self)
    }
}

fn authorize(client: &QueryClient, source: &Citation) -> Result<(), Failure> {
    if !source.valid() {
        return Err(Failure::InvalidResponse);
    }
    if !workspace::current(&client.config, &source.record_id)
        || super::super::experience::expired(&json!(source.expires_at))
        || !client.config.design_sources.iter().any(|entry| {
            entry.label == source.source_category
                && entry.admits(&json!({"source_revision":source.source_revision}))
                && if entry.record_ids.is_empty() {
                    entry.source_family.is_some() && entry.source_family == source.source_family
                } else {
                    entry.record_ids.contains(&source.record_id)
                }
        })
    {
        return Err(Failure::Authorization);
    }
    Ok(())
}

pub(in crate::ai) fn verify(
    config: &Path,
    source: &Citation,
    previous: Option<&Authority>,
) -> Result<Authority, Failure> {
    let client = QueryClient::open_design(config)?;
    authorize(&client, source)?;
    if let Some(receipt) = source.receipt.as_ref().filter(|receipt|
        receipt.valid() && receipt.snapshot == client.config.expected_snapshot_id)
    {
        let body = client.post("/v1/query/read", json!({
            "request_id":receipt.request,"publication_id":receipt.publication,
        }))?;
        if body["publication_id"] != receipt.publication || body["snapshot_id"] != receipt.snapshot {
            return Err(Failure::SnapshotMismatch);
        }
        let publication = super::Publication {
            request_id: receipt.request.clone(), id: receipt.publication.clone(), result: body,
        };
        if quoted_hits(&client, &publication, None, None)?.iter().any(|hit| source.matches(hit)) {
            return Ok(receipt.clone());
        }
        return Err(Failure::SnapshotMismatch);
    }
    if let Some(stamp) = previous
        .filter(|stamp| stamp.valid() && stamp.snapshot == client.config.expected_snapshot_id)
    {
        // Reuse the quote proof while still asking the service to authorize its publication.
        match client.post(
            "/v1/query/read",
            json!({"request_id":stamp.request,"publication_id":stamp.publication}),
        ) {
            Ok(page)
                if page["publication_id"] == stamp.publication
                    && page["snapshot_id"] == stamp.snapshot
                    && page["hits"].as_array().is_some_and(|hits| {
                        hits.iter().any(|hit| {
                            hit["record_stable_id"] == source.record_id
                                && hit["citation"]["record_sha256"] == source.record_sha256
                        })
                    }) =>
            {
                return Ok(stamp.clone());
            }
            Err(Failure::Authorization) => return Err(Failure::Authorization),
            _ => (),
        }
    }
    let mut request = project_query(&source.excerpt, None);
    request["include_record_ids"] = json!([source.record_id]);
    request["max_chunks_per_record"] = json!(6);
    let publication = client.query(request)?;
    let current = quoted_hits(&client, &publication, None, None)?;
    if !current.iter().any(|hit| source.matches(hit)) {
        return Err(Failure::SnapshotMismatch);
    }
    Ok(Authority {
        snapshot: client.config.expected_snapshot_id,
        request: publication.request_id,
        publication: publication.id,
    })
}
