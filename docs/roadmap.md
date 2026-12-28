# Faro 规划

基线：2026-12-25，提交 `c1ec9ab`。进度：30 批全部完成，之后又加了 E 部分。

缺口来自三处：52 个小程序逐个试常见写法和功能；代码里标 `shortcut:` 的已知限制；各平台的编译和 CI 情况。
标题后面是做完那一批的提交号。

## 每一批都要满足

- 只用 Faro 和 ISO C11，测试工具可用 Python 和 sh。C 代码零警告，程序零泄漏，检查零误报。
- 语法改动保持 LL(1) 无冲突；`spec/ai-primer.md` 不超过 6000 token（现约 3877），`spec/ai-std-card.md` 不超过 1500（现约 1375）。
- 新功能在 C 和 WASI 两个后端结果一致；某个后端做不到时，编译时说清楚。
- 新错误码写进 `spec/errors.md`；用户能看到的改动写进 `CHANGELOG.md` 和 `docs/guide.md`；标准库改动后重新生成 `docs/std-api.md`。
- 修错要有测试，且测试在旧编译器上失败。
- 自举到固定点后才更新 `bootstrap/faroc.c`。本地门禁和 CI 全部任务绿了才算完成。

## 顺序

1. A4：把常用的 `Option`、`Result` 方法补完
2. A5 到 A7：语言表达力
3. D1 到 D5：GUI 的核心，加 macOS 和 Linux
4. C1、C2，然后 D7、D8：iOS 和 Android，先平台后界面
5. C3 到 C6，然后 D6：Windows，先平台后界面
6. B1 到 B5：库和工具
7. C7、C8：WASI
8. C9、C10：裸机

共 30 批，全部完成。硬性依赖：D2 到 D8 依赖 D1；D6 依赖 C3 到 C6；D7 依赖 C1；D8 依赖 C2。其余可以换顺序。

时间参考：一批的本地自举加门禁实测 6 到 16 分钟（看机器忙不忙），CI 约 17 分钟。写代码和返工另算。

---

## A. 语言和标准库

### A1 修错（完成，`c1ec9ab`）

**1. `main` 返回 `Err` 被吞掉，最先修。** 程序不打印错误，退出码是 0。

```text
enum E { Bad }
fn f() -> Result<(), E> { return Err(E.Bad) }
fn main() -> Result<(), E> {
    f()?
    return Ok(())
}
```

- 目标：错误写到标准错误，退出码 1。`main() -> i32` 已正确，不动。
- 入口：`compiler/faroc/src/codegen.faro` 里 `(void)faro_fn_main();` 一处；WASI 的入口在 `lower.faro`。
- 结果：错误连同内容一起打印，例如 `Bad("why")`。

**2. 泛型枚举字面量不按结果类型推断。** `let e: E<u8> = same(E.A(1))` 报 `expects E<u8>, found E<i64>`。

- 入口：`typeck.faro` 的 `tc_enum_type`。列表和结构体字面量已修好，沿用 `tc_struct_lit` 里 `array_len = 1` 标记「类型还没定」的做法。

**3. 闭包里的循环不变式只报 `SKIPPED`。**

- 入口：`verify.faro` 的 `vfy_states_invariant` 及其调用处。
- 结果：能证明的给 `PROVED`。闭包没法写 `require`，外层函数保证的条件验证器看不到，所以依赖外部值又证不出的仍是 `SKIPPED`，不会误报失败。
- 留下的缺口：把外层已知的条件带进闭包，这类就能证明。等有人需要再做。

### A2 数字（完成，`c1ec9ab`）

- `f64`、`f32`：`sqrt`、`pow`、`exp`、`log`、三角函数、`floor`、`ceil`、`round`、`trunc`。
- `str.parse_f64() -> Option<f64>`，舍入必须正确；与 `to_string` 来回转换得到同一个值。
- 格式化：保留 N 位小数、十六进制和二进制输出、左右补齐。
- 难点：`sqrt` 和取整有机器指令；三角、指数、对数在 WASI 和原生后端没有 C 数学库，要用 Faro 自己实现并规定误差上限。
- 验收：各后端结果逐位一致，进差分测试；`parse_f64` 用随机值对照 Python。
- 结果：`tan` 误差最多 3 个末位单位，其他函数最多 1 个；`parse_f64` 与 Python 对照 12000 个值全对。
- 暂不做：`i128`、`u128`（现在报 `E_UNKNOWN_TYPE`），等有实际需要。

