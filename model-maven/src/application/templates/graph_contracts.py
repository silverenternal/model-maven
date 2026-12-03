
# Confirmed graph rules. Values remain local to the executing model.
class GraphContractViolation(ValueError):
    pass


def _record_graph_contract(model, spec, node, port, phase, expected, actual, passed, *, enforce=True):
    observation = {
        "id": spec["id"],
        "mode": spec["mode"],
        "node_id": node,
        "port": port,
        "phase": phase,
        "expected": expected,
        "actual": actual,
        "status": "passed" if passed else "violated",
    }
    record = getattr(model, "_model_maven_contract_event", None)
    if record is not None:
        record(observation)
    if not passed and enforce and spec["mode"] == "required":
        raise GraphContractViolation(
            f'Contract {spec["id"]} at {node}.{port}: expected {expected!r}, got {actual!r}'
        )


def _port_key(port):
    return port["node"], port["port"], port["direction"]


def _axis_length(shape, axis):
    return shape[axis] if shape is not None and axis < len(shape) else None


def _observe_graph_port(model, seen, key, value):
    # Keep dimensions only, including for shared modules called several times.
    seen[key] = tuple(value.shape) if isinstance(value, torch.Tensor) else None
    for spec in GRAPH_CONTRACTS:
        rule = spec["rule"]
        if rule["kind"] == "axis_size" and _port_key(rule["port"]) == key:
            actual = _axis_length(seen[key], rule["axis"])
            _record_graph_contract(model, spec, key[0], key[1], "forward",
                                   rule["size"], actual, actual == rule["size"])
        elif rule["kind"] == "equal_axis":
            left, right = _port_key(rule["left"]), _port_key(rule["right"])
            if key not in (left, right) or left not in seen or right not in seen:
                continue
            expected = _axis_length(seen[left], rule["left_axis"])
            actual = _axis_length(seen[right], rule["right_axis"])
            _record_graph_contract(model, spec, key[0], key[1], "forward", expected, actual,
                                   expected is not None and actual == expected)


def _check_graph_training(model, predictions, targets, objectives):
    for spec in GRAPH_CONTRACTS:
        rule = spec["rule"]
        if rule["kind"] == "target_dtype":
            target = targets.get(rule["target"])
            expected = getattr(torch, rule["dtype"], None)
            actual = target.dtype if isinstance(target, torch.Tensor) else None
            wired = any(isinstance(obj, dict)
                        and obj.get("output") == spec.get("output_name")
                        and obj.get("target", obj.get("output")) == rule["target"]
                        for obj in objectives)
            _record_graph_contract(model, spec, rule["output"], spec.get("boundary_port"), "training",
                                   rule["dtype"], str(actual) if wired and actual is not None else None,
                                   wired and isinstance(expected, torch.dtype) and actual == expected)
        elif rule["kind"] == "supervision":
            port = rule["port"]
            value = predictions.get(spec["output_name"])
            count, violations = 0, 0
            with torch.no_grad():
                if isinstance(value, torch.Tensor) and (rule["rule_kind"] != "range" or not value.is_complex()):
                    count = value.numel()
                    for constraint in spec["supervision"]:
                        bad = ~torch.isfinite(value)
                        if constraint["kind"] == "range":
                            if constraint["min"] is not None:
                                bad |= value < constraint["min"]
                            if constraint["max"] is not None:
                                bad |= value > constraint["max"]
                        violations = max(violations, int(bad.sum().item()))
            observed = count > 0
            passed = observed and (rule["rule_mode"] == "observe" or violations == 0)
            _record_graph_contract(
                model, spec, port["node"], port["port"], "training",
                {"kind": rule["rule_kind"], "mode": rule["rule_mode"]},
                {"observed": count, "violations": violations}, passed,
            )
