# 02 · RAG 知识库、证据链核验与跨任务子图经验闭环

`v0.2.0-alpha.2` 引入了一套极其严谨的 **局部作用域 RAG 证据链（Scoped Knowledge & Typed Evidence Bundle）** 与 **可验证跨任务经验迁移（Project Experience & Portable Subgraph）** 体系。

为了让你在 Windows / macOS / Linux 本机无需额外部署内部服务即可完整体验这套闭环，当前版本内置了 **开箱即用的本地轻量 NewEra 兼容回环引擎**，同时完整保留对外部 `MODEL_MAVEN_NEWERA_CONFIG` 服务的无缝透传。

---

## 一、架构原理：内置本地 RAG 引擎与外部透传双模式

```mermaid
flowchart LR
  UI["WebUI 决定面板 (Decisions)<br/>或 MCP 外部 Agent"] --> WS["Workspace API<br/>(intelligence.rs / runtime.rs)"]
  WS --> CheckEnv{"环境变量是否配置了<br/>MODEL_MAVEN_NEWERA_CONFIG?"}
  CheckEnv -- "已配置绝对路径" --> Ext["无缝透传至外部 NewEra 服务"]
  CheckEnv -- "未配置 (默认开箱模式)" --> Local["自动拉起内置 Local NewEra 回环服务<br/>(127.0.0.1:随机端口 + 64位Bearer密钥)"]
  Local --> Store["本地持久化索引库 (local_store.json)<br/>英文词元 + 中文Cjk双字组混合BM25检索"]
  Local --> Exp["跨平台经验写入器 (newera_experience.py)<br/>Windows msvcrt / Unix fcntl 原子锁"]
```

### 1. 默认零配置模式（内置引擎）
当你直接运行 `m-model web`（且未设置 `MODEL_MAVEN_AI=0`）时：
- 后端会在本机 AI 状态目录自动初始化 `local-newera/`（不污染你的 Git 工作区），生成 64 位随机十六进制私有密钥、`snapshot.json` 与 `config.json`，并在进程内绑定 `127.0.0.1:<port>` 回环服务；
- 自动预置 **3 组核心建模规范卡片**（算子画布与形状契约、受控可证伪实验方法、子图复用与前向导入）并自动扫描索引当前工作区下的 `docs/`、`playground/` 及 `.py/.md` 文档；
- 检索器同时支持 **英文标识符 / PyTorch 算子名分词** 与 **中文双字组（Bigram）BM25 相关性打分**，并严格执行原文字符区间（`start_char..end_char`）SHA-256 精确核验（`/v1/query/evidence-bundle`）。

### 2. 外部服务透传与显式关闭
- 若设置了 `MODEL_MAVEN_NEWERA_CONFIG=/absolute/path/to/config.json`，所有请求 100% 原样发往你指定的外部 NewEra 服务；
- 若设置 `MODEL_MAVEN_NEWERA_CONFIG=0`（或 `MODEL_MAVEN_AI=0`），则完全关闭知识检索层。

---

## 二、实战一：测试连接、浏览知识源与六阶段导入新文档

1. 先在 `工作区 → 一键体验沙盒` 点击生成沙盒（会自动写入 `playground/knowledge/padding_contract_spec.md` 与 `experiment_playbook.md` 并同步索引）。
2. 在顶栏 `工作区 → 决定（Decisions / AI）` 进入智能决策与知识面板，看右侧 **「NewEra」** 卡片：
   - 状态已自动显示为 **「已配置知识范围（Scoped knowledge available）」**；
   - 点击 **「测试连接（Test connection）」**，验证授权发布与读取链路返回 `urn:newera:snapshot:...`。
3. **手动编辑或新增项目文档并走完整六阶段快照发布**：
   - 假设你在项目中新建了一份 `docs/my_loss_spec.md`；
   - 展开右侧 **「知识来源（Knowledge sources）」**：
     1. 点击 **「索引覆盖率（Index coverage）」** 查看当前文档与代码分组统计；
     2. 在「项目相对文件路径」输入 `docs/my_loss_spec.md` 点击 **「登记来源（Register source）」**（状态变为 `pending_index`）；
     3. 展开下方的 **「导入并审核知识快照（Import and review a knowledge snapshot）」**：
        - 点击 **「查看声明的来源（List declared sources）」** → 找到 `docs/my_loss_spec.md` 点击 **「预览来源（Preview source）」**；
        - 预览成功后点击 **「导入已审核记录（Import reviewed records）」**；
        - 点击 **「查找已导入记录（Find imported records）」**，在「审核快照范围」勾选新记录，依次点击：
          **暂存快照 (`Stage`) → 检查快照 (`Check`) → 检查索引计划 (`Preflight`) → 发布索引 (`Publish`)**；
        - 最后填写来源分组名称（如 `Custom Loss Specs`）、选择主题（如 `training`），点击 **「启用已审核快照（Activate reviewed snapshot）」**！
   - 你也可以随时打开 `工作区 → CLI 工程工具箱 → 体检与环境`，点击 **「同步本地 RAG 语料（Sync local RAG）」** 一键将最新的 `docs/` 与 `playground/` 文件刷入活跃快照。

