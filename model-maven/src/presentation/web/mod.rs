//! Embedded local WebUI server (Axum + RustEmbed + SSE + Loopback/CSRF security).
//!
//! Strictly resides in the outer `presentation` layer so `domain`, `ports`,
//! `application`, and `adapters` retain clean Hexagonal Architecture boundaries.

use crate::{
    cli::{Cli, Command},
    domain::Report,
    ports::{ProjectConfigStore, RunRepository},
};
use axum::{
    Json, Router,
    body::Body,
    extract::{Path as AxumPath, Query, State},
    http::{HeaderMap, HeaderValue, Method, Request, StatusCode, header},
    middleware::{self, Next},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
    routing::{get, post},
};
use clap::Parser;
use rust_embed::RustEmbed;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    convert::Infallible,
    fs,
    io::Write,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio_stream::{StreamExt as _, wrappers::IntervalStream};
use tower_http::compression::CompressionLayer;

#[derive(RustEmbed)]
#[folder = "../web/dist"]
struct WebAssets;

pub type CommandExecutor = Arc<dyn Fn(&Cli, &Command) -> Report + Send + Sync>;

#[derive(Clone)]
pub struct WebServerContext {
    pub project_root: PathBuf,
    pub base_cli: Cli,
    pub session_token: String,
    pub allowed_hosts: Arc<HashSet<String>>,
    pub executor: CommandExecutor,
    pub project_config: Arc<dyn ProjectConfigStore + Send + Sync>,
    pub runs: Arc<dyn RunRepository + Send + Sync>,
}

fn generate_session_token() -> Result<String, String> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).map_err(|err| format!("failed to generate session token: {err}"))?;
    let mut out = String::with_capacity(64);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    Ok(out)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0_u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{b:02x}");
    }
    hex
}

fn host_allowed(headers: &HeaderMap, allowed: &HashSet<String>) -> bool {
    let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    allowed.contains(&host.to_ascii_lowercase())
}

fn origin_allowed(headers: &HeaderMap, allowed: &HashSet<String>) -> bool {
    let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) else {
        return true;
    };
    let normalized = origin.trim().to_ascii_lowercase();
    let Some(host) = normalized
        .strip_prefix("http://")
        .or_else(|| normalized.strip_prefix("https://"))
    else {
        return false;
    };
    allowed.contains(host)
}

async fn host_guard(
    State(ctx): State<WebServerContext>,
    request: Request<Body>,
    next: Next,
) -> Response {
    if !host_allowed(request.headers(), &ctx.allowed_hosts) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({
                "code": "DNS_REBINDING_BLOCKED",
                "error": "Request Host header does not match the bound local Model-Maven address."
            })),
        )
            .into_response();
    }
    if !origin_allowed(request.headers(), &ctx.allowed_hosts) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({
                "code": "CROSS_ORIGIN_BLOCKED",
                "error": "Cross-origin browser request rejected."
            })),
        )
            .into_response();
    }
    next.run(request).await
}

#[derive(Deserialize, Default)]
struct TokenQuery {
    token: Option<String>,
}

async fn api_auth_guard(
    State(ctx): State<WebServerContext>,
    Query(query): Query<TokenQuery>,
    request: Request<Body>,
    next: Next,
) -> Response {
    if request.uri().path() == "/api/v1/health" && request.method() == Method::GET {
        return next.run(request).await;
    }
    let header_token = request
        .headers()
        .get("x-model-maven-token")
        .and_then(|v| v.to_str().ok());
    let provided = header_token.or(query.token.as_deref()).unwrap_or_default();
    if !constant_time_eq(provided.as_bytes(), ctx.session_token.as_bytes()) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({
                "code": "SESSION_TOKEN_INVALID",
                "error": "Missing or invalid X-Model-Maven-Token session credential."
            })),
        )
            .into_response();
    }
    next.run(request).await
}

fn security_headers(response: &mut Response) {
    let headers = response.headers_mut();
    headers.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        HeaderName::from_static("x-frame-options"),
        HeaderValue::from_static("DENY"),
    );
}

use axum::http::HeaderName;

async fn serve_index(State(ctx): State<WebServerContext>) -> Response {
    let raw = WebAssets::get("index.html")
        .map(|file| String::from_utf8_lossy(file.data.as_ref()).into_owned())
        .unwrap_or_else(|| {
            "<!doctype html><html><head><meta charset=\"utf-8\"></head><body>Model-Maven WebUI</body></html>".into()
        });
    let meta = format!(
        "<meta name=\"mm-session-token\" content=\"{}\" />",
        ctx.session_token
    );
    let injected = if let Some((before, after)) = raw.split_once("</head>") {
        format!("{before}{meta}</head>{after}")
    } else {
        format!("{meta}{raw}")
    };
    let mut response = (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (
                header::CONTENT_SECURITY_POLICY,
                "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; connect-src 'self'; media-src 'self' blob:; worker-src 'self' blob:; frame-src 'self'",
            ),
        ],
        injected,
    )
        .into_response();
    security_headers(&mut response);
    response
}

