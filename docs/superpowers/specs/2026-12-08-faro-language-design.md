# Faro 语言核心设计规范（v0.1 Design Spec）

> **定位**：一门面向 **AI 编写、人类审计（AI-Write / Human-Audit）** 的全栈系统到应用编程语言，覆盖 **操作系统内核 → 硬件驱动 → 高性能中间件 → Web 服务 → 跨平台 UI**。  
> **日期**：2026-12-08  
> **状态**：Draft for Review（Sub-project 1：语言核心规范与 AI 协同协议）

---

## 1. 背景、核心定位与横向调研结论

### 1.1 为什么现有语言无法同时满足“全栈 + AI 友好 + 人类审计友好”

在 2024–2026 年的工程实践与多语言 LLM 评测（Multi-SWE-bench、LiveCodeBench 及编译器反馈闭环评测）中，现有代表语言均存在结构性短板：

| 语言 | OS / 驱动 | 中间件 / Web | 跨平台 UI | 内存管理机制 | AI 编写与纠错表现 | 核心缺口 |
| :--- | :---: | :---: | :---: | :--- | :--- | :--- |
| **Rust** | ★★★★★ | ★★★★★ | ★★★☆☆ | 所有权 + 借用检查 + `'a` 生命周期 | ★★☆☆☆ | 跨函数生命周期推理与 `&` xor `&mut` 使 LLM 易陷修复死循环（退化为滥用 `Arc<Mutex<T>>` / `unsafe`），写 UI 图结构阻力大 |
| **Zig** | ★★★★★ | ★★★★☆ | ★★☆☆☆ | 手动 `Allocator` + 切片边界检查 | ★★★☆☆ | 缺乏编译期防 UAF/防泄漏护栏，无法满足“人类免于逐行审内存实现”的信任前提 |
| **Embedded Swift** | ★★★★☆ | ★★★★☆ | ★★★★★ | 值语义 + `~Copyable` + ARC（裸机裁剪） | ★★★☆☆ | 证明了单语言从 OS（如 SwiftOS）到 UI 的可行性，但语法体量庞大、隐式规则多、生态绑定深 |
| **MoonBit** | ★★☆☆☆ | ★★★★☆ | ★★★★☆ | Wasm-GC / 原生轻量 RC | ★★★★★ | 扁平结构 + 毫秒增量编译是 AI-Native 标杆，但强依赖托管运行时，无法直接编写无运行时 OS 内核与中断驱动 |
| **Hylo** *(研究型)* | ★★★★☆ | ★★★★☆ | ★★★☆☆ | 可变值语义 (MVS) + 第二类借用 | ★★★★☆ | 证明了第二类借用可彻底消灭 `'a` 生命周期标注，但缺少对共享对象图/UI 闭包的统一表达 |
| **Koka / Lean 4** | ★★☆☆☆ | ★★★★☆ | ★★★☆☆ | Perceus 精确引用计数 + FBIP + 代数效应 | ★★★★☆ | Perceus + FBIP 实现了无 GC 的自动内存管理，但完整代数效应（可恢复续体）语料极少，对 AI 生成与人类阅读均构成负担 |

### 1.2 Faro 的核心定位（Contract-First）

Faro 围绕一个明确的人机分工模型设计：
- **AI 负责编写、重构、测试与迭代实现代码**；
- **人类扮演架构师与契约验收者（Auditor）**：日常主要审阅类型定义、能力（副作用）边界、状态不变量与前置/后置契约，高度信任由编译器和验证器兜底的实现体，仅在排障时深入实现细节。

由此推导出 Faro 的五条硬性设计约束：
1. **零 GC、零循环引用回收器、零 Rust `'a` 生命周期标注、零 C/Zig 式手动 `free()`**；
2. **全栈同一套核心语义，不拆方言**：通过编译期能力约束（而非多套语言方言）实现 OS 裸机零运行时；
3. **契约与副作用顶层显式化**：单文件规范排布，配合工具链一键生成只读审计视图（`faro audit`）；
4. **Canonical Syntax（一件事只有一种写法）**：无隐式规则、无文本宏、无运算符重载、无 UI 专属魔法语法；
5. **AI 工具链原生共设计**：编译器本身即 AI 的规格服务、增量诊断引擎与 MCP 外脑。

