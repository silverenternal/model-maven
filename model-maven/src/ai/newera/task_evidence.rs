//! Combine scoped project quotations with verified implementation links and prior trials.
use super::{Failure, QueryClient, clean, experience_for, identifier, project_for};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::thread;
use std::time::Instant;
use std::{collections::HashSet, path::Path};

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn qualified(name: &Value) -> Option<&str> {
    name.as_str().filter(|value| {
        value.len() <= 160
            && value.split('.').all(|part| {
                !part.is_empty()
                    && part
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
            })
    })
}

fn fetch_all<T: Copy + Send>(
    requests: impl IntoIterator<Item = T>,
    fetch: impl Fn(T) -> Result<Value, Failure> + Sync,
) -> Vec<Result<Value, Failure>> {
    let requests: Vec<_> = requests.into_iter().collect();
    let mut results = Vec::with_capacity(requests.len());
    for pair in requests.chunks(2) {
        thread::scope(|scope| {
            let fetch = &fetch;
            let pending: Vec<_> = pair
                .iter()
                .copied()
                .map(|request| {
                    scope.spawn(move || match fetch(request) {
                        Err(Failure::TemporarilyUnavailable) => fetch(request),
                        result => result,
                    })
                })
                .collect();
            results.extend(
                pending
                    .into_iter()
                    .map(|task| task.join().unwrap_or(Err(Failure::Unavailable))),
            );
        });
    }
    results
}

fn source_line(page: &Value, offset: u64) -> Option<Value> {
    let assembled = &page["assembled_context"];
    let source = assembled["content"].as_str()?;
    let start = assembled["start_char"].as_u64()?;
    let end = assembled["end_char"].as_u64()?;
    let position = usize::try_from(offset.checked_sub(start)?).ok()?;
    let chars: Vec<_> = source.chars().collect();
    if assembled["status"] != "contiguous_source_verified"
        || end.checked_sub(start)? != chars.len() as u64
        || position >= chars.len()
        || assembled["content_sha256"] != format!("{:x}", Sha256::digest(source.as_bytes()))
    {
        return None;
    }
    let left = chars[..position]
        .iter()
        .rposition(|ch| *ch == '\n')
        .map_or(0, |index| index + 1)
        .max(position.saturating_sub(120));
    let right = chars[position..]
        .iter()
        .position(|ch| *ch == '\n')
        .map_or(chars.len(), |index| position + index)
        .min(left + 360);
    let excerpt: String = chars.get(left..right)?.iter().collect();
    if excerpt.trim().is_empty()
        || excerpt
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\t' | '\r'))
    {
        return None;
    }
    Some(json!({
        "text": excerpt,
        "char_range": [start + left as u64, start + right as u64],
        "sha256": format!("{:x}", Sha256::digest(excerpt.as_bytes())),
    }))
}

fn corroborate(
    client: &QueryClient,
    result: &Value,
    publication: &Value,
    quote: &Value,
    offset: Option<u64>,
) -> (Value, Option<Value>) {
    let check = |reply: &Result<Value, Failure>, schema: &str, proof: &dyn Fn(&Value) -> bool| {
        match reply {
            Ok(value)
                if value["schema"] == schema
                    && value["snapshot_id"] == result["snapshot_id"]
                    && value["publication_id"] == publication["id"]
                    && proof(&value) =>
            {
                "verified"
            }
            Ok(_) => "unverified_response",
            Err(error) => error.code(),
        }
    };
    let request = &publication["request_id"];
    let id = &publication["id"];
    let (context, lineage) = thread::scope(|scope| {
        let context = scope.spawn(|| {
            client.post(
                "/v1/query/context",
                json!({"request_id":request,"publication_id":id,"chunk_id":quote["chunk_id"],
                "radius":2,"fit_budget":true,"assemble":true}),
            )
        });
        let lineage = client.post(
            "/v1/query/lineage",
            json!({"request_id":request,"publication_id":id,"record_id":quote["record_id"],"max_hops":1,"max_nodes":12}),
        );
        (context.join().unwrap_or(Err(Failure::Unavailable)), lineage)
    });
    let context_status = check(&context, "newera-scoped-query-context-v1", &|page| {
        page["anchor_chunk_id"] == quote["chunk_id"]
            && page["context_status"] == "source_slice_verified_unranked"
            && list(&page["chunks"]).any(|chunk| {
                chunk["id"] == quote["chunk_id"]
                    && chunk["citation"]["record_sha256"] == quote["record_sha256"]
            })
    });
    let excerpt = (context_status == "verified")
        .then(|| source_line(context.as_ref().ok()?, offset?))
        .flatten();
    (
        json!({"context":context_status,"lineage":check(&lineage, "newera-scoped-query-impact-v1",
            &|page| page["impact"].is_object())}),
        excerpt,
    )
}

