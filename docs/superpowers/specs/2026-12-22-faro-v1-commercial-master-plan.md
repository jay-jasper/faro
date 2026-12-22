# Faro v0.6.0 → v1.0.0 GA 商业完整版总体实施方案

> **基线状态（2026-12-22，`v0.6.0` / commit `c351ae5`）**：
> Faro 已完全脱离 Rust 宿主依赖，拥有 100% 纯 Faro 自举的 `faroc 0.6.0`（三阶段自举不动点 `bootstrap/faroc.c`）、零第三方依赖 ISO C11 运行时 `runtime/faro_rt.{h,c}`、19 个零泄漏标准库包（71 项 `@test`）、30 项编译器自测、Z3 Tier 3 验证、`faroc lsp`/`faroc mcp`/`faroc doc`、Zed & VS Code 插件及多线程 HTTP+JWT+KV 实战样板。

本文档是面向 **Faro v1.0.0 商业正式版（GA）** 的一次性完整工程规划，按 **6 个里程碑（M1–M6）** 自底向上闭环推进，覆盖语言语义、运行时、后端、形式化验证、标准库、IDE/工具链与生产交付的全部缺口。

---

## 总体架构与里程碑总览

```mermaid
flowchart LR
    M1["M1 (v0.7.0)\n语言语义与安全闭环\n静态类型/能力/借用检查\n模块命名空间隔离"]
    M2["M2 (v0.7.5)\n运行时与系统补全\nO(1) Fs.append / DNS\nTCP超时 / 信号 / Chan<T>"]
    M3["M3 (v0.8.0)\n后端与验证升级\nFBIP借用优化 / 纯Faro Wasm\n裸机全迁入 / Z3 elide / bench"]
    M4["M4 (v0.8.5)\n企业级标准库 (24包)\nstd/sql / std/compress\nChaCha20+PBKDF2 / HTTP全栈\n集合高阶函数"]
    M5["M5 (v0.9.0)\nIDE 与工程工具链\nLSP引用/重命名/大纲/QuickFix\nVS Code升级 / faro.lock / fix"]
    M6["M6 (v1.0.0 GA)\n生产样板与发布\n全栈商业服务 / 性能基准\ninstall.sh / 文档完备"]

    M1 --> M2 --> M3 --> M4 --> M5 --> M6
```

---

## M1（v0.7.0）：编译器前端语义与安全闭环（`compiler/faroc`）

**核心目标**：消除“靠底层 C 编译器兜底报错”的现象，让 `faroc` 自身在编译期精准拦截所有常见语义错误，并支持大型多包工程的符号隔离。

1. **完整静态类型检查器（`compiler/faroc/src/checker.faro`）**
   - 局部变量/参数/字段类型推导与表达式类型检查：拦截赋值类型不匹配（`E_TYPE_MISMATCH`）、函数实参个数/类型不匹配（`E_ARG_MISMATCH`）、返回值类型不匹配（`E_RET_MISMATCH`）。
   - 未定义标识符/函数/字段/枚举变体检查（`E_UNDEFINED_IDENT` / `E_UNKNOWN_FIELD` / `E_UNKNOWN_VARIANT`），附精确 0-based `line`/`col`。
   - 不可变绑定赋值拦截（`let x = 1; x = 2` → `E_IMMUTABLE_ASSIGN`）。
2. **显式能力传播与纯度校验**
   - 在 `checker.faro` 中校验函数体调用另一函数或内建能力（`Fs`/`Net`/`Clock`/`Rand`/`Io`/`Process`/`Env`/`Alloc`）时，调用方必须声明对应 `uses [...]`（`@test` 与 `main` 享有托管默认能力），否则报 `E_MISSING_CAP`（附精准行号与缺失能力名）。
3. **`match` 穷尽性检查 & 嵌套泛型容器**
   - 对 `enum` / `Option` / `Result` 的 `match` 检查是否遗漏分支（无 `_` 通配符时报错 `E_NON_EXHAUSTIVE_MATCH`）。
   - 支持嵌套泛型容器：`Vec<Option<T>>`、`Vec<Vec<T>>`、`Map<String, Vec<T>>` 与 `Map<i64, String>` / `Map<i64, i64>`。
4. **模块命名空间与可见性隔离**
   - 为多包工程引入包级前缀隔离或 `pub` 可见性校验（防止跨包调用非 `pub` 符号、防止不同依赖包内的私有辅助函数命名冲突）。

**验收门禁**：新增 15+ 正/负向语义检查 `@test`；全库 19 个 `std/*` 包与 `compiler/faroc` 自身全部通过严格类型+能力检查；3 阶段自举不动点 `diff` 为空，0 泄漏。

---

## M2（v0.7.5）：商业级 C11 运行时与系统原语（`runtime/`）

**核心目标**：补齐真实生产服务（高并发网络、持久化日志、优雅停机、域名访问）必需的零第三方依赖 POSIX 原语。

