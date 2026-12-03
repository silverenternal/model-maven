

class _GraphObjective(nn.Module):
    """Own the selected criterion so its buffers and parameters follow this model."""
    def __init__(self, reference, params):
        super().__init__()
        aliases = {"mse": nn.MSELoss, "cross_entropy": nn.CrossEntropyLoss}
        if reference in aliases:
            criterion = aliases[reference]
        else:
            module, name = reference.split(":", 1)
            criterion = importlib.import_module(module)
            for part in name.split("."):
                criterion = getattr(criterion, part)
        if not callable(criterion):
            raise TypeError(f"loss {reference} must resolve to a callable")
        self.strict_mse = criterion is nn.MSELoss
        self.kwargs = dict(params)
        self.tensor_kwargs = []
        # The JSON declarations for PyTorch class weights use numeric arrays.
        if getattr(criterion, "__module__", "").startswith("torch.nn."):
            for key in ("weight", "pos_weight"):
                if isinstance(self.kwargs.get(key), list):
                    self.kwargs[key] = torch.tensor(self.kwargs[key], dtype=torch.get_default_dtype())
        if isinstance(criterion, type):
            if not issubclass(criterion, nn.Module):
                raise TypeError(f"loss class {reference} must inherit torch.nn.Module")
            try:
                self.criterion = criterion(**self.kwargs)
            except (TypeError, ValueError) as error:
                raise ValueError(f"cannot construct loss {reference}: {error}") from error
            self.kwargs.clear()
        else:
            if isinstance(criterion, nn.Module):
                # A module exported as a singleton must have independent state per model.
                from copy import deepcopy
                criterion = deepcopy(criterion)
            self.criterion = criterion
            for key, value in list(self.kwargs.items()):
                if isinstance(value, torch.Tensor):
                    self.register_buffer(key, self.kwargs.pop(key))
                    self.tensor_kwargs.append(key)

    def forward(self, prediction, expected):
        if self.strict_mse and (not isinstance(prediction, torch.Tensor)
                                or not isinstance(expected, torch.Tensor)
                                or prediction.shape != expected.shape):
            raise ValueError("mse requires equal tensor shapes")
        options = {**self.kwargs, **{key: getattr(self, key) for key in self.tensor_kwargs}}
        return self.criterion(prediction, expected, **options)


def _objective_call(model, index, reference, params, prediction, expected):
    if not isinstance(params, dict):
        raise ValueError(f"objective {index} needs a loss_params object")
    owner = getattr(model, "module", model)
    specs = getattr(owner, "_objective_specs", ())
    spec = (reference, params)
    if index < len(specs) and specs[index] == spec:
        criterion = owner.objective_losses[index]
    elif specs.count(spec) == 1:
        # Explicit step overrides may select or reorder the declared objectives.
        criterion = owner.objective_losses[specs.index(spec)]
    else:
        # Existing callers may supply a different binary function to step().
        # Stateful criteria must belong to the model before optimizer creation.
        criterion = _GraphObjective(reference, params)
        if isinstance(criterion.criterion, nn.Module) and reference not in ("mse", "cross_entropy"):
            raise ValueError(f"construct model(objectives=...) before training with loss class {reference}")
        if isinstance(prediction, torch.Tensor):
            criterion.to(device=prediction.device)
        criterion.train(model.training)
    return criterion(prediction, expected)
