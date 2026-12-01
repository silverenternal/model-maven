use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    process::{Child, Command, Stdio},
    time::Duration,
};

struct ServerGuard(Child);

impl Drop for ServerGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn raw_http_request(
    port: u16,
    method: &str,
    path: &str,
    host_header: &str,
    extra_headers: &[(&str, &str)],
    body: Option<&[u8]>,
) -> (u16, String, Vec<u8>) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect to local WebUI");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let payload = body.unwrap_or(&[]);
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host_header}\r\nConnection: close\r\nContent-Length: {}\r\n",
        payload.len()
    );
    for (k, v) in extra_headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes()).unwrap();
    if !payload.is_empty() {
        stream.write_all(payload).unwrap();
    }
    stream.flush().unwrap();

    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .unwrap_or_else(|err| panic!("HTTP {method} {path} read failed: {err}"));
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("HTTP header separator");
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .expect("HTTP status code");
    (status, head, raw[split + 4..].to_vec())
}

#[test]
fn embedded_webui_enforces_loopback_csrf_security_and_executes_graph_workflow() {
    let project = tempfile::tempdir().unwrap();
    let python = std::env::var("MODEL_MAVEN_TEST_PYTHON")
        .unwrap_or_else(|_| if cfg!(windows) { "python" } else { "python3" }.into());

    let mut child = Command::new(env!("CARGO_BIN_EXE_m-model"))
        .current_dir(project.path())
        .args([
            "--json",
            "--no-interactive",
            "--python",
            &python,
            "web",
            "--port",
            "0",
            "--no-open",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn m-model web");

    let stdout = child.stdout.take().unwrap();
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    reader
        .read_line(&mut line)
        .expect("read startup JSON from m-model web");
    let _server = ServerGuard(child);

    let startup: Value = serde_json::from_str(line.trim()).unwrap_or_else(|err| {
        panic!("expected listening JSON line, got {line:?}: {err}");
    });
    assert_eq!(startup["operation"], "web");
    assert_eq!(startup["status"], "listening");
    let port = startup["data"]["port"].as_u64().unwrap() as u16;
    let auth_url = startup["data"]["authenticated_url"].as_str().unwrap();
    let token = auth_url
        .split_once("#token=")
        .map(|(_, t)| t.to_owned())
        .expect("token in authenticated_url");
    let valid_host = format!("127.0.0.1:{port}");

    // 1. Embedded SPA index.html + JS asset bundle
    let (status, _head, index_body) = raw_http_request(port, "GET", "/", &valid_host, &[], None);
    assert_eq!(status, 200);
    let html = String::from_utf8_lossy(&index_body);
    assert!(html.contains("mm-session-token"));
    assert!(html.contains(&token));
    if let Some((_, rest)) = html.split_once("src=\"/assets/")
        && let Some((asset_file, _)) = rest.split_once('"')
    {
        let (asset_status, _, asset_bytes) = raw_http_request(
            port,
            "GET",
            &format!("/assets/{asset_file}"),
            &valid_host,
            &[],
            None,
        );
        assert_eq!(asset_status, 200);
        assert!(asset_bytes.len() > 1024, "expected compiled React Flow JS bundle");
    }

    // 2. DNS Rebinding guard rejects mismatched Host header
    let (rebind_status, _, rebind_body) =
        raw_http_request(port, "GET", "/", "evil.attacker.example:80", &[], None);
    assert_eq!(rebind_status, 403);
    assert!(String::from_utf8_lossy(&rebind_body).contains("DNS_REBINDING_BLOCKED"));

    // 3. Cross-origin guard rejects foreign Origin header
    let (cors_status, _, cors_body) = raw_http_request(
        port,
        "GET",
        "/api/v1/workspace",
        &valid_host,
        &[
            ("Origin", "http://evil.example"),
            ("X-Model-Maven-Token", &token),
        ],
        None,
    );
    assert_eq!(cors_status, 403);
    assert!(String::from_utf8_lossy(&cors_body).contains("CROSS_ORIGIN_BLOCKED"));

    // 4. Missing/invalid CSRF session token rejected with 401
    let (unauth_status, _, unauth_body) =
        raw_http_request(port, "GET", "/api/v1/workspace", &valid_host, &[], None);
    assert_eq!(unauth_status, 401);
    assert!(String::from_utf8_lossy(&unauth_body).contains("SESSION_TOKEN_INVALID"));

    // 5. Authenticated workspace + layer catalog
    let (ws_status, _, ws_bytes) = raw_http_request(
        port,
        "GET",
        "/api/v1/workspace",
        &valid_host,
        &[("X-Model-Maven-Token", &token)],
        None,
    );
    assert_eq!(ws_status, 200);
    let ws: Value = serde_json::from_slice(&ws_bytes).unwrap();
    assert!(
        !ws["project_root"].as_str().unwrap().starts_with(r"\\?\"),
        "project_root should strip verbatim UNC prefix: {ws:#}"
    );

    let (cat_status, _, cat_bytes) = raw_http_request(
        port,
        "GET",
        "/api/v1/layers/catalog",
        &valid_host,
        &[("X-Model-Maven-Token", &token)],
        None,
    );
    assert_eq!(cat_status, 200);
    let catalog: Value = serde_json::from_slice(&cat_bytes).unwrap();
    assert_eq!(catalog["status"], "success");

    // 6. Two-phase Graph Plan + Codegen + Commit
    let graph_draft = json!({
        "graph": {
            "version": 1,
            "definitions": [
                { "id": "fc1", "factory": "torch.nn:Linear", "params": { "in_features": 16, "out_features": 8 } }
            ],
            "nodes": [
                { "id": "x_in", "kind": "input", "inputs": [], "outputs": ["out"] },
                { "id": "proj", "kind": "call", "definition": "fc1", "inputs": ["x"], "outputs": ["y"] },
                { "id": "y_out", "kind": "output", "inputs": ["in"], "outputs": [] }
            ],
            "edges": [
                { "from": { "node": "x_in", "port": "out" }, "to": { "node": "proj", "port": "x" } },
                { "from": { "node": "proj", "port": "y" }, "to": { "node": "y_out", "port": "in" } }
            ]
        },
        "output_source": "web_generated_model.py"
    });
    let plan_bytes = serde_json::to_vec(&graph_draft).unwrap();
    let (plan_status, _, plan_resp) = raw_http_request(
        port,
        "POST",
        "/api/v1/graph/plan",
        &valid_host,
        &[
            ("X-Model-Maven-Token", &token),
            ("Content-Type", "application/json"),
        ],
        Some(&plan_bytes),
    );
    assert_eq!(plan_status, 200);
    let planned: Value = serde_json::from_slice(&plan_resp).unwrap();
    assert_eq!(planned["plan"]["status"], "success", "{planned:#}");
    assert_eq!(planned["codegen"]["status"], "success", "{planned:#}");
    let code_plan_sha = planned["codegen"]["data"]["plan_revision"]
        .as_str()
        .unwrap()
        .to_owned();

    let commit_req = json!({
        "graph": graph_draft["graph"],
        "if_base": "absent",
        "output_source": "web_generated_model.py",
        "if_code_plan": code_plan_sha,
    });
    let commit_bytes = serde_json::to_vec(&commit_req).unwrap();
    let (commit_status, _, commit_resp) = raw_http_request(
        port,
        "POST",
        "/api/v1/graph/commit",
        &valid_host,
        &[
            ("X-Model-Maven-Token", &token),
            ("Content-Type", "application/json"),
        ],
        Some(&commit_bytes),
    );
    assert_eq!(commit_status, 200);
    let committed: Value = serde_json::from_slice(&commit_resp).unwrap();
    assert_eq!(committed["save"]["status"], "success", "{committed:#}");
    assert_eq!(committed["codegen"]["status"], "success", "{committed:#}");
    assert!(project.path().join("model-graph.json").is_file());
    let py_source = fs::read_to_string(project.path().join("web_generated_model.py")).unwrap();
    assert!(py_source.contains("Linear"), "{py_source}");

    // 7. Workspace now reports project_state == "configured" for Penrose Welcome Gate
    let (_, _, ws_after_bytes) = raw_http_request(
        port,
        "GET",
        "/api/v1/workspace",
        &valid_host,
        &[("X-Model-Maven-Token", &token)],
        None,
    );
    let ws_after: Value = serde_json::from_slice(&ws_after_bytes).unwrap();
    assert_eq!(ws_after["project_state"], "configured");

    // 8. CLI 28-key parity actions (data_presets, component_list, supervise_rules, scaffold_custom preview, cli argv)
    for action_payload in [
        json!({ "kind": "data_presets", "query": "resnet" }),
        json!({ "kind": "component_list" }),
        json!({ "kind": "supervise_rules" }),
        json!({ "kind": "scaffold_custom", "inputs": ["x=16"], "outputs": ["y=4:ce"], "apply": false }),
        json!({ "kind": "cli", "argv": ["data", "presets", "tiny"] }),
    ] {
        let body_vec = serde_json::to_vec(&action_payload).unwrap();
        let (act_status, _, act_resp) = raw_http_request(
            port,
            "POST",
            "/api/v1/action",
            &valid_host,
            &[
                ("X-Model-Maven-Token", &token),
                ("Content-Type", "application/json"),
            ],
            Some(&body_vec),
        );
        assert_eq!(act_status, 200);
        let parsed: Value = serde_json::from_slice(&act_resp).unwrap();
        assert_eq!(
            parsed["status"], "success",
            "action {action_payload} failed: {parsed:#}"
        );
    }

    // 9. Guarded CLI argv rejects recursive `web` and interactive-only `model supervise guide`
    let forbidden_web = serde_json::to_vec(&json!({ "kind": "cli", "argv": ["web"] })).unwrap();
    let (_, _, fb_resp) = raw_http_request(
        port,
        "POST",
        "/api/v1/action",
        &valid_host,
        &[
            ("X-Model-Maven-Token", &token),
            ("Content-Type", "application/json"),
        ],
        Some(&forbidden_web),
    );
    let fb_val: Value = serde_json::from_slice(&fb_resp).unwrap();
    assert_eq!(fb_val["diagnostics"][0]["code"], "CLI_SUBCOMMAND_FORBIDDEN");

    let forbidden_tty = serde_json::to_vec(
        &json!({ "kind": "cli", "argv": ["model", "supervise", "guide"] }),
    )
    .unwrap();
    let (_, _, tty_resp) = raw_http_request(
        port,
        "POST",
        "/api/v1/action",
        &valid_host,
        &[
            ("X-Model-Maven-Token", &token),
            ("Content-Type", "application/json"),
        ],
        Some(&forbidden_tty),
    );
    let tty_val: Value = serde_json::from_slice(&tty_resp).unwrap();
    assert_eq!(tty_val["diagnostics"][0]["code"], "CLI_TTY_ONLY");

    // 10. Artifact endpoint serves files inside .model-maven/ and blocks outside files
    let mm_dir = project.path().join(".model-maven");
    fs::create_dir_all(&mm_dir).unwrap();
    fs::write(mm_dir.join("preview.html"), "<html><body>preview-ok</body></html>").unwrap();
    fs::write(project.path().join("secret.txt"), "top-secret").unwrap();

    let (art_ok_status, _, art_ok_body) = raw_http_request(
        port,
        "GET",
        "/api/v1/artifact?path=.model-maven/preview.html",
        &valid_host,
        &[("X-Model-Maven-Token", &token)],
        None,
    );
    assert_eq!(art_ok_status, 200);
    assert!(String::from_utf8_lossy(&art_ok_body).contains("preview-ok"));

    let (art_deny_status, _, _) = raw_http_request(
        port,
        "GET",
        "/api/v1/artifact?path=secret.txt",
        &valid_host,
        &[("X-Model-Maven-Token", &token)],
        None,
    );
    assert_eq!(art_deny_status, 403);
}
