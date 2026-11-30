        if kind == "mse":
            if not isinstance(prediction, torch.Tensor) or not isinstance(expected, torch.Tensor) or prediction.shape != expected.shape:
                raise ValueError(f"objective {index} ({output}): mse requires equal tensor shapes")
            loss = nn.functional.mse_loss(prediction, expected)
        elif kind == "cross_entropy":
            loss = nn.functional.cross_entropy(prediction, expected)
        elif isinstance(kind, str) and kind.count(":") == 1:
            module, name = kind.split(":", 1)
            if not module or not name:
                raise ValueError(f"objective {index} has an invalid custom loss reference")
            function = importlib.import_module(module)
            for part in name.split("."):
                function = getattr(function, part)
            loss = function(prediction, expected)
        else:
            raise ValueError(f"objective {index} needs mse, cross_entropy, or a module:callable loss")
