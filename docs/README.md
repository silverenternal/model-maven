# Model-Maven 实战与架构手册（v0.2.0-alpha.2）

本目录收录了面向 **Model-Maven `v0.2.0-alpha.2`** 本地 Web 工作台（`m-model web`）、终端工作台（`m-model-tui`）与原生 CLI 的四份核心中文实战与架构参考文档。所有教程均支持在 Windows / macOS / Linux 下配合工作台内置的 **「一键体验沙盒（Demo Playground）」** 零配置开箱实操。

## 快速上手（30 秒进入全功能沙盒）

```powershell
# 1. 启动单二进制内嵌 Web 工作台（自动拉起本机 NewEra 兼容 RAG 检索服务）
m-model web --project path/to/your-project

# 2. 在浏览器顶部「工作区 (Workspace) → 一键体验沙盒 (Demo Playground)」点击「生成体验沙盒与语料」
#    自动生成：
#    - playground/tabular_demo.csv（64 行带掩码与切分标签的示例数据）
#    - playground/legacy_mlp.py（可直接测试任意 PyTorch 模型前向导入的模块）
#    - playground/knowledge/*.md（自动同步至本地 RAG 快照的领域契约与实验规范）
#    - （可选）直接载入「从算子开始」的四层分类图草稿
```

## 文档目录

1. [**01 · 从算子开始的空白画布全流程实战**](./01-operator-first-canvas-guide.md)
   - 不依赖预设脚手架，直接从 `input / call / add / concat / output` 构件搭图、运行时算子签名发现、形状与类型契约（`graph_contracts`）、上下游影响分析、子图库复用，到两阶段正式源码交付与一键撤销。
2. [**02 · RAG 知识库、证据链核验与跨任务子图经验闭环**](./02-rag-knowledge-and-experience-guide.md)
   - 内置轻量级本机 NewEra 兼容回环引擎原理、外部 `MODEL_MAVEN_NEWERA_CONFIG` 透传机制、知识源导入与六阶段快照激活、将引文绑定到 `masked_padding` 保护契约，以及跨任务可复用子图经验发布与迁移。
3. [**03 · v0.2.0-alpha.2 重磅隐藏新特性体验手册**](./03-whats-new-alpha2-hidden-gems.md)
   - 可证伪受控实验台（单步更新、多层梯度与激活机制追踪、独立留出集晋级门控、Padding 扰动不变性）、任意已有 PyTorch 模型前向观测导入与对齐校验、Codex MCP 细粒度任务预算授权、LR 调度器曲线预演与 RL Gymnasium 轨迹验证。
4. [**04 · CLI ↔ WebUI 全量能力对照与 Windows 原生训练架构说明**](./04-cli-webui-parity-reference.md)
   - 完整映射 `m-model` 全部子命令在官方六阶段工作台（`设计 / 数据 / 验证 / 运行 / 交付 / 决定` + `CLI 工程工具箱`）中的入口位置，并详解 Windows 后台受监督训练（Job / 命名事件优雅停止 / 创建时间防伪令牌）与跨平台文件锁设计。

## 关联协议与底层文档

- [CLI 任务导向指南](../model-maven/docs/cli-guide.md)
- [Agent API 与 MCP 授权契约 v1](../model-maven/docs/contracts/agent-api-v1.md)
- [显式图拓扑规划契约 v1](../model-maven/docs/contracts/graph-topology-plan-v1.md)