fn related_code(client: &QueryClient, context: &Value, result: &Value) -> (Value, Vec<Value>) {
    let mut verified = Vec::new();
    let mut states = HashSet::new();
    let mut wrong_sources = std::collections::BTreeSet::new();
    let mut relation_budget = 6;
    let mut proof_anchor = None;
    let preferred = selected_factory(context).map(|(module, member)| {
        let factory = format!("{module}:{member}");
        (
            module.replace('.', "/"),
            member,
            context["impact"]["observed_factories"][factory]["path"].as_str(),
        )
    });
    for publication in list(&result["publications"]).take(2) {
        let id = &publication["id"];
        let request = &publication["request_id"];
        let Some(prefix) = id.as_str().filter(|id| identifier(id)) else {
            continue;
        };
        let mut code = Vec::new();
        let mut seen = HashSet::new();
        let candidates: Vec<_> = list(&result["evidence"])
            .filter(|row| row["id"].as_str().is_some_and(|id| id.starts_with(prefix)))
            .filter(|quote| {
                quote["excerpt"].as_str().is_some_and(|text| {
                    text.contains("def ")
                        || text.contains("class ")
                        || quote["source_url"]
                            .as_str()
                            .is_some_and(|url| url.ends_with(".py"))
                }) && seen.insert(&quote["record_id"])
            })
            .take(4)
            .collect();
        let replies = fetch_all(candidates.iter().copied(), |quote| {
            client.post(
                "/v1/query/python-fragments",
                json!({
                    "request_id":request,"publication_id":id,"record_id":quote["record_id"],"limit":4,
                }),
            )
        });
        for (quote, reply) in candidates.into_iter().zip(replies) {
            let reply = match reply {
                Ok(reply) => reply,
                Err(error) => {
                    states.insert(error.code());
                    continue;
                }
            };
            if reply["schema"] != "newera-scoped-query-python-fragments-v1"
                || reply["snapshot_id"] != result["snapshot_id"]
                || reply["publication_id"] != *id
                || reply["record_origin"] != "returned_evidence"
                || reply["fragment"]["source_sha256"] != quote["record_sha256"]
            {
                states.insert("unverified_response");
                continue;
            }
            let names: Vec<_> = list(&reply["qualified_symbol_candidates"])
                .filter_map(qualified)
                .take(4)
                .map(str::to_owned)
                .collect();
            if let Some((_, member, Some(actual))) = &preferred
                && names
                    .iter()
                    .any(|name| name.rsplit('.').next() == Some(*member))
                && let Some(record) = quote["record_id"].as_str()
                && super::workspace::current_path(&client.config, record)
                    .is_some_and(|path| path != Path::new(actual))
            {
                wrong_sources.insert(record);
            }
            if !names.is_empty() {
                code.push((quote, names));
            }
        }
        let mut pairs = Vec::new();
        for (source, source_symbols) in &code {
            for (target, target_symbols) in &code {
                if source["record_id"] == target["record_id"] {
                    continue;
                }
                for (source_symbol, target_symbol) in source_symbols
                    .iter()
                    .flat_map(|source| target_symbols.iter().map(move |target| (source, target)))
                {
                    pairs.push((*source, *target, source_symbol, target_symbol));
                }
            }
        }
        if let Some((module, member, actual)) = &preferred {
            let file = format!("{module}.py");
            let package = format!("{module}/__init__.py");
            let preferred_records: HashSet<_> = code
                .iter()
                .filter_map(|(quote, _)| quote["record_id"].as_str())
                .filter(|record| {
                    super::workspace::current_path(&client.config, record).is_some_and(|path| {
                        actual.map_or_else(
                            || path == Path::new(&file) || path == Path::new(&package),
                            |actual| path == Path::new(actual),
                        )
                    })
                })
                .collect();
            pairs.sort_by_key(|(_, target, _, target_symbol)| {
                target_symbol.rsplit('.').next() != Some(*member)
                    || !target["record_id"]
                        .as_str()
                        .is_some_and(|record| preferred_records.contains(record))
            });
        }
        pairs.truncate(relation_budget);
        relation_budget -= pairs.len();
        let responses = fetch_all(
            pairs.iter().copied(),
            |(source, target, source_symbol, target_symbol)| {
                client.post("/v1/query/python-relation",json!({
                        "request_id":request,"publication_id":id,
                        "source_record_id":source["record_id"],"target_record_id":target["record_id"],
                        "source_symbol":source_symbol,"target_symbol":target_symbol,
            }))
            },
        );
        for ((source, target, source_symbol, target_symbol), response) in
            pairs.into_iter().zip(responses)
        {
            let response = match response {
                Ok(value) => value,
                Err(error) => {
                    states.insert(error.code());
                    continue;
                }
            };
            let edge = &response["relation"];
            if response["schema"] == "newera-scoped-query-python-relation-v1"
                && response["publication_id"] == *id
                && response["snapshot_id"] == result["snapshot_id"]
                && edge["status"] == "syntactic_candidate"
                && edge["source_record_id"] == source["record_id"]
                && edge["target_record_id"] == target["record_id"]
                && edge["source_symbol"] == *source_symbol
                && edge["target_symbol"] == *target_symbol
                && edge["source_sha256"] == source["record_sha256"]
                && edge["target"]["source_sha256"] == target["record_sha256"]
                && edge["source_call"]["line"].is_u64()
            {
                let call = &edge["source_call"];
                proof_anchor.get_or_insert((
                    publication,
                    source,
                    call["char_offset"]
                        .as_u64()
                        .filter(|_| call["source_sha256"] == source["record_sha256"]),
                ));
                verified.push(json!({"kind":"verified_import_call_syntax",
                            "from":source["id"],"to":target["id"],"source_symbol":source_symbol,
                            "target_symbol":target_symbol,"line":edge["source_call"]["line"],
                            "runtime_resolution":"not_evaluated"}));
            }
        }
    }
    let state = if !verified.is_empty() {
        "verified"
    } else if states.contains("authorization_expired_or_denied") {
        "authorization_or_freshness_rejected"
    } else if states.contains("timeout") {
        "timeout"
    } else if states.is_empty() {
        "no_supported_relation"
    } else {
        "unavailable"
    };
    let mut diagnostics: Vec<_> = states.into_iter().collect();
    diagnostics.sort_unstable();
    let proof = proof_anchor.map(|(publication, quote, offset)| {
        let (proof, excerpt) = corroborate(client, result, publication, quote, offset);
        if let Some(excerpt) = excerpt {
            verified[0]["source_excerpt"] = excerpt;
        }
        proof
    });
    (
        json!({"status":state,"diagnostics":diagnostics,"provenance":proof,"wrong_runtime_sources":wrong_sources}),
        verified,
    )
}