---

## 2. 项目范围拆解（Scope Decomposition）

完整构建从 OS 内核到跨平台 GPU UI 的全栈语言生态包含多个独立子系统，必须按严格依赖顺序拆解，每个子项目独立经历“设计 Spec → 实施 Plan → 验证闭环”：

1. **Sub-project 1（本规范范围）**：Faro 语言核心规范 v0.1 + 最小形式化语法 + AI 工具链协同协议 + **Phase 0 双维度评测门禁**。
2. **Sub-project 2**：增量核心编译器前端原型（`faroc`：容错 CST、类型/第二类借用/`unique`/能力检查、C11 引导后端、`faro check --json`、`faro audit`、`faro mcp`）。
3. **Sub-project 3**：裸机与硬件系统切片（`Hardware` 能力、MMIO/位域/内联汇编/链接段，QEMU RISC-V 64 最小内核 + 串口驱动验证）。
4. **Sub-project 4**：自动内存优化与高并发运行时切片（MIR 层 Perceus RC + FBIP 原地复用、`async` 无栈状态机对接 `kqueue`/`epoll`/`io_uring`、Tier 3 `@verify` SMT 集成）。
5. **Sub-project 5**：跨平台 UI 与多后端切片（Cranelift/LLVM/Wasm 后端、`std.ui` 纯函数视图 + `Signal<T>` 句柄 + 薄 GPU/Framebuffer 渲染管线）。

---

## 3. 语言最小正交内核与可读性设计

### 3.1 规范化语法铁律（Canonical Core）

Faro 采用大括号家族主流表面语法（对齐 TypeScript / Rust / Swift / MoonBit 的最大公约数，最大化利用现有大模型预训练分布），同时狠砍复杂特性：

- **禁止隐式类型转换**：所有数值拓宽/截断、字符串拼接必须显式调用类型方法（如 `u64.from_u32(x)`、`str.fmt(...)`）。
- **禁止运算符重载**：`+ - * / %` 仅用于数值算术；`& | ^ << >>` 仅用于位运算；字符串不使用 `+` 拼接。
- **禁止文本宏与过程宏**：元编程仅保留受限的 `comptime` 编译期求值（只能计算常量、检查类型布局或生成静态查找表，不可改写语法结构），确保 AI 与人类所见即所得。
- **禁止 `null` 与文件级可变全局变量**：空值统一为 `Option<T>`；所有外部可变状态必须通过显式参数或 `cap` 能力传入。
- **强制顶层显式签名 + 局部类型推导**：顶层 `fn`、`const`、`struct`、`enum` 必须写全类型、错误与 `uses` 能力；函数体内部局部变量支持确定性局部推导。
- **唯一官方格式**：格式规则内置于工具链（`faro fmt`），消除代码风格发散。

### 3.2 保留关键字表（精确 34 个，零上下文关键字歧义）

Faro 文法设计为无二义性 LL(1) / 确定性递归下降文法，不包含任何依赖上下文判断的关键字：

| 分类 | 关键字列表 | 数量 |
| :--- | :--- | :---: |
| **模块与声明** | `mod`, `pub`, `use`, `fn`, `struct`, `enum`, `trait`, `impl`, `type`, `const`, `cap` | 11 |
| **绑定与所有权** | `let`, `mut`, `inout`, `take`, `unique`, `unsafe` | 6 |
| **控制流与并发** | `if`, `else`, `match`, `for`, `while`, `return`, `break`, `continue`, `async`, `await` | 10 |
| **能力、契约与编译期** | `uses`, `with`, `contract`, `require`, `ensure`, `invariant`, `comptime` | 7 |
| **合计** | — | **34** |

