# LinkStart Worktree 开发规范（强制）

LinkStart 是独立的 Rust Cargo Workspace Git 仓库（主分支 `main`，远端 `origin`），主目录为 `LinkStart/`。主目录长期保持在干净的 `main` 分支，防止多个 AI 并发修改导致冲突或互相覆盖未提交改动。

仅读取、搜索或排查代码时无需建 worktree；**只要准备修改任何文件，必须先完成第 1 步**。

## 绝对禁止

- **严禁直接在主目录 `LinkStart/` 的 `main` 分支修改或提交任何代码。**
- 本仓库已配置 Git `pre-commit` / `pre-merge-commit` hook 拦截对 `main` 的直接提交和 merge commit，**严禁使用 `--no-verify` / `-n` 绕过**。
- **严禁在主目录执行 `git reset --hard`、`git checkout -- .`、`git clean` 等破坏性操作**（主目录可能存有用户或其他 AI 的未提交改动，一律不得清理或覆盖）。
- **严禁把 worktree 创建在 `LinkStart/` 目录内部**（会导致 `cargo check --workspace` / `cargo test`、IDE 索引与文件搜索扫描到副本代码，并污染 `target/`）。
- **提交信息（commit message）必须使用中文**：标题与正文均用中文描述改动内容与目的，可保留必要的代码标识符、crate 名、命令等英文术语，禁止只写英文提交信息。

## 标准开发流程

### 1. 创建 Worktree 与临时分支

`<task>` 使用简短英文标识并带上时间戳或随机后缀（例如 `fix-hotkey-1231`），避免并发 AI 撞名。从主目录执行：

```bash
git worktree add -b ai/<task> ../LinkStart-worktrees/<task> main
```

worktree 落在与 `LinkStart/` 平级的 `../LinkStart-worktrees/<task>`，不在仓库内部。

### 2. 在 Worktree 内开发、验证并提交

所有文件编辑、`cargo check --workspace`、`cargo test -p link-start-core`、`cargo tree -d`、`cargo build --release -p link-start-ui` 及 `git commit` 均在 `../LinkStart-worktrees/<task>` 内完成。提交时 commit message 必须使用中文（如 `修复 Windows 窗口外围双重边框`）。

验证命令与 `.github/workflows/ci.yml` 保持一致：

```bash
cargo tree -d
cargo check --workspace
cargo test -p link-start-core
cargo build --release -p link-start-ui
```

注意：

- `target/`、`.openidea/` 未入库，不会自动复制到 worktree；worktree 首次编译会重新构建，共享 `~/.cargo` 缓存。
- 本机运行数据 `config.json` / `usage.json` 与插件目录位于系统应用支持目录（macOS：`~/Library/Application Support/LinkStart/`），不在仓库内；如需配置请只读参考，**严禁提交真实凭据**。
- 若主目录 `git status --porcelain` 非空，不要触碰这些改动，新任务一律从干净的 `main` 在 worktree 中开始。

### 3. Rebase 对齐最新 main 并安全合回

在 worktree 内 rebase 到最新 `main`（如有冲突，在 worktree 内解决并重跑验证后执行 `git rebase --continue`）：

```bash
git fetch origin
git rebase main
cargo check --workspace && cargo test -p link-start-core
```

回到主目录，先确认处于 `main` 且 `git status --porcelain` 输出为空，再快进合回：

```bash
git branch --show-current     # 必须是 main
git status --porcelain        # 必须为空
git merge --ff-only ai/<task>
```

若 `--ff-only` 失败，说明并发 AI 刚推进了 `main`：回到 worktree 重新执行 `git fetch origin && git rebase main`，重新验证后再试 `--ff-only`。

清理 worktree 和临时分支：

```bash
git worktree remove ../LinkStart-worktrees/<task> && git branch -d ai/<task>
```

## 构建与验证约定（强制）

为避免 AI 在开发迭代中反复执行耗时的 release 构建，统一按以下策略选择命令：

| 场景 | 命令 | 说明 |
|---|---|---|
| 改完代码验证语法/类型 | `cargo check --workspace` | 秒级（增量下），不产出二进制，默认首选 |
| 需要看 warning 质量 | `cargo clippy --workspace` | 仅在检查 lint 问题时使用 |
| 实际运行调试 | `cargo run -p <crate>` | debug 模式，不开启优化 |
| 最终交付 / 性能验证 | `cargo build --release -p <crate>` | 仅在任务收尾、合并回 main 前执行**一次** |

规则：

- **开发迭代过程中严禁反复执行 `cargo build --release`**；release 构建只允许在每个任务收尾时执行一次（与 CI 验证对齐）。
- 优先用 `cargo check` 验证改动，能不跑 `cargo run` 就不跑；需要真实运行验证时才用 debug 模式运行。
- 尽量避免在任务中途修改 `Cargo.toml` 依赖版本（会触发全量重编）；如必须修改，一次性完成所有依赖调整后再继续开发。
- 排查增量编译异常变慢时，先检查是否误改了 workspace 级配置（`Cargo.toml`、`rust-toolchain` 等），而不是盲目清空 `target/`。

## Git Hook 拦截说明

本仓库的本地 `.git/hooks/pre-commit` 与 `.git/hooks/pre-merge-commit` 负责强制拦截：

- `pre-commit`：当前分支为 `main` 时拒绝任何提交（包括 merge commit）。
- `pre-merge-commit`：当前分支为 `main` 时拒绝产生 merge commit；`git merge --ff-only` 快进合回不产生提交，因此不受影响。

hooks 不纳入版本控制，新克隆可重新安装：

```bash
cp githooks/pre-commit githooks/pre-merge-commit .git/hooks/
chmod +x .git/hooks/pre-commit .git/hooks/pre-merge-commit
```