async fn serve_asset(AxumPath(path): AxumPath<String>) -> Response {
    let clean = path.trim_start_matches('/');
    if clean.is_empty() || clean == "index.html" {
        return StatusCode::NOT_FOUND.into_response();
    }
    match WebAssets::get(clean) {
        Some(content) => {
            let mime = mime_guess::from_path(clean).first_or_octet_stream();
            let mut response = (
                StatusCode::OK,
                [(header::CONTENT_TYPE, mime.as_ref())],
                content.data.into_owned(),
            )
                .into_response();
            security_headers(&mut response);
            response
        }
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn health() -> impl IntoResponse {
    Json(json!({
        "ok": true,
        "service": "model-maven-web",
        "protocol_version": crate::domain::PROTOCOL_VERSION,
    }))
}

fn invoke_args(ctx: &WebServerContext, extra_global: &[String], sub_args: &[String]) -> Report {
    let mut argv = vec![
        "m-model".to_owned(),
        "--json".to_owned(),
        "--no-interactive".to_owned(),
    ];
    if let Some(py) = &ctx.base_cli.python {
        argv.push("--python".into());
        argv.push(py.clone());
    }
    if let Some(timeout) = ctx.base_cli.timeout {
        argv.push("--timeout".into());
        argv.push(timeout.to_string());
    }
    argv.extend_from_slice(extra_global);
    argv.extend_from_slice(sub_args);
    match Cli::try_parse_from(&argv) {
        Ok(mut parsed) => {
            parsed.python_explicit = ctx.base_cli.python_explicit;
            let Some(command) = parsed.command.clone() else {
                return Report::error("web", "COMMAND_REQUIRED", "Missing CLI subcommand.", "");
            };
            (ctx.executor)(&parsed, &command)
        }
        Err(err) => Report::error("web", "CLI_ARGUMENT_INVALID", err.to_string(), ""),
    }
}

async fn get_workspace(State(ctx): State<WebServerContext>) -> impl IntoResponse {
    let response = tokio::task::spawn_blocking(move || {
        let root = &ctx.project_root;
        let project_config = ctx.project_config.load(root).ok().flatten();
        let config_revision = project_config
            .as_ref()
            .and_then(|cfg| crate::domain::input::content_revision(cfg).ok());

        let graph_path = root.join("model-graph.json");
        let (model_graph, model_graph_sha256) = match fs::read(&graph_path) {
            Ok(bytes) => {
                let sha = sha256_hex(&bytes);
                let parsed = serde_json::from_slice::<Value>(&bytes).ok();
                (parsed, Some(sha))
            }
            Err(_) => (None, None),
        };

        let recipe_path = root.join("model-maven.json");
        let (model_recipe, model_recipe_sha256) = match fs::read(&recipe_path) {
            Ok(bytes) => {
                let sha = sha256_hex(&bytes);
                let parsed = serde_json::from_slice::<Value>(&bytes).ok();
                (parsed, Some(sha))
            }
            Err(_) => (None, None),
        };

        let project_name = root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "workspace".into());

        let project_state = if project_config.is_some() || model_graph.is_some() || model_recipe.is_some() {
            "configured"
        } else {
            "unconfigured"
        };

        let variants_report = invoke_args(&ctx, &[], &["variant".into(), "list".into()]);
        let variants = variants_report.data["variants"]
            .as_array()
            .cloned()
            .unwrap_or_default();

        let recent_runs = ctx
            .runs
            .list(root)
            .unwrap_or_default()
            .into_iter()
            .take(25)
            .collect::<Vec<_>>();

        json!({
            "project_root": dunce::simplified(root).display().to_string(),
            "project_name": project_name,
            "project_state": project_state,
            "platform": std::env::consts::OS,
            "python_executable": ctx.base_cli.python,
            "project_config": project_config,
            "config_revision": config_revision,
            "model_graph": model_graph,
            "model_graph_sha256": model_graph_sha256,
            "model_recipe": model_recipe,
            "model_recipe_sha256": model_recipe_sha256,
            "variants": variants,
            "recent_runs": recent_runs,
        })
    })
    .await
    .unwrap_or_else(|err| json!({"error": err.to_string()}));
    Json(response)
}

async fn get_doctor(State(ctx): State<WebServerContext>) -> impl IntoResponse {
    let response = tokio::task::spawn_blocking(move || {
        let doctor = invoke_args(&ctx, &[], &["doctor".into()]);
        let discovered = invoke_args(&ctx, &[], &["discover".into()]);
        json!({
            "doctor": doctor,
            "discovered": discovered,
        })
    })
    .await
    .unwrap_or_else(|err| json!({"error": err.to_string()}));
    Json(response)
}

async fn get_layer_catalog(State(ctx): State<WebServerContext>) -> impl IntoResponse {
    let report = tokio::task::spawn_blocking(move || {
        invoke_args(&ctx, &[], &["layer".into(), "catalog".into()])
    })
    .await
    .unwrap_or_else(|err| Report::error("layer_catalog", "INTERNAL_ERROR", err.to_string(), ""));
    Json(report)
}

#[derive(Deserialize)]
struct ActionRequest {
    kind: String,
    argv: Option<Vec<String>>,
    model: Option<String>,
    batch: Option<String>,
    dataset: Option<String>,
    loss: Option<String>,
    variant: Option<String>,
    source_variant: Option<String>,
    dest_variant: Option<String>,
    path: Option<String>,
    parent: Option<String>,
    name: Option<String>,
    layer_type: Option<String>,
    component: Option<String>,
    strategy: Option<String>,
    params: Option<serde_json::Map<String, Value>>,
    target: Option<String>,
    dry_run: Option<bool>,
    local: Option<bool>,
    training_mode: Option<String>,
    step: Option<String>,
    loop_entry: Option<String>,
    steps: Option<u32>,
    lr: Option<f64>,
    detach: Option<bool>,
    request_id: Option<String>,
    run_id: Option<String>,
    right_run_id: Option<String>,
    force: Option<bool>,
    preset: Option<String>,
    data_dir: Option<String>,
    apply: Option<bool>,
    if_plan: Option<String>,
    inputs: Option<Vec<String>>,
    outputs: Option<Vec<String>>,
    routes: Option<Vec<String>>,
    slot: Option<String>,
    port: Option<String>,
    role: Option<String>,
    meaning: Option<String>,
    mark_id: Option<String>,
    rule_id: Option<String>,
    rule_kind: Option<String>,
    rule_mode: Option<String>,
    min: Option<f64>,
    max: Option<f64>,
    weight: Option<f64>,
    split: Option<String>,
    query: Option<String>,
    evaluator: Option<String>,
    export_dir: Option<String>,
}

fn validate_cli_argv(raw: &[String]) -> Result<Vec<String>, Report> {
    let cleaned: Vec<String> = raw
        .iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();
    let Some(first) = cleaned.first().map(|s| s.as_str()) else {
        return Err(Report::error(
            "web",
            "CLI_SUBCOMMAND_REQUIRED",
            "Missing CLI subcommand in argv.",
            "",
        ));
    };
    if matches!(first, "web" | "completions" | "workspace") || first.starts_with('-') {
        return Err(Report::error(
            "web",
            "CLI_SUBCOMMAND_FORBIDDEN",
            format!("Subcommand '{first}' cannot be invoked from WebUI."),
            "",
        ));
    }
    if cleaned.len() >= 3
        && cleaned[0] == "model"
        && cleaned[1] == "supervise"
        && cleaned[2] == "guide"
    {
        return Err(Report::error(
            "web",
            "CLI_TTY_ONLY",
            "`model supervise guide` is interactive TTY-only; use structured mark and rule actions.",
            "",
        ));
    }
    Ok(cleaned)
}

async fn post_action(
    State(ctx): State<WebServerContext>,
    Json(req): Json<ActionRequest>,
) -> impl IntoResponse {
    let report = tokio::task::spawn_blocking(move || {
        let mut globals = Vec::new();
        if let Some(variant) = req.variant.as_deref().filter(|v| !v.trim().is_empty()) {
            globals.push("--variant".into());
            globals.push(variant.trim().to_owned());
        }
        let mut args: Vec<String> = Vec::new();
        match req.kind.as_str() {
            "cli" => {
                let raw = req.argv.unwrap_or_default();
                match validate_cli_argv(&raw) {
                    Ok(valid) => args = valid,
                    Err(err_report) => return err_report,
                }
            }
            "init" => {
                args.push("init".into());
                if let Some(m) = req.model.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--model".into(), m.to_owned()]);
                }
                if let Some(b) = req.batch.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--batch".into(), b.to_owned()]);
                }
                if req.dry_run == Some(true) {
                    args.push("--dry-run".into());
                }
            }
            "create_preset" => {
                args.push("create".into());
                if let Some(p) = req.preset.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--preset".into(), p.to_owned()]);
                }
                if let Some(d) = req.data_dir.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--data".into(), d.to_owned()]);
                }
                if req.apply == Some(true) {
                    args.push("--apply".into());
                    if let Some(plan) = req.if_plan.as_deref().filter(|s| !s.is_empty()) {
                        args.extend(["--if-plan".into(), plan.to_owned()]);
                    }
                }
            }
            "scaffold_custom" => {
                args.extend(["scaffold".into(), "--write-recipe".into()]);
                if let Some(inputs) = &req.inputs {
                    for item in inputs.iter().filter(|s| !s.trim().is_empty()) {
                        args.extend(["--input".into(), item.trim().to_owned()]);
                    }
                }
                if let Some(routes) = &req.routes {
                    for r in routes.iter().filter(|s| !s.trim().is_empty()) {
                        args.extend(["--route".into(), r.trim().to_owned()]);
                    }
                }
                if let Some(outputs) = &req.outputs {
                    for o in outputs.iter().filter(|s| !s.trim().is_empty()) {
                        args.extend(["--output".into(), o.trim().to_owned()]);
                    }
                }
                if req.apply == Some(true) {
                    args.push("--apply".into());
                    if let Some(plan) = req.if_plan.as_deref().filter(|s| !s.is_empty()) {
                        args.extend(["--if-plan".into(), plan.to_owned()]);
                    }
                }
            }
            "inspect" => {
                args.extend(["model".into(), "inspect".into()]);
                if let Some(p) = req.path.as_deref().filter(|s| !s.is_empty()) {
                    args.push(p.to_owned());
                }
                if let Some(m) = req.model.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--model".into(), m.to_owned()]);
                }
            }
            "probe" => {
                args.extend(["model".into(), "probe".into()]);
                if let Some(p) = req.path.as_deref().filter(|s| !s.is_empty()) {
                    args.push(p.to_owned());
                    if req.local == Some(true) {
                        args.push("--local".into());
                    }
                }
                if let Some(m) = req.model.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--model".into(), m.to_owned()]);
                }
                if let Some(b) = req.batch.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--batch".into(), b.to_owned()]);
                }
            }
            "verify" => {
                args.extend(["model".into(), "verify".into()]);
                if let Some(m) = req.model.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--model".into(), m.to_owned()]);
                }
                if let Some(b) = req.batch.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--batch".into(), b.to_owned()]);
                }
                if let Some(l) = req.loss.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--loss".into(), l.to_owned()]);
                }
            }
            "layer_list" => {
                args.extend(["layer".into(), "list".into()]);
                if let Some(q) = req.query.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--search".into(), q.to_owned()]);
                }
                if let Some(m) = req.model.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--model".into(), m.to_owned()]);
                }
            }
            "layer_show" => {
                let Some(path) = req.path.as_deref().filter(|s| !s.is_empty()) else {
                    return Report::error("layer_show", "LAYER_PATH_REQUIRED", "Missing layer path.", "");
                };
                args.extend(["layer".into(), "show".into(), path.to_owned()]);
                if let Some(m) = req.model.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--model".into(), m.to_owned()]);
                }
            }
            "layer_set" => {
                let Some(path) = req.path.as_deref().filter(|s| !s.is_empty()) else {
                    return Report::error("edit", "LAYER_PATH_REQUIRED", "Missing layer path.", "");
                };
                args.extend(["layer".into(), "set".into(), path.to_owned()]);
                if let Some(params) = &req.params {
                    for (k, v) in params {
                        args.push("--param".into());
                        args.push(format!("{k}={v}"));
                    }
                }
                if let Some(m) = req.model.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--model".into(), m.to_owned()]);
                }
                if let Some(b) = req.batch.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--batch".into(), b.to_owned()]);
                }
                if req.target.as_deref() == Some("source") {
                    args.extend(["--target".into(), "source".into()]);
                }
                if req.dry_run.unwrap_or(true) {
                    args.push("--dry-run".into());
                }
            }
            "layer_add" => {
                let Some(parent) = req.parent.as_deref().filter(|s| !s.is_empty()) else {
                    return Report::error("edit", "PARENT_REQUIRED", "Missing container parent path.", "");
                };
                args.extend(["layer".into(), "add".into(), "--parent".into(), parent.to_owned()]);
                if let Some(name) = req.name.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--name".into(), name.to_owned()]);
                }
                if let Some(lt) = req.layer_type.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--type".into(), lt.to_owned()]);
                } else if let Some(comp) = req.component.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--component".into(), comp.to_owned()]);
                }
                if let Some(params) = &req.params {
                    for (k, v) in params {
                        args.extend(["--param".into(), format!("{k}={v}")]);
                    }
                }
                if let Some(m) = req.model.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--model".into(), m.to_owned()]);
                }
                if let Some(b) = req.batch.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--batch".into(), b.to_owned()]);
                }
                if req.target.as_deref() == Some("source") {
                    args.extend(["--target".into(), "source".into()]);
                }
                if req.dry_run.unwrap_or(true) {
                    args.push("--dry-run".into());
                }
            }
            "layer_replace" => {
                let Some(path) = req.path.as_deref().filter(|s| !s.is_empty()) else {
                    return Report::error("edit", "LAYER_PATH_REQUIRED", "Missing layer path.", "");
                };
                args.extend(["layer".into(), "replace".into(), path.to_owned()]);
                if let Some(lt) = req.layer_type.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--type".into(), lt.to_owned()]);
                } else if let Some(comp) = req.component.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--component".into(), comp.to_owned()]);
                }
                if let Some(params) = &req.params {
                    for (k, v) in params {
                        args.extend(["--param".into(), format!("{k}={v}")]);
                    }
                }
                if let Some(m) = req.model.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--model".into(), m.to_owned()]);
                }
                if let Some(b) = req.batch.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--batch".into(), b.to_owned()]);
                }
                if req.target.as_deref() == Some("source") {
                    args.extend(["--target".into(), "source".into()]);
                }
                if req.dry_run.unwrap_or(true) {
                    args.push("--dry-run".into());
                }
            }
            "layer_remove" => {
                let Some(path) = req.path.as_deref().filter(|s| !s.is_empty()) else {
                    return Report::error("edit", "LAYER_PATH_REQUIRED", "Missing layer path.", "");
                };
                args.extend(["layer".into(), "remove".into(), path.to_owned()]);
                if let Some(st) = req.strategy.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--strategy".into(), st.to_owned()]);
                }
                if let Some(m) = req.model.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--model".into(), m.to_owned()]);
                }
                if let Some(b) = req.batch.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--batch".into(), b.to_owned()]);
                }
                if req.target.as_deref() == Some("source") {
                    args.extend(["--target".into(), "source".into()]);
                }
                if req.dry_run.unwrap_or(true) {
                    args.push("--dry-run".into());
                }
            }
            "layer_undo" | "layer_redo" => {
                let sub = if req.kind == "layer_undo" { "undo" } else { "redo" };
                args.extend(["layer".into(), sub.into()]);
                if req.target.as_deref() == Some("source") {
                    args.extend(["--target".into(), "source".into()]);
                }
                if req.dry_run == Some(true) {
                    args.push("--dry-run".into());
                }
            }
            "assembly_show" => {
                args.extend(["assembly".into(), "show".into()]);
                if let Some(m) = req.model.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--model".into(), m.to_owned()]);
                }
                if let Some(b) = req.batch.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--batch".into(), b.to_owned()]);
                }
            }
            "assembly_set" => {
                let Some(slot) = req.slot.as_deref().filter(|s| !s.is_empty()) else {
                    return Report::error("assembly_set", "SLOT_REQUIRED", "Missing assembly slot.", "");
                };
                args.extend(["assembly".into(), "set".into(), slot.to_owned()]);
                if let Some(comp) = req.component.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--component".into(), comp.to_owned()]);
                } else if let Some(m) = req.model.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--factory".into(), m.to_owned()]);
                }
                if req.dry_run.unwrap_or(true) {
                    args.push("--dry-run".into());
                }
            }
            "component_list" => {
                args.extend(["component".into(), "list".into()]);
                if let Some(q) = req.query.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--query".into(), q.to_owned()]);
                }
            }
            "component_discover" => {
                args.extend(["component".into(), "discover".into()]);
            }
            "data_presets" => {
                args.extend(["data".into(), "presets".into()]);
                if let Some(q) = req.query.as_deref().filter(|s| !s.is_empty()) {
                    args.push(q.to_owned());
                }
            }
            "data_preview" => {
                args.extend(["data".into(), "preview".into()]);
                if let Some(ds) = req.dataset.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--dataset".into(), ds.to_owned()]);
                } else if let Some(b) = req.batch.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--batch".into(), b.to_owned()]);
                }
                if let Some(sp) = req.split.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--split".into(), sp.to_owned()]);
                }
            }
            "augment_list" => {
                args.extend(["augment".into(), "list".into()]);
                if let Some(sp) = req.split.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--split".into(), sp.to_owned()]);
                }
            }
            "marks_list" => {
                args.extend(["model".into(), "marks".into()]);
                if let Some(m) = req.model.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--model".into(), m.to_owned()]);
                }
            }
            "mark_port" => {
                let (Some(p), Some(port), Some(role), Some(meaning)) = (
                    req.path.as_deref().filter(|s| !s.is_empty()),
                    req.port.as_deref().filter(|s| !s.is_empty()),
                    req.role.as_deref().filter(|s| !s.is_empty()),
                    req.meaning.as_deref().filter(|s| !s.is_empty()),
                ) else {
                    return Report::error(
                        "mark",
                        "MARK_FIELDS_REQUIRED",
                        "path, port, role, and meaning are required.",
                        "",
                    );
                };
                args.extend([
                    "model".into(),
                    "mark".into(),
                    "--path".into(),
                    p.to_owned(),
                    "--port".into(),
                    port.to_owned(),
                    "--role".into(),
                    role.to_owned(),
                    "--meaning".into(),
                    meaning.to_owned(),
                ]);
                if let Some(m) = req.model.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--model".into(), m.to_owned()]);
                }
                if let Some(b) = req.batch.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--batch".into(), b.to_owned()]);
                }
            }
            "unmark_port" => {
                let Some(id) = req.mark_id.as_deref().filter(|s| !s.is_empty()) else {
                    return Report::error("unmark", "MARK_ID_REQUIRED", "Missing mark id.", "");
                };
                args.extend(["model".into(), "unmark".into(), "--id".into(), id.to_owned()]);
            }
            "supervise_rules" => {
                args.extend(["model".into(), "supervise".into(), "rule".into(), "list".into()]);
            }
            "supervise_rule_add" => {
                let (Some(mark), Some(rk), Some(rm)) = (
                    req.mark_id.as_deref().filter(|s| !s.is_empty()),
                    req.rule_kind.as_deref().filter(|s| !s.is_empty()),
                    req.rule_mode.as_deref().filter(|s| !s.is_empty()),
                ) else {
                    return Report::error("rule_add", "RULE_FIELDS_REQUIRED", "mark_id, rule_kind, and rule_mode are required.", "");
                };
                args.extend([
                    "model".into(),
                    "supervise".into(),
                    "rule".into(),
                    "add".into(),
                    "--mark".into(),
                    mark.to_owned(),
                    "--kind".into(),
                    rk.to_owned(),
                    "--mode".into(),
                    rm.to_owned(),
                ]);
                if let Some(min) = req.min {
                    args.extend(["--min".into(), min.to_string()]);
                }
                if let Some(max) = req.max {
                    args.extend(["--max".into(), max.to_string()]);
                }
                if let Some(w) = req.weight {
                    args.extend(["--weight".into(), w.to_string()]);
                }
            }
            "supervise_rule_remove" => {
                let Some(rid) = req.rule_id.as_deref().filter(|s| !s.is_empty()) else {
                    return Report::error("rule_remove", "RULE_ID_REQUIRED", "Missing rule_id.", "");
                };
                args.extend([
                    "model".into(),
                    "supervise".into(),
                    "rule".into(),
                    "remove".into(),
                    "--id".into(),
                    rid.to_owned(),
                ]);
            }
            "supervise_preview" => {
                args.extend(["model".into(), "supervise".into(), "preview".into()]);
                if let Some(m) = req.model.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--model".into(), m.to_owned()]);
                }
                if let Some(b) = req.batch.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--batch".into(), b.to_owned()]);
                }
            }
            "variant_list" => {
                args.extend(["variant".into(), "list".into()]);
            }
            "variant_show" => {
                let Some(v) = req.name.as_deref().filter(|s| !s.is_empty()) else {
                    return Report::error("variant_show", "VARIANT_NAME_REQUIRED", "Missing variant name.", "");
                };
                args.extend(["variant".into(), "show".into(), v.to_owned()]);
            }
            "variant_copy" => {
                let (Some(src), Some(dst)) = (
                    req.source_variant.as_deref().filter(|s| !s.is_empty()),
                    req.dest_variant.as_deref().filter(|s| !s.is_empty()),
                ) else {
                    return Report::error("variant_copy", "VARIANT_COPY_ARGS", "source_variant and dest_variant required.", "");
                };
                args.extend(["variant".into(), "copy".into(), src.to_owned(), dst.to_owned()]);
            }
            "env_check" => {
                args.extend(["env".into(), "check".into()]);
            }
            "env_devices" => {
                args.extend(["env".into(), "devices".into()]);
            }
            "env_libraries" => {
                args.extend(["env".into(), "libraries".into()]);
            }
            "runs_list" => {
                args.extend(["runs".into(), "list".into()]);
            }
            "runs_show" => {
                args.extend(["runs".into(), "show".into()]);
                if let Some(id) = req.run_id.as_deref().filter(|s| !s.is_empty()) {
                    args.push(id.to_owned());
                }
            }
            "runs_compare" => {
                let (Some(left), Some(right)) = (
                    req.run_id.as_deref().filter(|s| !s.is_empty()),
                    req.right_run_id.as_deref().filter(|s| !s.is_empty()),
                ) else {
                    return Report::error("runs_compare", "COMPARE_IDS_REQUIRED", "Two run IDs required.", "");
                };
                args.extend(["runs".into(), "compare".into(), left.to_owned(), right.to_owned()]);
            }
            "runs_rename" => {
                let (Some(id), Some(name)) = (
                    req.run_id.as_deref().filter(|s| !s.is_empty()),
                    req.name.as_deref().filter(|s| !s.is_empty()),
                ) else {
                    return Report::error("runs_rename", "RENAME_ARGS_REQUIRED", "run_id and name required.", "");
                };
                args.extend(["runs".into(), "rename".into(), id.to_owned(), name.to_owned()]);
            }
            "runs_keep" | "runs_unkeep" => {
                let Some(id) = req.run_id.as_deref().filter(|s| !s.is_empty()) else {
                    return Report::error("runs_keep", "RUN_ID_REQUIRED", "run_id required.", "");
                };
                let sub = if req.kind == "runs_keep" { "keep" } else { "unkeep" };
                args.extend(["runs".into(), sub.into(), id.to_owned()]);
            }
            "runs_storage" => {
                args.extend(["runs".into(), "storage".into()]);
                if let Some(id) = req.run_id.as_deref().filter(|s| !s.is_empty()) {
                    args.push(id.to_owned());
                }
            }
            "runs_stop" => {
                args.extend(["runs".into(), "stop".into()]);
                if let Some(id) = req.run_id.as_deref().filter(|s| !s.is_empty()) {
                    args.push(id.to_owned());
                }
                if req.force == Some(true) {
                    args.push("--force".into());
                }
            }
            "evaluate" => {
                let (Some(run), Some(ev), Some(data)) = (
                    req.run_id.as_deref().filter(|s| !s.is_empty()),
                    req.evaluator.as_deref().filter(|s| !s.is_empty()),
                    req.dataset.as_deref().filter(|s| !s.is_empty()),
                ) else {
                    return Report::error("evaluate", "EVAL_ARGS_REQUIRED", "run_id, evaluator, and dataset required.", "");
                };
                args.extend([
                    "evaluate".into(),
                    "--run".into(),
                    run.to_owned(),
                    "--evaluator".into(),
                    ev.to_owned(),
                    "--data".into(),
                    data.to_owned(),
                ]);
                if let Some(sp) = req.split.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--split".into(), sp.to_owned()]);
                }
            }
            "export_bundle" => {
                let Some(dir) = req.export_dir.as_deref().filter(|s| !s.is_empty()) else {
                    return Report::error("export", "EXPORT_DIR_REQUIRED", "export_dir required.", "");
                };
                args.extend(["export".into(), dir.to_owned()]);
                if let Some(run) = req.run_id.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--run".into(), run.to_owned()]);
                }
            }
            "try_run" => {
                args.push("try".into());
                if let Some(mode) = req.training_mode.as_deref() {
                    args.extend(["--training-mode".into(), mode.to_owned()]);
                }
                if let Some(m) = req.model.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--model".into(), m.to_owned()]);
                }
                if let Some(b) = req.batch.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--batch".into(), b.to_owned()]);
                }
                if let Some(s) = req.step.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--step".into(), s.to_owned()]);
                }
                if let Some(l) = req.loop_entry.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--loop".into(), l.to_owned()]);
                }
                if let Some(steps) = req.steps {
                    args.extend(["--steps".into(), steps.min(1000).to_string()]);
                }
                if let Some(lr) = req.lr {
                    args.extend(["--lr".into(), lr.to_string()]);
                }
            }
            "train_run" => {
                args.push("train".into());
                if let Some(mode) = req.training_mode.as_deref() {
                    args.extend(["--training-mode".into(), mode.to_owned()]);
                }
                if let Some(m) = req.model.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--model".into(), m.to_owned()]);
                }
                if let Some(b) = req.batch.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--batch".into(), b.to_owned()]);
                }
                if let Some(s) = req.step.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--step".into(), s.to_owned()]);
                }
                if let Some(l) = req.loop_entry.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--loop".into(), l.to_owned()]);
                }
                if let Some(steps) = req.steps {
                    args.extend(["--steps".into(), steps.to_string()]);
                }
                if let Some(lr) = req.lr {
                    args.extend(["--lr".into(), lr.to_string()]);
                }
                if req.detach == Some(true) {
                    args.push("--detach".into());
                }
                if let Some(req_id) = req.request_id.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--request-id".into(), req_id.to_owned()]);
                }
            }
            "loop_trial" => {
                let Some(l) = req.loop_entry.as_deref().filter(|s| !s.is_empty()) else {
                    return Report::error("loop_trial", "LOOP_REQUIRED", "Missing --loop callable.", "");
                };
                args.extend(["loop-trial".into(), "--loop".into(), l.to_owned()]);
                if let Some(steps) = req.steps {
                    args.extend(["--steps".into(), steps.min(1000).to_string()]);
                }
            }
            "loop_run" => {
                let Some(l) = req.loop_entry.as_deref().filter(|s| !s.is_empty()) else {
                    return Report::error("loop_run", "LOOP_REQUIRED", "Missing --loop callable.", "");
                };
                args.extend([
                    "loop-run".into(),
                    "--loop".into(),
                    l.to_owned(),
                    "--steps".into(),
                    req.steps.unwrap_or(20).to_string(),
                ]);
                if req.detach == Some(true) {
                    args.push("--detach".into());
                }
                if let Some(req_id) = req.request_id.as_deref().filter(|s| !s.is_empty()) {
                    args.extend(["--request-id".into(), req_id.to_owned()]);
                }
            }
            other => {
                return Report::error(
                    "web",
                    "ACTION_UNSUPPORTED",
                    format!("Unsupported WebUI action: {other}"),
                    "",
                );
            }
        }
        invoke_args(&ctx, &globals, &args)
    })
    .await
    .unwrap_or_else(|err| Report::error("web", "INTERNAL_ERROR", err.to_string(), ""));
    Json(report)
}