- **布尔字面量**：`true`、`false`（独立字面量词法单元）。
- **内置核心泛型原语**（普通类型名，非关键字）：`Option<T>`、`Shared<T>`、`Slice<T>`、`Ptr<T>`、`MutPtr<T>`、`Volatile<T>`、`Signal<T>`。
- **固定宽数值原语**：`u8`, `u16`, `u32`, `u64`, `usize`, `i8`, `i16`, `i32`, `i64`, `isize`, `f32`, `f64`, `bool`, `char`, `str`。

### 3.3 人类审计友好结构与只读 Audit View

每个顶层声明严格遵循自上而下的**四段式视觉结构**：`文档意图摘要 → 精简签名（含 ! Err 与 uses）→ contract 块 → 实现体`。

```faro
/// 扣减账户余额并返回扣减后的新余额；失败时保证账户余额不变
pub fn debit(inout acc: Account, amount: u64) -> u64 ! LedgerErr uses [Clock]
contract {
    require amount > 0
    require acc.balance >= amount
    ensure  result == old(acc.balance) - amount
    ensure! acc.balance == old(acc.balance)
} {
    acc.balance = acc.balance - amount
    acc.updated_at = Clock.now()
    return acc.balance
}
```

- **单份源码 + 自动派生只读审计视图**：AI 只维护单个 `.faro` 源文件，消除双文件同步负担；人类在 Code Review 时运行 `faro audit <path>`，编译器自动剥离函数实现体并折叠输出：
  1. 导出类型与结构体 `invariant`；
  2. 函数文档摘要、参数所有权模式、返回/错误类型与 `uses [...]` 能力边界；
  3. 完整 `contract { ... }` 块与 `unsafe` 块使用汇总清单。

---

## 4. 统一无 GC 内存与资源模型

Faro 采用**单一统一的编译期确定性内存模型**贯通从 OS 内核到跨平台 UI，不设置互相割裂的语言方言。

### 4.1 三类值与资源形态

| 类型形态 | 语法 | 内存与生命周期语义 | 典型适用场景 |
| :--- | :--- | :--- | :--- |
| **普通值（MVS）** | `struct Foo { ... }` | 默认**可变值语义**（逻辑独立、无隐藏别名）；栈存储或随宿主值存储，作用域结束自动确定性析构（RAII） | 90% 的普通业务数据、数学向量、协议帧、局部容器 |
| **唯一线性资源** | `unique struct Bar { ... }` | 禁止隐式拷贝；只能通过 `take` 转移所有权，或离开作用域自动执行 `drop`（若未消费完则报错） | 硬件外设寄存器、DMA 缓冲、自旋锁守卫、文件/Socket 句柄 |
| **无环共享值** | `Shared<T>`（需 `Alloc` 能力） | **编译期 Perceus 精确引用计数 + FBIP 原地复用**；内部数据**默认不可变**，数学上无法构造引用环，无需循环回收器与后台 GC，最后一次使用完即刻释放 | Web 不可变配置共享、闭包捕获、AST/UI 不可变树节点 |

- **可变共享状态的处理**：当 UI 或服务确实需要多处读取并修改同一状态（如响应式计数器、共享缓存）时，**禁止**将可变指针塞进 `Shared<T>` 制造循环引用；统一通过绑定到明确作用域存储（`Store` / `Arena`）的**轻量可拷贝句柄**（如 64 位带代际校验的 `Signal<T>` 或 `Handle<T>`）访问。句柄拷贝零开销、不产生引用环，且作用域结束时由宿主 `Store` 整块确定性销毁。

### 4.2 函数传参：第二类借用（彻底消灭 `'a` 生命周期标注）

