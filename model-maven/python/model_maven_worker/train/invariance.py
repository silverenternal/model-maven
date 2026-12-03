"""Compare a captured forward with an explicitly scoped input transformation."""

from copy import deepcopy
import math
import random

from ..protocol import UserError
from ..tensor_inputs import snapshot
from ..tensor_inputs.content_identity import fingerprint


def evaluate_padding_invariance(torch, model, request, *, spec=None, observed=None):
    if spec is None:
        spec = request.get("draft_invariance")
    expected = request.get("expected_input_content")
    path = request.get("replay_input_from")
    if observed is not None and not path:
        path = request.get("capture_input_to")
        expected = observed.get("batch_content", {}).get("digest")

    def fail(message):
        raise UserError("GRAPH_INVARIANCE_INVALID", message)

    if (
        type(spec) is not dict
        or set(spec) != {"kind", "padding", "outputs", "fill", "atol"}
        or spec["kind"] != "masked_padding"
        or type(path) is not str
        or not expected
    ):
        fail("比较规则必须声明掩码、输出、填充值与误差限，并复用已捕获输入。")
    padding, outputs, fill, atol = (
        spec[key] for key in ("padding", "outputs", "fill", "atol")
    )

    def name(value):
        return isinstance(value, str) and 0 < len(value) <= 128

    if (
        type(padding) is not dict
        or not 1 <= len(padding) <= 8
        or any(
            not name(key) or not name(mask) or key == mask
            for key, mask in padding.items()
        )
        or type(outputs) is not list
        or not 1 <= len(outputs) <= 8
        or any(not name(key) for key in outputs)
        or len(set(outputs)) != len(outputs)
        or type(fill) not in (int, float)
        or not math.isfinite(fill)
        or type(atol) not in (int, float)
        or not math.isfinite(atol)
        or atol < 0
    ):
        fail("请输入有效的掩码映射、输出和数值范围。")

    try:
        args, kwargs = snapshot.restore(
            snapshot.read_file(path), torch, expected_digest=expected
        )
    except (OSError, snapshot.SnapshotError) as error:
        raise UserError(
            "INPUT_SNAPSHOT_INVALID", "不变性检查无法读取已捕获输入。"
        ) from error
    edited = dict(kwargs)
    changes = {}
    try:
        for key, mask_name in padding.items():
            value, mask = kwargs.get(key), kwargs.get(mask_name)
            if (
                not isinstance(value, torch.Tensor)
                or not value.is_floating_point()
                or not isinstance(mask, torch.Tensor)
                or mask.dtype != torch.bool
                or value.shape[:-1] != mask.shape
                or value.device != mask.device
            ):
                fail(f"输入 {key} 与布尔掩码 {mask_name} 无法按序列维对齐。")
            replacement = value.masked_fill(~mask.unsqueeze(-1), fill)
            if not bool(torch.isfinite(replacement).all()):
                fail(f"输入 {key} 的填充值超出运行时类型范围。")
            changes[key] = int((replacement != value).sum())
            edited[key] = replacement
    except (RuntimeError, OverflowError, TypeError) as error:
        raise UserError(
            "GRAPH_INVARIANCE_INVALID", "无法在当前张量类型中应用填充值。"
        ) from error
    if not any(changes.values()):
        fail("当前批次未产生任何填充变更，无法验证不变性。")
    transformed = fingerprint(args, edited, torch).get("digest")
    if not transformed or transformed == expected:
        fail("无法确认两次前向使用了不同的填充值。")

    devices = {buffer.device for buffer in [*model.parameters(), *model.buffers()]}
    if any(device.type not in {"cpu", "cuda"} for device in devices):
        raise UserError(
            "GRAPH_INVARIANCE_RUNTIME_UNSUPPORTED",
            "当前运行时无法复用两次前向的随机状态。",
        )
    cuda_devices = sorted(device.index for device in devices if device.type == "cuda")
    model_device = next(iter(devices)) if len(devices) == 1 else None
    python_rng = random.getstate()
    results = []
    try:
        with torch.random.fork_rng(devices=cuda_devices):
            cpu_rng = torch.random.get_rng_state()
            cuda_rng = {
                device: torch.cuda.get_rng_state(device) for device in cuda_devices
            }
            for inputs in (kwargs, edited):
                torch.random.set_rng_state(cpu_rng)
                for device, state in cuda_rng.items():
                    torch.cuda.set_rng_state(state, device)
                random.setstate(python_rng)
                model_copy = deepcopy(model).eval()
                forward_args, forward_kwargs = deepcopy((args, inputs))
                if model_device is not None:
                    from .device import move_nested_batch

                    forward_args = move_nested_batch(torch, forward_args, model_device)
                    forward_kwargs = move_nested_batch(torch, forward_kwargs, model_device)
                with torch.inference_mode():
                    result = model_copy(*forward_args, **forward_kwargs)
                if not isinstance(result, dict):
                    fail("不变性验证需要具名输出字典。")
                selected = {key: result.get(key) for key in outputs}
                if any(
                    not isinstance(value, torch.Tensor)
                    or not value.numel()
                    or value.is_complex()
                    or not bool(torch.isfinite(value).all())
                    for value in selected.values()
                ):
                    fail("不变性检查的输出必须存在，且张量非空和有限。")
                results.append(selected)
    except UserError:
        raise
    except (RuntimeError, TypeError, ValueError) as error:
        raise UserError(
            "GRAPH_INVARIANCE_FORWARD_FAILED", "受控输入比较前向失败。"
        ) from error
    finally:
        random.setstate(python_rng)

    measurements = {}
    for key, original in results[0].items():
        counterfactual = results[1][key]
        compatible = (
            original.shape == counterfactual.shape
            and original.dtype == counterfactual.dtype
        )
        delta = (
            float((original.double() - counterfactual.double()).abs().max())
            if compatible
            else None
        )
        finite = delta is not None and math.isfinite(delta)
        measurements[key] = {
            "max_abs_delta": delta if finite else None,
            "atol": atol,
            "passed": finite and delta <= atol,
        }
    evidence = {
        "kind": spec["kind"],
        "base_input_sha256": expected,
        "transformed_input_sha256": transformed,
        "changed_elements": changes,
        "outputs": measurements,
        "status": "passed"
        if all(row["passed"] for row in measurements.values())
        else "violated",
    }
    return evidence
