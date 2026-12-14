# Faro 语言核心设计规范（v0.2 Design Spec）

> **定位**：一门面向 **AI 编写、人类审计（AI-Write / Human-Audit）** 的系统到应用编程语言。长期目标覆盖 **操作系统内核 → 硬件驱动 → 中间件 → 服务 → 跨平台 UI**；v1 只交付两个切入点（§2.1）。  
> **日期**：2026-12-08  
> **状态**：Draft v0.2 for Review（Sub-project 1：语言核心规范与 AI 协同协议）  
> **前序版本**：v0.1（见 git 历史）。本版依据 2026-12-08 设计评审意见修订，变更摘要见 §0。

---

## 0. 修订摘要（v0.1 → v0.2）

| 评审项 | v0.1 的问题 | v0.2 决议 | 章节 |
| :--- | :--- | :--- | :--- |
| P0-1 | 第二类借用缺少投影机制：零分配解析器、迭代器、元素访问无法表达 | 引入 `view` 值形态（参考 C# `ref struct`/`Span<T>`）与**内容来源派生规则**；`for` 与索引位置表达式内建 | §4.4 |
| P0-2 | `Hardware`/`Alloc` 沿调用链无限传染；高阶函数无法对能力多态 | 能力分为结构 / 环境 / 特权三类；环境与特权能力可经 `cap` + `with` 封装；引入能力变量与能力集别名；私有函数能力推断 | §5 |
| P0-3 | 普通值的拷贝语义未定义，隐式深拷贝会绕过 `Alloc` | **隐式复制永不分配**；非可复制值在最后一次使用处移动，其余情况显式 `.copy()`（需 `Alloc`） | §4.1、§4.2 |
| P0-4 | `unique` 同时声称“自动 drop”与“未消费报错” | **路径敏感线性**：正常退出路径必须显式消费，失败 / 取消路径自动 `discard` | §4.5 |
| P0-5 | 溢出、panic、release 下契约、越界、OOM 语义缺失 | 溢出默认 trap；panic = abort；release 默认检查 pub `require`；契约永不作为内存安全前提 | §6.2、§6.4 |
| P0-6 | MMIO 被建模为值类型，地址语义不成立 | `Mmio<T>` 唯一令牌；不安全点只在 `Hardware.map` | §8.3 |
| P0-7 | 无栈状态机持有借用，与第二类借用规则冲突；`await X?` 优先级歧义 | future 不是一等值；删除 `async` 关键字，统一为 `uses [Async]` + 后缀 `.await`；完成式 I/O 只接受所有权缓冲区 | §7 |
| P0-8 | 缺少全局状态、FFI、原子操作 | `static`、`extern`、`@export`/`@repr`、`Atomic<T>`、`RawMem`/`Ffi`/`Global` 能力、入口根能力、`@panic_handler` | §5.4、§8 |
| P1-1 | `ensure!`/`return!` 与前缀 `!` 只差一个空格 | 错误返回改为 `fail e`，失败后置条件改为 `onfail`；`!` 在类型中只表示错误集合 | §6.1、§6.3 |
| P1-2 | “零上下文关键字”不实（`old`/`result`/`err`、`for..in`、`comptime.asm`） | 41 个保留关键字 + 预置名称表 + 封闭属性集 | §3.2–§3.4 |
| P1-3 | `async` 与 `uses [Async]`、`trait` 与 `cap` 一事多写 | 删除 `async`；明确 trait 与 cap 的分工；示例去除冗余契约 | §3.2、§5.7 |
| P1-4 | `?` 的“错误类型兼容”实为隐式转换 | Zig 式错误集合：`T ! E1 \| E2`，`?` 要求子集关系 | §6.1 |
| P1-5 | `with` 承诺全单态化，但绑定的是运行时值 | 默认字典传递，静态可知时去虚化 | §5.3、§10.5 |
| P1-6 | `pub` 字段可从外部写入，绕过 `invariant` | `pub` 字段跨模块只读；明确不变量检查点 | §6.3 |
| P1-7 | `Shared<T>` 跨线程语义、`Signal` 失效语义、Store 归属未定义 | 非原子 RC + 跨线程 MT 标记；`Shared<T>` 要求深度不可变；句柄位布局与失效语义 | §4.6、§7.3 |
| P1-8 | Tier 3 缺少量词、循环不变量、终止性，范围过大 | 增加 `forall`/`exists`、循环 `invariant`、`decreases`；v0.2 只证明纯函数与简单数组程序 | §6.5 |
| P1-9 | LL(1) 只是声称 | 去掉大括号结构体字面量、表达式中禁止显式泛型实参、后缀 `.await`；给出文法骨架 | §3.5 |
| P1-10 | `str` 与 `String` 关系未定义 | `static str` / `str` / `String` 三分，字面量按期望类型定型 | §4.8 |
| P2 | 示例违反自身规则；对比表无来源；实现语言、UI 范围、AI 手册预算不现实 | 示例全部重写；对比表定性化并补先例；实现语言定为 Rust；UI 移出 v1；手册预算放宽并配 `std_lookup` | §1、§2、§9、§10 |
| 新增 | 可变实参在调用点不可见 | `inout` 实参在调用点显式标注；`with` 独占绑定写 `inout` | §4.3、§5.3 |
| 门禁 | Phase 0 依赖尚未建造的后端；统计强度不足；人类基准同义反复 | 拆为 Phase 0a / 0b；引入 Rust/Zig 基线、隐藏测试、契约杀伤率、缺陷植入实验 | §12 |

---

## 1. 背景、定位与先例

### 1.1 现状判断（定性，待 Phase 0 数据校正）

下表是作者对现有语言的定性判断，不是评测结论。“AI 可写性”一列的唯一可靠方法是 §12 的同题对照基线。

| 语言 | 内存与资源模型 | 对 Faro 的启示 | 尚未覆盖的缺口 |
| :--- | :--- | :--- | :--- |
| **Rust** | 所有权 + 借用检查 + 生命周期参数 | 编译期内存安全在内核到服务的全栈上可行 | 跨函数生命周期错误是非局部的，修复会在多处之间来回（作者判断，待基线验证） |
| **Zig** | 显式 `Allocator` + `comptime` + 错误集合 | 错误集合、`comptime` 的边界 | 无编译期 UAF / 泄漏防护 |
| **Swift**（含 Embedded Swift） | 值语义 + `inout` + 独占性法则 + ARC + `Sendable` + 结构化并发 | 值语义、独占性、结构化并发 | 隐式拷贝与 ARC 开销难以预测；语言体量大 |
| **Hylo**（研究型） | 可变值语义 + 第二类借用 + `subscript` 投影 | 无生命周期标注的内存安全 | 研究阶段，生态缺失 |
| **Koka / Lean 4** | Perceus 精确引用计数 + FBIP 原地复用（Lean 4 对跨线程对象做 MT 标记） | 无 GC 的自动内存管理 | 以托管运行时为前提；完整代数效应带来理解负担 |
| **MoonBit** | 托管运行时为主 | 语言与 AI 工具链共同设计、快速增量编译 | 定位以应用与 Wasm 为主，不以无运行时内核为目标 |
| **Austral** | 线性类型 + 能力安全，刻意保持语言小 | 线性资源与能力结合后的可审计性 | 严格线性在错误处理路径上人体工学负担重 |
| **Ada / SPARK** | 契约 + 形式证明，嵌入式实践成熟 | 契约分档与证明范围的工程经验 | 语料与生态规模小 |

一条已知的外部规律：多语言代码生成评测（如 MultiPL-E）普遍观察到，模型在一门语言上的表现与该语言在训练语料中的占比强相关。**对 Faro 而言这是头号风险**，§10.2 与 §12 专门应对。

### 1.2 核心定位与硬性约束（Contract-First）

人机分工：
- **AI 负责编写、重构、测试与迭代实现**；
- **人类是架构师与契约验收者**：日常审阅类型、值形态、能力边界、错误集合与契约，信任由编译器和验证器兜底的实现体，只在排障时深入实现。

由此导出六条硬性约束：
1. **零 GC（含零循环回收器）、零生命周期标注、零手动 `free()`**，并在规范中显式声明这样做的代价（§4.9）；
2. **全栈同一套核心语义，不拆方言**：裸机零运行时通过能力约束得到，而不是另一种方言；
3. **契约与副作用在 pub 边界显式化**：`faro audit` 一键生成只读审计视图；
4. **Canonical Syntax**：一件事只有一种写法；无宏、无运算符重载、无 UI 专属语法；
5. **AI 工具链共同设计**：编译器同时是规格服务、增量诊断引擎和 MCP 服务；
6. **契约永远不是内存安全的前提**：关闭全部契约检查后程序仍然内存安全（§6.4）。