函数参数具有三种显式传递语义：
1. **默认只读借用**（省略前缀，如 `x: Foo`）：调用期间不可修改，零拷贝。
2. **独占可变借用**（`inout x: Foo`）：调用期间可原地修改，编译器在调用点检查**局部独占性（Law of Exclusivity）**，禁止同一对象的两个别名同时以 `inout` 或 `inout + read` 传入。
3. **所有权移交**（`take x: Foo`）：将值或 `unique` 资源移入被调函数，调用后原变量立即失效。

> **核心铁律（Second-Class Reference Rule）**：借用只允许存在于函数参数与局部作用域中，**严禁存入任何 `struct` / `enum` 字段，严禁逃逸进返回闭包或堆对象**。  
> **工程收益**：所有别名与生命周期安全检查完全收敛为**函数级局部可判定分析**，彻底消除 Rust 式跨函数生命周期参数 `'a`，AI 永不陷入生命周期修复死循环。

### 4.3 裸机零运行时与硬件安全隔离

Faro **不通过切换语言方言**来区分内核与上层应用，而是通过**静态能力约束**实现完全透明的底层裁剪：
- 所有动态堆分配（构造 `Shared<T>`、`Vec<T>`、`String` 等）均要求调用链具备 `Alloc` 能力。
- 操作系统内核、中断服务程序（ISR）与裸机驱动的函数签名不声明 `uses [Alloc]`，编译器即在编译期硬禁止任何堆分配与 Perceus RC 指令生成，自动产成 **100% 零运行时、零隐式分配、可预测延迟**的机器码。
- 底层硬件原语：
  - `@packed` / `@align(N)`：精确控制结构体内存布局与对齐；
  - `@section(".text.boot")`：指定自定义链接器段；
  - `Volatile<T>` 字段：强制硬件 MMIO 易失性读写（通过显式 `.read()` / `.write(v)` 方法），禁止编译器重排或消除；
  - 裸指针（`Ptr<T>` / `MutPtr<T>`）解引用与内联汇编（`comptime.asm(...)`）：必须同时处于 `unsafe { ... }` 块内且函数声明 `uses [Hardware]`，确保人类通过 `faro audit` 可一键列出整个工程全部非安全硬件边界。

---

## 5. 能力隔离、错误处理、结构化并发与契约验证

### 5.1 静态能力系统（`cap` / `uses` / `with`）

Faro **刻意放弃**包含可恢复续体（`perform`/`resume`）的完整代数效应，仅保留其对全栈与 AI 价值最高、心智负担最低的部分——**静态能力声明与作用域绑定**：

- **能力声明**：通过 `cap Db { fn find_user(id: u64) -> User ! DbErr uses [Async]; ... }` 定义能力接口；内置核心能力包括 `Alloc`、`Hardware`、`Clock`、`Fs`、`Net`、`Async`、`Ui`。
- **传递、闭包与隔离**：函数签名 `uses [A, B]` 必须覆盖函数体及所有被调函数所需能力的并集；不写 `uses` 的函数由编译器强制保证为 100% 纯函数。高阶函数与回调闭包的类型同样显式携带能力集合（如 `fn() uses [Ui]`），杜绝借由回调偷偷逃逸副作用。
- **静态注入与零框架测试**：通过 `with { Db: pg_pool, Clock: sys_clock } { ... }` 为作用域绑定能力实现，编译期自动单态化消除虚表开销；单元测试只需用 `with { Db: fake_db, Clock: fixed_clock }` 即可零侵入隔离测试。

### 5.2 显式错误联合（`T ! E`）

- 禁止隐式异常抛出与栈展开（消除 OS 与嵌入式异常表开销，确保每条控制流肉眼可见）。
- 可失败函数的返回类型写作 `T ! E`，编译为零开销 Tagged Union：
  - 正常返回直接写 `return value`；
  - 返回错误显式写 `return! err_value`（与 `! E`、`ensure!` 统一使用 `!` 错误符，零额外关键字）；
  - 错误向上传播使用后缀 `?`（要求调用方错误类型兼容或显式映射），或使用 `match` 穷尽处理 `Ok(v)` / `Err(e)`。