### A3 文本（完成，`c1ec9ab`）

- `to_upper`、`to_lower` 支持 Unicode，包括一个字符变多个的情况（`ß` 变 `SS`）。数据表由 Unicode 官方文件生成，注明版本。
- 多行字符串，原样字符串（不处理反斜杠）。
- 字符串插值：用新前缀，例如 `f"n = {n}"`。普通字符串里的 `{n}` 现在就是字面文本，含义不能变。
- 结构体和枚举的调试文本：现在 `p.to_string()` 报没有这个方法，需要能自动得到一份可读的文本。
- 结果：插值用 `f"…"`，里面的变量能跟着改名，报错指到确切位置。除 `unique` 外所有值都有 `to_string()`，泛型函数里也能用。

### A4 Option 和 Result（完成，`d8ed4fd`）

- `Option` 已有 `is_some`、`is_none`。补 `map`、`and_then`、`filter`、`ok_or`、`unwrap_or`。
- `Result` 补 `is_ok`、`is_err`、`map`、`map_err`、`and_then`、`unwrap_or`、`ok`。
- 容器已能写 `impl`，优先放 `std/core`，不动编译器。
- `?` 也能用于返回 `Option` 的函数（现在报 `'?' needs a Result`）。
- `unwrap` 仍然不提供，保留现有的 `E_RUSTISM_UNWRAP`。

### A5 match（完成，`110187c`）

- `1 | 3 =>`、`1..=5 =>`、`x if x > 2 =>`、`P(x, y) =>`。
- 入口：`parser.faro` 的 `p_parse_pattern`、`p_parse_match_pattern`；`codegen.faro` 的 `cg_emit_match_cond`、`cg_emit_match_binds`；另有 `typeck.faro`、`lower.faro`、`verify.faro`。
- 穷尽检查要算上范围和多选；带 `if` 的分支不算覆盖。
- 结果：全部在 `typeck.faro` 里降成现有的 `match` 加 `if`，各后端和验证器没动。模式里的数最大到 9223372036854775807，`u64` 更大的值用 `n if n == …`。

### A6 类型（完成，`abff09f`）

- **枚举直接包含自己**：`enum L { Nil, Cons(i64, L) }` 现在报 `E_ENDLESS_TYPE`，要绕道 `Vec`。由编译器自动放到堆上；释放很长的链不能爆栈。
- **trait 默认方法**：trait 里可以写方法体。
- **运算符重载**：标准库定义 `Add`、`Sub`、`Mul`、`Div`、`Neg`、`Eq`、`Ord` 等 trait，内置类型的行为不变。
- 可选，做完上面再看：关联类型、常量泛型参数（`B<const N: usize>`）。
- 结果：前三项完成，另加 `Self`、`Rem`、`impl` 与 trait 签名不一致的检查（以前没人查）。可选的两项没做，没有别的批次依赖它们。
- 顺带修好：验证器在契约比较列表时报不成立的反例；WASI 和原生后端现在能编译 `forall`、`exists`。

### A7 遍历和小语法（完成，`05ed6a9`）

- `for` 能走自定义类型：有 `next(inout self) -> Option<T>` 就行。
- `enumerate`、`zip`、倒序、步长。`(0..3).rev()` 现在是语法错误。
- `m["a"] = 1` 和 `m["a"]`：现在报下标要整数。读不存在的键要陷入，并说出是哪个键。
- `t.0` 取元组的一项；`let (a, b): (i32, u8) = …`；`P(..p, x: 3)` 改几个字段得到新值。
- 带标签的 `break` 和 `continue`；函数里定义函数。

---

## B. 库和工具

### B1 文件和时间（完成，`c182ae9`）