### 1.3 机制先例映射

| Faro 机制 | 主要先例 |
| :--- | :--- |
| 默认只读借用 / `inout` / `take` 参数约定，独占性法则 | Swift、Hylo、Mojo 的参数约定 |
| 第二类借用，无生命周期标注 | Hylo |
| `view` 值形态与无标注逃逸规则 | C# `ref struct`、`Span<T>`、`scoped` |
| `Shared<T>` 精确引用计数与原地复用 | Koka（Perceus、FBIP）、Lean 4（reset/reuse、MT 标记） |
| `unique` 线性资源 | Austral、Rust |
| `cap` / `uses` / `with` 能力系统 | Austral（能力安全）、Koka（效应类型，去掉可恢复续体）、Roc（平台与效应分离） |
| 错误集合 `T ! E1 \| E2` | Zig |
| `require` / `ensure` / `invariant` 契约 | Eiffel、Ada/SPARK；`onfail` 对应 JML 的 `signals` |
| Tier 3 证明 | Dafny、Verus、SPARK |
| 结构化并发 | Trio（nursery）、Swift |
| 代际句柄 `Signal<T>` / `Handle<T>` | Vale（代际引用）、ECS / slotmap 模式 |
| `static str` | Swift `StaticString`、Rust `&'static str` |

---

## 2. 范围、切入点与路线

### 2.1 v1 切入点

“从内核到 GPU UI”是长期目标，不是 v1 范围。v1 只交付契约优先价值最高、且能完全依靠 C11 后端交付的两个切入点：

- **切入点 A：关键业务逻辑库**（账本、支付、规则引擎）。以库的形式经 C ABI 或 Wasm（C11 → clang wasm32）嵌入现有系统，审计视图直接服务于合规审阅。
- **切入点 B：固件与裸机驱动**。QEMU RISC-V `virt` 平台 + ns16550 串口作为参考目标，验证零 `Alloc` 子集、`Mmio<T>`、中断与 `static`。

### 2.2 子项目拆解（重排）

每个子项目独立经历“设计 Spec → 实施 Plan → 验证闭环”：

1. **SP1（本规范范围）**：语言核心规范 v0.2 → v0.3、完整 EBNF（工具验证 LL(1)）、AI 手册、**Phase 0a 门禁**（§12.1）。
2. **SP2**：`faroc` 增量前端（容错 CST、类型 / 视图 / 独占性 / `unique` 线性 / 能力 / 错误集合检查）、`faro check --json`、`faro audit`、`faro mcp`、**MIR 解释器**；**Phase 0b 门禁**（§12.2、§12.3）。
3. **SP3**：C11 后端 + Perceus 运行时（托管目标）→ 交付切入点 A。
4. **SP4**：裸机切片（`static`、`extern`、`Atomic<T>`、`Mmio<T>`、中断、panic handler，freestanding C11）→ 交付切入点 B。
5. **SP5**：结构化并发运行时（先 `epoll`/`kqueue`，`io_uring` 以所有权缓冲区接入）+ Tier 3（纯函数与简单数组程序）。
6. **v1 之后单独立项**：Cranelift 开发后端、LLVM 发布后端、原生 Wasm 后端、`std.ui`。`std.ui` 的真实范围包括文本整形与排版、无障碍树、输入法、窗口系统集成，不是“薄 GPU 绘制命令”；首版优先通过 C ABI 桥接成熟的文本与平台组件。

### 2.3 实现语言与后端策略

- **编译器实现语言：Rust**（复用 Salsa 增量框架，后续复用 Cranelift）。v1 之前不自举。
- **v1 唯一主后端：C11**（托管与 freestanding）。Koka、Lean 4、Nim 已证明这条路径可行；`Volatile`、内联汇编、链接段通过 GCC/Clang 扩展生成。
- **Wasm**：v1 经 C11 → clang `wasm32` 生成。
- **Cranelift / LLVM / 原生 Wasm**：v1 之后按需引入。

---

## 3. 语法、可读性与审计

### 3.1 规范化语法铁律（Canonical Core）

表面语法采用大括号家族（TypeScript / Rust / Swift / MoonBit 的最大公约数），同时删去复杂特性：

- **禁止隐式类型转换**：数值拓宽 / 截断必须显式调用（`u64.from_u32(x)`）。字面量按期望类型定型（整数字面量 → 任一整数类型；字符串字面量 → `static str` 或 `String`，§4.8），这不是转换。唯一的隐式关系是视图子类型：`static str` 可用于期望 `str` 的位置。
- **禁止运算符重载**：`+ - * / %` 只用于数值；`& | ^ << >>` 只用于位运算；字符串不用 `+` 拼接。`==`/`!=` 对基本类型、文本类型以及满足 §4.1 条件的复合类型按结构定义；`< <= > >=` 只用于数值类型，其余排序用 `.cmp()`。
- **禁止文本宏与过程宏**：元编程只有受限的 `comptime`（计算常量、检查布局、生成静态表、在编译期按类型反射编写泛型逻辑；不改写语法）。
- **禁止 `null` 与可变全局变量**：空值统一为 `Option<T>`；全局状态只能是 `static`，可变 `static` 必须通过原子类型、同步原语或 `unsafe` + `RawMem`（§8.1）。
- **pub 签名完整显式**：pub 的 `fn`/`const`/`static`/`struct`/`enum`/`cap` 必须写全类型、错误集合与 `uses`。私有函数必须写参数与返回类型，**不写** `uses`（由编译器推断，§5.6）。函数体内局部变量做确定性的局部推导。
- **无大括号结构体字面量**：一律用逐成员构造器 `Account(id: 1, balance: 0)`，消除 `if x == Foo {` 一类文法歧义。
- **表达式中不出现显式泛型实参**：类型实参通过类型标注提供（`let v: Vec<u8> = Vec.new()`），`<` 在表达式中永远是小于号。
- **唯一官方格式**：`faro fmt` 内置格式规则。

### 3.2 保留关键字（41 个）

| 分类 | 关键字 | 数量 |
| :--- | :--- | :---: |
| **模块与声明** | `mod`, `pub`, `use`, `fn`, `struct`, `enum`, `trait`, `impl`, `type`, `const`, `static`, `extern`, `cap` | 13 |
| **绑定、所有权与值形态** | `let`, `mut`, `self`, `inout`, `take`, `unique`, `view`, `unsafe` | 8 |
| **控制流与并发** | `if`, `else`, `match`, `for`, `in`, `while`, `return`, `break`, `continue`, `fail`, `await` | 11 |
| **能力、契约与编译期** | `uses`, `with`, `contract`, `require`, `ensure`, `onfail`, `invariant`, `decreases`, `comptime` | 9 |
| **合计** | — | **41** |

相对 v0.1：删除 `async`（由 `uses [Async]` 表达）；新增 `static`、`extern`、`self`、`view`、`in`、`fail`、`onfail`、`decreases`。

- 布尔字面量 `true`、`false` 是独立的字面量词法单元。
- 固定宽数值与基本类型：`u8 u16 u32 u64 usize i8 i16 i32 i64 isize f32 f64 bool char`，以及 `Never`（发散类型）。
- 内置泛型原语（普通类型名，非关键字）：`Option<T>`、`Shared<T>`、`Slice<T>`、`MutSlice<T>`、`Ref<T>`、`MutRef<T>`、`Ptr<T>`、`MutPtr<T>`、`Volatile<T>`、`Mmio<T>`、`Atomic<T>`、`Signal<T>`、`Handle<T>`。
- 文本类型：`str`、`String`（§4.8）。

### 3.3 预置名称（非关键字，按名字解析）

以下名称不是关键字，文法不依赖它们；它们在特定作用域内由名字解析预先声明，且不可被同名参数或变量遮蔽（违反报 `E_RESERVED_NAME_SHADOWED`）：

| 作用域 | 预置名称 |
| :--- | :--- |
| 契约子句（`require`/`ensure`/`onfail`/`invariant`/`decreases`） | `old(e)`、`forall(range, \|i\| p)`、`exists(range, \|i\| p)` |
| `ensure` 子句 | `result` |
| `onfail` 子句 | `err` |
| `trait` / `impl` / `cap` 体 | `Self` |
| `comptime` 块 | `size_of(T)`、`align_of(T)`（编译期可把类型作为实参传递） |
| 全局 prelude | `Some`、`None`、`Ok`、`Err`、`assert` |

### 3.4 封闭属性集

属性只能从下表选取，不可扩展：