### 5.3 结构化并发（Structured Concurrency）

- 异步函数显式声明 `uses [Async]`，在 MIR 阶段编译为**无栈状态机**（服务端/中间件对接 `io_uring` / `kqueue` / `epoll`，Web 对接 Wasm Promise）。
- **强制结构化作用域**：语言与标准库不提供“放飞不管的孤儿后台任务”；所有并发子任务必须在 `task.scope(|s| { ... })` 内派生。父作用域退出、超时或任一子任务报错时，运行时自动取消其余子任务并等待其确定性 `drop` 全部 `unique` 资源。

### 5.4 结构化契约与三档渐进验证

- **类型级不变量**：在 `struct` 定义内声明 `invariant <bool_expr>`，编译器保证构造时及每次 `inout` 方法返回时成立。
- **函数级契约**：位于函数签名与实现体之间的 `contract { ... }` 块支持三条清晰指令：
  - `require <bool_expr>`：调用前置条件；
  - `ensure <bool_expr>`：正常返回（`Ok`）后置条件，内置 `result: T` 与入口快照 `old(expr)`；
  - `ensure! <bool_expr>`：错误返回（`Err`）后置条件，内置 `err: E` 与 `old(expr)`，专门用于声明失败时的原子性/回滚保证。
- **三档渐进验证（防 AI 卡死在证明器超时）**：
  - **Tier 1（默认编译期，毫秒级）**：类型、第二类借用独占性、`unique` 线性消耗、`uses` 能力边界、数组/切片边界检查与 `match` 穷尽性检查。
  - **Tier 2（Debug 与 `faro test` 默认开启）**：所有 `require` / `ensure` / `ensure!` / `invariant` 编译为精确运行时断言；`faro test` 解析 `require` 约束自动生成边界与属性测试（Property-Based Testing）。
  - **Tier 3（按需 `@verify` 开启）**：仅对 OS 内存分配器、锁原语、驱动程序、资金账本等核心函数标注 `@verify`，由 `faro verify` 下沉至 SMT 求解器（Z3）执行静态数学证明；证明超时或反例会直接以 JSON 反例返回给 AI，绝不拖慢常规业务与 UI 编译。

---

## 6. 全栈跨层一致性示例

以下三段代码展示 Faro 在 **OS 驱动、Web 微服务、跨平台 UI** 中 100% 统一的语法、内存语义与契约风格（零运算符重载、无借用逃逸、零 UI 魔法）：

### 6.1 OS 内核 / 硬件驱动（零 `Alloc`、零运行时、`@verify` 可证明）
```faro
@packed
pub unique struct Uart0 {
    data: Volatile<u8>,
    status: Volatile<u8>,
}

/// 向串口发送单个 ASCII 字节（零堆分配，中断安全）
@verify
pub fn uart_write_ascii(inout uart: Uart0, byte: u8) uses [Hardware]
contract {
    require byte <= 0x7F
} {
    unsafe {
        while (uart.status.read() & 0x20) == 0 {}
        uart.data.write(byte)
    }
}
```

### 6.2 中间件 / Web 服务（显式能力 + 失败回滚契约 + 结构化异步）
```faro
pub struct OrderReq {
    pub user_id: u64,
    pub amount_cents: u64,
    invariant amount_cents > 0
}

/// 异步创建订单；调用者只需看此签名与契约即可确认全部外部依赖与失败边界
pub async fn create_order(req: OrderReq) -> OrderId ! ApiErr uses [Alloc, Async, Db]
contract {
    require req.amount_cents > 0
    ensure  result.raw > 0
} {
    let user = await Db.find_user(req.user_id)?
    let order_id = await Db.insert_order(user.id, req.amount_cents)?
    return order_id
}
```