#[derive(Deserialize)]
struct ArtifactQuery {
    path: String,
}

async fn get_preview_artifact(
    State(ctx): State<WebServerContext>,
    Query(q): Query<ArtifactQuery>,
) -> Response {
    let allowed_root = match ctx.project_root.join(".model-maven").canonicalize() {
        Ok(dir) => dir,
        Err(_) => return StatusCode::NOT_FOUND.into_response(),
    };
    let candidate = if Path::new(&q.path).is_absolute() {
        PathBuf::from(&q.path)
    } else {
        ctx.project_root.join(&q.path)
    };
    let Ok(resolved) = candidate.canonicalize() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !resolved.starts_with(&allowed_root) || !resolved.is_file() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Ok(bytes) = fs::read(&resolved) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mime = mime_guess::from_path(&resolved).first_or_octet_stream();
    let mut response = (
        StatusCode::OK,
        [(header::CONTENT_TYPE, mime.as_ref())],
        bytes,
    )
        .into_response();
    security_headers(&mut response);
    response
}

#[derive(Deserialize)]
struct GraphPlanBody {
    graph: Value,
    output_source: Option<String>,
}

fn file_sha256_or_absent(path: &Path) -> String {
    match fs::read(path) {
        Ok(bytes) => sha256_hex(&bytes),
        Err(_) => "absent".into(),
    }
}