1. **文件与环境原语**
   - `Fs.append(path, content) -> Result<(), IoErr>`：真正 `O_APPEND` 追加写入（将 `std/kv` 写入复杂度从 O(N) 降为 **O(1)**！）。
   - `Fs.file_size(path) -> Result<i64, IoErr>`、`Fs.rename(src, dst) -> Result<(), IoErr>`（原子替换，用于 `std/kv` 崩溃安全压缩！）。
   - `Env.current_dir() -> Result<String, IoErr>`、`Env.set_var(k, v)`。
2. **生产级网络原语（`Net`）**
   - **DNS 域名解析**：`faro_net_tcp_connect` 升级为 `getaddrinfo`（兼容 IPv4/IPv6 与域名如 `localhost`/`example.com`），不再局限 `inet_pton`。
   - **TCP 读写超时**：`Net.tcp_set_timeout_ms(fd, ms)`（`SO_RCVTIMEO`/`SO_SNDTIMEO`），防止慢连接永久阻塞服务线程。
3. **优雅停机与通用并发通道**
   - **信号捕获**：`Process.install_sigint_handler()` + `Process.should_exit() -> bool`（基于 `volatile sig_atomic_t`，服务收到 `Ctrl-C`/`SIGTERM` 后完成在途请求再安全退出）。
   - **泛型/字符串通道**：新增 `ChanStr`（`FaroChanStr`，支持在 OS `pthread` 间零拷贝安全传递 `FaroStr` + 自动 `faro_str_mark_mt`）。

**验收门禁**：`cc -std=c11 -Wall -Wextra -Werror -Wpedantic -pthread -c runtime/faro_rt.c -o /dev/null` 零警告；`std/kv` 切换为 `Fs.append` + `Fs.rename` 原子压缩；新增超时、DNS 与 `ChanStr` 多线程测试且 `faro_rt_live_allocs() == 0`。

---

## M3（v0.8.0）：后端优化、原生 Wasm、裸机完备化与验证/基准

**核心目标**：提升生成代码性能、恢复纯 Faro 原生 Wasm 后端与裸机完整能力，并补齐性能微基准与 Z3 契约消除。

1. **Perceus RC 优化（减少冗余 dup/drop）**
   - 在 `codegen.faro` 中对只读借用参数（如 `s: str`、只读函数调用实参）与 `return local_var` 路径实行**零 `dup` 移动传递**，消除不必要引用计数增减。
2. **纯 Faro 原生 WebAssembly 1.0 后端（`compiler/faroc/src/wasm.faro`）**
   - 用纯 Faro 直接从 `Program` 发射 raw `.wasm` 二进制（`faroc build --emit=wasm -o out.wasm file.faro`，零外部 `wasm-ld` 依赖），支持 `i32`/`i64`/`f32`/`f64`/控制流/递归/调用，通过 `node` `WebAssembly.instantiate` 实测验证。
3. **裸机 `--freestanding` 完整能力迁入 `faroc`**
   - 支持 `Mmio<T>`、`Volatile<U>`、`@repr(C)`、`@section("...")`、`@panic_handler`，使 `examples/baremetal_qemu_arm64/uart_demo.faro` 直接由纯 Faro `faroc emit-c --freestanding` 编译通过零 libc 检查。
4. **Tier 3 Z3 扩展 + `--verify-elide` + `faroc bench` + `faroc test --filter`**
   - `faroc build --verify-elide`：对被 Z3 `PROVED` 的函数自动消除运行时 `require`/`ensure` 分支，实现零开销形式化安全。
   - 新增 `@bench` 属性与 `faroc bench <dir>`：自动预热、计时并输出 `ns/op` 与 `ops/sec`。
   - 为 `faroc test` 增加 `--filter <substr>` 与 `--json` 输出。

**验收门禁**：`make test-wasm`（`node` 实测 `.wasm`）、`make test-baremetal`（`uart_demo.faro` 零 libc 编译）、`faroc bench std/core`、`faroc build --verify-elide` 全绿通过。

---

## M4（v0.8.5）：企业级标准库完备化（19 → 24 个包）

**核心目标**：补齐商业后端、数据处理与安全开发最核心的最后 5 块标准库拼图。

1. **`std/collections` 高阶函数扩展**（充分利用 `v0.6.0` 捕获闭包）
   - `vec_map_i64`、`vec_filter_i64`、`vec_fold_i64`、`vec_any_i64`、`vec_all_i64`、`vec_map_str`、`vec_filter_str`。
2. **`std/crypto` 安全增强**（100% 纯 Faro，零第三方依赖）
   - **PBKDF2-HMAC-SHA256**（RFC 2898 / RFC 6070 向量校验，用于用户密码安全存储）。
   - **ChaCha20-Poly1305 AEAD**（RFC 8439 认证加密与解密，保护敏感落盘/传输数据）。
   - **CRC32（IEEE 802.3）**（高速帧校验）。
3. **`std/compress`**（100% 纯 Faro）
   - **LZ77 / RLE 流式压缩解压** + **Adler-32 / CRC32** 完整性校验，支持日志/KV 快照压缩。