| 属性 | 用途 |
| :--- | :--- |
| `@packed`、`@align(N)`、`@repr(C)` | 内存布局 |
| `@section("name")` | 链接段 |
| `@export("C")` | 以 C ABI 导出符号 |
| `@interrupt` | 中断服务入口 |
| `@panic_handler` | 裸机 panic 处理函数 |
| `@verify` | 启用 Tier 3 证明 |
| `@test` | 测试函数 |

### 3.5 核心文法骨架（非规范性）

完整 EBNF 与 LL(1) 冲突检测是 SP1 的交付物。下面的骨架固定了几处关键文法决策：

```ebnf
file        = { item } ;
item        = { attr } [ "pub" ] ( fn_decl | struct_decl | enum_decl | trait_decl | impl_decl
            | cap_decl | type_alias | const_decl | static_decl | extern_block | use_decl | mod_decl )
            | "comptime" block ;
attr        = "@" IDENT [ "(" ( literal | IDENT ) { "," ( literal | IDENT ) } ")" ] ;

fn_sig      = "fn" IDENT [ generics ] "(" [ params ] ")" [ "->" ret_type ] [ uses ] ;
fn_decl     = fn_sig [ contract ] block ;
generics    = "<" gparam { "," gparam } ">" ;
gparam      = IDENT [ ":" bound { "+" bound } ] | "cap" IDENT ;
params      = param { "," param } ;
param       = [ "inout" | "take" ] ( "self" | IDENT ":" type ) ;
ret_type    = type [ "!" type_path { "|" type_path } ] ;
uses        = "uses" "[" [ type_path { "," type_path } ] "]" ;
contract    = "contract" "{" { ( "require" | "ensure" | "onfail" ) expr } "}" ;

struct_decl = [ "unique" | "view" ] "struct" IDENT [ generics ] "{" { field | "invariant" expr } "}" ;
field       = [ "pub" ] IDENT ":" type [ "," ] ;
cap_decl    = "cap" IDENT ( "{" { fn_sig } "}" | "=" "[" type_path { "," type_path } "]" ) ;
impl_decl   = "impl" [ generics ] type_path [ "for" type ] [ uses ] "{" { fn_decl } "}" ;
static_decl = "static" [ "mut" ] IDENT ":" type "=" expr ;
extern_block= "extern" STRING "{" { fn_sig } "}" ;

type        = "static" type | "fn" "(" [ type { "," type } ] ")" [ "->" ret_type ] [ uses ]
            | "(" type { "," type } ")" | "[" type ";" expr "]" | type_path [ "<" type { "," type } ">" ] ;

stmt        = "let" [ "mut" ] pattern [ ":" type ] "=" expr
            | "return" [ expr ] | "fail" expr | "break" | "continue"
            | "while" expr { ( "invariant" | "decreases" ) expr } block
            | "for" [ "inout" ] pattern "in" expr block
            | "with" "{" binding { "," binding } "}" block
            | expr [ "=" expr ] ;
binding     = IDENT ":" [ "inout" ] expr ;
postfix     = primary { "." IDENT | "." "await" | "?" | "[" expr "]" | "(" [ args ] ")" } ;
args        = arg { "," arg } ;
arg         = [ IDENT ":" ] [ "inout" ] expr ;   (* 具名实参前缀经左因子化后为 LL(1) *)
primary     = literal | path | "(" expr { "," expr } ")" | "[" [ expr { "," expr } ] "]"
            | closure | "if" expr block [ "else" ( block | if_expr ) ] | "match" expr "{" { arm } "}"
            | "unsafe" block | "comptime" block | block ;
closure     = ( "||" | "|" [ cparam { "," cparam } ] "|" ) expr ;
cparam      = [ "inout" ] IDENT ;
```

未展开的非终结符（`pattern`、`arm`、`block`、`literal`、`path`、`type_path`、`bound`、`enum_decl`、`use_decl`、范围运算 `..`、定长重复数组 `[v; N]` 等）以及词法层换行自动语句分隔规则见完整规范 `spec/grammar/faro.ebnf` 与 `spec/grammar/lexer_spec.md`。

要点：结构体构造是普通调用；`.await` 是后缀，`f().await?` 的结合顺序唯一；`while expr {` 中，完整表达式之后的 `{` 不可能延续表达式；`||` 在前缀位置是零参闭包，在中缀位置是逻辑或；函数返回类型中若直接返回函数类型须用括号包裹 `-> (fn(...) -> T)` 以避免 `!`/`uses` 归属歧义。

### 3.6 四段式结构与 `faro audit`

每个顶层声明自上而下排布：`文档意图摘要 → 签名（所有权模式、! 错误集合、uses）→ contract 块 → 实现体`。

```faro
pub enum LedgerErr { Insufficient, Frozen }

pub struct Account {
    pub id: u64,
    pub balance: u64,
    pub frozen: bool,
    pub updated_at: u64,
}

/// 扣减账户余额并返回新余额；失败时账户余额与更新时间保持不变
pub fn debit(inout acc: Account, amount: u64) -> u64 ! LedgerErr uses [Clock]
contract {
    require amount > 0
    ensure  result == old(acc.balance) - amount
    ensure  acc.balance == result
    onfail  acc.balance == old(acc.balance)
    onfail  acc.updated_at == old(acc.updated_at)
} {
    if acc.frozen { fail LedgerErr.Frozen }
    if acc.balance < amount { fail LedgerErr.Insufficient }
    acc.balance = acc.balance - amount
    acc.updated_at = Clock.now()
    return acc.balance
}
```

AI 只维护 `.faro` 源文件；人类运行 `faro audit <path>`，编译器剥离实现体后输出（示意）：

```text
struct Account                         [trivial · sendable]
  pub id: u64 · pub balance: u64 · pub frozen: bool · pub updated_at: u64   (跨模块只读)
enum LedgerErr { Insufficient, Frozen }

pub fn debit(inout acc: Account, amount: u64) -> u64 ! LedgerErr
  uses [Clock]                         alloc: 否 · 挂起点: 否 · unsafe: 无
  errors (推断的精确变体): LedgerErr.Frozen | LedgerErr.Insufficient
  contract
    require amount > 0
    ensure  result == old(acc.balance) - amount
    ensure  acc.balance == result
    onfail  acc.balance == old(acc.balance)
    onfail  acc.updated_at == old(acc.updated_at)
  verification: Tier 2 ✓ · 契约杀伤率 <最近一次 faro test 结果> · Tier 3 未启用
```

审计视图的完整内容：
1. 导出类型、`invariant`、值形态标签（`trivial` / `shared` / `owned` / `unique` / `view`，以及 `sendable`）；
2. pub 函数签名：参数所有权模式、返回类型、错误集合及推断出的精确变体、展开后的 `uses`（含别名展开）；
3. 私有函数推断出的 `uses`（折叠显示）；
4. 完整 `contract` 块与验证状态（Tier 2 结果、契约杀伤率、Tier 3 证明 / 超时 / 反例）；
5. 能力绑定点清单：每个 `with` 绑定了哪个实现，以及该实现消化了哪些能力；
6. 不安全清单：`unsafe` 块、`Hardware.map` 地址、内联汇编、`static mut`、`extern` 调用；
7. `unique` 类型的 `discard` 行为。

---

## 4. 内存与资源模型

### 4.1 值形态

| 形态 | 如何得到 | 复制语义 | 典型用途 |
| :--- | :--- | :--- | :--- |
| **trivial** | 所有字段都是 trivial 的 struct/enum/元组；基本数值类型；`static str`；`Signal<T>`/`Handle<T>` | 隐式位拷贝 | 数值、协议帧头、坐标、句柄 |
| **shared** | `Shared<T>`、`String`，以及只含 trivial 与 shared 字段的复合类型 | 隐式复制 = 引用计数 +1，**只允许出现在声明（或推断出）`Alloc` 的函数中** | 不可变配置、AST、View 树 |
| **owned** | 含独占堆缓冲的类型（`Vec<T>`、`Map<K,V>`、可变缓冲），以及包含它们的复合类型 | 不可隐式复制；最后一次使用处移动；需要副本时显式 `.copy()`（深拷贝，需 `Alloc`） | 局部容器、请求体 |
| **unique** | `unique struct`；含 unique 字段的复合类型**必须**自身声明 `unique`；以 unique 类型实例化的泛型也是 unique | 不可复制；路径敏感线性（§4.5） | MMIO 令牌、DMA 缓冲、文件 / Socket |
| **view** | `view struct`、`str`、`Slice<T>`、`MutSlice<T>`、`Ref<T>`、`MutRef<T>`、捕获了借用的闭包；以 view 实例化的泛型也是 view | 只读视图可隐式复制；可变视图（`MutSlice`/`MutRef`）不可复制 | 解析器、迭代器、子串 |

