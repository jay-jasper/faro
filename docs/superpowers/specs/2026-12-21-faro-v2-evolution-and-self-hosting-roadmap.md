# Faro v1 → v2 长期演进与自实现编译器（Self-Hosting）路线图

> **基线状态（2026-12-21，commit `defb8cf`）**：Faro v1 路线（SP1–SP5）及工具链扩展（SP6–SP7）已全部落地——12 个零第三方依赖 Rust crate、510 项 Rust 测试 + 110 项 Python 测试、托管 Perceus/FBIP C11 运行时 + 零 libc Freestanding C11 后端、结构化并发（`kqueue`/`epoll` + `pthread`）、Tier 1/2/3（Z3）三档验证、`faro fmt`、`faro mcp` 与 `faro.toml` 多包路径依赖均已闭环。

---

## 1. 总体演进策略（三阶段、门禁驱动）

自实现编译器（Self-Hosting）不是“把 Rust 代码机械翻译成 Faro”，而是对语言表达力、性能模型、标准库完备度与编译器确定性的终极压力测试（Dogfooding）。为了避免在语言尚不稳定时过早陷入自举维护泥潭，长期演进分为三个阶段：

```mermaid
flowchart LR
    V1["v1.0-alpha\n(当前 Rust 宿主编译器\n+ C11 托管/裸机后端)"]
    PA["Phase A (v1.1)\n实证门禁 + 语言冻结\n+ 自举前置能力(Fs/Env/Process/模块)"]
    PB["Phase B (v1.5)\n增量查询引擎 + 原生后端\n(Cranelift / LLVM / Wasm)\n+ Tier 3 扩展 + std.ui 桥接"]
    PC["Phase C (v2.0)\n自实现编译器 faroc\n(分阶段差分替换 → 3 阶段自举不动点)"]

    V1 --> PA --> PB --> PC
    PA -. "可直接并行启动\nStage-0 原型" .-> PC
```

> **关键架构红利**：因为 Faro v1 已经拥有**零第三方依赖、确定性输出的 ISO C11 后端**，自举完成后的终极形态可以保留一份极简 C11 种子（`bootstrap/faroc.c`）——未来任何只有 `cc` 的机器都可以在**不依赖 Rust 工具链**的情况下从零引导出完整的原生 `faroc`！

---

## 2. Phase A（v1.1）：实证闭环与自举前置补齐

在编写自举编译器之前，必须先补齐“用 Faro 写一个真实编译器”所必需的最小标准库与语言能力，并用真实 LLM 数据冻结 **Faro Core v1.0** 规范。

### A1. Phase 0a / 0b 真实 LLM 实证与语言规范冻结
- 运行 `tools/phase0a/eval_runner.py` 与 `tools/phase0b/eval_runner.py --lang both`（2–3 个主流模型 × 每题 ≥ 5 次采样）以及 §12.3 人类审计缺陷植入实验。
- 按门禁规则回溯修订出现频率超过 3 次的错误码与高频变通写法。
- 冻结 **Core v1.0** 文法与核心语义（`spec/grammar/faro.ebnf` + 语义基线），此后只做向后兼容扩展。

### A2. 编译器级标准库能力（`Fs`、`Env`、`Process`、`Io`）
当前 `faro-c11` 运行时已有 `FaroStr`、`FaroVec`、`FaroMap`、`FaroStore`、`FaroReactor` 与 `FaroTaskScope`，但编写自举编译器还缺少 4 个托管标准库能力（均以显式 `cap` 建模，保持裸机零侵入）：
- `cap Fs`: `read_to_string`, `write`, `exists`, `is_dir`, `read_dir`, `create_dir_all`, `remove_file`
- `cap Env`: `args`, `var`, `current_dir`, `temp_dir`
- `cap Process`: `exec(program, args, cwd)` -> `ProcessOutput { code, stdout, stderr }`（用于调用 `cc`、`ar`、`z3`）
- `cap Io`: `stdout_write`, `stderr_write`, `stdin_read_line`（支撑 `faro mcp` 与 CLI 输出）

