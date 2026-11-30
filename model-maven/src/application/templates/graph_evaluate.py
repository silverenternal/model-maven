

# Model-Maven graph batch evaluator v1
def evaluate_batch(model, batch, context):
    """Evaluate one labeled batch, using the output metrics from this graph."""
    batch = context.transform_batch(batch)
    loss_inputs = batch.get("loss_inputs", {})
    targets = loss_inputs.get("targets", loss_inputs.get("target"))
    specs = model.model_maven_metric_specs
    tensors = [targets] if isinstance(targets, torch.Tensor) else [
        targets[name] for name in sorted({spec["target"] for spec in specs})
    ]
    if any(not isinstance(tensor, torch.Tensor) or tensor.ndim == 0 for tensor in tensors):
        raise ValueError("Evaluation requires targets with a sample dimension")
    count = tensors[0].shape[0]
    if any(tensor.shape[0] != count for tensor in tensors):
        raise ValueError("Output metrics must use targets from the same batch")
    context.report_samples(count)

    def move(value):
        if isinstance(value, torch.Tensor):
            return value.to(context.device)
        if isinstance(value, dict):
            return {key: move(item) for key, item in value.items()}
        if isinstance(value, (tuple, list)):
            return type(value)(move(item) for item in value)
        return value

    args, kwargs = batch.get("args", []), batch.get("kwargs", {})
    if context.device is not None:
        args, kwargs = move(args), move(kwargs)
    predictions = model(*args, **kwargs)
    return {"metrics": graph_metric_batch(specs, predictions, batch)}