结构相等 `==`：对不含浮点、`unique`、可变视图或闭包的类型自动可用。含浮点的类型需通过 `Eq` trait 的方法显式比较。

### 4.2 复制与移动规则

1. **隐式复制永不分配、永不深拷贝**：只有位拷贝（trivial）和引用计数加一（shared）两种。
2. **不声明 `Alloc` 的函数不分配内存，也不生成任何引用计数指令**：其中出现的 shared 值只能以只读借用形式使用（不能复制、移入或销毁）。
3. **owned 值**：`let b = a`、传给 `take` 参数、作为返回值时，若这是 `a` 的最后一次使用就移动；否则报 `E_USE_AFTER_MOVE`，已验证补丁给出 `.copy()`（需 `Alloc`）或调整顺序两种修法。
4. 调用点不写移动标记；所有权移交由被调函数的 `take` 参数声明。

### 4.3 参数传递与独占性

| 写法 | 语义 |
| :--- | :--- |
| `x: T`（默认） | 只读借用，零拷贝；调用期间实参冻结 |
| `inout x: T` | 独占可变借用，调用期间原地修改 |
| `take x: T` | 所有权移交；调用后原变量失效 |
| 方法接收者 | `self`、`inout self`、`take self`，规则同上 |

**调用点标注**：传给 `inout` 形参的实参必须在调用点写 `inout`（如 `debit(inout acc, 100)`），让每一处修改在调用点可见；方法接收者不写标注，但调用 `inout self` 方法要求接收者绑定为 `let mut`；传给 `take` 形参的实参不写标注（移动由 §4.2 检查）。

**独占性法则**：同一调用中，同一个根位置不能同时作为 `inout` 与任何其他实参出现。`swap(inout v[i], inout v[j])` 因同根 `v` 被拒绝，改用 `v.swap(i, j)`。

**位置表达式**：`v[i]`、`s.field`、`m.reg` 是位置，可以直接赋值或以 `inout` 传递。`let x = v[i]` 对可复制元素复制；对不可复制元素报错，并给出 `v.at(i)`（取视图）、`.copy()` 或 `v.take_at(i)` 三种补丁。

### 4.4 视图与第二类借用（无生命周期标注）

**借用可以**：作为局部变量；作为参数传递；存入 `view struct` 的字段；被非逃逸闭包捕获；跨越 `.await` 存活（帧由父作用域持有，§7.1）。

**借用不可以**：存入非 view 的 struct/enum 字段；存入 `Shared<T>`、`Vec<T>`、Store 或 `static`；被逃逸闭包捕获；写入任何参数的字段，除非该视图派生自同一个参数。

**`static` 视图例外**：类型为 `static str`、`static Slice<T>` 的值来自静态存储（字面量、`comptime` 生成的表），属于 trivial，可以存入任何位置。

**内容来源派生规则（返回视图时，全部由签名决定，无需推断）**：
1. 函数返回的视图，被视为派生自该调用的全部借用实参（只读与 `inout`）；
2. 若某个实参**本身是 view 类型**，则返回的视图派生自它的**内容来源**（它所借用的东西），而不是对这个实参本身的借用；
3. 返回对 view 类型参数自身存储的引用（例如 `Ref` 指向某个 view struct 的字段）一律禁止（`E_VIEW_SELF_REF`）；
4. 可变视图不按内容来源传递：经由 `inout self` 返回的 `MutRef`/`MutSlice` 视为派生自 `self` 本身，保证同一时刻至多一个可变视图；
5. 调用方在返回视图存活期间，对来源实参保持相应的冻结（只读）或独占（`inout`）。

调用方和被调方的检查都只看单个函数体加被调函数签名，仍然是函数级局部分析。

```faro
pub view struct Lexer {
    src: str,
    pos: usize,
}

pub view struct Word {
    pub text: str,
}

impl Lexer {
    pub fn new(src: str) -> Lexer {
        return Lexer(src: src, pos: 0)
    }

    /// 返回的 Word 派生自 self 的内容来源（即 src 的出处），而不是对 self 的借用
    pub fn next(inout self) -> Option<Word> {
        while self.pos < self.src.len() && self.src.byte_at(self.pos) == 0x20 {
            self.pos = self.pos + 1
        }
        if self.pos >= self.src.len() { return None }
        let start = self.pos
        while self.pos < self.src.len() && self.src.byte_at(self.pos) != 0x20 {
            self.pos = self.pos + 1
        }
        return Some(Word(text: self.src.slice(start, self.pos)))
    }
}

/// 零分配：返回的两个 Word 都是 input 的子串视图
fn first_and_last(input: str) -> (Option<Word>, Option<Word>) {
    let mut lx = Lexer.new(input)
    let first = lx.next()          // first 借用 input 的内容，不冻结 lx
    let mut last = first
    let mut next = lx.next()       // ✓ 持有 first 时仍可推进 lx
    while next != None {
        last = next
        next = lx.next()
    }
    return (first, last)
}
```

```faro
pub struct Cache {
    key: str,       // ✗ E_VIEW_IN_NON_VIEW：非 view 结构体不能持有借用视图
}                   //   补丁：改为 String（需 Alloc）、static str，或将 Cache 声明为 view struct
```

**`for` 循环内建**：`for x in xs` 逐个以只读视图绑定元素（可复制元素直接复制）；`for inout x in xs` 以独占方式逐个绑定可变元素。可变迭代由语言内建，不经由用户迭代器返回多个可变视图。

### 4.5 `unique`：路径敏感线性

- **正常退出路径**（`return`、块尾）：作用域内每个 unique 值必须已被消费（传给 `take` 参数、移入字段或容器、作为返回值）。未消费时报 `E_UNIQUE_NOT_CONSUMED`。
- **失败退出路径**（`fail`、`?` 传播）与**取消路径**（§7.4）：编译器按声明的逆序自动调用 `discard(take self)`。
- **trap / panic**：托管目标直接中止进程，裸机目标进入 `@panic_handler`；两种情况都不执行 `discard`。
- `discard` 默认按字段逆序依次 `discard` 各字段；类型可以自定义 `fn discard(take self)`，但不得失败、不得挂起，它所需的能力在每个隐式调用点检查。
- `Shared<T>` 的 `T` 不得是 unique。

这样设计的理由是：正常路径必须显式提交、关闭、释放，审计价值最高；错误路径自动清理，避免严格线性类型在 `?` 传播上的人体工学负担（Austral 的经验）。

### 4.6 共享与可变共享

**`Shared<T>`**：
- 要求 `T` **深度不可变**：不含 unique、视图、`Atomic`、锁或任何内部可变性。这使得引用环在构造上不可能出现，因此不需要循环回收器。
- `Shared.update(s, |inout v| ...)`：引用计数为 1 时原地修改（FBIP），否则复制一份再修改（需 `Alloc`）。由于 `s` 已被移入，闭包内无法引用它自身，因此不会造成环。
- 引用计数**默认非原子**；当值被 `spawn_parallel` 捕获而跨线程时，运行时将其对象图标记为 MT，此后改用原子操作（Lean 4 的做法）。

**可变共享状态**：通过 Store/Arena 加可拷贝句柄表达，禁止把可变状态塞进 `Shared<T>`。
- `Handle<T>` / `Signal<T>` 为 64 位：**32 位槽位索引 | 24 位代际 | 8 位 Store 标识**。槽位的代际计数用尽后，该槽位永久退役，不再复用。
- `store.get(h) -> Option<Ref<T>>`：句柄失效（代际不匹配或 Store 不匹配）时返回 `None`。
- `Ui.read(sig)`：失效时 trap（信号预期总是存活）；需要可失败语义时用 `Ui.try_read(sig) -> Option<T>`。
- Store 随宿主作用域确定性整块销毁；单个元素用 `store.remove(h)` 或 `Ui.dispose(sig)` 释放。

### 4.7 闭包

- **非逃逸（view）闭包**：捕获了借用的闭包属于 view，只能作为参数传递，不能存储或返回，可以修改被 `inout` 捕获的局部变量。
- **逃逸闭包**：不捕获借用。可复制的捕获值按复制规则复制，不可复制的捕获值在最后一次使用处移入。环境不可变（与 `Shared` 一样深度不可变），非空环境在堆上分配（需 `Alloc`）。闭包不能引用自身，因此不会成环。
- 闭包类型写作 `fn(A) -> B ! E uses [C]`。**闭包所需的能力在调用点解析**（动态作用域），不在创建时捕获。
- 要存储闭包，参数须声明为 `take f: fn() uses [Ui]`，且实参必须是逃逸闭包。

