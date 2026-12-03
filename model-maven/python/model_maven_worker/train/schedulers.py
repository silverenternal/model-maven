"""Drive a graph scheduler at explicit optimizer or measurement boundaries."""
import math

from ..protocol import UserError


def rates(optimizer):
    values = [float(group["lr"]) for group in optimizer.param_groups]
    if not all(math.isfinite(value) and value >= 0 for value in values):
        raise UserError("SCHEDULER_RATE_INVALID", "调度器产生了无效学习率。")
    return values


class GraphScheduler:
    def __init__(self, runtime, optimizer, spec, restored):
        self.spec = spec
        self.optimizer = optimizer
        self.events = 0
        self.samples = []
        if not spec:
            if restored:
                raise UserError("RESUME_SCHEDULER_MISMATCH", "checkpoint 包含当前模型未声明的调度器。")
            return
        try:
            ctor = runtime.entrypoint(spec["factory"])
            self.scheduler = ctor(optimizer, **spec.get("params", {}))
            if self.scheduler.optimizer is not optimizer:
                raise ValueError("scheduler must own the active optimizer")
        except Exception as exc:
            raise UserError("SCHEDULER_CONSTRUCT_FAILED", f"无法构造调度器 {spec['factory']}：{exc}") from exc
        if restored is not None:
            if restored.get("declaration") != spec:
                raise UserError("RESUME_SCHEDULER_MISMATCH", "checkpoint 调度器声明与当前配置不同。")
            self.scheduler.load_state_dict(restored["state"])
            self.events = restored["events"]
            self.samples = list(restored["samples"])
        else:
            self.samples.append({"update": 0, "rates": rates(optimizer)})

    def validation_values(self, runtime, request, batch_fn, step_fn, model, index, result):
        if self.spec["event"] != "validation" or index % self.spec.get("every", 1):
            return {}
        split = self.spec.get("validation_split")
        if not split:
            return runtime.scalar_map(result.get("validation_metrics"), "validation_metrics")
        expected = {"val": "model_csv:batch", "validation": "model_maven_worker.data.presets:graph_image_batch"}
        params = dict(request.get("batch_params", {}))
        if (request["batch"] != expected.get(split) or params.get("split", "train") != "train"
                or step_fn.__module__ != type(model).__module__ or step_fn.__name__ != "step"):
            raise UserError("SCHEDULER_VALIDATION_BINDING_CHANGED", "运行配置已偏离图中声明的训练步骤或数据切分。")
        # Re-evaluate one held-out batch at each boundary. The CSV training cursor is stateful.
        # Image batches accept an explicit offset, which leaves the training cursor untouched.
        if not hasattr(self, "heldout_batch"):
            params["split"] = split
            if split == "val":
                batch = type(batch_fn)()(**params)
            else:
                params["sample_offset"] = 0
                batch = batch_fn(**params)
            if runtime.move_batch is not None and request.get("batch_device_policy") != "preserve":
                options = {"strict": True} if request.get("batch_device_policy") == "recursive-strict" else {}
                batch = runtime.move_batch(batch, request.get("_resolved_device", "cpu"), **options)
            self.heldout_batch = batch
        training_flags = [(part, part.training) for part in model.modules()]
        try:
            model.eval()
            with runtime.torch.no_grad():
                heldout = step_fn(model, self.heldout_batch, runtime.step_context(index, request["steps"]),
                                  **request.get("training_params", {}))
            metrics = runtime.scalar_map(heldout.get("metrics"), "validation_metrics")
            metrics["$loss"] = runtime.scalar_value(heldout["loss"], "validation_loss")
            return metrics
        finally:
            for part, flag in training_flags:
                part.training = flag

    def advance(self, index, loss, metrics, validation):
        if not self.spec:
            return
        event = self.spec["event"]
        value = None
        if event != "update":
            name = self.spec["metric"]
            source = validation if event == "validation" else metrics
            if event == "validation" and not source:
                return
            value = loss if event == "metric" and name == "$loss" else source.get(name)
            if value is None or not math.isfinite(value):
                raise UserError("SCHEDULER_METRIC_MISSING", f"调度器未取得 {event} 指标 {name}。")
        if event == "update":
            self.scheduler.step()
        else:
            self.scheduler.step(value)
        self.events += 1
        self.samples.append({"update": index, "rates": rates(self.optimizer),
                             **({"metric": value} if value is not None else {})})
        if len(self.samples) > 65:
            del self.samples[1]

    def checkpoint(self):
        return {"declaration": self.spec, "state": self.scheduler.state_dict(),
                "events": self.events, "samples": self.samples}

    def report(self):
        return {"factory": self.spec["factory"], "event": self.spec["event"],
                "metric": self.spec.get("metric"), "every": self.spec.get("every"),
                "validation_split": self.spec.get("validation_split"), "events": self.events, "samples": self.samples,
                "next_rates": rates(self.optimizer)}
