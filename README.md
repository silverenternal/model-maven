# Model-Maven

Model-Maven is an early-stage CLI, terminal workbench, and embedded local WebUI for constructing, diagnosing, and training deep-learning models. The repository contains the [backend & embedded WebUI](model-maven/), [terminal & Neovim interface](model-maven-tui/), and [WebUI frontend source](web/).

- **CLI & Embedded WebUI (`m-model`)**: Hexagonal Rust CLI + Python worker with a single-binary embedded WebUI (`m-model web`, powered by Axum + React Flow / Dagre) bound to `127.0.0.1` with session-token & DNS-rebinding protection. Supports Linux, macOS, and Windows (including detached run supervision and transactional source edits).
- **Terminal Workbench (`m-model-tui`)**: Supports the unified Neovim 0.10+ workspace as well as the native fullscreen Rust TUI (Braille Penrose welcome screen, 3D/2D model graphs, forward mismatch diagnosis, and interactive menus) across Unix PTYs and Windows Terminal / PowerShell / ConPTY (`--native-tui`, or automatic fallback when `nvim` is not on `PATH`), plus `--web` to launch the browser workbench.

The npm distribution provides `m-model` and `m-model-tui`. Python and model-framework environments are managed by the user. See each component's README for setup, capabilities and limitations. Native platform packages are tested for installation and startup; this does not certify all model training or hardware configurations.

Licensed under the MIT license. Third-party dependencies retain their own licenses.
