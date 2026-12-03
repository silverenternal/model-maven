//! Same-origin transport for the typed workspace interface.
use crate::{
    cli::Cli,
    domain::Report,
    workspace_api::{Request, Workspace},
};
use axum::{
    Router,
    extract::{DefaultBodyLimit, Json, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{
        IntoResponse, Response, Sse,
        sse::{Event, KeepAlive},
    },
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::json;
use std::{
    convert::Infallible,
    io::{self, Write},
    net::{Ipv4Addr, SocketAddrV4},
    path::Path,
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

const COOKIE: &str = "model_maven_session";
const INDEX: &[u8] = include_bytes!("../web/embedded/index.html");
const SCRIPT: &[u8] = include_bytes!("../web/embedded/workbench.js");
const STYLES: &[u8] = include_bytes!("../web/embedded/workbench.css");

#[derive(Clone)]
struct Local {
    workspace: Workspace,
    authority: String,
    origin: String,
    launch: String,
    session: String,
    stopping: Arc<AtomicBool>,
}

impl Local {
    fn permitted_host(&self, headers: &HeaderMap) -> bool {
        headers.get(header::HOST).and_then(|v| v.to_str().ok()) == Some(self.authority.as_str())
    }

    fn permitted_origin(&self, headers: &HeaderMap) -> bool {
        self.permitted_host(headers)
            && headers.get(header::ORIGIN).and_then(|v| v.to_str().ok())
                == Some(self.origin.as_str())
    }

    fn authenticated(&self, headers: &HeaderMap) -> bool {
        self.permitted_host(headers)
            && headers
                .get(header::ORIGIN)
                .is_none_or(|_| self.permitted_origin(headers))
            && headers.get("sec-fetch-site").and_then(|v| v.to_str().ok()) != Some("cross-site")
            && headers
                .get(header::COOKIE)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|cookies| {
                    cookies
                        .split(';')
                        .filter_map(|token| token.trim().split_once('='))
                        .any(|(key, value)| {
                            key == COOKIE && constant_time_equal(value, &self.session)
                        })
                })
    }
}

fn constant_time_equal(candidate: &str, expected: &str) -> bool {
    candidate.len() == expected.len()
        && candidate
            .bytes()
            .zip(expected.bytes())
            .fold(0, |diff, (a, b)| diff | (a ^ b))
            == 0
}

fn token() -> io::Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|error| io::Error::other(error.to_string()))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn denial() -> Response {
    (
        StatusCode::FORBIDDEN,
        Json(Report::error(
            "web",
            "LOCAL_SESSION_REQUIRED",
            "Open the workbench using its local project link.",
            "",
        )),
    )
        .into_response()
}

fn asset(local: &Local, headers: &HeaderMap, mime: &'static str, bytes: &'static [u8]) -> Response {
    if !local.permitted_host(headers) {
        return denial();
    }
    ([
        (header::CONTENT_TYPE, mime),
        (header::CACHE_CONTROL, "no-store"),
        (header::HeaderName::from_static("x-content-type-options"), "nosniff"),
        (header::CONTENT_SECURITY_POLICY, "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; connect-src 'self'; img-src 'self' data:; font-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'"),
        (header::REFERRER_POLICY, "no-referrer"),
    ], bytes).into_response()
}

async fn index(State(local): State<Local>, headers: HeaderMap) -> Response {
    asset(&local, &headers, "text/html; charset=utf-8", INDEX)
}
async fn script(State(local): State<Local>, headers: HeaderMap) -> Response {
    asset(&local, &headers, "text/javascript; charset=utf-8", SCRIPT)
}
async fn styles(State(local): State<Local>, headers: HeaderMap) -> Response {
    asset(&local, &headers, "text/css; charset=utf-8", STYLES)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Bootstrap {
    token: String,
}

async fn bootstrap(
    State(local): State<Local>,
    headers: HeaderMap,
    Json(body): Json<Bootstrap>,
) -> Response {
    if !local.permitted_origin(&headers) || !constant_time_equal(&body.token, &local.launch) {
        return denial();
    }
    let cookie = HeaderValue::from_str(&format!(
        "{COOKIE}={}; Path=/api; HttpOnly; SameSite=Strict",
        local.session
    ))
    .expect("hexadecimal session key");
    (
        StatusCode::NO_CONTENT,
        [
            (header::SET_COOKIE, cookie),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
        ],
    )
        .into_response()
}

async fn run(local: Local, request: Request) -> Response {
    let report = tokio::task::spawn_blocking(move || local.workspace.request(request))
        .await
        .unwrap_or_else(|_| {
            Report::error(
                "workspace",
                "WORKSPACE_UNAVAILABLE",
                "The project request did not finish.",
                "",
            )
        });
    let status = if report.success() {
        StatusCode::OK
    } else if report
        .diagnostics
        .first()
        .is_some_and(|d| d.code.ends_with("_CONFLICT"))
    {
        StatusCode::CONFLICT
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    (status, [(header::CACHE_CONTROL, "no-store")], Json(report)).into_response()
}

async fn snapshot(State(local): State<Local>, headers: HeaderMap) -> Response {
    if !local.authenticated(&headers) {
        return denial();
    }
    run(local, Request::Snapshot).await
}

async fn action(
    State(local): State<Local>,
    headers: HeaderMap,
    Json(request): Json<Request>,
) -> Response {
    if !local.authenticated(&headers) || !local.permitted_origin(&headers) {
        return denial();
    }
    run(local, request).await
}

#[derive(Deserialize)]
struct Cursor {
    after: Option<u64>,
}

async fn events(
    State(local): State<Local>,
    headers: HeaderMap,
    Query(query): Query<Cursor>,
) -> Response {
    if !local.authenticated(&headers) {
        return denial();
    }
    let mut after = headers
        .get("last-event-id")
        .and_then(|value| value.to_str().ok())
        .and_then(|id| id.parse().ok())
        .or(query.after)
        .unwrap_or(0);
    let mut saved = None;
    let stream = async_stream::stream! {
        let mut timer = tokio::time::interval(Duration::from_millis(500));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            timer.tick().await;
            if local.stopping.load(Ordering::Relaxed) { break; }
            let workspace = local.workspace.clone();
            let Ok(Ok(next)) = tokio::task::spawn_blocking(move || workspace.events(after)).await else {
                yield Ok::<_, Infallible>(Event::default().event("unavailable").data("Workspace unavailable"));
                break;
            };
            let sequence = next["sequence"].as_u64().unwrap_or(0);
            let reset = next["reset"].as_bool() == Some(true);
            if reset || saved.as_ref().is_some_and(|value| value != &next["saved_revision"]) {
                after = sequence;
                yield Ok(Event::default().id(after.to_string()).event("refresh").data(next["saved_revision"].to_string()));
            } else if let Some(changes) = next["events"].as_array() {
                for change in changes {
                    if let Some(id) = change["sequence"].as_u64() {
                        after = id;
                        yield Ok(Event::default().id(id.to_string()).event("edit").data(change.to_string()));
                    }
                }
            }
            saved = Some(next["saved_revision"].clone());
        }
    };
    Sse::new(stream)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
        .into_response()
}

fn open_browser(url: &str) {
    #[cfg(target_os = "macos")]
    let mut opener = Command::new("open");
    #[cfg(target_os = "windows")]
    let mut opener = Command::new("explorer.exe");
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    let mut opener = Command::new("xdg-open");
    if let Ok(mut child) = opener
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

pub(crate) fn serve(
    cli: &Cli,
    project: Option<&Path>,
    port: u16,
    task: Option<&str>,
    launch_browser: bool,
) -> io::Result<()> {
    if task.is_some_and(|id| {
        id.len() != 32
            || !id
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    }) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose a saved modeling task ID",
        ));
    }
    let root = std::env::current_dir()?;
    let workspace = Workspace::open(project.unwrap_or(&root), cli)?;
    let _ = workspace.ensure_local_knowledge(true);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let listener =
            tokio::net::TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)).await?;
        let authority = listener.local_addr()?.to_string();
        let origin = format!("http://{authority}");
        let stopping = Arc::new(AtomicBool::new(false));
        let local = Local {
            workspace,
            authority,
            origin,
            launch: token()?,
            session: token()?,
            stopping: stopping.clone(),
        };
        let task_query = task.map_or_else(String::new, |id| format!("?task={id}"));
        let url = format!("{}/{task_query}#session={}", local.origin, local.launch);
        if cli.json {
            println!(
                "{}",
                json!({"operation":"web","status":"ready","data":{"url":url,"origin":local.origin}})
            );
        } else {
            println!("Model Maven · {url}");
        }
        io::stdout().flush()?;
        if launch_browser {
            open_browser(&url);
        }

        let router = Router::new()
            .route("/", get(index))
            .route("/workbench.js", get(script))
            .route("/workbench.css", get(styles))
            .route("/api/session", post(bootstrap))
            .route("/api/workspace", get(snapshot).post(action))
            .route("/api/events", get(events))
            .layer(DefaultBodyLimit::max(128 * 1024))
            .with_state(local);
        axum::serve(listener, router)
            .with_graceful_shutdown(async move {
                let _ = tokio::signal::ctrl_c().await;
                stopping.store(true, Ordering::Relaxed);
            })
            .await
    })
}
