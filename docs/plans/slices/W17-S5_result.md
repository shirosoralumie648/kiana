# W17-S5 结果报告

已完成 `kiana-resources` 的 RES-01、RES-02、RES-03、RES-05 和 RES-06，新增安全与行为回归全部通过。四条指定命令均已运行。格式、严格 Clippy、架构棘轮和序列化检查通过。全量 Nextest 在固定终端能力后通过 618 项，两个现有故障报告上传用例仍被沙箱的回环套接字限制阻断，全量通过的验收条件尚未达到。

## 实现与回归覆盖

| 项目 | 实现 | 已通过的回归覆盖 |
| --- | --- | --- |
| RES-01 包管理 | npm、pnpm、Bun 的直接安装和 Git 包依赖安装默认追加 `--ignore-scripts`，移除 pnpm 的 `--config.strict-dep-builds=false`。宿主可通过 `with_lifecycle_scripts(true)` 显式允许脚本。校验 npm 包名和托管安装根，并核对现有路径祖先的规范路径。Git 拒绝危险 ref，clone、fetch、checkout 使用参数分隔符，统一关闭终端提示、hooks 和 fsmonitor。查询与修改子进程默认分别限时 10 秒和 300 秒，可通过 `with_command_timeout` 覆盖。子进程启用 `kill_on_drop(true)`。 | 三种包管理器的两条安装入口、显式放行、非法包名和 Git ref 在启动子进程前拒绝、托管路径软链越界、Git 实际参数与环境、子进程超时。 |
| RES-01 包根与完整性 | Manifest 路径和扩展入口按规范路径校验包根，glob 在读取目录前也校验边界。`with_integrity_verification(true)` 为托管 npm/Git 包启用 SHA-256 记录和加载前比对。临时 Git 包刷新后再次校验。比对失败记录警告并跳过该包。 | `../../etc/passwd` 形态的临时夹具、越界文件与目录软链、相对和绝对 glob、二进制内容改动、文件重命名和 Git 运维文件变动。 |
| RES-02 指令导入 | Project 来源限于项目根、`cwd` 与允许的附加目录，明确排除 `agent_dir` 和托管指令的父目录。User 或 Managed 内容进入工作区后，后续导入按项目权限检查。所有来源逐级检查凭据拒绝列表与 `excludes`，并检查软链接解析后的路径。工作区配置及其 Profile 继承无法授予 Managed 来源权限。读盘使用 `File::take`，单文件上限 4 MiB，并拒绝含 NUL 的内容和不受支持的扩展名。最终 XML 始终保护路径属性，并大小写不敏感地中和两组项目区块的起始和结束定界符。 | `auth.json`、`mcp-auth.json`、`.env`、`.env.*`、密钥和 `sessions/`，多级排除规则、来源降权、托管配置来源、二进制及超限输入、混合大小写 XML、显式 `Off` 时的最终渲染。 |
| RES-03 递归扫描 | Skill、Package 文件和技能目录的递归扫描共用规范目录已访问集合，目录深度上限为 32。扫描遇到循环、重复目标或超深目录时跳过并记录 `Warning`。Skill 诊断随加载结果返回，Package 诊断经结构化日志输出。 | 自环、互环、重复目录目标、深度边界，以及异常条目存在时继续加载合法资源。 |
| RES-05 Skill 参数 | 模型调用和用户调用共用单遍替换器，支持 `$1`、`${1}`、`$name`、`${name}` 和 `$ARGUMENTS`。复用引号分词，保留无参数声明时的原始自由文本，替换结果整体做 XML 转义。`SkillTool::invoke_user` 可取得展开正文与激活结果。 | 参数值中的 `$2`、`${name}` 和 `$ARGUMENTS` 保持字面值，多词引号参数和空参数维持分组，未知占位符原样保留。 |
| RES-06 系统提示 | 保留 `SystemPromptSections` 的有序映射接口，通过 `CacheTier::for_section` 查询缓存层级。段序为 `preamble`、`docs`、`tools`、`rules`、`DYNAMIC_BOUNDARY`，随后是项目上下文、技能、`cwd`、Git 状态、记忆和规划等动态段。内置文档的安装绝对路径移入边界后的 `docs_paths`。 | 默认段序、缓存层级、动态内容变化时静态前缀保持一致、文档路径位置、段落增量更新及强制提示兼容性。 |

Git 分支或提交参数置于 `checkout` 的 `--` 之前，避免进入路径参数区。npm 包名校验保留了合法作用域包的命名规则。 [Git checkout 文档](https://git-scm.com/docs/git-checkout.html) · [npm 包名文档](https://docs.npmjs.com/files/package.json/)

完整性功能默认关闭。启用后，摘要以原子私有写入保存在 `agent_dir/package-integrity/`。校验覆盖排序后的相对路径、条目类型、文件字节、Unix 可执行位和软链目标文本，Git 的根 `.git` 运维元数据除外。无记录的旧包仍可加载，可用 `record_managed_package_integrity` 登记已审阅的包。此摘要用于发现与既有快照不符的变化，独立的发布者签名和摘要存储防篡改属于不同的信任保证。

## 验收命令与退出码

```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-resources -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-resources --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-resources --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

| 命令 | 退出码 | 最终结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-resources -- --check` | `0` | 通过。 |
| `cargo clippy -p kiana-resources --all-targets -- -D warnings` | `0` | 通过，零告警。已有测试中的 JSON 文本序列化调用迁移到 `kiana-json`，保留原断言。 |
| `cargo nextest run -p kiana-resources --test-threads 4` | `100` | 原始环境运行 620 项，615 项通过、5 项失败、0 项跳过。固定终端能力后全量复跑，618 项通过、2 项失败、0 项跳过，退出码仍为 `100`。 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | `0` | 两项检查均通过，共扫描 2010 个 Rust 源文件。 |

验收环境为 Linux x86_64、Rust 1.99.1 和 cargo-nextest 0.9.151。原始环境继承 `NO_COLOR=1` 与 `TERM=dumb`，使三个主题测试收到纯文本。复跑前执行 `unset NO_COLOR` 和 `export TERM=xterm-256color`，主题定向用例 5 项全部通过，随后全量复跑中也全部通过。

剩余两个失败发生在现有上传测试创建本地监听器时。独立探针同样返回 `EPERM`（errno 1），测试尚未进入 HTTP 响应断言。

- `bug_report::upload_failure_detail_uses_js_truthiness_and_string_conversion`
- `bug_report::upload_success_requires_ok_true_and_a_string_id`

保持相同终端设置，仅按上述两个测试的名称过滤后，补充 Nextest 运行退出码为 `0`。618 项通过，2 项因过滤跳过。

回归范围为本机 Linux 上的资源层和本地测试夹具。Windows 的子进程启动、真实远程包安装和提供商侧缓存命中率本轮未实测。

仓库内的本次变更限于 `crates/kiana-resources/**` 与本报告。`git diff --check` 通过。根 `Cargo.toml`、`Cargo.lock` 和 `crates/kiana-resources/Cargo.toml` 的前后 SHA-256 一致，仓库的 Git 索引、提交和引用未执行写操作。