### A3. 编译器级容器与模块系统增强
- **容器与字符串原语**：`StringBuilder`（或 `String.push_str` / `push_char` 避免 O(n²) 拼接）、`Map` 确定性有序遍历（或 `BTreeMap` 保证生成 C11 源码 100% 确定性——这是 3 阶段自举字节级不动点的必要条件！）、`Vec.sort_by`、`Vec.extend`、`str.chars()`。
- **跨包命名空间与模块导入**：完善 `use pkg.mod.{A, B}` 显式导入与跨文件符号隔离（§13.2），使自举编译器能清晰拆分为 `faro_diag`、`faro_syntax`、`faro_types`、`faro_check`、`faro_mir`、`faro_c11` 多个 `faro.toml` 包。
- **泛型与派生实用边界**（§13.1）：仅按需引入关联类型与基础 `comptime` 结构遍历（避免引入宏）。

---

## 3. Phase B（v1.5）：增量查询引擎、高性能后端与生态扩展

Phase B 与 Phase C 可按优先级交错或并行推进：

### B1. 增量查询编译引擎（毫秒级 LSP / MCP）
- 引入类似 Salsa 的细粒度查询缓存（文件级 parse → 顶层签名摘要 → 函数体并行类型/借用/能力检查），确保 10 万行工程下的 `faro check` 与 `faro mcp` `speculative_check` 保持亚 50ms 响应。
- 增加 `faro lsp`（复用 `faro-check`、`faro-audit`、`faro-fmt` 与 `faro-mcp` 查询引擎）。

### B2. 多后端演进
- **C11 后端（持续作为基准与裸机/自举后端）**：补充链接段/中断向量表支持、完善 `faro_rt_freestanding.h` 在 ARM64/RISC-V QEMU 上的真机镜像冒烟测试。
- **Cranelift 开发后端**：承担 `faro test` / `faro run` 的毫秒级本地代码生成，消除调试期调用 `cc` 的等待时间。
- **LLVM 发布后端**：承担 `-O2/-O3` 与 SIMD/LTO 极致性能优化。
- **原生 Wasm32 / WASI Component 后端**：摆脱外部 `clang --target=wasm32` / `wasm-ld` 依赖，原生产出 Wasm 模块。

### B3. Tier 3 形式化验证扩展 & `std.ui` 原生桥接
- **Tier 3**：支持 `inout` 数组/切片原地修改（排序、环形队列、二分原地操作）、`Map`/`Store` 理论公理、幽灵状态（Ghost State）以及分配器/锁的不变量证明（§13.5）。
- **`std.ui` 原生桥接**：通过 C ABI 桥接成熟文本排版（CoreText/HarfBuzz）、无障碍树与 GPU 绘制（Metal/Vulkan/WebGPU），将现有 `Signal<T>` + `View` 响应式状态模型落到真实桌面/移动端窗口。

---

## 4. Phase C（v2.0）：自实现编译器（Self-Hosting `faroc` in Faro）

### C1. 架构设计：用 Faro 自己的强项写 `faroc`
自举编译器 `selfhost/` 组织为一个多包 `faro.toml` 工作区，全面 Dogfood Faro 核心特性：
- **AST / 类型 / MIR 竞技场**：使用 Faro 原生 `Store<Node>` + `Handle<Node>` 表达语法树、类型表与基本块图（零生命周期标注、无悬空引用、O(1) 访问）。
- **零分配词法与切片视图**：词法器与诊断切片使用 `view struct` + `Slice<u8>`，不声明 `Alloc` 即可零拷贝扫描源码。
- **确定性输出**：全流程仅使用确定性有序集合（`Vec` + 有序 `BTreeMap`），禁用非确定性哈希迭代顺序，确保相同输入永远生成**逐字节完全一致**的 C11 代码。
- **自验证编译器（Contract-Verified Compiler）**：对编译器自身关键不变量编写 `contract` 与 `@verify` Z3 证明（如 token span 单调性、Perceus RC 计数守恒、符号表唯一性、拓扑排序无环性），让 `faroc` 成为自带形式化契约的自举编译器。

### C2. 六步增量迁徙与差分验证（每步皆可独立交付）

绝不“一次性重写全部”，而是按 crate 顺序逐个用 Faro 实现，并与 Rust 参考实现做全语料差分比对：

