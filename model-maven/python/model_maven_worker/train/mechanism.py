"""Bounded per-component observations for a small paired training experiment."""

from copy import deepcopy
from itertools import islice
from math import isfinite, sqrt
import random

from ..protocol import UserError

# This bound covers clones, independently of the model or experiment budget.
MAX_CLONE_BYTES = 32 * 1024 * 1024
MAX_PARAMETERS = 64
MAX_ACTIVATION_CALLS = 16
MAX_OBSERVED_ELEMENTS = 4 * 1024 * 1024


class MechanismTrace:
    def __init__(self, torch, model, configuration):
        self.torch = torch
        self.rows = []
        self.components = {}
        self.parameters = {}
        self.activations = {}
        self.hooks = []
        modules = dict(model.named_modules(remove_duplicate=False))
        for definition, path in configuration.items():
            module = modules.get(path)
            if module is None:
                self.components[definition] = None
                continue
            parameters = []
            for name, parameter in islice(module.named_parameters(), MAX_PARAMETERS):
                if isinstance(parameter, torch.nn.parameter.UninitializedParameter):
                    continue
                identifier = id(parameter)
                self.parameters[identifier] = parameter
                parameters.append((name, identifier))
            self.components[definition] = parameters
            self.hooks.append(module.register_forward_hook(self._record_activation(definition)))

    def _rms(self, value):
        if not 0 < value.numel() <= MAX_OBSERVED_ELEMENTS:
            return None
        magnitude = value.detach().abs().float()
        observed = float(self.torch.linalg.vector_norm(magnitude).item()) / sqrt(value.numel())
        return observed if isfinite(observed) else None

    def _record_activation(self, definition):
        def observe(_module, _inputs, output):
            values = self.activations.setdefault(definition, [])
            if len(values) < MAX_ACTIVATION_CALLS:
                if isinstance(output, self.torch.Tensor):
                    values.append(self._rms(output))
                else:
                    values.append(None)
        return observe

    def start_step(self):
        self.activations.clear()

    def before_update(self, optimizer, optimized):
        budget = MAX_CLONE_BYTES
        before, observations = {}, {}
        for identifier, parameter in self.parameters.items():
            gradient = parameter.grad
            if gradient is not None and gradient.is_sparse:
                gradient = gradient.coalesce().values()
            gradients = self._rms(gradient) if gradient is not None else None
            state = (
                "frozen" if not parameter.requires_grad else
                "absent" if gradient is None else
                "unmeasured" if gradients is None else
                "zero" if gradients == 0 else "nonzero"
            )
            observations[identifier] = {"gradient": state, "gradient_rms": gradients,
                                        "optimized": identifier in optimized}
            size = parameter.numel() * parameter.element_size()
            if identifier in optimized and parameter.layout == self.torch.strided and budget >= size:
                before[identifier] = parameter.detach().clone()
                budget -= size
        return before, observations, [float(group["lr"]) for group in optimizer.param_groups]

    def after_update(self, step, batch, routes, exposure):
        before, observations, rates = batch
        for identifier, observation in observations.items():
            previous = before.get(identifier)
            observation["update_rms"] = (
                self._rms(self.parameters[identifier].detach() - previous) if previous is not None else None
            )
        components = {}
        for definition, parameters in self.components.items():
            if parameters is None:
                components[definition] = {"status": "unobserved"}
                continue
            components[definition] = {
                "status": "observed",
                "activation_rms_by_call": self.activations.get(definition, []),
                "parameters": {name: observations[identifier] for name, identifier in parameters},
            }
        self.rows.append({"step": step, "learning_rates": rates, "components": components,
                          "routes": routes,
                          "optimizer_update": "executed",
                          "exposure": {"reported_samples": exposure.get("count"),
                                       "stable_ids": exposure.get("stable") is True}
                          if isinstance(exposure, dict) else {"reported_samples": None, "stable_ids": False}})

    def report(self):
        return {"scope": "repeated_captured_training_batch", "steps": self.rows}

    def close(self):
        for hook in self.hooks:
            hook.remove()


def create_mechanism(torch, model, request):
    specification = request.get("draft_mechanism")
    if specification is None:
        return None, 1
    if not isinstance(specification, dict):
        raise UserError("GRAPH_MECHANISM_SCOPE_INVALID", "早期更新诊断需要有界的组件观察配置。")
    updates, components = specification.get("updates"), specification.get("components")
    if (
        type(updates) is not int or not 2 <= updates <= 5
        or type(components) is not dict or not 1 <= len(components) <= 8
        or any(not isinstance(key, str) or not isinstance(value, str) for key, value in components.items())
        or not request.get("replay_input_from")
    ):
        raise UserError("GRAPH_MECHANISM_SCOPE_INVALID", "请选择同一捕获批次及一到八个组件，执行两到五次更新。")
    return MechanismTrace(torch, model, components), updates


