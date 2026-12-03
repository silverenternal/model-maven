"""Run bounded managed updates with temporary graph state and draft rules."""

import json
from copy import deepcopy

from ..protocol import UserError
from ..tensor_inputs import snapshot as input_snapshot
from ..tensor_inputs.content_identity import fingerprint
from .checkpoint import load_verified_checkpoint_payload, model_state_digest, state_dict_digest
from .mechanism import create_mechanism, measure_silent_components
from .supervision import TrainingSupervision


def load_diagnostic_weights(torch, model, request):
    checkpoint = request.get("draft_diagnostic_checkpoint")
    if (type(checkpoint) is not dict or not request.get("draft_mechanism")
            or type(request.get("seed")) is not int
            or any(type(checkpoint.get(key)) is not str for key in ("run", "path", "sha256"))):
        raise UserError("GRAPH_DIAGNOSTIC_CHECKPOINT_INVALID", "检查点分支需要已确认摘要、观测范围及固定种子。")
    payload, manifest = load_verified_checkpoint_payload(torch, checkpoint["path"], checkpoint["sha256"])
    state = payload.get("model_state")
    identity = payload.get("model_state_sha256")
    try:
        if not isinstance(state, dict) or state_dict_digest(torch, state) != identity:
            raise ValueError("checkpoint state identity changed")
        model.load_state_dict(state, strict=True)
        if model_state_digest(torch, model) != identity:
            raise ValueError("loaded weights differ from the confirmed checkpoint")
    except (RuntimeError, ValueError, TypeError) as error:
        raise UserError("GRAPH_DIAGNOSTIC_CHECKPOINT_INCOMPATIBLE", "检查点权重与草稿的参数布局不一致。") from error
    return {"run": checkpoint["run"], "checkpoint_sha256": manifest["sha256"],
            "completed_steps": manifest["completed_steps"], "model_state_sha256": identity,
            "scope": "weights_only", "optimizer_restored": False, "random_state_restored": False,
            "seed": str(request["seed"])}


def prepare_captured_training(torch, module, request, make_batch, entrypoint):
    """Verify the declared batch against captured forward inputs and freeze this trial's targets."""
    try:
        payload = input_snapshot.read_file(request["replay_input_from"])
        input_snapshot.restore(payload, torch, expected_digest=request["expected_input_content"])
    except (OSError, input_snapshot.SnapshotError) as error:
        raise UserError("INPUT_SNAPSHOT_INVALID", "训练试跑的输入快照无法读取或无法通过校验。") from error
    args, kwargs, batch = make_batch(request, torch, entrypoint)
    content = fingerprint(args, kwargs, torch)
    if content.get("digest") != request["expected_input_content"]:
        raise UserError("GRAPH_DRAFT_TRAIN_INPUT_CHANGED", "声明数据和捕获批次不一致。")
    if type(batch) is not dict or type(batch.get("loss_inputs")) is not dict:
        raise UserError("GRAPH_DRAFT_TRAIN_TARGETS_REQUIRED", "同批短训需要可验证的损失目标。")
    targets = fingerprint((), batch["loss_inputs"], torch)
    if not targets.get("digest"):
        raise UserError("GRAPH_DRAFT_TRAIN_TARGETS_UNSUPPORTED", "无法核对损失目标内容。")
    if request.get("draft_eval_split"):
        prepare_heldout(request, batch, entrypoint)
    module._captured_training_batch = lambda: deepcopy(batch)
    request["batch"] = module.__name__ + ":_captured_training_batch"
    request["batch_params"] = {}
    return targets


def prepare_heldout(request, batch, entrypoint):
    """Freeze one disjoint held-out batch from the same corpus and mapping."""
    split = request["draft_eval_split"]
    params = request["batch_params"]
    partition = batch.get("metadata", {}).get("csv_partition", {})
    factory = entrypoint(request["batch"])
    scheme = "csv-row-index-sha256-v1"
    if (split not in {"val", "test"} or params.get("split") != "train"
            or getattr(factory, "model_maven_partition_scheme", None) != scheme
            or partition.get("scheme") != scheme or partition.get("split") != "train"):
        raise UserError("GRAPH_DRAFT_EVAL_CONFIGURATION", "预留评估需要声明 train 切分的新版本 CSV 批次适配器。")
    try:
        heldout_factory = type(factory)()
        heldout = heldout_factory(**{**params, "split": split})
        cohort = heldout["metadata"]["csv_partition"]
        if cohort["rows"] < params.get("batch_size", 2):
            heldout = type(factory)()(**{**params, "split": split, "batch_size": cohort["rows"]})
    except (TypeError, ValueError, KeyError, OSError) as error:
        raise UserError("GRAPH_DRAFT_EVAL_BATCH_FAILED", f"无法读取留出批次：{error}") from error
    if cohort["scheme"] != scheme or cohort["corpus_sha256"] != partition.get("corpus_sha256"):
        raise UserError("GRAPH_DRAFT_EVAL_CORPUS_CHANGED", "训练批次与留出批次未读取同一数据版本。")
    request["_heldout_batch"] = heldout
    request["_heldout_conditions"] = {
        "scheme": scheme, "split": split, "corpus_sha256": cohort["corpus_sha256"],
        "split_seed": params["split_seed"], "split_weights": params["split_weights"],
        "max_samples": params.get("batch_size", 2),
        "optimizer_updates": (request.get("draft_mechanism") or {}).get("updates", 1),
        "training_profile_sha256": request["draft_eval_profile_sha256"],
    }


