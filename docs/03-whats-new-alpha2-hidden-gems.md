# 03 · v0.2.0-alpha.2 重磅隐藏新特性体验手册

除了显式算子画布与 RAG 证据链外，`v0.2.0-alpha.2` 在可证伪科学实验、存量 PyTorch 模型接管、多智能体 MCP 授权与强化学习/调度器评估上埋入了大量含金量极高的工程能力。本手册带你配合 **一键体验沙盒** 逐一上手。

---

## 一、可证伪受控实验台（Falsifiable Controlled Experiments）

入口：次级导航栏 **「验证（Checks）」** → 右侧 **「实验（Experiments）」** 卡片（需先点击一次「捕获真实批次」）。

不同于盲目改超参跑全量训练，Model-Maven 提供了 **4 类带严格对照条件与事前可证伪预测（Pre-registered Prediction）的微实验**：

1. **训练机制剖析（`mechanism` / `Inspect training mechanism`）**：
   - 在完全相同的捕获批次与固定随机种子上连续执行 `2 ~ 5` 步更新（可选从某个正式训练检查点切出无串扰临时分支 `diagnostic_checkpoint`）；
   - 选择要重点观测的组件定义（如 `proj_in`、`proj_out`），自动追踪首步至末步的 **梯度范数变化（Gradient change）**、**激活分布偏移** 与 **参数更新比**；
   - 你可以勾选 **「记录预测（Record a prediction）」** 填写机制假设与最低预期指标阈值——若实测未达标，实验回执会自动标记为 `falsified`（已证伪），防止后见之明偏差！
2. **单步更新对比试验（`single_update`）**：
   - 甚至无需修改当前画布，直接在实验表单展开「试验参数修改（Test a parameter change）」临时覆盖某个构造器或优化器参数，对比单步损失下降。
3. **独立留出集晋级门控（`holdout` + `Compare recorded holdouts`）**：
   - 在 `val` 或 `test` 独立切分上评估不同候选，随后展开「对比留出检查（Compare recorded holdouts）」，选定对照（Baseline）与候选（Candidate）、目标指标（如 `accuracy`、`higher`）和最低增益门槛（如 `0.02`），由引擎给出确定性的晋级/拦截裁定（`Promotion decision`）。
4. **掩码外填充不变性反例测试（`padding_contract`）**：
   - 自动将掩码标记为 `0` 的输入位置替换为极端反例填充值（如 `9.0`），验证模型输出张量与原始输出的绝对误差是否严格小于 `atol`。
5. **可复现实验档案包（Experiment Study Record）**：
   - 在 `工作区 → 模型历史（Model history）` 保存两个草稿版本后，可在实验面板底部一键导出 `model-experiment-*.json` 独立研究档案包，支持跨会话导入并在同一批次快照上复验当前草稿！

---

## 二、任意已有 PyTorch 模型前向观测导入（Arbitrary PyTorch Model Import）

如果你手里已经有一份手写的原生 PyTorch `nn.Module` 代码（不想从零重画），可以直接通过**一次真实前向追踪**将其导入工作台画布！

### 实操步骤（使用沙盒自带的 `playground/legacy_mlp.py`）
1. 先运行过一次 `工作区 → 一键体验沙盒`，确认项目内已生成 `playground/legacy_mlp.py`（内含 `LegacyResidualEncoder` 与 `build_legacy_encoder`）。
2. 打开顶栏 **「工作区（Workspace）→ 导入 PyTorch 模型（Import a PyTorch model）」**。
3. 填写导入配置：
   - **模型工厂 (`Model factory`)**：`playground.legacy_mlp:build_legacy_encoder`
   - **批次来源 (`Batch source`)**：`playground.legacy_mlp:example_features`（沙盒内置的 `8×4` `float32` 示例输入信封）
4. 点击 **「观察一个批次（Observe a batch）」**：
   - Worker 会在沙盒中构造你的 `LegacyResidualEncoder`，挂接非侵入式前向观测钩子，捕获真实的模块调用序列（`stem: Linear(4→16)` → `norm: LayerNorm(16)` → `act: GELU` → `head: Linear(16→2)`）及共享层别名关系！
5. 点击 **「打开为草稿（Open as draft）」**：
   - 该模型会作为 `model_maven:imported_model` 节点载入画布；
   - 点击该节点，在检查器中可以直接可视化调整其内部观测到的各子层构造参数；
   - 捕获批次后，卡片底部还会自动出现 **「与原模型比较（Compare with original）」** 按钮，逐元素校验修改前后的前向输出是否完全一致！

---

## 三、外部 Agent（Codex / Claude / Cursor）细粒度 MCP 预算授权

`v0.2.0-alpha.2` 内置了完整的 **MCP（Model Context Protocol）服务端**（`m-model mcp serve`）与 **带时间/次数预算的局部任务授权（Task Grants）**：

1. **一键只读连接 Codex**：
   - 点击顶栏 `工作区 → 连接 Codex（Connect Codex）`，可直接复制 `m-model mcp codex` 启动命令或 `.codex/config.toml` 片段；默认只暴露 `maven_snapshot` 等零副作用只读工具。
2. **签发带配额的提案与实验授权（External Agent Access）**：
   - 进入 `工作区 → 决定（Decisions）`，先点击 **「保存任务，稍后选择 AI」** 创建一个建模任务；
   - 展开任务下方的 **「外部 Agent 授权（External agent access）」**：
     - 设定有效秒数（如 `300` 秒）、最多允许执行的临时 Python 验证次数（如 `3` 次 `checks`，超额立即返回 `AGENT_BUDGET_EXHAUSTED`）以及允许访问的知识源分组；
     - 点击 **「授权本地客户端（Authorize local client）」**，一键复制带 `--grant <token>` 的 MCP JSON 或 Codex 启动命令！
   - 外部 Agent 只能通过 `maven_propose` 提交**待人工审核的候选图操作（External candidate）**，绝无权限直接覆写你的正式 `.py` 源码；你可以随时在界面一键 **「撤销授权（Revoke grant）」** 立即熔断访问，或在核验通过后点击采纳提案。

---

## 四、学习率调度器曲线预演（LR Scheduler Preview）

入口：次级导航栏 **「运行（Runs）」** → 左侧卡片展开 **「学习率调度器曲线预演（LR scheduler curve preview）」**。

在启动耗时的正式训练前，无需准备数据集或构造大模型，即可用真实 `torch.optim.lr_scheduler` 模拟整条学习率演化曲线：
1. 选择调度器（内置 `CosineAnnealingLR`、`OneCycleLR`、`StepLR`、`LinearLR` 默认参数模板）；
2. 输入步数（如 `50`）与初始 `lr`（如 `0.005`），点击 **「模拟 LR 曲线（Simulate LR curve）」**；
3. 界面会直接渲染出每一步的学习率柱状包络图及最小/最大 LR 区间。

---

## 五、强化学习（Gymnasium）有界轨迹评估（RL Rollout Probe）

入口：顶栏 `工作区 → 设置（Settings）` → 底部 **「运行环境（Runtime environment）」** → 展开 **「运行有界 Gymnasium 评估（Run a bounded Gymnasium evaluation）」**。

若你的 Python 环境安装了 `gymnasium`：
1. 环境 ID 填入如 `CartPole-v1`，独立评估种子填 `42`，填写回合数与每回合步数上限；
2. （可选）填入你项目中的策略/训练器入口 `module:callable`；
3. 点击运行后，Worker 会在受控时间与步数预算内执行固定种子的环境交互轨迹并返回回报统计摘要。
