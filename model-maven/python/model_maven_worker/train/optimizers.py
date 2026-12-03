"""Construct explicitly selected optimizers for managed training.

This module does not choose a user's optimizer or install dependencies. The
caller owns request validation, provenance, checkpoint compatibility and the
decision to execute project code.
"""

import hashlib
import inspect
import json

from ..protocol import UserError



def graph_parameter_groups(model, selected):
    """Resolve overlapping calls by Parameter identity before changing requires_grad."""
    selected_by_id = {id(parameter): parameter for parameter in selected}
    owners, frozen, groups, coverage = {}, [], [], []
    for name, calls, lr in model.model_maven_parameter_groups():
        group_ids = set()
        for node, module in calls.items():
            for parameter in module.parameters():
                key = id(parameter)
                if key not in selected_by_id:
                    continue
                owner, origin = owners.setdefault(key, (name, node))
                if owner != name:
                    raise UserError("OPTIMIZER_PARAMETER_GROUP_CONFLICT",
                                    f"{origin} ({owner}) 和 {node} ({name}) 指定了同一个真实参数。")
                group_ids.add(key)
        members = [p for p in selected if id(p) in group_ids]
        if not members:
            raise UserError("OPTIMIZER_PARAMETER_GROUP_EMPTY", f"参数组 {name} 中没有可训练参数。")
        if lr is None:
            frozen.extend(members)
        else:
            groups.append({"params": members, "lr": lr})
        coverage.append({"name": name, "nodes": list(calls), "frozen": lr is None, "lr": lr,
                         "parameter_tensors": len(members), "elements": sum(p.numel() for p in members)})
    other = [p for p in selected if id(p) not in owners]
    if other:
        groups.append({"params": other})
    if not groups:
        raise UserError("MODEL_PARAMETERS_MISSING", "所有可训练参数均已冻结。请至少保留一个用于更新的参数组。")
    for parameter in frozen:
        parameter.requires_grad_(False)
    return groups, {"groups": coverage, "unassigned_tensors": len(other), "frozen_tensors": len(frozen)}