### 6.3 跨平台 UI（纯函数值树 + 64 位 `Signal<T>` 句柄，零借用逃逸、零语法魔法）
```faro
/// 纯普通函数返回不可变 View 树；count 为可拷贝的轻量 Signal 句柄，无借用逃逸风险
pub fn counter_view(count: Signal<i32>) -> View uses [Alloc, Ui] {
    let label = str.fmt("Count: {}", [i32.to_str(Ui.read(count))])
    return ui.vstack(gap: 12, children: [
        ui.text(label),
        ui.button(
            label: "Increment",
            on_click: || Ui.update(count, |v| v + 1),
        ),
    ])
}
```

---

## 7. AI-Native 编译器工具链与多后端架构

### 7.1 总体编译与 AI 协同架构

```mermaid
flowchart TD
    subgraph Agent_Loop["AI-Native 工具链协议层"]
        PRIMER["faro spec --ai (<=1,500 tokens 自托管微型手册)"]
        AUDIT["faro audit (人类/AI 共享只读契约审计视图)"]
        MCP["faro mcp (speculative_check / query_audit / blast_radius / run_contracts)"]
        JSON_DIAG["faro check --json (机器错误码 + 内存预验证补丁)"]
    end

    subgraph Frontend["增量查询式编译器前端 (Salsa 架构)"]
        CST["容错 Lexer / LL(1) Parser -> CST/AST"]
        HIR["Typed HIR (类型 / 第二类借用 / unique / uses / contract 检查)"]
        VERIFY["Tier 2 契约属性测试生成 / Tier 3 @verify SMT (Z3)"]
    end

    subgraph Middle["统一优化中端 (MIR)"]
        MIR["Perceus 精确 RC & FBIP 插桩 / 无栈 async 状态机 / 契约降级"]
    end

    subgraph Backends["全栈多目标后端"]
        C11["Phase 1-2 引导后端: 标准 C11 (裸机/全平台/C ABI 零门槛)"]
        NATIVE["正式原生后端: Cranelift (开发期毫秒编译) + LLVM (发布极致优化)"]
        WASM["Web/Edge 后端: WebAssembly"]
        UI_LIB["std.ui 纯库渲染层: wgpu (Metal/Vulkan/DX12/WebGPU) + Software Framebuffer"]
    end

    Agent_Loop <--> Frontend
    CST --> HIR
    HIR --> VERIFY
    HIR --> MIR
    MIR --> C11
    MIR --> NATIVE
    MIR --> WASM
    NATIVE --> UI_LIB
    WASM --> UI_LIB
```

### 7.2 AI-Native 四大工具链契约

1. **自托管微型 AI 手册（`faro spec --ai`）**
   - 随编译器二进制内置，严格控制在 **≤ 1,500 tokens**，包含：34 关键字、值/`unique`/`Shared<T>` 规则、`inout`/`take` 规则、`uses`/`! Err`/`contract` 写法，以及 5 条常见误区对照（明确提醒“无 `'a` 生命周期、无 `+` 拼字符串、无隐式转换”）。
   - 任何主流 LLM 注入该手册即可打破新语言冷启动壁垒。
2. **结构化 JSON 诊断 + 预验证补丁（`faro check --json`）**
   - 增量检查目标延迟 **< 50ms**。
   - 每条诊断包含：`code`（稳定机器错误码）、`span`（精确文件与字节偏移）、`message`、`context`（最小结构化约束差异，如缺失的 `uses` 能力或冲突的 `inout` 参数）、`verified_patches[]`（编译器在内存试编验证通过的确定性补丁）。
   ```json
   {
     "ok": false,
     "elapsed_ms": 12,
     "diagnostics": [
       {
         "code": "E_CAP_MISSING",
         "severity": "error",
         "span": { "file": "kernel/uart.faro", "start": 214, "end": 236 },
         "message": "Call to 'str.fmt' requires capability 'Alloc', which is not declared in 'uart_write_ascii'.",
         "context": { "declared_caps": ["Hardware"], "missing_cap": "Alloc" },
         "verified_patches": [
           {
             "title": "Remove heap formatting in bare-metal function or declare Alloc if hosted",
             "edits": []
           }
         ]
       }
     ]
   }
   ```