### 4.8 文本类型

| 类型 | 形态 | 说明 |
| :--- | :--- | :--- |
| `static str` | trivial | 静态存储的只读 UTF-8；字符串字面量默认是这个类型；零分配，可存入任何位置 |
| `str` | view | 借用的 UTF-8 视图（子串、解析输入）；`static str` 是它的子类型 |
| `String` | shared | 拥有的不可变文本，有静态与堆两种后备；在期望 `String` 的位置，字符串字面量直接定型为静态后备的 `String`（零分配）；运行时构造需 `Alloc` |

`String` 转视图需显式调用 `s.as_str()`。格式化使用 `String.fmt(template: static str, args: Slice<String>)`；当实参是数组字面量时，`comptime` 校验占位符数量与参数个数是否一致。

### 4.9 无 GC、无手动回收的代价（诚实声明）

“零 GC + 零生命周期标注 + 零手动 free”的代价被转移到了以下三处，AI 和人类都需要知道：

1. **表达力受限**：不能存储引用；共享数据不可变；双向链表、带父指针的树、观察者模式、有环的图都必须改用 Store + 句柄。
2. **部分错误从编译期移到运行时**：悬空句柄是被检测到的运行时错误（`None` 或 trap），本质上是不会破坏内存的“释放后使用”。Store 中的元素如果从不移除，就会出现**逻辑泄漏**，长期运行的服务需要以组件或请求为单位划分 Store。`faro run --store-stats` 报告 Store 增长情况。
3. **保守派生**：§4.4 的规则在“只从部分实参派生”的场景（如 `find(haystack, needle)`）会多冻结一些实参。变通做法是返回下标，可选的精化标注列为未决问题（§13）。

---

## 5. 能力系统（`cap` / `uses` / `with`）

Faro **刻意放弃**可恢复续体（`perform`/`resume`），只保留静态能力声明与作用域绑定。

### 5.1 声明与调用

```faro
pub cap Db {
    fn find_user(self, id: u64) -> User ! DbErr uses [Alloc, Async]
    fn insert_order(self, user_id: u64, amount_cents: u64) -> OrderId ! DbErr uses [Alloc, Async]
}
```

- 能力操作以 `Cap.op(args)` 调用，绑定的实现值作为接收者传入；声明了 `Async` 的操作必须 `.await`。
- 函数的 `uses` 必须覆盖函数体及全部被调函数所需能力的并集。
- **pub 函数不写 `uses` 即为纯函数**：不产生任何外部效应；但仍可能修改 `inout` 实参、trap 或不终止。

### 5.2 三类能力

| 类别 | 内置成员 | 规则 |
| :--- | :--- | :--- |
| **结构能力** | `Alloc`、`Async` | 决定代码生成（引用计数插桩、状态机）与延迟特性，**不可封装**，必须沿调用链一路显式传递；能力操作签名必须写出它需要的结构能力 |
| **环境能力** | `Clock`、`Fs`、`Net`、`Ui`、`Global`（访问含内部可变性的 `static`，§8.1），以及全部用户定义的 `cap` | 可经 `with` 绑定封装（§5.3） |
| **特权能力** | `Hardware`（MMIO、内联汇编、中断控制）、`RawMem`（原始指针、`static mut`）、`Ffi`（`extern` 调用） | 与环境能力一样可封装；对应的原始操作还必须位于 `unsafe { }` 块内 |

`Alloc` 是可实现的能力接口：托管目标由运行时提供，裸机目标由内核用 `with { Alloc: kernel_heap }` 绑定自己的分配器。

### 5.3 `with` 绑定与封装

```faro
impl Db for PgPool uses [Net] { ... }

with { Db: pg_pool } {
    create_order(req).await?
}
```

- `impl Cap for T uses [...]` 声明实现自身需要的**环境 / 特权能力**。这些能力在 `with` 绑定点检查并消化，不再向上传染；实现不得使用超出能力操作签名所声明的结构能力。
- 若能力含 `inout self` 操作，绑定须写 `with { Cap: inout v }`（`v` 为 `let mut`），在整个作用域内独占借用 `v`；否则以只读借用绑定。
- 实现方式：默认以**字典传递**（隐藏的上下文参数）实现；绑定在编译期静态唯一时由优化器去虚化。根据配置在运行时选择实现（如 PostgreSQL 或 SQLite）可以直接写。
- 测试替身零框架：`with { Db: fake_db, Clock: fixed_clock } { ... }`。

### 5.4 入口根能力

入口函数的 `uses` 只能取自其目标的根能力集合；用户定义的能力必须在入口内部用 `with` 绑定。

| 入口 | 根能力 |
| :--- | :--- |
| 托管 `pub fn main()` | `Alloc`、`Async`、`Clock`、`Fs`、`Net`、`Global`、`RawMem`、`Ffi`（GUI 应用另有 `Ui`） |
| `@test` 函数 | `Alloc`、`Async`、`Global`、`Hardware`、`Ui`（内置模拟 `Hardware`/`Ui` 测试根能力；其余能力必须用 `with` 绑定替身，测试天然隔离） |
| 裸机 `@export` 入口、`@interrupt`、`@panic_handler` | `Hardware`、`Global`、`RawMem`、`Ffi`（`Alloc` 须由内核用 `with` 绑定） |

### 5.5 能力多态与能力集别名

```faro
/// 能力变量 C：f 需要什么能力，map 就需要什么能力（外加 Alloc）
pub fn map<T, U, cap C>(xs: Slice<T>, f: fn(T) -> U uses [C]) -> Vec<U> uses [Alloc, C] { ... }

/// 能力集别名：audit 视图中总是展开显示
pub cap Backend = [Alloc, Async, Db]
```

### 5.6 可见性与推断

- pub 函数**必须**显式写 `uses`，这是审计边界。
- 私有函数**不写** `uses`，由编译器在模块内按调用图推断（最小不动点），并在 `faro audit` 与 IDE 内联提示中显示。每种可见性只有一种写法。

### 5.7 `trait` 与 `cap` 的分工

- **`trait` 描述“某个类型能做什么”**：静态分发、单态化，不携带效应。v0.2 不提供 trait 对象；异构集合用 `enum` 表达。
- **`cap` 描述“这段代码能对外部世界做什么”**：出现在 `uses` 中，由 `with` 绑定实现值，是唯一的运行时多态机制。

---

## 6. 错误、故障与契约

### 6.1 错误集合

- 可失败函数的返回类型写作 `T ! E1 | E2`，其中 `E*` 是普通 `enum`。编译为零开销的标签联合。
- 正常返回写 `return v`；错误返回写 `fail e`（`fail` 的类型是 `Never`，且 `e` 的类型必须属于声明的集合）。
- `?` 传播要求被调函数的错误集合是调用方错误集合的**子集**；错误值原样传递，不做转换。需要改写错误时显式 `match` 或 `.map_err(...)`。
- `match` 用 `Ok(v)` / `Err(e)` 穷尽处理，可以细分到具体变体（`Err(DbErr.NotFound)`）。
- `faro audit` 同时显示声明的集合和编译器推断出的精确变体。
- 禁止隐式异常与栈展开。

### 6.2 故障语义（trap / panic）

| 情形 | 语义 |
| :--- | :--- |
| 整数溢出、除零、移位量 ≥ 位宽 | 所有构建模式下 trap；需要其他语义时显式调用 `wrapping_*`、`checked_* -> Option<T>`、`saturating_*` |
| 数组 / 切片越界 | Tier 1 能证明安全时消除检查，否则插入运行时检查并 trap |
| 契约违反 | 按 §6.4 的策略检查，违反即 trap，并报告契约编号 |
| 分配失败 | `Shared.new`、`vec.push` 等 trap；可失败版本为 `Shared.try_new(...) -> Shared<T> ! AllocErr`、`vec.try_push` 等；`faro check --profile=kernel` 对会 trap 的分配给出警告 |
| panic（含 `assert` 失败、`Ui.read` 读到失效句柄） | **panic = abort**，无栈展开。托管目标打印诊断后中止进程；裸机目标调用 `@panic_handler` |

**错误（`! E`）是可恢复的失败通道；trap / panic 表示程序缺陷，不可恢复。**

### 6.3 契约

```faro
pub fn f(...) -> T ! E uses [...]
contract {
    require <expr>      // 前置条件
    ensure  <expr>      // 正常返回后成立；可用 result 与 old(e)
    onfail  <expr>      // 以错误返回后成立；可用 err 与 old(e)，用于声明原子性 / 回滚保证
} { ... }
```