pub(in crate::ai) fn retrieve(config: &Path, context: &Value) -> Result<Value, Failure> {
    let client = QueryClient::open_design(config)?;
    retrieve_in_phases(&client, context, |_, _| true)
}

fn linked_paths(relations: &[Value]) -> Vec<Value> {
    let mut paths = Vec::new();
    for first in relations {
        for second in relations {
            if first["to"] == second["from"] && first["from"] != second["to"] {
                paths.push(json!({"nodes":[first["source_symbol"],first["target_symbol"],second["target_symbol"]],
                    "records":[first["from"],first["to"],second["to"]],
                    "runtime_resolution":"not_evaluated"}));
                if paths.len() == 6 {
                    return paths;
                }
            }
        }
    }
    paths
}

fn bind_observed_calls(
    client: &QueryClient,
    context: &Value,
    result: &Value,
    relations: &mut [Value],
) {
    let impact = &context["impact"];
    if impact["coverage"] != "current_draft_observation" {
        return;
    }
    let nodes = &context["topology"]["nodes"];
    let definitions = &context["topology"]["definitions"];
    for relation in relations {
        let mut bindings = Vec::new();
        let mut rejected = Vec::new();
        for (side, endpoint, symbol) in [
            ("caller", "from", "source_symbol"),
            ("callee", "to", "target_symbol"),
        ] {
            let Some(hit) = list(&result["evidence"]).find(|hit| hit["id"] == relation[endpoint])
            else {
                continue;
            };
            let Some(path) = hit["record_id"]
                .as_str()
                .and_then(|record| super::workspace::current_path(&client.config, record))
                .and_then(Path::to_str)
            else {
                continue;
            };
            for node in
                list(&impact["affected_nodes"]).filter(|node| node["coverage"] == "observed")
            {
                let Some(defined) = list(nodes).find(|item| item["id"] == node["id"]) else {
                    continue;
                };
                let Some(factory) = list(definitions)
                    .find(|definition| definition["id"] == defined["definition"])
                    .and_then(|definition| {
                        definition["reference"]
                            .as_str()
                            .or_else(|| definition["factory"].as_str())
                    })
                else {
                    continue;
                };
                let Some((_, member)) = factory.split_once(':') else {
                    continue;
                };
                let observed = &impact["observed_factories"][factory];
                if !relation[symbol].as_str().is_some_and(|name| {
                    name == member
                        || name
                            .strip_suffix(member)
                            .is_some_and(|prefix| prefix.ends_with('.'))
                }) || !super::super::experience::valid_digest(&observed["sha256"])
                {
                    continue;
                }
                if observed["path"] != path || observed["sha256"] != hit["record_sha256"] {
                    rejected.push(
                        json!({"source_record":hit["record_id"],"factory":factory,"node":node["id"],
                        "status":"different_runtime_source"}),
                    );
                    continue;
                }
                bindings.push(json!({"side":side,"node":node["id"],"factory":factory,
                    "definition":defined["definition"],"observation":"current_draft_observation",
                    "source_record":hit["record_id"],"source_path":path,"source_sha256":observed["sha256"],
                    "source_line":observed["line"]}));
            }
        }
        if !bindings.is_empty() {
            relation["observed_bindings"] = json!(bindings);
            relation["observed_boundaries"] = json!(list(&impact["outputs"])
                .filter(|output| output["coverage"] == "observed" && output["observed_tensor"].is_object())
                .take(8).map(|output| json!({"node":output["node"],"tensor":output["observed_tensor"],
                    "semantics":output["semantics"],"supervision_count":output["supervision_count"]}))
                .collect::<Vec<_>>());
        }
        if !rejected.is_empty() {
            relation["excluded_bindings"] = json!(rejected);
        }
    }
}