def evaluate_heldout(torch, module, model, request, entrypoint):
    from types import SimpleNamespace
    from .evaluation import EvaluationContext

    evaluator = getattr(module, "evaluate_batch", None)
    specs = getattr(model, "model_maven_metric_specs", None)
    if not evaluator or not specs:
        raise UserError("GRAPH_DRAFT_EVAL_METRICS_REQUIRED", "请在输出端口声明小型对照要使用的指标。")
    batch, conditions = request["_heldout_batch"], request["_heldout_conditions"]
    content = fingerprint(batch["args"], {"inputs": batch["kwargs"], "targets": batch["loss_inputs"]}, torch)
    if not content.get("digest"):
        raise UserError("GRAPH_DRAFT_EVAL_IDENTITY_INVALID", "无法核对留出批次与目标的内容。")
    context = EvaluationContext(conditions["split"], conditions["max_samples"],
                                SimpleNamespace(resolve_entrypoint=entrypoint))
    parameter = next(model.parameters(), None)
    context.device = parameter.device if parameter is not None else None
    training = model.training
    try:
        model.eval()
        with torch.inference_mode():
            metrics = evaluator(model, batch, context)["metrics"]
    except (RuntimeError, KeyError, ValueError, TypeError) as error:
        raise UserError("GRAPH_DRAFT_EVAL_FAILED", f"留出批次评估失败：{error}") from error
    finally:
        model.train(training)
    scope = ("one_heldout_batch_after_one_update" if conditions["optimizer_updates"] == 1
             else "one_heldout_batch_after_diagnostic_updates")
    return {**conditions, "sample_count": context._samples_seen, "batch_sha256": content["digest"],
            "metric_specs": specs, "metrics": metrics, "scope": scope}


def run_draft_trial(torch, model, module_name, request, run_training_probe):
    trial = request["draft_trial"]
    if (
        not isinstance(trial, dict)
        or trial.get("mode") != "managed-step"
        or trial.get("has_objective") is not True
        or request.get("capture_input_to") is not None
    ):
        raise UserError("GRAPH_TRIAL_CONFIGURATION_REQUIRED", "草稿短训需要托管训练、声明的数据和损失。")

    optimizer = trial.get("optimizer") or {}
    optimizer_params = dict(optimizer.get("params") or {})
    factory = optimizer.get("factory")
    if factory:
        for key in ("lr", "weight_decay"):
            if optimizer.get(key) is not None:
                optimizer_params.setdefault(key, optimizer[key])

    step = trial.get("step")
    if not step or step == "$model:step":
        step = module_name + ":step"
    training = {
        **request,
        "steps": 1,
        "training_mode": "managed-step",
        "training_step": step,
        "training_params": trial.get("step_params") or {},
        "lr": optimizer.get("lr", 0.001),
        "weight_decay": optimizer.get("weight_decay", 0.01),
        "optimizer_factory": factory,
        "optimizer_params": optimizer_params,
        "batch_device_policy": "recursive-strict",
    }

    marks = []
    for index, item in enumerate(request.get("draft_marks", [])):
        role, name = item.get("role"), item.get("name")
        if not isinstance(role, str) or not role or not isinstance(name, str):
            raise UserError("GRAPH_TRIAL_MARK_INVALID", "请先为受监督的端口手动标记语义。")
        direction = item.get("direction") or "outputs"
        port = direction + "[" + json.dumps(name, ensure_ascii=False) + "]"
        rules = [
            {**rule, "id": f"draft-{index}-{position}"}
            for position, rule in enumerate(item["rules"])
        ]
        marks.append({
            "module": model,
            "mark": {"id": f"draft-{index}", "role": role, "module_path": "model", "port": port, "rules": rules},
        })
    if marks:
        training["_training_supervision"] = TrainingSupervision(torch, marks)

    mechanism, updates = create_mechanism(torch, model, request)
    training["steps"] = updates
    if mechanism:
        training["_mechanism_trace"] = mechanism
    try:
        result = run_training_probe(model, training)
    except UserError as error:
        if mechanism:
            error.data["mechanism"] = mechanism.report()
        raise
    finally:
        if mechanism:
            mechanism.close()
    result["validation"] = "candidate_diagnostic_updates" if mechanism else "candidate_one_step"
    if mechanism:
        report = mechanism.report()
        report["activation_interventions"] = measure_silent_components(torch, model, request, report)
        result["mechanism"] = report
        result["initialization"] = {
            "weights": "verified_checkpoint" if request.get("draft_diagnostic_checkpoint") else "fresh_factory",
            "optimizer": "fresh",
            "scheduler": "fresh_if_configured",
            "random_state": "explicit_seed" if request.get("seed") is not None else "runtime_default",
            "data_cursor": "reset_to_captured_batch",
        }
    result["supervision_scope"] = "draft_ports" if marks else "no_draft_rules"
    return result
