use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

struct GuardedChild(Child);

impl Drop for GuardedChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn python_bin() -> String {
    std::env::var("MODEL_MAVEN_TEST_PYTHON")
        .unwrap_or_else(|_| if cfg!(windows) { "python" } else { "python3" }.into())
}

fn has_torch(python: &str) -> bool {
    Command::new(python)
        .args(["-c", "import torch"])
        .status()
        .is_ok_and(|s| s.success())
}

#[test]
fn embedded_web_builtin_rag_playground_and_cli_parity_work_end_to_end() {
    let project = tempfile::tempdir().unwrap();
    let ai_state = tempfile::tempdir().unwrap();
    let py = python_bin();

    let mut child = GuardedChild(
        Command::new(env!("CARGO_BIN_EXE_m-model"))
            .args([
                "--json",
                "--python",
                &py,
                "web",
                "--project",
                project.path().to_str().unwrap(),
                "--port",
                "0",
                "--no-open",
            ])
            .env("MODEL_MAVEN_AI_STATE_DIR", ai_state.path())
            .env_remove("MODEL_MAVEN_NEWERA_CONFIG")
            .env_remove("MODEL_MAVEN_AI")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );

    let stdout = child.0.stdout.take().unwrap();
    let mut reader = BufReader::new(stdout);
    let mut first_line = String::new();
    reader.read_line(&mut first_line).unwrap();
    let ready: Value = serde_json::from_str(first_line.trim()).expect("web ready JSON");
    assert_eq!(ready["status"], "ready", "{ready:#}");
    let origin = ready["data"]["origin"].as_str().unwrap().to_owned();
    let url = ready["data"]["url"].as_str().unwrap().to_owned();
    let launch_token = url.split("#session=").nth(1).expect("launch session token");
    let authority = origin.strip_prefix("http://").unwrap().to_owned();

    let agent: ureq::Agent = ureq::Agent::config_builder()
        .proxy(None)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .into();

    // 1. Static embedded assets & session bootstrap
    let html_res = agent
        .get(&format!("{origin}/"))
        .header("Host", &authority)
        .call()
        .unwrap();
    assert_eq!(html_res.status(), 200);
    let js_res = agent
        .get(&format!("{origin}/workbench.js"))
        .header("Host", &authority)
        .call()
        .unwrap();
    assert_eq!(js_res.status(), 200);

    let boot_res = agent
        .post(&format!("{origin}/api/session"))
        .header("Host", &authority)
        .header("Origin", &origin)
        .header("Content-Type", "application/json")
        .send(json!({"token": launch_token}).to_string().as_bytes())
        .unwrap();
    assert_eq!(boot_res.status(), 204);
    let set_cookie = boot_res
        .headers()
        .get("set-cookie")
        .unwrap()
        .to_str()
        .unwrap();
    let session_cookie = set_cookie.split(';').next().unwrap().to_owned();

    let post_ws = |payload: Value| -> Value {
        let mut res = agent
            .post(&format!("{origin}/api/workspace"))
            .header("Host", &authority)
            .header("Origin", &origin)
            .header("Cookie", &session_cookie)
            .header("Content-Type", "application/json")
            .send(payload.to_string().as_bytes())
            .unwrap_or_else(|e| panic!("workspace call failed for {payload}: {e}"));
        let status = res.status();
        let text = res.body_mut().read_to_string().unwrap();
        serde_json::from_str(&text)
            .unwrap_or_else(|e| panic!("non-JSON response ({status}) for {payload}: {e}\n{text}"))
    };

    // 2. Initial snapshot + built-in local NewEra RAG readiness
    let snap = post_ws(json!({"action": "snapshot"}));
    assert_eq!(snap["status"], "success", "{snap:#}");
    let rev0 = snap["data"]["revision"].as_str().unwrap().to_owned();

    let ai = post_ws(json!({"action": "ai_settings"}));
    assert_eq!(ai["status"], "success", "{ai:#}");
    assert_eq!(
        ai["data"]["knowledge"]["status"], "configured",
        "built-in local RAG should auto-configure: {ai:#}"
    );

    let check_k = post_ws(json!({"action": "check_knowledge"}));
    assert_eq!(check_k["status"], "success", "{check_k:#}");
    assert_eq!(check_k["data"]["status"], "ready");

    // 3. One-Click Demo Playground setup + Starter Operator Graph
    let play = post_ws(json!({
        "action": "setup_playground",
        "load_starter_graph": true,
        "base": rev0,
    }));
    assert_eq!(play["status"], "success", "{play:#}");
    assert!(project.path().join("playground/tabular_demo.csv").is_file());
    assert!(project.path().join("playground/legacy_mlp.py").is_file());
    assert!(project.path().join("playground/knowledge/padding_contract_spec.md").is_file());
    let rev1 = play["data"]["view"]["revision"].as_str().unwrap().to_owned();
    assert_eq!(
        play["data"]["view"]["graph"]["nodes"]
            .as_array()
            .unwrap()
            .len(),
        6
    );

    // 4. End-to-end RAG Evidence Retrieval + Cite Contract + Cross-platform Experience List
    let saved_task = post_ws(json!({
        "action": "save_modeling_task",
        "base": rev1,
        "intent": "Verify masked padding contract tolerance for logits",
        "node": "logits"
    }));
    assert_eq!(saved_task["status"], "success", "{saved_task:#}");
    let task_id = saved_task["data"]["task"].as_str().unwrap().to_owned();

    let accepted = post_ws(json!({
        "action": "start_evidence",
        "base": rev1,
        "id": task_id,
        "node": "logits",
        "question": "masked_padding atol 1e-5 fill 9.0 padding contract specification",
        "quotes_only": false,
        "sources": ["Workspace Docs & Code", "Project & Operator Contracts"],
        "observation": null
    }));
    assert_eq!(accepted["status"], "success", "{accepted:#}");
    let job_id = accepted["data"]["job"].as_str().unwrap().to_owned();

    let deadline = Instant::now() + Duration::from_secs(15);
    let evidence_report = loop {
        let polled = post_ws(json!({
            "action": "task_evidence",
            "id": task_id,
            "job": job_id,
        }));
        assert_eq!(polled["status"], "success", "{polled:#}");
        if polled["data"]["status"] == "complete" {
            break polled;
        }
        assert!(
            Instant::now() < deadline,
            "RAG evidence job timed out: {polled:#}"
        );
        thread::sleep(Duration::from_millis(120));
    };
    let hits = evidence_report["data"]["result"]["evidence"]
        .as_array()
        .expect("evidence array");
    assert!(!hits.is_empty(), "expected verified RAG quotes: {evidence_report:#}");
    let first_hit_id = hits[0]["id"].as_str().unwrap();

    let cited = post_ws(json!({
        "action": "cite_contract",
        "id": task_id,
        "job": job_id,
        "evidence": first_hit_id,
        "declaration": {
            "id": "pad_logits_guard",
            "mode": "required",
            "rule": {
                "kind": "masked_padding",
                "padding": { "features": "pad_mask" },
                "outputs": ["logits"],
                "fill": 9.0,
                "atol": 0.00001
            }
        }
    }));
    assert_eq!(cited["status"], "success", "cite_contract failed: {cited:#}");
    assert!(cited["data"]["declaration"]["evidence"]["citation"].is_object());

    // Cross-platform experience writer (`newera_experience.py` on Windows/Unix)
    let exp_list = post_ws(json!({
        "action": "experiences",
        "base": rev1,
        "operation": { "kind": "list" }
    }));
    assert_eq!(exp_list["status"], "success", "experience list failed: {exp_list:#}");
    assert_eq!(exp_list["data"]["status"], "ready");

    // 5. CLI Toolbox parity operations (Augment, Supervision, Config History, Discover, Knowledge Scope)
    let aug = post_ws(json!({
        "action": "cli_toolbox",
        "operation": { "kind": "augment_list", "split": "train" }
    }));
    assert_eq!(aug["status"], "success", "{aug:#}");

    let rules = post_ws(json!({
        "action": "cli_toolbox",
        "operation": { "kind": "supervise_rules" }
    }));
    assert_eq!(rules["status"], "success", "{rules:#}");

    let cfg_hist = post_ws(json!({
        "action": "cli_toolbox",
        "operation": { "kind": "config_history" }
    }));
    assert_eq!(cfg_hist["status"], "success", "{cfg_hist:#}");

    let disc = post_ws(json!({
        "action": "cli_toolbox",
        "operation": { "kind": "discover_project" }
    }));
    assert_eq!(disc["status"], "success", "{disc:#}");

    let k_scope = post_ws(json!({
        "action": "knowledge",
        "operation": "scope",
        "parameters": {}
    }));
    assert_eq!(k_scope["status"], "success", "{k_scope:#}");
    assert_eq!(k_scope["data"]["result"]["dataset_id"], "local-workspace");

    if !has_torch(&py) {
        eprintln!("PyTorch unavailable in {py}; skipping PyTorch runtime checks");
        return;
    }

    // 6. LR Scheduler Curve Preview + Arbitrary PyTorch Model Forward Import + Batch Capture + Delivery + Background Training
    let sched = post_ws(json!({
        "action": "training",
        "operation": {
            "kind": "scheduler_preview",
            "library": "torch.optim.lr_scheduler",
            "scheduler": "torch.optim.lr_scheduler:CosineAnnealingLR",
            "steps": 20,
            "lr": 0.005,
            "params": { "T_max": 20 }
        }
    }));
    assert_eq!(sched["status"], "success", "scheduler preview failed: {sched:#}");

    let imported = post_ws(json!({
        "action": "preview_import",
        "base": rev1,
        "inputs": {
            "factory": "playground.legacy_mlp:build_legacy_encoder",
            "batch": "playground.legacy_mlp:example_features"
        }
    }));
    assert_eq!(imported["status"], "success", "preview_import failed: {imported:#}");
    assert_eq!(imported["data"]["eligible"], true, "{imported:#}");

    let captured = post_ws(json!({
        "action": "capture_batch",
        "base": rev1,
    }));
    assert_eq!(captured["status"], "success", "capture_batch failed: {captured:#}");
    let capture_id = captured["data"]["capture"].as_str().unwrap().to_owned();

    let review_del = post_ws(json!({
        "action": "review_delivery",
        "base": rev1,
        "source": "model_graph.py"
    }));
    assert_eq!(review_del["status"], "success", "{review_del:#}");
    let plan_rev = review_del["data"]["plan_revision"].as_str().unwrap();

    let delivered = post_ws(json!({
        "action": "confirm_delivery",
        "base": rev1,
        "source": "model_graph.py",
        "plan": plan_rev,
        "capture": capture_id
    }));
    assert_eq!(delivered["status"], "success", "confirm_delivery failed: {delivered:#}");
    assert!(project.path().join("model_graph.py").is_file());

    #[cfg(any(target_os = "linux", windows))]
    {
        let settings = json!({
            "name": "parity-smoke",
            "steps": 6,
            "checkpoint_every": 3,
            "request_id": "parity-train-req-0001",
            "supervision": false
        });
        let prep = post_ws(json!({
            "action": "training",
            "operation": { "kind": "prepare", "settings": settings }
        }));
        assert_eq!(prep["status"], "success", "training prepare failed: {prep:#}");
        let train_plan_rev = prep["data"]["plan_revision"].as_str().unwrap();

        let started = post_ws(json!({
            "action": "training",
            "operation": {
                "kind": "start",
                "settings": settings,
                "revision": train_plan_rev
            }
        }));
        assert_eq!(started["status"], "success", "detached training start failed: {started:#}");
        let run_id = started["data"]["run_id"].as_str().unwrap();

        let run_deadline = Instant::now() + Duration::from_secs(25);
        loop {
            let detail = post_ws(json!({
                "action": "training",
                "operation": { "kind": "inspect", "run": run_id }
            }));
            assert_eq!(detail["status"], "success", "{detail:#}");
            let st = detail["data"]["record"]["status"].as_str().unwrap_or("");
            if st == "completed" {
                break;
            }
            assert!(
                !matches!(st, "failed" | "unknown"),
                "detached run failed unexpectedly: {detail:#}"
            );
            assert!(Instant::now() < run_deadline, "detached run timed out: {detail:#}");
            thread::sleep(Duration::from_millis(200));
        }
    }
}