- 契约表达式必须是纯的：只能调用纯函数，不能 `fail`，不能修改状态。
- `old(e)` 要求 `e` 可隐式复制（快照不分配）；在不声明 `Alloc` 的函数中，`e` 必须是 trivial。
- 契约中的算术与普通代码一样，溢出即 trap，并视为契约违反。
- **类型不变量** `invariant <expr>`（写在 struct 体内），检查点：
  1. 逐成员构造时（构造器隐含对应的 `require`）；
  2. 定义模块内任何以 `inout` 或 `take` 接收该类型的函数（含方法）在每条退出路径上。
- **`pub` 字段跨模块只读**：跨模块写入必须经过方法，因此不变量无法从外部绕过。只有当全部字段都是 `pub` 时，模块外才能使用逐成员构造器。
- 契约是可选的，但不应与不变量重复（示例中不再出现 `invariant x > 0` 加 `require x > 0` 这种写法）。

### 6.4 发布模式策略

- `faro build --contracts=pub|all|none`，默认 `pub`：检查 pub 函数的 `require` 与 pub struct 构造时的 `invariant`；`ensure`、`onfail` 和私有函数的契约只在 debug 与 `faro test` 中检查。
- 经 Tier 3 证明成立的契约在任何模式下都不生成运行时检查。
- **契约永远不是内存安全的前提**：越界检查、独占性、视图规则、线性检查都独立于契约。在 `--contracts=none` 下，违反契约只会导致逻辑错误，不会破坏内存。

### 6.5 三档渐进验证

- **Tier 1（编译期，增量毫秒级目标）**：类型、视图与内容来源派生、独占性、`unique` 路径敏感线性、`uses` 能力、错误集合子集关系、`match` 穷尽性、可证明的边界检查消除。
- **Tier 2（debug 与 `faro test` 默认开启）**：全部契约编译为运行时断言。`faro test` 依据 `require` 生成边界输入与属性测试，以 `ensure`/`onfail`/`invariant` 为判定依据，并对实现体做变异测试，计算**契约杀伤率**（被契约与测试捕获的变异体比例），写入审计视图。
- **Tier 3（`@verify` 按需开启，交给 Z3 等 SMT 求解器）**：
  - 支持 `forall`/`exists`、循环 `invariant`、`decreases`（循环与递归的终止性度量）；
  - **v0.2 只承诺证明纯函数，以及只含 `inout` 整数 / 数组的程序**；分配器、锁、并发、硬件交互所需的幽灵状态与分离逻辑推迟到 v0.3 之后评估（参考 Verus、SPARK）；
  - 证明超时或找到反例时，以 JSON 返回给 AI，不阻塞常规编译。

---

## 7. 并发

### 7.1 异步：`uses [Async]` + 后缀 `.await`

- 不再有 `async` 关键字。一个函数可能挂起，当且仅当它的 `uses` 中有 `Async`。
- 调用这样的函数必须**立即** `.await`（如 `Db.find_user(id).await?`），或在 `task.scope` 中派生任务。**future 不是一等值**：不能存储、返回或稍后再 await。
- 因此异步帧总是由调用者（或父作用域）持有，借用可以安全地跨越 `.await`，不存在自引用 future 的问题。
- MIR 阶段编译为无栈状态机：服务端接 `epoll`/`kqueue`（`io_uring` 见 §7.4），Wasm 接 Promise。

### 7.2 结构化作用域

```faro
task.scope(|s| {
    s.spawn(|| load_profile(inout profile).await)  // 同线程协作任务，可借用父作用域的局部变量
    s.spawn_parallel(|| checksum(data))          // 跨线程任务，捕获值必须是 Sendable
}).await?
```

- 不存在孤儿任务：所有子任务都在 `task.scope` 内派生。作用域的句柄 `s` 是 view，派生的闭包可以借用父作用域的局部变量；独占性法则在派生点检查（两个任务不能同时以 `inout` 捕获同一个变量）。
- 父作用域退出、超时或任一子任务以错误结束时，其余子任务在下一个 `.await` 点被取消（§7.4），然后错误向上传播。

### 7.3 Sendable 与并行

- `Sendable` 是编译器按结构推导的分类，在审计视图中显示。
  - 非 Sendable：`Signal<T>`（绑定在单线程的 UI Store 上），以及视图中含非 Sendable 内容的类型。
  - Sendable：trivial 值、`Handle<T>`（普通数据）、`Shared<T>`（跨线程时 MT 标记）、`Atomic<T>`、同步原语。
- 由于独占性法则和“内部可变性只能经由原子类型与同步原语”，多个并行任务共享同一个只读借用不会产生数据竞争。

### 7.4 取消与完成式 I/O

- 取消是协作式的，只发生在 `.await` 点；被取消任务帧中存活的 unique 值按 §4.5 执行 `discard`。
- 完成式 I/O（`io_uring`）的缓冲区**必须以 `take` 移交所有权**，完成时再归还：`let (n, buf) = Net.read(sock, buf).await?`。取消时缓冲区仍归运行时所有，直到内核完成该操作后才丢弃。借用式缓冲区不允许用于完成式 I/O。

---

## 8. 系统编程设施

### 8.1 `static`

```faro
static TICKS: Atomic<u64> = Atomic.new(0)          // 线程安全，可在任何地方访问
static BANNER: static str = "faro kernel v0"
static mut BOOT_STACK: [u8; 16384] = [0; 16384]    // 只能在 unsafe 块内访问，且需 uses [RawMem]
```

- 初始化表达式必须能在编译期求值。
- 非 `mut` 的 `static` 必须是 Sendable，且深度不可变或属于同步原语。
- 读取深度不可变的 `static`（如 `BANNER`）不需要能力，不影响函数的纯度；访问含内部可变性的 `static`（原子类型、同步原语）需要 `uses [Global]`，因此“pub 函数不写 `uses` 即为纯函数”（§5.1）依然成立。
- `static` 中不能存放 `Shared<T>` 或任何需要 `Alloc` 的值。

### 8.2 原子操作与同步原语

- `Atomic<T>` 只接受整数类型与 `bool`；操作显式给出内存序：`a.fetch_add(1, Ordering.Relaxed)`、`a.load(Ordering.Acquire)`、`a.compare_exchange(...)`。内存模型采用 C11 内存模型（与 C11 后端一一对应）。
- 标准库的 `SpinLock<T>`、`Mutex<T>` 基于 `Atomic` 与 `unsafe` 实现，只提供闭包式 API：`lock.with(|inout data| ...)`，不暴露守卫对象。
- **内部可变性只能经由 `Atomic<T>` 与标准库同步原语获得**，而这两者都不能放入 `Shared<T>`（§4.6）。

### 8.3 MMIO

- `Mmio<T>` 是内置的 unique 令牌，持有寄存器块的基地址；`T` 是只描述布局的 `@repr(C)` 结构体。
- 获取令牌是唯一的不安全点：`let regs: Mmio<Ns16550Regs> = unsafe { Hardware.map(0x1000_0000) }`（需 `uses [Hardware]`）。安全前提“该地址确实存在这个寄存器块，并且全程序只映射一次”由书写 `unsafe` 的那一行承担，并出现在审计视图中。
- 经由 `Mmio<T>` 的字段访问得到位于固定地址上的位置；其中 `Volatile<U>` 字段只能 `.read()` / `.write(v)`，需要 `uses [Hardware]`，但**不需要** `unsafe`。布局结构体中的非 `Volatile` 字段只能作为保留填充，不可访问。
- 内联汇编：`unsafe { Hardware.asm("wfi") }`。

### 8.4 FFI 与原始指针

```faro
extern "C" {
    fn memcmp(a: Ptr<u8>, b: Ptr<u8>, n: usize) -> i32
}

@export("C")
pub fn faro_ledger_debit(...) -> i32 uses [...] { ... }
```

- 调用 `extern` 函数需要 `unsafe` + `uses [Ffi]`；创建（来自整数地址）与解引用 `Ptr<T>`/`MutPtr<T>` 需要 `unsafe` + `uses [RawMem]`。
- `@repr(C)`、`@packed`、`@align(N)` 控制布局；`@export("C")` 导出 C ABI 符号。

### 8.5 中断与 panic 处理

```faro
@interrupt
pub fn timer_isr() uses [Global] {
    TICKS.fetch_add(1, Ordering.Relaxed)
}

@panic_handler
pub fn on_panic(info: PanicInfo) -> Never uses [Hardware] {
    while true { unsafe { Hardware.asm("wfi") } }
}
```

中断服务函数没有调用者传入的参数，需要的状态通过 `static`（原子类型或同步原语）获取。