---

## 三、实战二：发起带证据链的检索，并将引文绑定到 Padding 保护契约

Model-Maven 的 RAG 不是“把文本塞进聊天框完事”，而是能将核验过哈希的引文**直接作为模型不可变契约的法律级依据**：

1. 确保画布中已有包含 `features`、`pad_mask`（两个 `input`）与 `logits`（`output`）的模型（可直接用一键体验沙盒载入示例图）。
2. 在 `决定（Decisions）` 面板右侧 **「NewEra」** 卡片的检索表单中：
   - **哪个决定需要证据**：输入 `masked_padding 填充值不变性容差 atol 规范是多少？`
   - **证据范围（Sources）**：勾选 `Workspace Docs & Code` 与 `Project & Operator Contracts`；
   - **检索模式**：选择 `关联证据（Linked evidence）`，点击 **「证据检索（Evidence searches）」**。
3. 数秒内后台异步检索任务（`ai-newera-job`）完成，卡片中会展示经 SHA-256 精确核验的原文字段摘录（来自 `padding_contract_spec.md` 中 `atol = 1e-5, fill = 9.0` 的段落）以及系统给出的 `下一项检查建议（Suggested next check）`。
4. **将引文绑定为画布契约（Cite Contract）**：
   - 在检索命中的引文卡片下方，展开 **「保护输出免受填充值影响（Protect outputs from padded values）」**；
   - 选择输入 `features`、掩码输入 `pad_mask`、输出 `logits`，填入反例填充值 `9.0`、绝对容差 `0.00001`，点击 **「应用（Apply）」**！
   - 此时该条引文的 `snapshot_id`、`record_id`、`span_sha256` 与授权回执被正式写入 `model-graph.json` 的 `contracts` 字段。后续在 `验证（Checks）` 阶段重放 `padding_contract` 实验或执行正式交付时，系统都会向本地 NewEra 服务复核该引文未过期且未被篡改！

---

## 四、实战三：跨任务子图经验发布与一键检索迁移（Experience Loop）

当你通过实验证明某段子图改动确实有效后，可以将其沉淀为跨任务、跨分支可检索的 **已验证项目经验（`model-maven-project-experience-v1`）**：

1. **产生已核验候选回执**：
   - 在 `验证（Checks）` 先点击 **「捕获真实批次」**；
   - 在 `决定（Decisions）` 保存一个建模任务（点击 `保存任务，稍后选择 AI`），或通过外部 Agent / AI 任务提交一个候选提案并在捕获批次上点击 **「在捕获输入上检查（Check on captured input）」** 获得 `Candidate check passed` 回执。
2. **发布验证通过的子图到 NewEra**：
   - 在任务审核区展开 **「共享已验证子图（Share a verified subgraph）」**；
   - 勾选要导出的算子节点（如 `hidden_proj`、`act`），输入经验标题，先预览脱敏后的经验文档（不含原始训练样本行或权重数值），再点击 **「发布至 NewEra（Publish to NewEra）」**。
   - 跨平台写入器 `newera_experience.py` 会在 Windows / Unix 文件锁保护下写入经验记录、推进快照版本并自动登记 `Verified project experiences` 分组。
3. **在新任务中检索并插入可复用子图**：
   - 展开右侧 NewEra 卡片底部的 **「复用已经发布的子图（Reuse a published subgraph）」**；
   - 输入需求描述（如 `带 GELU 激活的 16 维特征投影子图`）点击 **「检索可复用子图」**（也可粘贴导出的经验回执 JSON 直接解析）；
   - 点击命中经验的审核映射，设置新组件前缀（如 `reused_`）与输入/输出连线端口，即可一键将该已验证子图连同迁移证据链（`transfer_evidence`）安全合入当前草稿！