def construct_optimizer(runtime, model, factory_ref, parameters):
    """Bind optimizer classes to trainable parameters, or call a model factory.

    The optimizer may select a subset of trainable parameters, but may not
    own external parameters or include one parameter more than once. The
    caller must surface partial coverage rather than claiming a full update.
    """
    if not isinstance(factory_ref, str) or not factory_ref or len(factory_ref) > 1024:
        raise UserError("OPTIMIZER_FACTORY_INVALID", "优化器工厂必须是 module:callable。")
    if not isinstance(parameters, dict) or len(parameters) > 64:
        raise UserError("OPTIMIZER_PARAMETERS_INVALID", "优化器参数必须是最多 64 项的 JSON 对象。")
    if any(not isinstance(key, str) or not key.isidentifier() for key in parameters):
        raise UserError("OPTIMIZER_PARAMETERS_INVALID", "优化器参数名必须是 Python 标识符。")
    try:
        encoded = json.dumps(parameters, ensure_ascii=False, allow_nan=False, sort_keys=True, separators=(",", ":"))
    except (TypeError, ValueError, RecursionError) as error:
        raise UserError("OPTIMIZER_PARAMETERS_INVALID", "优化器参数必须是有限、可序列化的 JSON。") from error
    if len(encoded.encode("utf-8")) > 65536:
        raise UserError("OPTIMIZER_PARAMETERS_INVALID", "优化器参数不能超过 64 KiB。")
    selected = [parameter for parameter in model.parameters() if parameter.requires_grad]
    if not selected:
        raise UserError("MODEL_PARAMETERS_MISSING", "模型没有可训练参数。")
    plan = None
    has_plan = callable(getattr(model, "model_maven_parameter_groups", None))
    try:
        factory = runtime.entrypoint(factory_ref)
        if inspect.isclass(factory) and issubclass(factory, runtime.torch.optim.Optimizer):
            if factory is runtime.torch.optim.Optimizer:
                raise UserError("OPTIMIZER_FACTORY_INVALID", "请选择一个具体的优化器实现。")
            # Existing project factories can explicitly accept the complete model
            # to build named parameter groups, including class-based factories.
            try:
                first = next(iter(inspect.signature(factory).parameters.values()), None)
            except (TypeError, ValueError):
                first = None
            wants_model = first is not None and first.name == "model"
            if has_plan and not wants_model:
                groups, plan = graph_parameter_groups(model, selected)
                selected = [p for p in selected if p.requires_grad]
                optimizer = factory(groups, **parameters)
            elif has_plan:
                raise UserError("OPTIMIZER_PARAMETER_GROUP_FACTORY", "当前优化器接收整个模型并管理分组。请选择接收参数列表的优化器类或移除画布分组。")
            else:
                optimizer = factory(model if wants_model else selected, **parameters)
        else:
            if has_plan:
                raise UserError("OPTIMIZER_PARAMETER_GROUP_FACTORY", "自定义工厂自行管理参数组。请选择优化器类或移除画布分组。")
            optimizer = factory(model, **parameters)
    except UserError:
        raise
    except Exception as error:
        raise UserError("OPTIMIZER_FACTORY_FAILED", f"优化器工厂执行失败：{type(error).__name__}: {error}") from error
    if not isinstance(optimizer, runtime.torch.optim.Optimizer):
        raise UserError("OPTIMIZER_FACTORY_INVALID", "工厂必须返回 torch.optim.Optimizer 实例。")
    try:
        step_signature = inspect.signature(optimizer.step)
    except (TypeError, ValueError):
        step_signature = None
    if step_signature is not None:
        try:
            step_signature.bind()
        except TypeError as error:
            raise UserError(
                "OPTIMIZER_STEP_UNSUPPORTED",
                f"{factory_ref} 的 step 需要额外参数：{error}。",
                "受管训练调用 optimizer.step()。需要 closure 或其他输入时，可在自定义完整训练循环中调用优化器。",
            ) from error
    try:
        owned = [parameter for group in optimizer.param_groups for parameter in group["params"]]
    except (KeyError, TypeError) as error:
        raise UserError("OPTIMIZER_PARAMETERS_INVALID", "优化器参数组格式无效。") from error
    selected_ids = {id(parameter) for parameter in selected}
    owned_ids = [id(parameter) for parameter in owned]
    if not owned_ids or len(owned_ids) != len(set(owned_ids)) or not set(owned_ids).issubset(selected_ids):
        raise UserError("OPTIMIZER_PARAMETERS_INVALID", "受管优化器必须使用至少一个模型可训练参数，不能重复或包含其他参数。")
    names = {id(parameter): name for name, parameter in model.named_parameters()}
    if not set(owned_ids).issubset(names):
        raise UserError("OPTIMIZER_PARAMETERS_INVALID", "优化器工厂改变了模型参数；请在构建模型时完成结构修改。")
    groups = [[names[id(parameter)] for parameter in group["params"]] for group in optimizer.param_groups]
    group_bytes = json.dumps(groups, ensure_ascii=True, separators=(",", ":")).encode("utf-8")
    cls = type(optimizer)
    return optimizer, {
        "factory": factory_ref,
        **({"graph_parameter_groups": plan} if plan is not None else {}),
        "parameters_sha256": hashlib.sha256(encoded.encode("utf-8")).hexdigest(),
        "optimizer_type": f"{cls.__module__}.{cls.__qualname__}",
        "parameter_count": len(selected),
        "optimized_parameter_count": len(owned_ids),
        "omitted_trainable_parameter_count": len(selected_ids - set(owned_ids)),
        "parameter_groups_sha256": hashlib.sha256(group_bytes).hexdigest(),
        "parameter_group_sizes": [len(group) for group in groups],
    }
