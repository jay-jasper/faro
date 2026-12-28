# GUI 设计：各系统原生控件

状态：已实现（设计于 2026-12-25）。细节以代码和 [guide.md](guide.md) 为准。实施分批见 [roadmap.md](roadmap.md) 的 D1 到 D8。

目标：一份 Faro 界面代码，在 macOS、Linux、Windows、iOS、Android 上用系统自己的控件显示。
输入法、复制粘贴、无障碍、深色模式由系统控件提供，不自己画。

## 1. 用起来的样子

```text
use std.ui

struct Todo { id: i64, title: String, is_done: bool }

fn todos(items: Signal<Vec<Todo>>, draft: Signal<String>) -> View uses [Alloc, Ui] {
    let mut rows: Vec<View> = Vec.new()
    for t in Ui.read(items) {
        rows.push(checkbox(t.title, t.is_done, |on| toggle(items, t.id, on)).key(t.id))
    }
    return column([
        text("待办").style(TextStyle.Title),
        row([
            text_field(Ui.read(draft), |s| Ui.set(draft, s)).label("新事项").grow(1),
            button("添加", || add(items, draft)).enabled(!Ui.read(draft).is_empty()),
        ]).gap(8),
        scroll(column(rows)).grow(1),
    ]).gap(12).padding(16)
}

fn main() uses [Alloc, Ui] {
    let items: Signal<Vec<Todo>> = Ui.signal([])
    let draft = Ui.signal("")
    ui_run(App(title: "待办", width: 360, height: 480), || todos(items, draft))
}
```

- 界面是状态的函数。程序只改 `Signal`，不直接操作控件。
- 事件处理就是闭包，不用字符串动作名。
- 没有标记语言，没有样式表，也没有宏。

## 2. 分层

```text
程序代码          fn view() -> View
    │
std/ui（Faro）    View 树、比对、布局、事件分发        与平台无关，可单独测试
    │             约 15 个 C 函数
后端（C11）       faro_ui_macos.c / _gtk.c / _win32.c / _ios.c / _android.c
    │
系统控件          AppKit / GTK 4 / Win32 / UIKit / android.widget
```

平台无关的部分尽量厚，后端尽量薄。后端只会六件事：建控件、改属性、量大小、摆位置、删控件、报事件。

**为什么自己做布局。** 五个系统的布局机制差别很大，分别适配很难得到一致结果。
所以大小由系统控件量出来，位置由 Faro 算好再摆上去。控件平铺在一个容器里，只有滚动区有自己的容器。

## 3. 数据模型

```text
pub struct View {
    kind: Kind,            // 是哪种控件，以及它独有的数据
    key: Option<String>,   // 列表项的身份
    layout: Layout,        // gap、padding、grow、最小和最大尺寸、对齐
    look: Look,            // 是否可用、文字样式、颜色角色
    label: String,         // 给屏幕阅读器
    children: Vec<View>,
}
```

- `View` 是普通的值，没有身份，用完就丢。每次重画都重新生成。
- 修饰写成方法：`.gap(8)`、`.enabled(false)`，返回改过的新值。
- `View` 在 `std/ui`。语言内置的那个只为 `bench` 的旧程序留着，文档不再提它。
- 现有的 `UiTree`、`ui_vstack` 等函数删除。`ui_render_html` 和 `ui_render_ansi` 改为接收 `View`，供测试和服务端使用。

### 控件

| 函数 | macOS | Linux | Windows | iOS | Android |
|---|---|---|---|---|---|
| `text` | NSTextField | GtkLabel | STATIC | UILabel | TextView |
| `button` | NSButton | GtkButton | BUTTON | UIButton | Button |
| `text_field` | NSTextField | GtkEntry | EDIT | UITextField | EditText |
| `text_area` | NSTextView | GtkTextView | EDIT 多行 | UITextView | EditText 多行 |
| `checkbox` | NSButton | GtkCheckButton | BUTTON | UISwitch | CheckBox |
| `select` | NSPopUpButton | GtkDropDown | COMBOBOX | UIButton 加菜单 | Spinner |
| `slider` | NSSlider | GtkScale | TRACKBAR | UISlider | SeekBar |
| `progress` | NSProgressIndicator | GtkProgressBar | PROGRESS | UIProgressView | ProgressBar |
| `image` | NSImageView | GtkPicture | STATIC | UIImageView | ImageView |
| `scroll` | NSScrollView | GtkScrolledWindow | 滚动窗口 | UIScrollView | ScrollView |
| `list` | 建在 `scroll` 上，只建看得见的行（D5 决定：一份 Faro 代码，不用各系统的列表控件；代价是没有系统自带的选中和键盘移动） | 同左 | 同左 | 同左 | 同左 |