- `Fs`：大小、修改时间、权限、改名、追加、分块读写、临时文件。现在只能整个读写。
- 有了文件时间后，编译缓存改为只删最旧的（`main.faro` 的 `shortcut:`）。
- 时间：解析 ISO 8601、本地时区、日期加减。现在只能输出 UTC。

### B2 HTTPS（完成，`57ad98b`、`6875764`）

- 2026-12-28 决定用甲。下面的「现状」和对比表是做之前写的。
- Android 用 Java 的 `SSLEngine`，只在应用里可用。
- 遗留：macOS 和 iOS 上，连接被切断和正常结束分不开，系统不告诉。

- 现状：`std/tls` 靠调用外部 `curl`，只有客户端。
- 目标：HTTPS 客户端和服务端，证书校验默认打开，连接能复用。
- 不自己实现 TLS。

| | 甲：系统自带的 TLS | 乙：各平台都用 OpenSSL | 丙：维持 `curl` |
|---|---|---|---|
| macOS、iOS | Network.framework | 用户自己装，iOS 要自己编译 | iOS 不能起进程 |
| Linux | OpenSSL 3，发行版自带 | 同左 | 要装 `curl` |
| Windows | Schannel | 用户自己装 | 系统自带 `curl.exe` |
| Android | 只有 Java 接口，和 D8 一起决定 | 自己编译 | 不能起进程 |
| 证书 | 用系统的 | 除 Linux 外要另外带 | 用系统的 |
| 服务端 | 能 | 能 | 不能 |
| 连接复用 | 能 | 能 | 每个请求起一个进程 |
| 代码量 | 三份 C，每份约 300 到 500 行（估计） | 一份 | 不用写 |

- **建议甲**。理由：不用装东西，系统更新时一起修漏洞；`std/ui` 已是同样做法，只有用到的程序才链接系统库。Linux 上用 `dlopen` 找 OpenSSL，没装就报错并说出包名，这样编译时不需要它。
- 代价：三个系统的行为要靠同一份用例保证一致；Schannel 的 TLS 1.3 要 Windows 11 或 Server 2022。

### B3 HTTP/2 和正则（完成，`09d8a6c`）

- `hpack.faro`：Huffman 编码和动态表，用 RFC 7541 附录的例子验收。
- `h2.faro`：`CONNECT`，需要代理时再做。
- 正则：捕获组、替换、按正则切分。必须保持线性时间。
- 遗留：`.` 和 `[...]` 按字节匹配，不按字符。

### B4 编辑器和调试（完成，`52c4aa3`）

- 语言服务器补：全工程符号搜索、参数提示、语义高亮。
- 改名：trait 的方法，以及两个包同名的情况（`lsp.faro` 的 `shortcut:`）。

### B5 性能和已知限制（完成，`4b98768`）

- 原生后端：浮点数留在浮点寄存器（`native.faro`）。
- `verify`：缓存自动找到的不变式；大函数按单个检查去掉运行时检查，而不是整个放弃。
- 其余 `shortcut:` 逐个判断要不要解除，用 `git grep -n "shortcut:" -- compiler runtime std` 查看。包括：编译期整数只有 64 位有符号；写有第二个所有者的列表会复制，但不要求 `Alloc`；清单文件最多向上找六层；任务每毫秒轮询一次。

---

## C. 平台

| 平台 | 现在 |
|---|---|
| Linux x64 / ARM64，macOS Apple 芯片 | 支持，CI 全绿 |
| macOS Intel | 在 GitHub 的 `macos-15-intel` 上通过全部测试，出安装包 |
| BSD | 有代码，没在真机上验证 |
| WASI | 计算、文本、容器、文件、时钟、输入可用，内存会回收；没有网络、线程、起进程 |
| 裸机 ARM64、RISC-V 64 | CI 在 QEMU 里启动；可以有固定大小的堆、中断和定时器；没有文件、网络、线程 |
| Windows x64（MinGW-w64） | 支持，CI 跑与 Linux 相同的测试；没有 CPU 采样、MSVC、ARM64 |
| iOS / Android | 支持，标准库测试在 CI 的模拟器里通过；界面只有 iOS |