async fn post_graph_plan(
    State(ctx): State<WebServerContext>,
    Json(body): Json<GraphPlanBody>,
) -> impl IntoResponse {
    let payload = tokio::task::spawn_blocking(move || {
        let mut encoded = serde_json::to_vec_pretty(&body.graph).unwrap_or_default();
        encoded.push(b'\n');
        let draft_sha256 = sha256_hex(&encoded);
        let base_sha256 = file_sha256_or_absent(&ctx.project_root.join("model-graph.json"));

        let mut draft_file = match tempfile::Builder::new()
            .prefix("mm-web-graph-")
            .suffix(".json")
            .tempfile()
        {
            Ok(file) => file,
            Err(err) => {
                let fail = Report::error("graph_plan", "TEMPFILE_FAILED", err.to_string(), "");
                return json!({
                    "plan": fail,
                    "codegen": Value::Null,
                    "draft_sha256": draft_sha256,
                    "base_sha256": base_sha256,
                });
            }
        };
        let _ = draft_file.write_all(&encoded);
        let _ = draft_file.flush();
        let draft_path = draft_file.path().to_string_lossy().into_owned();

        let plan = invoke_args(
            &ctx,
            &[],
            &[
                "graph-plan".into(),
                "--graph".into(),
                draft_path.clone(),
                "--if-graph".into(),
                draft_sha256.clone(),
            ],
        );

        let codegen = if plan.success() {
            let mut gen_args = vec![
                "graph-generate".to_owned(),
                "--graph".into(),
                draft_path,
                "--if-graph".into(),
                draft_sha256.clone(),
            ];
            if let Some(out) = body.output_source.as_deref().filter(|s| !s.trim().is_empty()) {
                let clean = out.trim();
                gen_args.extend(["--output".into(), clean.to_owned()]);
                let existing = ctx.project_root.join(clean);
                if let Ok(bytes) = fs::read(&existing) {
                    gen_args.extend(["--if-source".into(), sha256_hex(&bytes)]);
                }
            }
            Some(invoke_args(&ctx, &[], &gen_args))
        } else {
            None
        };

        json!({
            "plan": plan,
            "codegen": codegen,
            "draft_sha256": draft_sha256,
            "base_sha256": base_sha256,
        })
    })
    .await
    .unwrap_or_else(|err| json!({"error": err.to_string()}));
    Json(payload)
}