4. **`std/http` 生产级增强**
   - 支持 `http_post` / `http_put` / `http_delete` / 自定义请求头客户端。
   - HTTP 服务端增强：路由表注册、CORS 响应头辅助、静态文件读取响应、状态码全覆盖。
5. **`std/sql`**（可选系统 `libsqlite3` 极薄桥接，或纯 Faro 关系表查询层）
   - 方案 A（推荐零依赖纯 Faro）：基于 `std/kv` + `std/json` 构建 **`std/db` 轻量嵌入式文档/索引库**（支持集合、主键、二级索引、条件过滤、事务回滚与磁盘持久化，**100% 零外部库依赖**，任何平台直接编！）。
   - 方案 B（可选 C 链接）：`examples/sqlite_bridge/` 演示如何通过 `faroc` C ABI 无缝链接系统 `libsqlite3`。

**验收门禁**：标准库扩至 **21+ 个零依赖纯 Faro 包**，全部 `@test`（预计 100+ 项）在严格 C11 下零警告、0 泄漏通过；重新用 `faroc doc` 生成完整 `docs/std-api.md`。

---

## M5（v0.9.0）：商业级 IDE 与工程工具链

**核心目标**：让 VS Code 与 Zed 的日常开发体验达到 Go / Rust 级顺手程度。

1. **`faroc lsp` 完整协议补齐**（VS Code + Zed 双端同步生效）
   - `textDocument/documentSymbol`：LSP 驱动的符号大纲（彻底解决借用文法在 `uses`/`contract` 处大纲缺失的问题！）。
   - `textDocument/references`：跨包查找所有引用位置。
   - `textDocument/rename`：跨文件安全重命名。
   - `textDocument/codeAction`：一键 QuickFix（缺失 `uses [Cap]` 自动插入、格式修复）。
2. **VS Code 扩展全面升级（`editors/vscode-faro/`）**
   - 补齐 `completion`、`hover`、`definition`、`formatting`、`documentSymbol`、`inlayHint`、`codeAction` 桥接。
   - 内置右键/命令面板一键运行 `Faro: Run File` / `Faro: Test Package` / `Faro: Verify (Z3)`，并附 `.vsix` 打包脚本。
3. **工程化 CLI 增强**
   - `faroc check --json`：输出完整结构化 JSON 诊断数组（含 `file`、`line`、`col`、`code`、`message`）。
   - `faro.lock` 确定性包锁文件与 `faroc fmt <dir>` 目录递归格式化。

**验收门禁**：`make test-lsp` 覆盖全部 9 项 LSP 能力（diagnostics / completion / inlayHint / hover / definition / formatting / documentSymbol / references / codeAction），0 泄漏。

---

## M6（v1.0.0 GA）：生产全栈样板、性能基准与正式发布

**核心目标**：用真实商业级系统验证全部特性协同工作，交付可直接推广使用的 `v1.0.0` 正式版。

1. **全栈商业微服务样板（`examples/production_service/`）**
   - 集齐：`std/http`（GET/POST/DELETE 路由 + JSON 响应）+ `std/jwt`（Bearer 鉴权）+ `std/crypto`（PBKDF2 密码哈希 + ChaCha20 加密）+ `std/db`/`std/kv`（O(1) WAL 持久化 + 原子压缩）+ `std/log`（结构化 JSON 日志）+ `std/time`（ISO-8601）+ `Task.spawn_parallel` 多线程并发 + `SIGINT` 优雅退出 + `faroc verify` Z3 核心不变量证明！
2. **性能基准报告（`docs/benchmarks/v1_perf_report.md`）**
   - 使用 `faroc bench` 实测并记录：编译耗时、SHA-256 吞吐、Thompson NFA 正则吞吐、WAL KV 读写 QPS、Perceus RC 零泄漏内存峰值。
3. **一键安装与完整文档**
   - 根目录 `scripts/install.sh`（支持 `curl ... | sh` 零 Rust 一键编译安装 `faroc` + `runtime/` + `std/`）。
   - 完整 `docs/guide.md`、`docs/std-api.md`、`CHANGELOG.md`、`README.md`，最终冻结 `bootstrap/faroc.c` 并发布 **`v1.0.0`**！

---

## 执行纪律（全程严格遵守）

- **零 Rust 宿主依赖**：全链路仅依赖 ISO C11 编译器（`cc`）与 OS POSIX 标准库（验证阶段可选 `z3` / `node`）。
- **三阶段自举不动点门禁**：每个涉及 `compiler/faroc` 的里程碑完成后，必须通过 `faroc1 → faroc2.c → faroc2 → faroc3.c` 且 `diff -u faroc2.c faroc3.c` 字节级为空，再更新 `bootstrap/faroc.c`。
- **零泄漏铁律**：所有编译器测试、标准库测试、LSP/MCP 烟雾测试与示例测试必须开启 `--check-leaks` 并满足 `faro_rt_live_allocs() == 0`。
- **构建产物清理**：每个里程碑验收推送后自动执行 `make clean`，保持磁盘与工作区干净。
