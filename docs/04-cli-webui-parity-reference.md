# 04 · CLI ↔ WebUI 全量能力对照与 Windows 原生训练架构说明

本文档提供 `m-model` CLI 子命令与官方 Web 工作台（`m-model web`）的全量功能映射表，并说明 Windows 平台下后台受监督训练、ConPTY 终端工作台与跨平台文件锁的底层架构。

---

## 一、CLI ↔ WebUI 全量能力映射表

官方 WebUI 保持极简顶栏结构（`设计 Design` / `数据 Data` / `验证 Checks` / `运行 Runs` 四大核心阶段 + `工作区 Workspace` 菜单收纳 `决定 Decisions`、`交付 Delivery`、`一键体验沙盒` 与 `CLI 工程工具箱`）：

| CLI 命令族 | 代表子命令 / 参数 | WebUI 对应阶段与操作入口 |
| :--- | :--- | :--- |
| **显式图与画布** | `graph-plan`, `graph-edit-plan`, `graph-reorder-plan`, `graph-impact`, `graph-generate` | **设计（Design）**：节点/连线增删改、算子动态发现、Shift 拖拽重排、检查器「检查上下游」、分栏「源码」实时预览 |
| **模型导入与历史** | `import_model`（前向观测导入）, `variant`, `subgraph_library`, `model_history` | **工作区菜单 / 画布右键**：「导入 PyTorch 模型」、「模型变体」、「子图库」（支持导出/导入卡片）、「模型历史」（版本分叉与同批次对比） |
| **正式交付与回滚** | `graph-delivery-plan`, `graph-delivery-start`, `graph-delivery-status`, `graph-delivery-undo` | **交付（Delivery）**：审核交付、确认交付工程（含受保护契约校验）、展开「撤销最近一次正式交付」两阶段回滚 |
| **数据接入与增强** | `data csv-template`, `data index`, `data preview`, `augment list / add / move / remove` | **数据（Data）**：CSV 列读取与模板生成、图像分类目录索引、批次字段预览、左侧展开 **「有序数据增强流水线」**（`train` / `eval` 切分管理） |
| **优化器与调度器** | `env probe --optimizer-catalog`, `--scheduler-catalog`, `--scheduler-preview` | **数据（Data）** 右侧训练设置动态发现优化器/调度器；**运行（Runs）** 左侧展开 **「学习率调度器曲线预演」** |
| **批次验证与实验** | `graph-draft-probe`（`--capture-input-to`, `--trial-one`, `--diagnostic-updates`, `--eval-split`, `--invariance-check`） | **验证（Checks）**：捕获真实批次、重放输入、单步训练更新；右侧 **「实验」** 卡片（机制剖析、单步对比、留出集门控、Padding 契约反例、实验档案包） |
| **语义标记与监督** | `model mark / marks / unmark`, `model supervise rule list / add / remove`, `model supervise preview` | **验证（Checks）** 右下卡片：**「语义标记与监督规则」**（端口语义绑定、`observe / require / penalty` 规则管理与只读前向预览） |
| **正式训练与恢复** | `train --detach`, `train --resume`, `train --migrate-from --migration-plan` | **运行（Runs）**：新建后台受监督运行（Linux & Windows 原生支持）；检查点操作内含 **「继续训练」** 与 **「跨结构迁移权重 (`--migrate-from`)」** |
| **运行评估与治理** | `evaluate --preview-samples`, `export`, `runs list / show / attach / stop / compare / rename / keep / unkeep / storage / clean` | **运行（Runs）**：实时损失曲线轮询、检查点安全停止 / 强制中断、重命名、星标保留（★）、磁盘占用统计、两阶段产物清理（`Clean`）、评估预测样本预览与推理验证包导出 |
| **RAG 知识与经验** | `ai-newera-knowledge`, `ai-newera-job`, `ai-newera-experience`, `cite_contract` | **决定（Decisions / AI）**：内置开箱本地 NewEra 兼容 RAG 服务、知识源登记与六阶段快照激活、引文绑定契约、跨任务可复用子图检索与经验发布 |
| **外部 Agent / MCP** | `mcp serve`, `mcp codex`, `agent describe / authorize / call / revoke` | **工作区 → 连接 Codex**，以及 **决定（Decisions）→ 外部 Agent 授权**（签发带秒数与检查次数配额的局部授权并复制配置） |
| **环境与工程治理** | `doctor`, `discover`, `env check / devices / libraries / lock / setup`, `env wheelhouse`, `config history / restore`, `component`, `assembly`, `recipe-bundle` | **工作区 → CLI 工程工具箱（CLI Toolbox）**：分设「体检与环境」、「配置历史」、「扩展组件」、「装配与打包」四大页签 |

---

## 二、Windows 原生训练、终端与锁机制说明

### 1. Windows 后台受监督训练（Detached Training Supervisor）
在早期上游构建中，`workspace_api/training.rs` 将后台训练限制为仅 Linux 可用。当前版本在 Windows 原生打通了完整生命周期：
- **防伪进程身份令牌（`win32-<creation_time_100ns>`）**：通过 Win32 `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)` + `GetProcessTimes` 读取内核进程创建时间戳，杜绝 PID 复用导致的误杀或假存活判断；
- **安全检查点优雅停止（Named Event Cooperative Stop）**：`runs stop <id>`（及 WebUI「在检查点停止」）会触发与运行绑定的本地命名事件信号，通知后台监督器与 Python Worker 在当前训练步结束、写完完整性校验通过的 checkpoint 后平滑退出（状态记为 `interrupted`）；
- **强制中断与进程组清理（`--force`）**：需要立即终止卡死算子时，支持一键强制中断并安全回退至最近一个已落盘的完整 checkpoint。

### 2. Windows 终端工作台（ConPTY & Native TUI）
- `m-model-tui` 在 Windows Terminal / PowerShell 下完整支持原生全屏 Rust TUI（含盲文彭罗斯三角欢迎屏、3D/2D 结构视口与交互诊断），当系统未安装 `nvim` 时自动无缝进入原生 TUI，也可通过 `m-model-tui --web` 直接拉起浏览器工作台。

### 3. Windows 跨进程原子替换与文件锁适配
- Rust 侧工作区草稿（`draft.lock`）、运行记录与本地 NewEra 配置锁统一采用 `fs2`（Windows 下映射为 `LockFileEx`）配合 `tempfile::NamedTempFile::persist`（`MoveFileExW(MOVEFILE_REPLACE_EXISTING)`）；
- Python 侧经验写入器（`newera_experience.py`）在 Windows 下自动切换为 `msvcrt.locking(LK_NBLCK)` 非阻塞排他锁，并严格确保在 `os.fsync` 后先关闭临时文件句柄再执行 `Path.replace`，彻底规避 Windows `WinError 32` 句柄占用异常。
