def _make_imported_model(original, arguments, replacements, observed):
    """Keep Python control flow and replace only explicitly edited modules."""
    model = _make_component(original, json.dumps(arguments))
    for row in replacements:
        if row["params"] == row["observed_params"]:
            continue
        paths = row["paths"]
        previous = model.get_submodule(paths[0])
        for path in paths:
            if model.get_submodule(path) is not previous:
                raise ValueError(f"Imported shared module changed at {path}")
        candidate = _make_component(row["factory"], json.dumps(row["params"]))
        if type(candidate) is not type(previous):
            raise TypeError(f"Imported module type changed at {paths[0]}")
        placement = next(previous.parameters(), None)
        if placement is None:
            placement = next(previous.buffers(), None)
        if placement is not None:
            candidate.to(device=placement.device, dtype=placement.dtype)
        before = previous.state_dict()
        after = candidate.state_dict()
        retained = {name: tensor for name, tensor in before.items()
                    if name in after and after[name].shape == tensor.shape}
        candidate.load_state_dict(retained, strict=False)
        candidate.train(previous.training)
        for path in paths:
            parent, _, leaf = path.rpartition(".")
            model.get_submodule(parent)._modules[leaf] = candidate
    return model