---

## 9. 全栈示例

### 9.1 裸机：串口驱动与内核入口（零 `Alloc`）

```faro
/// ns16550 寄存器布局（只描述布局，不持有地址）
@repr(C)
pub struct Ns16550Regs {
    thr: Volatile<u8>,      // +0 发送保持寄存器
    _reserved: [u8; 4],     // +1..+4
    lsr: Volatile<u8>,      // +5 线路状态寄存器，bit5 = THRE（发送保持寄存器空）
}

comptime { assert(size_of(Ns16550Regs) == 6) }

/// 上层代码只依赖 Uart 能力，不接触 Hardware
pub cap Uart {
    fn write_byte(inout self, b: u8)
}

pub unique struct Ns16550 {
    regs: Mmio<Ns16550Regs>,
}

impl Ns16550 {
    pub fn new(take regs: Mmio<Ns16550Regs>) -> Ns16550 {
        return Ns16550(regs: regs)
    }
}

impl Uart for Ns16550 uses [Hardware] {
    fn write_byte(inout self, b: u8) {
        while (self.regs.lsr.read() & 0x20) == 0 {}
        self.regs.thr.write(b)
    }
}

fn console_print(s: str) {                  // 私有：uses [Uart] 由编译器推断
    for b in s.bytes() { Uart.write_byte(b) }
}

@export("C")
@section(".text.boot")
pub fn kmain() -> Never uses [Hardware] {
    // 全工程唯一的不安全声明：QEMU virt 平台在该地址有一个 ns16550，且只映射一次
    let regs: Mmio<Ns16550Regs> = unsafe { Hardware.map(0x1000_0000) }
    let mut uart0 = Ns16550.new(regs)
    with { Uart: inout uart0 } {            // Hardware 在此处被 Uart 能力封装
        console_print("hello, faro\n")
    }
    while true {}
}
```

审计视图给出：唯一的 `unsafe` 位置（`kmain`，地址 `0x1000_0000`），唯一的 `Hardware` 消化点（`with { Uart: inout uart0 }`），以及 `console_print` 推断出的 `uses [Uart]`（不分配，无挂起点）。

### 9.2 服务：错误集合、能力与测试

```faro
// cap Db 的声明见 §5.1，能力集别名 Backend 见 §5.5
pub enum DbErr { NotFound, Timeout, Conflict }
pub enum ApiErr { UserNotFound }

pub struct User {
    pub id: u64,
    pub name: String,
}

pub struct OrderId {
    pub raw: u64,
    invariant raw > 0
}

pub struct OrderReq {
    pub user_id: u64,
    pub amount_cents: u64,
    invariant amount_cents > 0
}

/// 创建订单：外部依赖 = Backend；失败种类 = ApiErr | DbErr
pub fn create_order(req: OrderReq) -> OrderId ! ApiErr | DbErr uses [Backend] {
    let user = match Db.find_user(req.user_id).await {
        Ok(u) => u,
        Err(DbErr.NotFound) => fail ApiErr.UserNotFound,
        Err(e) => fail e,
    }
    return Db.insert_order(user.id, req.amount_cents).await?
}

@test
fn missing_user_maps_to_api_err() {         // FakeDb 是测试模块中实现了 Db 的普通类型
    let db = FakeDb.empty()
    with { Db: db } {
        let r = create_order(OrderReq(user_id: 7, amount_cents: 100)).await
        assert(r == Err(ApiErr.UserNotFound))
    }
}
```

### 9.3 UI：视图函数与 `Signal<T>`

```faro
/// 视图函数只读取状态并返回不可变的 View 树；状态更新只发生在事件闭包中
pub fn counter_view(count: Signal<i32>) -> View uses [Alloc, Ui] {
    let label = String.fmt("Count: {}", [Ui.read(count).to_string()])
    return ui.vstack(gap: 12, children: [
        ui.text(label),
        ui.button(label: "Increment", on_click: || Ui.update(count, |v| v + 1)),
    ])
}
```

`on_click` 闭包只捕获 trivial 的 `count`，属于逃逸闭包，存入 View 树；`"Increment"` 在期望 `String` 的位置定型为静态后备的 `String`，不分配。（`std.ui` 不在 v1 范围内，此例用于约束语言设计不为 UI 引入专属语法。）

### 9.4 Tier 3：可证明的纯函数

```faro
/// 返回首个等于 key 的下标
@verify
pub fn find(xs: Slice<u32>, key: u32) -> Option<usize>
contract {
    ensure match result {
        Some(i) => i < xs.len() && xs[i] == key,
        None    => forall(0..xs.len(), |j| xs[j] != key),
    }
} {
    let mut i: usize = 0
    while i < xs.len()
        invariant i <= xs.len()
        invariant forall(0..i, |j| xs[j] != key)
        decreases xs.len() - i
    {
        if xs[i] == key { return Some(i) }
        i = i + 1
    }
    return None
}
```

---

## 10. AI-Native 工具链

### 10.1 总体架构

```mermaid
flowchart TD
    subgraph Agent_Loop["AI 协同协议层"]
        PRIMER["faro spec --ai（核心手册 ≤ 6k tokens）"]
        AUDIT["faro audit（契约审计视图）"]
        MCP["faro mcp（speculative_check / query_audit / std_lookup / blast_radius / run_contracts / explain）"]
        JSON_DIAG["faro check --json（稳定错误码 + 已验证补丁）"]
    end

    subgraph Frontend["增量查询式前端（Rust 实现，Salsa 架构）"]
        CST["容错 Lexer / LL(1) Parser → CST/AST"]
        HIR["Typed HIR：类型 / 视图与独占性 / unique 线性 / uses 能力 / 错误集合"]
        VERIFY["Tier 2 属性测试与变异测试 · Tier 3 @verify → Z3"]
    end

    subgraph Middle["统一中端（MIR）"]
        MIR["Perceus RC + FBIP / 无栈状态机 / 契约降级 / 能力字典传递与去虚化"]
        INTERP["MIR 解释器（Phase 0b 评测；模拟 MMIO、单线程执行器）"]
    end

    subgraph Backends["后端（按阶段）"]
        C11["v1 主后端：C11（托管 + freestanding）"]
        WASM_C["v1 Wasm：C11 → clang wasm32"]
        LATER["v1 之后：Cranelift（开发）/ LLVM（发布）/ 原生 Wasm"]
    end

    Agent_Loop <--> Frontend
    CST --> HIR
    HIR --> VERIFY
    HIR --> MIR
    MIR --> INTERP
    MIR --> C11
    C11 --> WASM_C
    MIR -.-> LATER
```

### 10.2 AI 手册与“假朋友”诊断

**`faro spec --ai`**：随编译器内置，核心部分 **≤ 6,000 tokens（目标 4,000）**，覆盖关键字、值形态与复制规则、参数约定、视图规则、能力、错误集合、契约，以及“假朋友”对照表。标准库 API 不放进手册，而是通过 MCP `std_lookup` 按需查询：没有语料的语言，主要失分点是模型编造标准库 API，而不是语法。

**“假朋友”诊断**：Faro 的表面语法接近 Rust，模型会习惯性写出 Rust 写法。编译器为这些写法分配专用错误码（`E_RUSTISM_*`），并给出已验证的补丁：

| 模型写出的 Rust 写法 | Faro 写法 |
| :--- | :--- |
| `&x`、`&mut x` | 只读：直接传 `x`（默认只读借用）；可变：形参声明 `inout`，调用点写 `inout x` |
| `x.clone()` | `x.copy()`（仅 owned 类型需要，且需 `Alloc`） |
| `'a`、`&'a T` | 删除；视图类型按 §4.4 自动处理 |
| `Result<T, E>`、`return Err(e)` | `T ! E`、`fail e` |
| `Foo { a: 1 }` | `Foo(a: 1)` |
| `println!`、`format!`、`vec![]` | 无宏：`String.fmt(...)`、`Vec.new()` |
| `a + b`（字符串） | `String.fmt("{}{}", [a, b])` |
| `async fn`、`x.await` | `uses [Async]`；`.await` 写法相同 |
| `impl Trait` / `dyn Trait` | 泛型参数 / `enum` 或 `cap` |
| `Vec::<u8>::new()` | `let v: Vec<u8> = Vec.new()` |
| `x as u64` | `u64.from_u32(x)` |

### 10.3 结构化 JSON 诊断与已验证补丁

- `faro check --json`：单文件编辑的增量检查目标延迟 **< 50ms**（只做前端检查，不生成代码），在 Phase 0 中实测。
- 每条诊断包含：`code`（稳定的机器错误码）、`span`（文件与字节偏移）、`message`、`context`（最小结构化约束差异）、`verified_patches[]`。`verified: true` 表示应用补丁后**整个工作区**检查通过；未通过时给出 `blocked_by`。

