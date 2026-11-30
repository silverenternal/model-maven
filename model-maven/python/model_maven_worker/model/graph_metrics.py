def graph_metric_batch(specs, predictions, batch, *, preview=False):
    """Compute declared metrics on this batch. Classification class axis is 1."""
    import math
    import torch

    envelope = batch.get("loss_inputs") if isinstance(batch, dict) else None
    targets = envelope.get("targets", envelope.get("target")) if isinstance(envelope, dict) else None
    if isinstance(targets, torch.Tensor):
        names = {spec["target"] for spec in specs}
        if len(names) == 1:
            targets = {next(iter(names)): targets}
    result = {}
    for spec in specs:
        key = spec["key"]
        try:
            if not isinstance(targets, dict) or spec["target"] not in targets:
                raise ValueError(f"missing batch target {spec['target']}")
            prediction, target = predictions[spec["output"]], targets[spec["target"]]
            if not isinstance(prediction, torch.Tensor) or not isinstance(target, torch.Tensor):
                raise ValueError("prediction and target must both be tensors")
            prediction, target = prediction.detach(), target.detach().to(prediction.device)
            if not target.numel() or not prediction.numel():
                raise ValueError("empty prediction or target")
            kind = spec["kind"]
            if kind in ("mae", "mse"):
                if prediction.shape != target.shape or prediction.is_complex() or target.is_complex():
                    raise ValueError("regression requires equal real tensor shapes")
                error = prediction.double() - target.double()
                value = (error.abs() if kind == "mae" else error.square()).mean().item()
            else:
                if not prediction.is_floating_point() or not torch.isfinite(prediction).all().item():
                    raise ValueError("expected finite floating-point scores")
                mode = spec["decision"]
                if mode == "argmax":
                    if prediction.ndim < 2 or target.shape != (prediction.shape[0], *prediction.shape[2:]):
                        raise ValueError("class scores [N,C,...] require targets [N,...]")
                    labels, classes = prediction.argmax(1), prediction.shape[1]
                else:
                    scores = prediction
                    if scores.ndim == target.ndim + 1 and scores.shape[1:2] == (1,):
                        scores = scores.squeeze(1)
                    if target.shape != scores.shape:
                        raise ValueError("binary scores and targets must have matching shapes")
                    if mode == "logits":
                        scores = scores.sigmoid()
                    elif ((scores < 0) | (scores > 1)).any().item():
                        raise ValueError("probabilities must be in [0,1]; choose logits for raw scores")
                    labels, classes = scores >= spec["threshold"], 2
                if target.is_complex() or (target.is_floating_point() and
                        (not torch.isfinite(target).all().item() or (target != target.round()).any().item())):
                    raise ValueError("targets must be integer class IDs")
                y, guessed = target.long().reshape(-1), labels.long().reshape(-1)
                if ((y < 0) | (y >= classes)).any().item():
                    raise ValueError(f"expected class IDs in [0,{classes})")
                correct = y == guessed
                if kind == "accuracy" or spec.get("average") == "micro":
                    value = correct.double().mean().item()
                else:
                    # Compact indices keep memory proportional to observed labels.
                    present, inverse = torch.unique(torch.cat((y, guessed)), return_inverse=True)
                    truth, pred = inverse.split(y.numel())
                    support = torch.bincount(truth, minlength=present.numel())
                    denom = support + torch.bincount(pred, minlength=present.numel())
                    tp = torch.bincount(truth[correct], minlength=present.numel())
                    f1 = 2 * tp.double() / denom.clamp_min(1)
                    average = spec["average"]
                    if average == "binary":
                        value = f1[present == 1].sum().item()
                    elif average == "macro":
                        value = f1.mean().item()
                    else:
                        value = (support * f1).sum().item() / y.numel()
            if not math.isfinite(value):
                raise ValueError("metric produced a nonfinite value")
            result[key] = {"value": value} if preview else value
        except (KeyError, ValueError, TypeError, RuntimeError) as error:
            if not preview:
                raise ValueError(f"{key} ({spec['target']}): {error}") from error
            result[key] = {"error": str(error)[:240]}
    return result