| 里程碑 | 自举模块（`selfhost/`） | 验收标准（与 Rust `faroc0` 差分） |
| --- | --- | --- |
| **M1** | `faro_diag` + `faro_fmt` | 原生编译出的 Faro 版 `faro fmt` 对全库 90 个 `.faro` 文件输出与 Rust 版 **100% 逐字节一致**，且 `faro_rt_live_allocs() == 0` |
| **M2** | `faro_syntax`（词法 + LL(1) 解析 + 补丁） | 解析全库有效/无效语料，诊断码、Span、补丁与 AST 摘要与 Rust 版 100% 一致 |
| **M3** | `faro_types` + `faro_check` | 全套类型、视图、独占性、`unique` 线性、能力、错误集合测试与 Phase 0a/0b 语料 100% 诊断一致 |
| **M4** | `faro_audit` + `faro_mcp` + `faro_pkg` | `faro audit` 输出、MCP 6 工具 JSON 协议与 `faro.toml` 解析与 Rust 版 100% 一致 |
| **M5** | `faro_mir` + `faro_c11` + `faro_cli` | `faroc1`（由 Rust `faroc0` 编译出）能够独立编译自身源码 `selfhost/` 生成 `faroc2` |
| **M6** | `faro_verify`（Tier 2 + Tier 3 Z3） | 完整自举版 `faroc` 接管全部 CLI 子命令（`init`/`check`/`audit`/`mcp`/`run`/`test`/`build`/`fmt`/`spec`） |

### C3. 三阶段自举不动点门禁（Bootstrap Fixed-Point Gate）

自举完成的唯一客观标准是经典的 **3-Stage Bootstrap 不动点验证**：

```mermaid
flowchart LR
    S0["Stage 0: faroc0\n(Rust 宿主编译器)"] -->|"编译 selfhost/"| C1["faroc1.c → cc → faroc1"]
    C1 -->|"faroc1 编译 selfhost/"| C2["faroc2.c → cc → faroc2"]
    C2 -->|"faroc2 编译 selfhost/"| C3["faroc3.c → cc → faroc3"]
    C2 --- EQ{"sha256(faroc2.c)\n==\nsha256(faroc3.c)?"}
    C3 --- EQ
    EQ -->|"相等 + 全套测试 0 泄漏"| DONE["v2.0 自举完成!\n保留 bootstrap/faroc.c 种子"]
```

1. **确定性不动点**：`sha256(faroc2.c) == sha256(faroc3.c)`（字节级完全一致，证明编译器无未初始化内存、无哈希顺序抖动、无宿主编译器偏差）。
2. **全量回归通过**：用 `faroc2` 编译并运行全部规范示例（`01`–`09`）、Phase 0a/0b 语料、切入点 A（C ABI 静态库宿主嵌入）与切入点 B（裸机 Freestanding UART + `Atomic` ISR）。
3. **编译器自身零泄漏**：`faroc2` 编译自身全工程结束时 `faro_rt_live_allocs() == 0`。
4. **种子化与切换**：将通过不动点校验的 `faroc2.c` 冻结为 `bootstrap/faroc.c`（纯 ISO C11 单/多文件种子），Rust 版 `crates/` 归档为历史引导标签；此后 CI 直接验证 `cc bootstrap/faroc.c → faroc_boot → faroc_next` 持续守卫自举健康度。

---

## 5. 推荐启动顺序（最小第一步）

如果准备启动下一阶段的实际开发，建议按以下顺序切入：
1. **SP8 Plan 1（Phase A2）**：为 `faro-c11` 运行时与 prelude 补齐托管 `Fs`、`Env`、`Process`、`Io` 能力 + `StringBuilder` / 有序 `BTreeMap`（直接解锁用 Faro 写 CLI 工具）。
2. **SP8 Plan 2（Phase C-M1）**：用 Faro 编写第一个自举模块 `selfhost/faro_fmt` 并编译为原生 C11 二进制，对全仓库 90 个 `.faro` 文件执行 Rust vs Faro 差分一致性测试与零泄漏验证——用最小闭环验证“Faro 写编译器”的真实体验与性能！
