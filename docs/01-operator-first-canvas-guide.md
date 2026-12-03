# 01 · 从算子开始的空白画布全流程实战（Operator-First Canvas）

在 `v0.2.0-alpha.2` 中，Model-Maven 将建模的核心范式统一到了 **显式算子图（`model-graph.json` v1）**：你不再需要先跑命令行脚手架生成一堆模板文件，而是可以直接在空白画布上从 `输入端口（Input）→ 算子构造器（Operator / Merge）→ 输出端口（Output）` 自由拼装网络，实时预览生成的原生 PyTorch 源码，在独立 Worker 中用真实批次做单步或机制验证，最后通过可恢复的两阶段事务正式交付为项目 Python 模块。

---

## 一、快速准备：空项目启动与一键沙盒

在任意空目录（或现有项目）启动工作台：

```powershell
mkdir E:\demo-operator-first
m-model web --project E:\demo-operator-first
```

进入界面后你会看到「设计你的模型（Design your model）」空白画布引导页。你有两种方式开始：
- **纯手工从零搭图**：直接点击画布右侧三维张量叠片上的 **「输入（Input）」**、**「算子（Operators）」**、**「输出（Output）」**；
- **生成配套数据后再搭图**：点击左下角 **「一键体验沙盒（Demo Playground）」**，取消勾选“载入示例分类图”，仅点击 **「生成体验沙盒与语料」**——系统会自动为你准备好 `playground/tabular_demo.csv` 与 `csv_data.py`，方便稍后绑定真实数据。

---

## 二、第一步：声明边界输入端口（Input）与张量契约

1. 点击空白画布上的 **「添加输入（Add an input）」**（或顶栏 **「添加块」** → 选择 `输入 / Input`）。
2. 填写：
   - **名称 (`id`)**：`features`（必须为合法 Python 标识符，对应生成的 `forward(self, features)` 参数名）。
   - **输出端口 (`outputs`)**：默认 `value`。
3. 点击画布上刚生成的 `features` 节点（或点击其右侧端口圆点打开快捷卡片），补充边界形状与类型契约：
   - **张量形状 (`shape`)**：`[null, 4]`（其中 `null` 表示动态批次维 `batch_size`，`4` 表示特征维）。
   - **数据类型 (`dtype`)**：`float32`。
4. 点击 **「应用（Apply）」**。此时规划器（`graph-plan`）会记录该端口的静态契约，并在后续连线不兼容时立即给出静态诊断。

---

## 三、第二步：从 Python 运行时动态发现算子并拼装网络

Model-Maven 不把你限制在死板的内置层列表里，而是支持直接反射当前所选 Python 环境中任意模块（默认 `torch.nn`）的公开构造签名：

1. 打开左侧 **「算子（Operators）」** 面板（若收起可在顶栏 `工作区 → 算子` 打开），点击底部的 **「发现构造器（Discover constructors）」**。
2. 输入模块名 `torch.nn` 并确认执行。面板会立即列出当前 PyTorch 版本下所有可构造 `nn.Module`（如 `Linear`、`LayerNorm`、`GELU`、`MultiheadAttention`、`Conv2d`）及其必填/默认参数。
3. **添加第一层线性投影**：
   - 在算子面板点击 `Linear`（或直接拖拽到画布 / 连线上）：
   - `名称 (id)`：`hidden_proj`
   - `in_features`：`4`，`out_features`：`16`
4. **在连线上直接插入算子（Edge Insertion）**：
   - 先添加一个 `输出（Output）` 节点，命名为 `logits`；
   - 将 `features.value` 连接到 `hidden_proj.value`，再将 `hidden_proj.value` 连接到 `logits.value`；
   - **右键点击** `hidden_proj.value → logits.value` 这条连线，选择 **「插入算子（Insert operator）」**：弹窗会自动展示上游实测/声明形状，并优先推荐同图已用算子！依次插入 `GELU` 与第二个 `Linear(in_features=16, out_features=2)`。