3. **原生 MCP 服务（`faro mcp`）**
   - `query_audit(module)`：仅返回模块导出签名、能力与契约，节省 85%+ 上下文 Token；
   - `speculative_check(edits)`：在内存中应用补丁并运行完整前端检查，返回 JSON 诊断，不改写工作区文件；
   - `blast_radius(symbol)`：返回改动某符号波及的全部调用点、能力传递链与受影响契约；
   - `run_contracts(symbol)`：针对单个函数运行 Tier 2 属性测试或 Tier 3 `@verify` 静态证明。
4. **跨平台 UI 纯库架构（`std.ui`）**
   - 不在编译器引入 UI 专属语法；`std.ui` 提供不可变 `View` 原语树、确定性 Flexbox 布局与显式 `Signal<T>` 响应式图；
   - 底层渲染接口抽象为极薄的 2D/3D GPU 绘制命令列表（桌面/移动/Web 对接 `wgpu` → Metal/Vulkan/DX12/WebGPU；嵌入式/自研 OS 切换 CPU Framebuffer 软光栅实现）。

---

## 8. Phase 0 验证门禁与成功标准（先验证设计，再投入重型后端）

在投入精力开发重型 LLVM 优化器、OS 内核或 GPU 渲染器之前，必须先通过 **Phase 0 双维度验证门禁**，用客观数据证明 Faro 的语言设计真正达到了“AI 写得稳、人类读得爽”：

### 8.1 AI 可写性冷启动基准（20 题全栈评测集）
- **题库构成**：
  - 5 题裸机/系统层（位操作、固定容量环形缓冲、MMIO 寄存器状态机、自定义页帧位图、`unique` 锁守卫）；
  - 5 题算法与解析器（无堆解析器、状态机、图遍历、带 `invariant` 的数据结构）；
  - 5 题并发与 Web 服务（`uses [Async, Db]` 服务、结构化超时取消、错误回滚契约 `ensure!`、能力 Mock 测试）；
  - 5 题 UI 与状态流（纯函数 `View` 树、`Signal<T>` 表单校验、列表过滤与派生状态）。
- **测试条件**：主流 LLM（如 Claude / Gemini / GPT）仅获得 `faro spec --ai`（≤ 1,500 tokens）和 `faro check --json` 反馈，最多 3 轮自动修复。
- **通过门槛**：
  - **3 轮内编译 + Tier 2 契约测试总通过率 ≥ 90%**；
  - 同一类语法/语义错误在 20 题中重复出现超过 3 次，必须回溯修订语言核心规范（而不是靠堆更长的 Prompt 掩盖语言缺陷）。

### 8.2 人类审计可读性基准（对照评测）
- 从题库抽取 4 道跨层核心题（驱动、账本服务、并发调度、UI 表单），分别展示 **Rust / Go / Faro (`faro audit` + 源码)**。
- **通过门槛**：人类审阅者在不阅读函数实现体的前提下，仅凭 `faro audit` 视图在 **60 秒内**准确回答以下 4 个问题（准确率 100%）：
  1. 该函数是否会分配堆内存或阻塞/挂起？
  2. 该函数依赖哪些外部系统副作用？
  3. 该函数可能返回哪几种失败，失败后状态是否回滚？
  4. 代码中哪些精确位置包含 `unsafe` 硬件操作？

---

## 9. 下一阶段衔接

本规范审阅通过后，将正式进入 **writing-plans** 阶段，为 **Sub-project 1 + Sub-project 2 的首批落地（Phase 0 形式化 EBNF 文法 + ≤ 1,500 token `ai-primer.md` + 最小 `faroc` 词法/语法/类型与能力检查原型 + 20 题 AI 评测套件）** 制定逐任务可执行的详细实施计划。