#[derive(Deserialize)]
struct GraphCommitBody {
    graph: Value,
    if_base: String,
    output_source: Option<String>,
    if_code_plan: Option<String>,
}

async fn post_graph_commit(
    State(ctx): State<WebServerContext>,
    Json(body): Json<GraphCommitBody>,
) -> impl IntoResponse {
    let payload = tokio::task::spawn_blocking(move || {
        let mut encoded = serde_json::to_vec_pretty(&body.graph).unwrap_or_default();
        encoded.push(b'\n');
        let draft_sha256 = sha256_hex(&encoded);

        let mut draft_file = match tempfile::Builder::new()
            .prefix("mm-web-commit-")
            .suffix(".json")
            .tempfile()
        {
            Ok(file) => file,
            Err(err) => {
                let fail = Report::error("graph_save", "TEMPFILE_FAILED", err.to_string(), "");
                return json!({ "save": fail, "codegen": Value::Null });
            }
        };
        let _ = draft_file.write_all(&encoded);
        let _ = draft_file.flush();
        let draft_path = draft_file.path().to_string_lossy().into_owned();

        let save_preview = invoke_args(
            &ctx,
            &[],
            &[
                "graph-save".into(),
                "--draft".into(),
                draft_path.clone(),
                "--if-draft".into(),
                draft_sha256.clone(),
                "--output".into(),
                "model-graph.json".into(),
                "--if-base".into(),
                body.if_base.clone(),
            ],
        );
        if !save_preview.success() {
            return json!({ "save": save_preview, "codegen": Value::Null });
        }
        let Some(save_plan) = save_preview.data["plan_revision"].as_str().map(str::to_owned) else {
            return json!({ "save": save_preview, "codegen": Value::Null });
        };

        let save_commit = invoke_args(
            &ctx,
            &[],
            &[
                "graph-save".into(),
                "--draft".into(),
                draft_path,
                "--if-draft".into(),
                draft_sha256,
                "--output".into(),
                "model-graph.json".into(),
                "--if-base".into(),
                body.if_base,
                "--apply".into(),
                "--if-plan".into(),
                save_plan,
            ],
        );
        if !save_commit.success() {
            return json!({ "save": save_commit, "codegen": Value::Null });
        }

        let codegen = if let (Some(out), Some(code_plan)) = (
            body.output_source.as_deref().filter(|s| !s.trim().is_empty()),
            body.if_code_plan.as_deref().filter(|s| !s.trim().is_empty()),
        ) {
            let saved_graph_path = ctx.project_root.join("model-graph.json");
            let saved_sha = file_sha256_or_absent(&saved_graph_path);
            let mut gen_args = vec![
                "graph-generate".to_owned(),
                "--graph".into(),
                "model-graph.json".into(),
                "--if-graph".into(),
                saved_sha,
                "--output".into(),
                out.trim().to_owned(),
                "--apply".into(),
                "--if-plan".into(),
                code_plan.trim().to_owned(),
            ];
            let existing = ctx.project_root.join(out.trim());
            if let Ok(bytes) = fs::read(&existing) {
                gen_args.extend(["--if-source".into(), sha256_hex(&bytes)]);
            }
            Some(invoke_args(&ctx, &[], &gen_args))
        } else {
            None
        };

        json!({ "save": save_commit, "codegen": codegen })
    })
    .await
    .unwrap_or_else(|err| json!({"error": err.to_string()}));
    Json(payload)
}