fn focused_implementation(
    client: &QueryClient,
    context: &Value,
    result: &mut Value,
) -> Result<(), Failure> {
    let (module, symbol) = selected_factory(context).ok_or(Failure::NoDesignContext)?;
    let factory = format!("{module}:{symbol}");
    let mut narrowed = context.clone();
    narrowed["project_evidence"]["intent"] = json!(format!(
        "Python code importing {module}.{symbol}, its callers, exact definition and source files"
    ));
    let actual = context["impact"]["observed_factories"][&factory]["path"].as_str();
    let (other, route) = match focused_returned_records(client, result, module, symbol, actual) {
        Ok(Some(other)) => (other, "newera_focus"),
        Err(Failure::SnapshotMismatch) => return Err(Failure::SnapshotMismatch),
        _ => (project_for(client, &narrowed)?, "scoped_symbol_query"),
    };
    let (status, mut relations) = related_code(client, context, &other);
    result["coverage"]["implementation"]["follow_up"] =
        json!({"target":factory,"result":status["status"],"route":route});
    if relations.is_empty() {
        return Ok(());
    }
    bind_observed_calls(client, context, &other, &mut relations);
    let follow_up = result["coverage"]["implementation"]["follow_up"].clone();
    result["coverage"]["implementation"] = status;
    result["coverage"]["implementation"]["follow_up"] = follow_up;
    result["relation_paths"] = json!(linked_paths(&relations));
    result["relations"] = json!(relations);
    for field in ["evidence", "publications"] {
        if let Some(entries) = result[field].as_array_mut() {
            entries.extend(list(&other[field]).cloned());
        }
    }
    Ok(())
}

fn focused_returned_records(
    client: &QueryClient,
    result: &Value,
    module: &str,
    symbol: &str,
    actual: Option<&str>,
) -> Result<Option<Value>, Failure> {
    let path = module.replace('.', "/");
    let file = format!("{path}.py");
    let package = format!("{path}/__init__.py");
    for publication in list(&result["publications"]).take(2) {
        let Some(id) = publication["id"].as_str().filter(|id| identifier(id)) else {
            continue;
        };
        let mut records = std::collections::BTreeMap::new();
        let mut has_factory = false;
        for hit in list(&result["evidence"]).filter(|hit| {
            hit["id"]
                .as_str()
                .and_then(|id| id.split_once(':'))
                .is_some_and(|(prefix, _)| prefix == id)
        }) {
            let Some(record) = hit["record_id"].as_str() else {
                continue;
            };
            let Some(path) = super::workspace::current_path(&client.config, record) else {
                continue;
            };
            let exact = actual.map_or_else(
                || path == Path::new(&file) || path == Path::new(&package),
                |actual| path == Path::new(actual),
            );
            let mentions_import = path.extension().and_then(|value| value.to_str()) == Some("py")
                && hit["excerpt"]
                    .as_str()
                    .is_some_and(|excerpt| excerpt.contains(module) && excerpt.contains(symbol));
            if exact || mentions_import {
                has_factory |= exact;
                records.insert(record, hit);
            }
        }
        if !has_factory || !(2..=4).contains(&records.len()) {
            continue;
        }
        let subset: Vec<_> = records.keys().copied().collect();
        let mut request = client.post(
            "/v1/query/focus",
            json!({
                "request_id":publication["request_id"],"publication_id":id,"record_ids":subset
            }),
        )?;
        if request["expected_snapshot_id"] != result["snapshot_id"]
            || !request["include_record_ids"].as_array().is_some_and(|ids| {
                ids.len() == subset.len()
                    && subset.iter().all(|record| ids.contains(&json!(record)))
            })
        {
            return Err(Failure::SnapshotMismatch);
        }
        request["query"] = json!(format!(
            "Python import call to {module}.{symbol} and verified definition"
        ));
        request["limit"] = json!(subset.len());
        request["max_chunks_per_record"] = json!(1);
        let focused = client.query(request)?;
        let mut evidence = super::quoted_hits(client, &focused, None, None)?;
        evidence.retain_mut(|hit| {
            let Some(original) = hit["record_id"]
                .as_str()
                .and_then(|record| records.get(record))
            else {
                return false;
            };
            hit["source_category"] = original["source_category"].clone();
            hit["source_topic"] = original["source_topic"].clone();
            true
        });
        return Ok(Some(json!({"snapshot_id":result["snapshot_id"],
            "publications":[{"id":focused.id,"request_id":focused.request_id}],"evidence":evidence})));
    }
    Ok(None)
}