`row`、`column`、`stack`、`spacer` 只参与布局，不产生控件。

## 4. 重画

1. `Ui.set` 改值，并把「界面要重画」记一笔。一次事件里改多少个值都只重画一次。
2. 事件处理完，重新调用界面函数，得到新的 `View` 树。
3. 和旧树比对，得到最少的改动：建、改属性、移动、删除。
4. 布局，只摆位置变了的控件。

**比对规则**
- 同一父节点下，有 `key` 的按 `key` 配对，没有的按顺序配对。
- 种类不同就删旧建新。种类相同则沿用控件，焦点、光标和滚动位置都保留。
- 同一父节点下 `key` 重复是程序错误，陷入并说出是哪个 `key`。

**代价**：每次重画生成整棵树。先按 5000 个节点以内设计，目标是一次重画不超过 8 毫秒；D1 实测约 4 毫秒（生成树 1 毫秒，比对和布局 3 毫秒，不含系统控件）。长列表用 `list`，只建看得见的行。

### 输入框

最容易出错的地方，规则定死：

- 属性里的文字与控件里的相同就不写回，否则光标会跳。
- 输入法正在组字时不写回，组完再同步。
- 程序主动改了文字（例如提交后清空）才写回，光标放到末尾。

## 5. 布局

只做一维弹性布局，不做网格和绝对定位。

- 父节点给出最大宽高，子节点报出想要的大小。文字给定宽度后量高度，才能自动换行。
- `row` 和 `column` 先放固定大小的，剩余空间按 `grow` 的比例分。
- 空间不够时，先压缩 `grow` 大于 0 的，再截断；不允许重叠。
- 单位是逻辑像素，缩放由后端换算。
- 从右往左的语言里，`row` 的顺序和对齐自动翻转。
- 量过的大小按「控件、属性、宽度」缓存。

## 6. 后端接口

```text
void faro_ui_run(app, on_event)                    开始事件循环，直到退出
void faro_ui_create(id, kind, parent)
void faro_ui_set_text(id, prop, text, len)         文字、无障碍标签、图片路径
void faro_ui_set_num(id, prop, value)              可用、勾选、数值、样式
void faro_ui_set_items(id, texts, n)               下拉框的选项
FaroUiSize faro_ui_measure(id, max_width)
void faro_ui_place(id, x, y, w, h)
void faro_ui_remove(id)
void faro_ui_focus(id)
void faro_ui_window(prop, …)                       标题、大小、最小尺寸、关闭
void faro_ui_menu(items, n)
void faro_ui_ask(kind, …)                          提示框、打开和保存文件
void faro_ui_clipboard(…)
void faro_ui_watch(fd)                             Faro 任务的事件循环，见第 7 节
void faro_ui_quit(code)
```

- `id` 是 Faro 分配的整数，后端自己存「整数到控件」的表。Faro 这边没有任何指针。
- 事件只有一个入口：`on_event(id, 种类, 文字, 数值)`。种类有点击、文字改变、数值改变、选择、提交、窗口大小、关闭、菜单、出现在屏幕上。
- **由系统调用我们，不是我们去取事件。** 手机系统必须自己掌握主循环；macOS 拖动窗口边缘时也会进入自己的循环，靠取事件的话那时界面会卡住。
- 重画过程中来的事件先排队，画完再处理。
- 处理函数按 `id` 存在 Faro 这边，每次重画换成新的闭包，控件删除时一起释放。
- 闭包传给 C 的办法沿用运行时里任务的做法，所以后端放在 `runtime/`，由编译器认识的内部操作调用，不经过 `extern`。

**构建**：只有用到 `ui_run` 的程序才编译对应的后端并链接系统库。其他程序不变。

| 平台 | 链接 | 用户要装 |
|---|---|---|
| macOS | Cocoa | 无 |
| Linux | `pkg-config gtk4` 给出的库 | GTK 4 开发包；缺了就报错并说出包名 |
| Windows | user32、gdi32、comctl32、comdlg32 | 无 |
| iOS | UIKit | Xcode |
| Android | android、log | NDK 和 SDK |