五个安装包（Linux 和 macOS 各两种、Windows x64）由 `release.yml` 构建。

### C1 iOS（完成，`ac5b5e1`）

- `--target=ios|ios-sim`，`--emit=lib` 产出能放进 Xcode 工程的静态库和头文件。
- 沙盒不许起子进程，用到 `Process` 时编译就报错。
- 入口：`main.faro` 里写死的 `"cc"` 和 `"ar"`。
- 验收：标准库测试在 CI 的 iOS 模拟器里通过；一个最小 App 示例。

### C2 Android（完成，`465cfbd`）

- `--target=android`，用 NDK 编译，沿用 Linux 的运行时代码。
- 验收：标准库测试在 CI 的模拟器里通过；一个最小 App 示例。Linux runner 支持硬件加速，但要先给用户加 KVM 权限。
- 先核实：runner 是否预装 NDK。

### C3 Windows：能编译运行（完成，`0b02b97`）

- 用 MinGW-w64，它自带 pthread 兼容层。补内存、时钟、随机数、文件、盘符和 `\` 路径。
- 入口：`runtime/faro_rt.c` 的 `FARO_HOST_POSIX`（约 40 处）；`project.faro`、`lsp.faro`、`std/path` 里写死的 `/`。
- 已核实：`windows-2025` runner 预装 gcc 15.2.0（MinGW）和 MSYS2。

### C4 Windows：进程和自举（完成，`0b02b97`）

- 起子进程、传参的引号规则、找 `z3` 和 `git`（`verify.faro` 写死了 `/opt/homebrew/bin/z3` 作为备选）。
- 验收：编译器在 Windows 上自举到固定点。

### C5 Windows：网络和任务（完成，`0b02b97`）

- 套接字、事件循环、任务栈切换（x64 调用约定不同）、栈溢出检测。

### C6 Windows：收尾（完成，`6f82723`）

- 与 Linux 跑同一套测试，进 CI，加打包配置。
- 暂不做：CPU 采样分析、MSVC、Windows ARM64。

### C7 WASI：文件、时钟、随机数、参数、环境变量（完成，`f3610bc`）

- WASI 第一版接口就有，本机 Node 可测。
- 入口：`wasm.faro` 的导入表（现在只有 `fd_write` 和 `proc_exit`）；`lower.faro` 的 `lw_wasi_method`。

### C8 WASI：内存回收（完成，`5fa7479`）

- 标记清除，保守扫描：看起来像地址的数会留住一块内存。
- 验收：反复分配的程序内存不增长。实测同一程序从 1429 MiB 降到 4.4 MiB，耗时从 554 变为 626 毫秒。
- 暂缓：网络要 WASI 0.2 以上的组件格式，等于重做输出格式；线程仍是实验性的。

### C9 裸机：堆（完成，`e2ab347`）

- 固定大小的内存块当堆，`String`、`Vec`、`Map` 可用；耗尽时走 panic 处理函数。

### C10 裸机：中断、定时器、RISC-V 64（完成，`e8dd089`）

- 都在 QEMU 里验收。
- 裸机没有操作系统，文件、网络、线程不是目标。

---

## D. GUI

路线：**各系统原生控件**。详细设计见 [gui-design.md](gui-design.md)。

现状：macOS 和 Linux（GTK 4）能开窗口（`ui_run`），测试用 `ui_test`；其他系统还没有窗口。

### D1 核心，不含窗口（完成，`8cc2e99`）

- 合并两套模型：`View` 移进 `std/ui`，删掉 `UiTree` 那套。
- 比对、布局、事件分发，全部用 Faro 写；配一个记录调用的假后端。
- 验收：随机新旧两棵树，改完等于直接新建；5000 个节点重画的耗时有实测数字；`examples/gui_demo` 改用新模型。

### D2 macOS（完成，`6a2a04d`）

- `runtime/faro_ui_macos.c`，C11 直接调 Objective-C 运行时（可行性已用小程序验证）。
- 文字、按钮、输入框、复选框、滚动；窗口和退出。
- 只有用到界面的程序才链接 Cocoa。
- 验收：待办清单能用；中文输入法组字时不被打断；建删 10000 次无泄漏。

### D3 Linux（完成，`d9ff130`）

- `runtime/faro_ui_gtk.c`，GTK 4。没装时报错并说出包名。
- 验收：与 D2 同一份用例，在 CI 的虚拟显示器里通过。

### D4 其余控件和对话框（完成，`da7fa25`）

- 多行文本、下拉框、滑块、进度条、图片；菜单和快捷键；提示框、打开和保存文件；剪贴板。
- 缺无障碍标签时 `faroc check` 警告。

### D5 后台工作和长列表（完成，`493cea4`）

- Faro 的事件循环挂到系统主循环，`Ui.spawn` 里能等网络和计时。
- `list` 只建看得见的行。验收：10 万行滚动流畅，空闲时不占 CPU。

### D6 Windows（完成，`3fc48dd`）

- `runtime/faro_ui_win32.c`，Win32 公共控件第 6 版，纯 C。高分屏缩放。

### D7 iOS（完成，`13778c9`）

- UIKit，办法同 macOS。安全区域、键盘弹出、转屏。

### D8 Android（完成，`413290f`、`febfb29`）

- C 通过 JNI 调系统控件，加一个约 40 行的 Java 文件转发事件（JNI 不能新建类，绕不开）。

---

## E. 收尾和增强

### E1 到 E4（完成，`2524eb7`）

- 语言服务器和 Zed 按包检查文件，不再把别的包的文件拿旧规则报错。
- 未知转义是错误；`std/regex` 按字符匹配；闭包里的循环不变式。

### E5 到 E8（完成，`6bf3892`）

- trait 里的类型（`type Item`）、常量参数（`const N: usize`）、HTTP `CONNECT`、查域名不挡别的任务。

### E9 平台补齐（完成，`e68059e`、`f03b243`、`034c798`、`229d817`）

- 裸机堆支持多个处理器和中断里分配；Windows 的 `--profile`；Windows 事件循环改用完成端口，几千连接不拖慢；Android 的 TLS 用多个线程。
- tree-sitter 语法跟上编译器，CI 检查全部 `.faro` 文件（`07281f5` 到 `f74afc4`）。
- `--target=windows-arm64`，CI 有真机任务；CI 有 FreeBSD 任务。
- 路上修掉两个真 bug：新 Clang 下 `SpinLock` 和 `Mutex` 失效；Windows 上同一套接字同时读写时，写的一方会睡到超时。

### E10 多窗口（完成，`f03b243`）

- `ui_window`，macOS、Windows、Linux。手机只有一个窗口。

### 做不到的

- WASI 的网络、线程、起别的程序：`wasi_snapshot_preview1` 没有这些函数。
- MSVC：运行时用到 `__attribute__`、`__builtin_*` 和 POSIX 线程，只支持 MinGW-w64 和 llvm-mingw。
- 真手机、真开发板：这里和 CI 都没有，只在模拟器和 QEMU 里测过。

---

## 有意不做

这些写法现在会报错并给出替代，原因是同一件事只留一种写法。要放开需要先改这条原则。

- `+=`、`if let`、`while let`、`loop`、`dyn`、`unwrap`、`.iter()`
- 函数的默认参数
- 普通闭包修改外面的变量（`task.scope` 的闭包可以）

## 需要先做决定

| 事项 | 何时 |
|---|---|
| B2：是否允许链接系统 TLS 库 | 已定：用系统自带的 |
| A6：枚举自动放堆上，是否要求写出 `Alloc` | 开始 A6 前，默认要求 |
| D8：Android 要带约 40 行 Java，是否接受 | 已定：接受，仅此一个文件 |

## 主要风险

- **Windows**：本机没有 Windows 环境，只能靠 CI 试错，来回最慢。
- **iOS 和 Android**：本机没有模拟器系统和 NDK，同样靠 CI 验收。
- **GUI**：行为要在五个系统上一致，靠同一份用例保证；外观只能人工看截图。
- **A5、A6 改语法**：解析、检查、三个后端、验证器、格式化、编辑器都要跟上，漏一处就会出现「检查通过、编译失败」。