async fn stream_run_events(
    State(ctx): State<WebServerContext>,
    AxumPath(run_id): AxumPath<String>,
) -> Sse<impl tokio_stream::Stream<Item = Result<Event, Infallible>>> {
    let mut cursor = 0_usize;
    let mut finished = false;
    let interval = IntervalStream::new(tokio::time::interval(Duration::from_millis(300)));
    let stream = interval.map(move |_| {
        if finished {
            return Ok(Event::default().comment("closed"));
        }
        let progress = ctx.runs.progress(&ctx.project_root, &run_id).unwrap_or_default();
        if cursor < progress.len() {
            let item = &progress[cursor];
            cursor += 1;
            let mut event_obj = item.clone();
            if let Some(map) = event_obj.as_object_mut() {
                map.insert("type".into(), json!("progress"));
            }
            return Ok(Event::default().data(event_obj.to_string()));
        }
        if let Ok(shown) = ctx.runs.show(&ctx.project_root, &run_id) {
            let status = shown["record"]["status"]
                .as_str()
                .unwrap_or("unknown")
                .to_owned();
            if !matches!(status.as_str(), "running" | "stopping") {
                finished = true;
                return Ok(
                    Event::default().data(json!({ "type": "status", "status": status }).to_string())
                );
            }
        }
        Ok(Event::default().comment("keepalive"))
    });
    Sse::new(stream).keep_alive(KeepAlive::default())
}