fn selected_factory(context: &Value) -> Option<(&str, &str)> {
    let chosen = context["selection"]["factory"]
        .as_str()
        .or_else(|| context["selection"]["to"]["factory"].as_str());
    let observed = context["impact"]["observed_factories"].as_object();
    let local = observed
        .filter(|entries| entries.len() == 1)
        .and_then(|entries| entries.keys().next().map(String::as_str));
    let factory = chosen
        .filter(|reference| observed.is_some_and(|entries| entries.contains_key(*reference)))
        .or(local)
        .or(chosen)
        .filter(|value| value.len() <= 128)?;
    let (module, member) = factory.split_once(':')?;
    [module, member]
        .iter()
        .all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_.".contains(&byte))
        })
        .then_some((module, member))
}

fn selected_source_status(client: &QueryClient, context: &Value) -> Option<Value> {
    let (module, member) = selected_factory(context)?;
    let reference = format!("{module}:{member}");
    let observed = context["impact"]["observed_factories"][&reference]["path"].as_str()?;
    let status = super::workspace::path_status(&client.config, Path::new(observed))?;
    (status != "verified").then(|| {
        json!({
            "status": status,
            "decision_effect":"rely_on_local_observation_until_source_is_verified"
        })
    })
}

fn record_phase(result: &mut Value, phase: &str, start: Instant) {
    let event = json!({"phase":phase,"elapsed_ms":start.elapsed().as_millis(),
        "accepted_quotes":list(&result["evidence"]).count(),
        "verified_links":list(&result["relations"]).count()});
    if let Some(trace) = result["trace"].as_array_mut() {
        trace.push(event);
    }
}

fn bind_decision_sources(client: &QueryClient, context: &Value, result: &mut Value) {
    let observed = context["impact"]["coverage"] == "current_draft_observation";
    let selected = selected_factory(context).and_then(|(module, member)| {
        let factory = format!("{module}:{member}");
        Some((
            member,
            context["impact"]["observed_factories"][factory]["path"].as_str()?,
        ))
    });
    let rows: Vec<_> = list(&result["evidence"])
        .filter_map(|hit| {
            let source = super::subscriptions::Citation::from_hit(&result["snapshot_id"], hit)?;
            let (priority, category) = client
                .config
                .design_sources
                .iter()
                .enumerate()
                .find(|(_, category)| category.label == source.source_category)?;
            let calls: Vec<_> = list(&result["relations"])
                .flat_map(|relation| list(&relation["observed_bindings"]))
                .filter(|binding| binding["source_record"] == hit["record_id"])
                .collect();
            let wrong_implementation = calls.is_empty() && (list(&result["coverage"]["implementation"]["wrong_runtime_sources"])
                .any(|record| record == &hit["record_id"]) || list(&result["relations"])
                    .flat_map(|relation| list(&relation["excluded_bindings"]))
                    .any(|binding| binding["source_record"] == hit["record_id"])
                    || selected.is_some_and(|(member, actual)| {
                        hit["record_id"].as_str().and_then(|record| super::workspace::current_path(&client.config, record))
                            .is_some_and(|path| path.extension().is_some_and(|ext| ext=="py") && path != Path::new(actual))
                            && hit["excerpt"].as_str().is_some_and(|excerpt| {
                                let constructor = format!("def {member}(");
                                let class = format!("class {member}(");
                                excerpt.lines().map(str::trim_start).any(|line| line.starts_with(&constructor) || line.starts_with(&class))
                            })
                    }));
            let subject = match category.topic {
                super::Topic::Inputs => "data_binding",
                super::Topic::Training => "objective_or_supervision",
                super::Topic::Components => "factory_or_contract",
                super::Topic::Project => "project_contract",
                super::Topic::Method => "experiment_method",
                super::Topic::Experience => "run",
            };
            Some(
                json!({"evidence_id":hit["id"],"citation":source,"subject":subject,
                "source_priority":priority,"requested_field":context["decision"]["field"],
                "selected_port":context["selection"]["port"],"calls":calls,
                    "status":if wrong_implementation {"excluded_implementation"}
                        else if observed && !calls.is_empty() {"runtime_verified"} else {"quoted"}}),
            )
        })
        .collect();
    result["decision_sources"] = json!(rows);
}