def measure_silent_components(torch, model, request, measurement):
    """Check whether a silent module's activation reaches any named model output."""
    from ..tensor_inputs import snapshot
    from .device import move_nested_batch

    steps = measurement["steps"]
    if not steps or type(request.get("seed")) is not int:
        return {}
    names = next(iter(steps))["components"]

    def silent(name):
        def disconnected(step):
            observation = step["components"].get(name, {})
            return observation.get("status") == "observed" and any(
                parameter["optimized"] and parameter["gradient"] == "absent"
                for parameter in observation.get("parameters", {}).values()
            )
        return all(disconnected(step) for step in steps)

    suspects = [name for name in names if silent(name)]
    if not suspects:
        return {}
    storage = [*model.parameters(), *model.buffers()]
    devices = {value.device for value in storage}
    if len(devices) > 1 or any(device.type not in {"cpu", "cuda"} for device in devices) or any(
        isinstance(value, torch.nn.parameter.UninitializedTensorMixin) for value in storage
    ) or sum(value.numel() * value.element_size() for value in storage) > MAX_CLONE_BYTES:
        return {name: {"status": "unsupported_model_state"} for name in suspects}
    device = next(iter(devices), torch.device("cpu"))
    try:
        payload = snapshot.read_file(request["replay_input_from"])
        expected = request["expected_input_content"]
        args, kwargs = snapshot.restore(payload, torch, expected_digest=expected)
        args, kwargs = move_nested_batch(torch, (args, kwargs), device)
    except (OSError, TypeError, ValueError, snapshot.SnapshotError):
        return {name: {"status": "unavailable_input"} for name in suspects}

    def forward(path=None):
        modified = 0

        def intervene(_module, _inputs, output):
            nonlocal modified
            if (isinstance(output, torch.Tensor) and output.is_floating_point()
                    and 0 < output.numel() <= MAX_OBSERVED_ELEMENTS):
                # A nonuniform change also discriminates downstream reductions that cancel a constant shift.
                changed = output.detach().clone()
                view = changed.reshape(-1).clone()
                view[::2] += 0.25
                view[1::2] -= 0.125
                changed = view.reshape(output.shape)
                modified += int((changed != output).sum().item())
                return changed

        rng = random.getstate()
        try:
            with torch.random.fork_rng(devices=[device.index] if device.type == "cuda" else []):
                seed = request["seed"]
                random.seed(seed)
                torch.random.default_generator.manual_seed(seed)
                if device.type == "cuda":
                    torch.cuda.default_generators[device.index].manual_seed(seed)
                shadow = deepcopy(model).eval()
                hook = shadow.get_submodule(path).register_forward_hook(intervene) if path is not None else None
                try:
                    with torch.inference_mode():
                        outputs = shadow(*deepcopy(args), **deepcopy(kwargs))
                    if (type(outputs) is not dict or not outputs or len(outputs) > 16 or any(
                        not isinstance(value, torch.Tensor) or not value.is_floating_point()
                        or not 0 < value.numel() <= MAX_OBSERVED_ELEMENTS for value in outputs.values()
                    )):
                        raise ValueError("unsupported output")
                    return outputs, modified
                finally:
                    if hook:
                        hook.remove()
        finally:
            random.setstate(rng)

    try:
        baseline, _ = forward()
    except (RuntimeError, ValueError, TypeError, AttributeError):
        return {name: {"status": "baseline_unavailable"} for name in suspects}
    result = {}
    for name in suspects:
        try:
            candidate, changed = forward(request["draft_mechanism"]["components"][name])
            if not changed or baseline.keys() != candidate.keys():
                raise ValueError("unobserved activation")
            deltas = {key: float((baseline[key].double() - value.double()).abs().max().item())
                      for key, value in candidate.items() if baseline[key].shape == value.shape}
            if len(deltas) != len(baseline) or not all(isfinite(delta) for delta in deltas.values()):
                raise ValueError("unsupported output change")
            result[name] = {"status": "measured", "input_sha256": expected, "modified_elements": changed,
                            "output_max_abs_deltas": deltas, "forward_changed": any(delta > 1e-7 for delta in deltas.values())}
        except (RuntimeError, ValueError, TypeError, AttributeError):
            result[name] = {"status": "unmeasured"}
    return result