## 7. 线程和后台工作

- 界面只在主线程。`Signal` 本来就不能进并行任务（`E_NOT_SENDABLE`），这条规则正好够用。
- 等待类的工作（网络、计时）在主线程上用 Faro 的任务做：Faro 的事件循环挂到系统主循环上，有事才唤醒，不占用 CPU。

```text
button("刷新", || ui_spawn(|| {
    Ui.set(state, State.Loading)
    Ui.set(state, load().await)
}))
```

- 计算类的工作用 `spawn_parallel`，结果经通道送回主线程的任务再写 `Signal`。
- 界面关掉后，任务里的等待立即结束（睡眠返回、连接算关闭、通道算空），任务自己收尾；`ui_is_open()` 供循环判断。

## 8. 各平台要点

**macOS**：C11 直接调 Objective-C 运行时，不写 Objective-C。已用小程序验证，见第 11 节。

**Linux**：GTK 4 本身就是 C 接口，最直接。

**Windows**：用 Win32 和公共控件第 6 版，纯 C。不选 WinUI 3，因为它要 C++/WinRT，还要随程序带运行库。代价是外观偏旧，深色模式只能覆盖窗口和一部分控件。高分屏按每个显示器分别缩放。依赖 C3 到 C6。

**iOS**：和 macOS 同一套办法，换成 UIKit。要处理安全区域、键盘弹出时的可用高度、转屏。依赖 C1。

**Android**：C 通过 JNI 调控件。JNI 不能新建类，而点击监听器必须是一个 Java 类的对象，所以**绕不开一个很小的 Java 文件**（约 40 行，只把事件转给 C）。监听器用 Java 的 `Proxy` 做，一个类应付所有监听接口。转屏时不重建界面，清单里的 `configChanges` 声明由程序自己处理。依赖 C2。

## 9. 无障碍和本地化

- 系统控件自带角色和键盘操作，不重做。
- `image` 必须给说明文字，纯装饰的用 `image_decorative`。
- `text_field`、`slider`、`select` 没有 `.label` 时，`faroc check` 给出警告。
- 颜色只给角色（主要、次要、危险、强调），具体颜色由系统主题决定。
- 文字大小跟随系统设置。

## 10. 测试

| 层 | 怎么测 |
|---|---|
| 比对、布局、事件 | 用 Faro 写一个假后端，记下收到的调用；固定字宽。所有平台都跑 |
| 比对的正确性 | 随机生成新旧两棵树，改完必须等于直接建新树 |
| macOS | 建真控件但不显示窗口，触发点击和输入，检查结果和内存 |
| Linux | CI 里用虚拟显示器跑同一套用例 |
| Windows、iOS、Android | CI 的 Windows runner 和模拟器跑同一套用例 |
| 泄漏 | 建删 10000 次后，控件表和 Faro 的分配数都回到起点 |
| 外观 | 每个平台一张示例截图，人工看 |

五个后端跑**同一份**用例，行为不同就算失败。

## 11. 已验证和待验证

**已验证**（2026-12-25，本机 macOS，C11 加 `-Wall -Wextra -Werror -Wpedantic` 零警告）：不写 Objective-C，用 C 建出按钮和输入框，量出大小，按钮点击和文字改变都回到 C 函数，中文正常，全程不显示窗口。

**后来验证**：GTK 4 的测试在 CI 的虚拟显示器里跑通，Linux 和 FreeBSD 都有。

**待验证**
- Win32 控件的深色模式能做到什么程度。
- macOS 按钮的无障碍角色：小程序里读出的是 `AXUnknown`，要在真窗口里用系统的无障碍检查器确认。
- 5000 个节点重画的实际耗时。

## 12. 第一版不做

自绘画布、动画、拖放、托盘、富文本编辑、网页版。接口都给它们留得出位置，等有人需要再加。多窗口后来加了（`ui_window`，手机除外）。

## 13. 已经定下的事

| 事项 | 决定 |
|---|---|
| Android 要带约 40 行 Java，打破「只用 Faro 和 C」 | 接受，仅此一个文件 |
| Linux 要用户自己装 GTK 4 | 接受；没有系统自带的替代 |
| Windows 外观偏旧，换来纯 C | 接受 |