pub fn build_router(ctx: WebServerContext) -> Router {
    let api_routes = Router::new()
        .route("/health", get(health))
        .route("/workspace", get(get_workspace))
        .route("/doctor", get(get_doctor))
        .route("/layers/catalog", get(get_layer_catalog))
        .route("/action", post(post_action))
        .route("/artifact", get(get_preview_artifact))
        .route("/graph/plan", post(post_graph_plan))
        .route("/graph/commit", post(post_graph_commit))
        .route("/runs/{id}/events", get(stream_run_events))
        .route_layer(middleware::from_fn_with_state(ctx.clone(), api_auth_guard));

    Router::new()
        .route("/", get(serve_index))
        .route("/index.html", get(serve_index))
        .route("/{*path}", get(serve_asset))
        .nest("/api/v1", api_routes)
        .layer(CompressionLayer::new())
        .layer(middleware::from_fn_with_state(ctx.clone(), host_guard))
        .with_state(ctx)
}

pub fn serve(
    base_cli: &Cli,
    host: &str,
    port: u16,
    open_browser: bool,
    executor: CommandExecutor,
    project_config: Arc<dyn ProjectConfigStore + Send + Sync>,
    runs: Arc<dyn RunRepository + Send + Sync>,
) -> Result<(), String> {
    let current = std::env::current_dir().map_err(|err| err.to_string())?;
    let project_root = current.canonicalize().map_err(|err| err.to_string())?;
    let session_token = generate_session_token()?;

    let bind_addr: SocketAddr = format!("{host}:{port}")
        .parse()
        .map_err(|err| format!("无效的监听地址 {host}:{port}：{err}"))?;

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .thread_stack_size(8 * 1024 * 1024)
        .enable_all()
        .build()
        .map_err(|err| format!("无法初始化异步运行时：{err}"))?;

    runtime.block_on(async move {
        let listener = tokio::net::TcpListener::bind(bind_addr)
            .await
            .map_err(|err| format!("无法绑定端口 {bind_addr}：{err}"))?;
        let local_addr = listener.local_addr().map_err(|err| err.to_string())?;
        let actual_port = local_addr.port();

        let mut allowed_hosts = HashSet::new();
        allowed_hosts.insert(format!("127.0.0.1:{actual_port}"));
        allowed_hosts.insert(format!("localhost:{actual_port}"));
        allowed_hosts.insert(format!("[::1]:{actual_port}"));
        allowed_hosts.insert(format!("{}:{actual_port}", host.to_ascii_lowercase()));

        let ctx = WebServerContext {
            project_root: project_root.clone(),
            base_cli: base_cli.clone(),
            session_token: session_token.clone(),
            allowed_hosts: Arc::new(allowed_hosts),
            executor,
            project_config,
            runs,
        };
        let app = build_router(ctx);

        let display_host = if local_addr.ip().is_unspecified() {
            "127.0.0.1".to_owned()
        } else {
            local_addr.ip().to_string()
        };
        let url_base = format!("http://{display_host}:{actual_port}");
        let auth_url = format!("{url_base}/#token={session_token}");

        if base_cli.json {
            println!(
                "{}",
                serde_json::to_string(&json!({
                    "protocol_version": crate::domain::PROTOCOL_VERSION,
                    "operation": "web",
                    "status": "listening",
                    "data": {
                        "url": url_base,
                        "authenticated_url": auth_url,
                        "host": display_host,
                        "port": actual_port,
                        "project_root": dunce::simplified(&project_root).display().to_string(),
                    }
                }))
                .expect("JSON serializes")
            );
        } else {
            eprintln!(
                "Model-Maven WebUI 已启动：{url_base}\n项目目录：{}\n按 Ctrl+C 停止服务。",
                dunce::simplified(&project_root).display()
            );
        }

        if open_browser {
            let _ = open::that_detached(&auth_url);
        }

        axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = tokio::signal::ctrl_c().await;
            })
            .await
            .map_err(|err| err.to_string())
    })
}