fn assess_decision(client: &QueryClient, context: &Value, result: &Value) -> Value {
    let required_violations: Vec<_> = list(&context["impact"]["contracts"])
        .filter(|row| row["mode"] == "required" && row["status"] == "violated")
        .filter_map(|row| row["id"].as_str())
        .take(8)
        .collect();
    let implementation = &result["coverage"]["implementation"]["status"];
    let code_bound =
        list(&result["relations"]).any(|row| list(&row["observed_bindings"]).next().is_some());
    let code_expected = implementation != "not_requested"
        || result["mode"] == "linked" && selected_factory(context).is_some();
    let requested_requirements: Vec<_> = client
        .config
        .design_sources
        .iter()
        .filter(|source| {
            matches!(
                source.topic,
                super::Topic::Project | super::Topic::Inputs | super::Topic::Training
            )
        })
        .filter(|source| {
            list(&context["project_evidence"]["sources"])
                .any(|value| value == source.label.as_str())
        })
        .collect();
    let missing_requirements: Vec<_> = requested_requirements.iter()
        .filter(|source| !list(&result["evidence"]).any(|quote| quote["source_category"] == source.label.as_str()))
        .map(|source| &source.label).collect();
    let primary_missing = requested_requirements.first().is_some_and(|source| missing_requirements.contains(&&source.label));
    let mut gaps = Vec::new();
    if result["coverage"]["project"] != "found" || !missing_requirements.is_empty() {
        gaps.push("current_project_requirement");
    }
    if code_expected && !code_bound {
        gaps.push("resolved_runtime_implementation");
    }
    if result["coverage"]["history"] != "not_requested" && result["experience_retest"].is_null() {
        gaps.push("comparable_positive_and_negative_runs");
    }
    let mut ranked: Vec<_> = list(&result["decision_sources"])
        .filter(|row| {
            matches!(
                row["subject"].as_str(),
                Some("project_contract" | "data_binding" | "objective_or_supervision")
            )
        })
        .collect();
    ranked.sort_by_key(|row| row["source_priority"].as_u64().unwrap_or(u64::MAX));
    let protection = list(&context["impact"]["contracts"]).find(|row| {
        row["mode"] == "required"
            && row["check_kind"] == "masked_padding"
            && (row["status"] != "passed" || context["decision_candidate"]["graph"].is_string())
            && list(&result["evidence"]).any(|hit| row["source_record"] == hit["record_id"])
    });
    let history = result["experience_retest"]["next_check"].as_str();
    let (next, reason) = if protection.is_some() {
        ("invariance", "verify_required_input_transformation")
    } else if !required_violations.is_empty() {
        ("forward", "inspect_violated_contract")
    } else if code_expected && !code_bound {
        (
            "forward",
            "resolve_live_factory_before_relying_on_indexed_code",
        )
    } else if primary_missing {
        ("verify_requirement", "selected_project_source_is_missing")
    } else if let Some(check) = history {
        (
            check,
            "distinguish_current_candidate_from_matched_counterexample",
        )
    } else {
        ("review", "no_discriminating_check_supported_by_evidence")
    };
    let next_check = match next {
        "invariance" => protection.map(|rule| json!({"kind":"padding_contract","contract":rule["id"]})),
        "heldout" => Some(json!({"kind":"holdout","choose_independent_split":true})),
        "one_update" => Some(json!({"kind":"single_update","capture_required":true})),
        "mechanism" => Some(json!({"kind":"mechanism","choose_definition":true})),
        _ => None,
    };
    json!({"decision":context["decision"],"runtime_binding_verified":code_bound,
        "required_violations":required_violations,"missing":gaps,"missing_requirement_sources":missing_requirements,
        "suggested_next_check":next,"reason":reason,"protection":protection.map(|row| &row["id"]),
        "check_plan":next_check,
        "preferred_requirement":ranked.first().map(|row| &row["evidence_id"]),
        "other_requirements":ranked.iter().skip(1).map(|row| &row["evidence_id"]).take(4).collect::<Vec<_>>(),
        "counterexample":result["experience_retest"]["counterexample"],
        "status":if !required_violations.is_empty() {"contract_conflict"}
            else if gaps.is_empty() {"ready_for_review"} else {"partial"}})
}