5. **分支汇聚与权重共享（Shared Constructor）**：
   - 若要构建残差连接或多模态融合，添加 `相加（Add）` 或 `拼接（Concatenate，需指定 axis）` 节点（默认带 `left, right` 两个输入端口）；
   - 若希望两个不同调用节点**共享同一份 `nn.Module` 权重**（如孪生编码器或循环复用层），在新建 `call` 节点时展开 **「共享已有构造器（Share existing constructor）」**，直接选择已有的 `definition` ID 即可！画布会自动标识共享定义，且右侧检查器的 **「检查上下游（Inspect connected blocks）」**（对应 `m-model graph-impact`）会精确列出修改该构造参数会影响的所有调用点。

---

## 四、第三步：实时查看生成的原生 Python 源码与子图库沉淀

1. 在顶栏 `工作区 → 源码（Source）`（或节点右键菜单点击 `源码`）打开分栏代码视图：
   - 右侧会实时调用 `graph-generate` 渲染出零魔法、可读性极高的原生 `torch.nn.Module` 代码；
   - 在画布中点击任意节点，右侧代码编辑器会自动高亮跳转到该节点对应的构造与前向调用行！
2. **保存为可复用子图卡片（Subgraph Library）**：
   - 在画布右键开启 **「选择多个块（Select multiple blocks）」**，框选或点选 `hidden_proj` + `GELU`；
   - 右键选择 **「子图库（Subgraph library）」**，即可将这段结构保存为带端口契约的本地子图卡片（支持导出 `.json` 卡片跨项目导入，插入前还会自动校验端口映射与前向兼容性）。

---

## 五、第四步：接入 CSV 数据、配置训练目标与输出守护

点击次级导航栏切换到 **「数据（Data）」** 阶段：

1. 点击 **「数据来源（Data source）」**，选择 `CSV`：
   - 填入路径 `playground/tabular_demo.csv`，点击 **「读取列名（Inspect columns）」**；
   - 为输入 `features` 多选绑定 `f1, f2, f3, f4` 四列；
   - 标签字段名填 `label`，列名选 `label`，类型选 `int64`，批量大小填 `16`，切分选 `train`（可在 `切分权重` 中设置 `train=70, val=15, test=15, seed=42`）；
   - 点击 **「审核绑定」**（若项目尚无 `csv_data.py` 适配器，系统会先预览模板并由你确认生成）。
2. 在右侧 **「训练设置（Training setup）」** 卡片：
   - 点击 **「添加目标（Add objective）」**：模型输出选 `logits`，标签字段填 `label`，损失填 `cross_entropy`；
   - 点击 **「优化器（Optimizer）」**：点击发现 `torch.optim` 后选择 `torch.optim:AdamW`，设置 `lr = 0.005, weight_decay = 0.01`；
   - （可选）点击 **「调度器（Scheduler）」** 配置 `CosineAnnealingLR`。
3. 切回画布点击输出节点 `logits` 的输入端口，标记 **输出语义 (`semantic`)** 为 `logits`，并将 **数值有限 (`finite`)** 设为 `require`（若训练中出现 `NaN/Inf` 将在参数更新前立即拦截）。

---

## 六、第五步：捕获真实批次试跑与两阶段正式交付（含一键撤销）

1. 切换到 **「验证（Checks）」** 阶段：
   - 点击 **「捕获真实批次（Capture a real batch）」**：独立 Python Worker 会真实采样一批数据并保存不可变输入快照（显示 12 位 `input_digest`），完成真实前向并核对所有端口形状；
   - 点击 **「执行一次训练更新（One training update）」**：在临时权重上执行 1 步前向 + 反向 + `AdamW` 更新，确认损失有限且梯度畅通，绝不污染项目文件。
2. 切换到 **「交付（Delivery）」** 阶段：
   - 确认目标文件名为 `model_graph.py`，点击 **「审核交付（Review delivery）」**（对应 `graph-delivery-plan`）；
   - 核对连接数、数据源与保护契约数后，点击 **「确认交付工程（Confirm project delivery）」**（对应带崩溃恢复日志的 `graph-delivery-start`）。此时 `model-graph.json`、`model_graph.py` 与 `.model-maven/project.json` 原子同步完成！
   - 若交付后想回退，随时展开下方的 **「撤销最近一次正式交付（Undo last delivery）」**，先预览修订号再点击确认，即可无损回滚图声明、Python 源码与项目配置。
