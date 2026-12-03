# Model Maven Agent API v1

External clients can use the same workspace as the Web and terminal workbenches. Start with a read-only session.

```sh
m-model mcp serve --project /absolute/path/to/project
m-model agent describe --project /absolute/path/to/project
printf '%s\n' '{}' | m-model agent call maven_snapshot --project /absolute/path/to/project
```

A stdio client can register the server with this configuration. Resolve the executable and project paths on the host where it runs.

```json
{
  "mcpServers": {
    "model_maven": {
      "command": "/absolute/path/to/m-model",
      "args": ["mcp", "serve", "--project", "/absolute/path/to/project"]
    }
  }
}
```

Use `maven_snapshot` for the current revision and graph or read `maven://workspace/snapshot`. The graph declaration and edit examples are available at `maven://contracts/graph-v1`. `maven_capabilities` describes inputs, outputs, authorization, check costs, and which operations hand off to a background worker. `tools/list` returns only the tools available in the current session and uses MCP's `nextCursor` pagination.

## Editing and verifying

1. Read the draft with `maven_snapshot` and inspect any selected node with `maven_inspect_node`.
2. Preview typed operations with `maven_preview_edit`. An authorized `maven_edit` applies them to the shared draft at an exact base revision.
3. Save the modeling intent with `maven_save_task`. Use `maven_preview_data` to inspect fields and `maven_capture_batch` to retain the private input identity.
4. Stage a proposal with `maven_propose`. Run `maven_check_task_candidate` on the same capture to associate validation with the task. Disconnected clients can recover the proposal with `maven_task_status`.
5. Open `m-model web --task TASK_ID` from the project to review the proposal. Review formal delivery with `maven_review_delivery` and authorize its exact plan digest before confirmation.

```sh
m-model agent authorize --seconds 300 --checks 3 \
  --allow maven_save_task --allow maven_propose \
  --allow maven_capture_batch --allow maven_check_task_candidate
```

Pass the returned local grant with `--grant` when starting the server or calling the JSON tool. Grants bind capabilities to one local project and expire. Use `--task`, `--source`, and `--library` when granting task, NewEra, and Python discovery access. Check budgets count attempts. The owner can revoke a grant with `m-model agent revoke GRANT_ID`. Keep grants in local host configuration outside project history.

Client-side consent is controlled by the MCP host. Configure consent for the specific tools approved by the owner. A host that filters child process environment variables needs explicit entries for a configured `MODEL_MAVEN_NEWERA_CONFIG` or `MODEL_MAVEN_AI_STATE_DIR`. Model Maven reads the selected interpreter and knowledge configuration at runtime.

## Results and recovery

Both transports return a result with `api_version`, `operation`, `status`, `data`, and `diagnostics`. Tools return stable diagnostic codes such as `AGENT_SCOPE_DENIED` and `WORKSPACE_REVISION_CONFLICT`. JSON-RPC errors represent invalid transport requests. The JSON CLI reports tool failures with a nonzero exit status.

Reuse the same `invocation_id` when retrying the exact payload. `maven_invocation_status` reads the recorded receipt. When a request has an unresolved receipt, inspect the named task or run before attempting further action. Workspace edits additionally use a `request_id` and base revision. A revision conflict leaves the existing draft available for review through `maven_conflict`.

NewEra search returns a job ID. `maven_task_evidence` polls it and revalidates its source scope. `maven_control_evidence` can stop staged retrieval or retry a transient failure. Training uses a separate local grant with explicit run IDs and an exact execution review for starting, resuming, evaluating, or exporting a checkpoint.

## NewEra decisions and transfers

Use `maven_knowledge_scope` to see the approved source groups and observed service admission. A focused search can reference a current experiment ID and typed candidate operations. The evidence packet includes source spans, checked relations, excluded historical runs, and a proposed check when supported. Workspace and agent clients read the same receipt.

`maven_decision_save` binds an exact field and source to a check. A proposal can reference measured decisions and independent holdout comparisons. Source changes invalidate the affected approval. Other measured decisions remain available.

Publish an experience by reviewing it with `maven_experience_review` and granting the exact `--publication-plan` for that task. Keep the returned record ID and exact document string. In another project, pass both to `maven_experience_resolve`. This verifies the active NewEra record and content digest through the local catalog. It works with a running catalog when ranked retrieval is unavailable. Use `maven_experience_inspect` and `maven_experience_adapt` to map the destination ports and select the local factories. Capture and verify a batch in the destination before formal delivery.