fn minimum_retest(history: &Value) -> Option<Value> {
    let compatible = |row: &&Value| {
        let case = &row["experience"];
        case["protected_metrics_match"] == true && case["match_basis"].is_string()
    };
    let run = list(&history["evidence"])
        .filter(compatible)
        .find(|hit| hit["experience"]["outcome"] == "passed")?;
    let failure = list(&history["evidence"])
        .filter(compatible)
        .find(|hit| hit["experience"]["outcome"] == "failed")?;
    let check = match failure["experience"]["failure_code"].as_str() {
        Some("FORWARD_FAILED") => "forward",
        Some("GRAPH_INVARIANCE_VIOLATED" | "GRAPH_BEHAVIOR_CONTRACT_VIOLATED") => "invariance",
        _ if failure["experience"]["reviewed_note"]["retest"] == "mechanism"
            && run["experience"]["execution"]["updates"]
                .as_u64()
                .is_some_and(|n| n >= 2) =>
        {
            "mechanism"
        }
        _ if (run["experience"]["scope"] == "heldout_comparison"
            || (run["experience"]["observations"]["heldout_cohort"].is_string()
                && run["experience"]["observations"]["heldout_cohort"]
                    == failure["experience"]["observations"]["heldout_cohort"]))
            && matches!(
                failure["experience"]["reviewed_note"]["retest"].as_str(),
                Some("heldout")
            ) =>
        {
            "heldout"
        }
        _ => "one_update",
    };
    Some(
        json!({"status":"hypothesis","successful_evidence":run["id"],"counterexample":failure["id"],
        "next_check":check,"replay_current_input":true}),
    )
}

fn add_history(result: &mut Value, history: Result<Value, Failure>) {
    match history {
        Ok(history) => {
            result["coverage"]["history"] = history["status"].clone();
            result["excluded_experience"] = history["excluded_experience"].clone();
            result["experience_retest"] = json!(minimum_retest(&history));
            for (field, limit) in [("evidence", 4), ("publications", 1)] {
                if let Some(entries) = result[field].as_array_mut() {
                    entries.extend(list(&history[field]).take(limit).cloned());
                }
            }
        }
        Err(error) => result["coverage"]["history"] = json!(error.code()),
    }
}