```json
{
  "ok": false,
  "elapsed_ms": 12,
  "diagnostics": [
    {
      "code": "E_CAP_MISSING",
      "severity": "error",
      "span": { "file": "kernel/console.faro", "start": 214, "end": 251 },
      "message": "Call to 'String.fmt' requires structural capability 'Alloc', which pub fn 'console_log' does not declare.",
      "context": { "fn": "console_log", "declared_caps": ["Uart"], "missing_cap": "Alloc", "cap_kind": "structural" },
      "verified_patches": [
        {
          "title": "Format without heap allocation",
          "verified": true,
          "edits": [
            { "file": "kernel/console.faro", "start": 214, "end": 251,
              "replacement": "console_print(\"tick=\"); console_print_u64(n)" }
          ]
        },
        {
          "title": "Declare Alloc on console_log",
          "verified": false,
          "blocked_by": "E_CAP_MISSING at kernel/main.faro: kmain has no Alloc root on target riscv64-bare",
          "edits": [
            { "file": "kernel/console.faro", "start": 120, "end": 120, "replacement": "Alloc, " }
          ]
        }
      ]
    }
  ]
}
```

### 10.4 MCP 服务（`faro mcp`）

| 工具 | 作用 |
| :--- | :--- |
| `query_audit(module)` | 只返回模块的导出签名、能力、错误集合与契约 |
| `std_lookup(symbol)` | 查询标准库符号的签名、能力与契约（可以理解为标准库的审计视图） |
| `speculative_check(edits)` | 在内存中应用补丁并运行完整前端检查，返回 JSON 诊断，不改写工作区 |
| `blast_radius(symbol)` | 改动某符号会波及的调用点、能力传递链与受影响的契约 |
| `run_contracts(symbol)` | 对单个函数运行 Tier 2 属性测试 / 变异测试，或 Tier 3 证明 |
| `explain(code)` | 返回某个错误码的规则说明与正反例 |

### 10.5 编译性能策略

- 无宏，无过程宏展开；顶层签名完整（私有函数的 `uses` 推断只在模块内进行），函数体可以独立、并行地检查；借用检查是函数级局部分析。
- 泛型单态化；能力默认字典传递，绑定静态唯一时去虚化，避免按 `with` 组合成倍实例化。
- `faro check` 不生成代码；debug 构建的 C11 用低优化级别编译。v1 之后由 Cranelift 承担开发期快速编译。

---

## 11. 性能模型（可预测性规则）

| 规则 | 保证 |
| :--- | :--- |
| 隐式复制只有位拷贝或引用计数加一 | 不会出现隐藏的深拷贝 |
| 深拷贝只能写 `.copy()`，且需要 `Alloc` | 每一次 O(n) 复制都在源码中可见 |
| 不声明（且推断不出）`Alloc` 的函数 | 零分配、零引用计数指令 |
| 引用计数默认非原子；跨线程时 MT 标记后才用原子操作 | 单线程代码不为并发付费 |
| 默认只读借用、`inout` 原地修改 | 传参零拷贝 |
| 能力字典传递 + 去虚化 | 运行时选择实现时只有一次间接调用 |
| release 默认只检查 pub 的 `require` | 契约开销集中在 API 边界；Tier 3 证明过的契约零开销 |
| 溢出与越界检查 | 有小的固定开销；可证明时消除 |
| 句柄访问 | O(1) 索引 + 代际比较 |

---

## 12. Phase 0 验证门禁

在投入后端、内核或渲染器之前，必须用数据证明语言设计达到了“AI 写得稳、人类审得准”。

### 12.1 Phase 0a：便宜的早期验证（SP1 内完成，不需要代码生成）

- **交付物**：完整 EBNF（通过 LL(1) 冲突检测）、AI 手册、**只做检查的最小前端**（解析、类型、视图 / 独占性、`unique`、能力、错误集合）。
- **压力题**：专门针对 §4.4、§4.6 的设计风险，三类各 5 题——零分配解析器、图结构（Store + 句柄）、UI 表单状态（`Signal` 与派生状态）。
- **测试条件**：每题每个模型至少 5 次采样，使用 2–3 个主流模型；只提供 AI 手册与 `faro check --json` 反馈，最多 3 轮修复。
- **门槛**：
  - 3 轮内通过检查的比例 ≥ 85%；
  - 解析器与图结构两类题，与 Rust 同题基线（同样的手册预算和 `cargo check --message-format=json` 反馈循环）相比，修复轮数不更多；
  - 统计变通写法的出现频率（为绕开视图规则改用下标、多余的 `.copy()` 等），频率高的规则族必须回到 §4.4 / §4.6 修订。
- **未通过时**：修订核心规范，不进入 SP2 的后续工作。

### 12.2 Phase 0b：AI 可写性基准（SP2 内，基于 MIR 解释器）

- **题库**：≥ 30 题，覆盖四类（裸机 / 系统，使用模拟 MMIO；算法与解析器；并发与服务，使用单线程执行器与能力替身；UI 状态流，只测 View 树与 Signal，不渲染）。其中 **≥ 30% 由第三方编写，且在评测前对语言设计者保密**。
- **判定**：使用出题人编写的**隐藏参考测试**，不使用 AI 自己写的契约生成的测试。
- **基线**：同一题目、同样的反馈循环和轮数预算，分别用 Rust 与 Zig 完成。
- **指标**：pass@1、pass@3、平均修复轮数、按错误码统计的错误分布（含 `E_RUSTISM_*`）、token 消耗、契约杀伤率。
- **门槛**：
  - Faro 的 pass@3 ≥ 85%，且不低于 Rust 基线；
  - 平均修复轮数比 Rust 基线低 ≥ 30%；
  - 同一错误码在不同题目中出现超过 3 次，必须回溯修订语言规范，而不是加长 Prompt 掩盖；
  - 核心题的契约杀伤率 ≥ 80%。

### 12.3 人类审计基准：缺陷植入实验

v0.1 的“四问六十秒”只能证明签名里写了这些信息，不能证明人类只看审计视图就能放心不读实现。v0.2 改为：

- **材料**：4 个跨层模块（驱动、账本服务、并发调度、UI 表单），每个模块植入 2–3 个能通过编译的缺陷，例如契约过弱而漏掉业务规则、遗漏 `onfail` 回滚保证、多声明的能力、错误变体处理不当。
- **对照**：≥ 6 名审阅者。Faro 组只看 `faro audit` 视图（必要时可展开某个函数）；对照组在相同时间预算内审阅 Rust / Go 的完整代码。
- **指标与门槛**：
  - Faro 组的缺陷检出率 ≥ 对照组，且用时 ≤ 对照组的 50%；
  - 事实性四问（60 秒内作答，准确率 ≥ 95%）：
    1. 是否分配堆内存、是否存在挂起点？（忙等与不终止不在静态保证范围内）
    2. 依赖哪些外部副作用，在哪里绑定？
    3. 可能返回哪些失败变体，失败后保证什么状态？
    4. 不安全操作在哪些精确位置？

---

## 13. 未决问题（v0.3 待定）

1. 泛型细节：关联类型、一致性 / 孤儿规则、`comptime` 类型反射的边界（无宏条件下的序列化等派生需求）。
2. 模块、包与构建系统；跨包增量编译。
3. 内容来源派生规则（§4.4）的可选精化标注，用于缓解过度保守。
4. `view` 与 `unique` 的组合（守卫类对象）是否开放。
5. Tier 3 的幽灵状态与分离逻辑（分配器、锁、驱动的证明）。
6. Store 的回收策略：组件级 / 请求级 Store、弱句柄。
7. FFI 回调与 C 指针的生命周期约定。
8. 浮点相等与排序语义；Unicode 与文本 API 细节。
9. `faro fmt` 规范格式与 EBNF 的一致性测试。

---

## 14. 下一阶段

本规范审阅通过后进入 **writing-plans** 阶段。首份实施计划只覆盖 **SP1 + Phase 0a**：

1. 完整 EBNF 与 LL(1) 冲突检测；
2. `ai-primer.md`（≤ 6k tokens，含“假朋友”对照表）；
3. 只做检查的最小前端（解析、类型、视图 / 独占性、`unique`、能力、错误集合）与 `faro check --json`；
4. 15 道压力题、Rust 同题基线与评测脚本。

Phase 0a 门禁通过后，再为 SP2（完整前端、`faro audit`、`faro mcp`、MIR 解释器、Phase 0b）制定计划。