pub(super) fn retrieve_in_phases(
    client: &QueryClient,
    context: &Value,
    mut publish: impl FnMut(&str, &Value) -> bool,
) -> Result<Value, Failure> {
    let mode = context["project_evidence"]["mode"]
        .as_str()
        .filter(|mode| matches!(*mode, "quotes" | "linked"))
        .ok_or(Failure::NoDesignContext)?;
    let start = Instant::now();
    let inspect_implementation = context["project_evidence"]["skip_implementation"] != true;
    let inspect_implementation = mode == "linked" && inspect_implementation;
    let inspect_history = mode == "linked" && context["project_experience"].is_object();
    let mut result = std::thread::scope(|scope| {
        enum Branch {
            Project(Result<Value, Failure>),
            Implementation(Value, Vec<Value>),
            History(Result<Value, Failure>),
        }
        let (sender, receiver) = std::sync::mpsc::channel();
        let send = sender.clone();
        scope.spawn(move || {
            let _ = send.send(Branch::Project(project_for(client, context)));
        });
        let mut remaining = 1;
        if inspect_history {
            remaining += 1;
            let send = sender.clone();
            scope.spawn(move || {
                let _ = send.send(Branch::History(experience_for(client, context)));
            });
        }
        let mut result = json!({"mode":mode,"status":"no_matches",
            "snapshot_id":client.config.expected_snapshot_id,"evidence":[],"publications":[],"trace":[],
            "coverage":{"project":"pending",
            "history":if inspect_history {"pending"} else {"not_requested"},
            "implementation":{"status":if inspect_implementation {"pending"} else {"not_requested"}}}
        });
        let mut project_failure = None;
        while remaining > 0 {
            let evidence = receiver.recv().map_err(|_| Failure::Unavailable)?;
            remaining -= 1;
            let phase = match evidence {
                Branch::Project(Ok(project)) => {
                    result["coverage"]["project"] = project["status"].clone();
                    result["project_sources"] = project["project_sources"].clone();
                    if inspect_implementation && project["status"] == "found" {
                        remaining += 1;
                        let send = sender.clone();
                        let quotation_receipt = project.clone();
                        scope.spawn(move || {
                            let (status, relations) =
                                related_code(client, context, &quotation_receipt);
                            let _ = send.send(Branch::Implementation(status, relations));
                        });
                    } else if inspect_implementation {
                        result["coverage"]["implementation"]["status"] =
                            json!("no_project_evidence");
                    }
                    for field in ["evidence", "publications"] {
                        if let Some(entries) = result[field].as_array_mut() {
                            entries.extend(list(&project[field]).cloned());
                        }
                    }
                    "quotes"
                }
                Branch::Project(Err(error)) => {
                    if matches!(error, Failure::SnapshotMismatch) {
                        return Err(error);
                    }
                    result["coverage"]["project"] = json!(error.code());
                    if inspect_implementation {
                        result["coverage"]["implementation"]["status"] =
                            json!("no_project_evidence");
                    }
                    project_failure = Some(error);
                    "quotes"
                }
                Branch::Implementation(status, mut relations) => {
                    bind_observed_calls(client, context, &result, &mut relations);
                    result["coverage"]["implementation"] = status;
                    result["relation_paths"] = json!(linked_paths(&relations));
                    result["relations"] = json!(relations);
                    "implementation"
                }
                Branch::History(history) => {
                    add_history(&mut result,history);
                    "history"
                }
            };
            if result["first_evidence_ms"].is_null() && list(&result["evidence"]).next().is_some() {
                result["first_evidence_ms"] = json!(start.elapsed().as_millis());
                result["status"] = json!("found");
            }
            record_phase(&mut result, phase, start);
            if !publish(phase, &result) {
                return Err(Failure::SnapshotMismatch);
            }
        }
        if result["status"] != "found"
            && let Some(error) = project_failure
        {
            return Err(error);
        }
        Ok(result)
    })?;
    if inspect_history && matches!(result["coverage"]["history"].as_str(), Some("busy"|"temporarily_unavailable"))
        && client.deadline.saturating_duration_since(Instant::now()).as_secs() >= 20
    {
        add_history(&mut result, experience_for(client, context));
        record_phase(&mut result,"history_after_capacity_released",start);
        if !publish("history", &result) { return Err(Failure::SnapshotMismatch); }
    }
    if matches!(result["coverage"]["project"].as_str(), Some("busy"|"temporarily_unavailable"))
        && client.deadline.saturating_duration_since(Instant::now()).as_secs() >= 20
    {
        match project_for(client, context) {
            Ok(project) => {
                result["coverage"]["project"] = project["status"].clone();
                result["project_sources"] = project["project_sources"].clone();
                for field in ["evidence", "publications"] {
                    if let Some(entries) = result[field].as_array_mut() {
                        entries.extend(list(&project[field]).cloned());
                    }
                }
                if inspect_implementation && project["status"] == "found" {
                    result["coverage"]["implementation"]["status"] = json!("no_supported_relation");
                }
            }
            Err(Failure::SnapshotMismatch) => return Err(Failure::SnapshotMismatch),
            Err(error) => result["coverage"]["project"] = json!(error.code()),
        }
        record_phase(&mut result,"quotes_after_capacity_released",start);
        if !publish("quotes", &result) { return Err(Failure::SnapshotMismatch); }
    }
    if inspect_implementation && let Some(source) = selected_source_status(client, context) {
        result["coverage"]["implementation"]["selected_source"] = source;
    } else if inspect_implementation
        && result["coverage"]["project"] == "found"
        && matches!(
            result["coverage"]["implementation"]["status"].as_str(),
            Some("no_supported_relation" | "authorization_or_freshness_rejected" | "unavailable")
        )
        && client
            .deadline
            .saturating_duration_since(Instant::now())
            .as_secs()
            >= 8
    {
        match focused_implementation(client, context, &mut result) {
            Ok(()) => {
                record_phase(&mut result, "focused_implementation", start);
                if !publish("implementation", &result) {
                    return Err(Failure::SnapshotMismatch);
                }
            }
            Err(Failure::NoDesignContext) => (),
            Err(error) => {
                result["coverage"]["implementation"]["follow_up"] = json!({"result":error.code()});
            }
        }
    }
    let relation_ids: HashSet<_> = list(&result["relations"])
        .flat_map(|row| [row["from"].clone(), row["to"].clone()])
        .collect();
    let referenced_spans: HashSet<_> = list(&result["evidence"])
        .filter(|item| relation_ids.contains(&item["id"]))
        .map(|item| (item["record_id"].clone(), item["span_sha256"].clone()))
        .collect();
    let mut seen = HashSet::new();
    if let Some(evidence) = result["evidence"].as_array_mut() {
        evidence.retain(|item| {
            let span = (item["record_id"].clone(), item["span_sha256"].clone());
            clean(&item["id"], 128).is_some()
                && (relation_ids.contains(&item["id"])
                    || (!referenced_spans.contains(&span) && seen.insert(span)))
        });
        evidence.sort_by_key(|item| item["experience"].is_object());
        result["status"] = json!(if evidence.is_empty() {
            "no_matches"
        } else {
            "found"
        });
    }
    result["retrieval_ms"] = json!(start.elapsed().as_millis());
    if mode == "linked" {
        bind_decision_sources(client, context, &mut result);
    }
    result["decision_assessment"] = assess_decision(client, context, &result);
    if context["observation"].is_object() {
        result["decision_observation"] = context["observation"].clone();
    }
    record_phase(&mut result, "decision", start);
    Ok(result)
}
