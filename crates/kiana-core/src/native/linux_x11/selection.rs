//! Read and decode an X11 clipboard selection.

use std::time::{Duration, Instant};

use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, Property, WindowClass,
};
use x11rb::reexports::x11rb_protocol::parse_display::parse_display;
use x11rb::reexports::x11rb_protocol::xauth::get_auth;
use x11rb::rust_connection::{DefaultStream, RustConnection};

use super::DeadlineStream;
use crate::native::{ClipboardError, ClipboardValue};

/// `MAX_CLIPBOARD_BYTES`：单次读取的**累积**上限（INCR 各分块之和也受限）。
const MAX_CLIPBOARD_BYTES: usize = 50 * 1024 * 1024;
/// `CLIPBOARD_TIMEOUT_MS`：一次读取的 X11 协议预算，X11 握手
/// （`connect_to_stream_with_auth_info`）、TARGETS 查询、回复等待与 INCR 分块共享它
/// （由 `DeadlineStream` 实施），不是每一步各自 2 秒。候选地址的阻塞
/// `DefaultStream::connect` 在 `DeadlineStream` 构造之前，不会被它中断，但阻塞耗时仍计入同一
/// 份预算（deadline 的时间点在循环之前固定）。
const CLIPBOARD_TIMEOUT_MS: u64 = 2000;

/// `XCB_ATOM_ATOM`：TARGETS 回复里元素的类型（atom 数组）。
const XCB_ATOM_ATOM: Atom = 4;
/// `XCB_ATOM_STRING`：ICCCM 定义的 `STRING` 文本类型，内容是 Latin-1。
const XCB_ATOM_STRING: Atom = 31;
/// `XCB_NONE`：X11 的无效 atom / “没有属性”哨兵。
const XCB_NONE: Atom = 0;

/// `text_types[]`。
///
/// **顺序即优先级**：`preferred_target` 按此顺序挑第一个被 owner 提供的 target，因此
/// `text/plain;charset=utf-8` 优先于 `UTF8_STRING`，`STRING` 最后。顺序必须与 C 源码一致
/// （`docs/wiki/reference/spec/tui-core.md` §2.16.4 特意强调过这一点）。
const TEXT_TYPES: [&str; 5] = [
    "text/plain;charset=utf-8",
    "text/plain;charset=UTF-8",
    "UTF8_STRING",
    "text/plain",
    "STRING",
];

/// `image_types[]`。顺序即优先级，规则与 `TEXT_TYPES` 相同。
const IMAGE_TYPES: [&str; 6] = [
    "image/png",
    "image/jpeg",
    "image/webp",
    "image/gif",
    "image/bmp",
    "image/tiff",
];

// ---------------------------------------------------------------------------
// X11 selection 读取
// ---------------------------------------------------------------------------

/// 读到的属性内容。
///
/// X11 属性带三类元数据：`format` 是每个元素的位数（只允许 8/16/32），`items` 是元素个数，
/// `length` 是这里累积的**字节数**；三者必须满足 `items * format / 8 == length` 才能跨块
/// 合并（见 [`PropertyData::append_property`]）。
///
/// `data`: `Some` 与 `None` 的含义不同（对应 C 的 `data == NULL`）：`None` 表示没有收到任何
/// 属性（映射为 `Empty`），`Some` 即使内容为空也表示“收到了属性”，会继续按 `type_` 判定
/// `Latin1`/`Utf8`/`Buffer`。
#[derive(Debug, Default)]
struct PropertyData {
    /// C 里 `data == NULL` 与“空但已分配”是两种状态：`None` 表示从未收到属性。
    data: Option<Vec<u8>>,
    length: usize,
    items: u32,
    format: u8,
    type_: Atom,
}

impl PropertyData {
    /// `append_bytes(result, bytes, length)`；超过 50 MiB 时返回 `false`。
    ///
    /// 上限按**累积后**的长度判断：本次 `bytes` 超过剩余额度就整块拒绝，不会部分写入。
    /// 即使 `bytes` 为空，也会把 `data` 从 `None` 变成 `Some(空)`（与 C 里 `realloc(0+1)`
    /// 总会得到非空指针一致），因此“零长度属性”不等于“没有属性”。
    fn append_bytes(&mut self, bytes: &[u8]) -> bool {
        if bytes.len() > MAX_CLIPBOARD_BYTES.saturating_sub(self.length) {
            return false;
        }
        let mut data = self.data.take().unwrap_or_default();
        data.extend_from_slice(bytes);
        self.length += bytes.len();
        self.data = Some(data);
        true
    }

    /// `append_property(result, chunk)`。
    ///
    /// 合并一个 INCR 分块；返回 `false` 表示**整次读取失败**（调用方不再使用已累积的数据）。
    /// 拒绝条件逐条对应 C 的实现，顺序即下面的检查顺序：
    /// 1. `format` 只能是 8/16/32（X11 属性的合法单位）；
    /// 2. `type == XCB_NONE` 的属性没有类型，无法参与合并；
    /// 3. `items * format / 8 == length`：分块自身的元数据必须自洽；
    /// 4. 非首块时 `type_`/`format` 必须与已累积的一致——INCR 分块属于同一个属性；
    /// 5. `items` 累加不得溢出 `u32`；
    /// 6. 累积字节数不得超过 50 MiB（由 [`PropertyData::append_bytes`] 判定）。
    ///
    /// 注意 `items == 0` 的终止块也要走完全部检查：元数据与之前不一致时，终止块同样判失败
    /// （测试 `validates_x11_incremental_property_metadata_before_accumulating_bytes` 的末尾）。
    fn append_property(&mut self, chunk: &PropertyData) -> bool {
        if !matches!(chunk.format, 8 | 16 | 32)
            || chunk.type_ == XCB_NONE
            || (chunk.items as usize) * (chunk.format as usize / 8) != chunk.length
            || (self.type_ != XCB_NONE
                && (self.type_ != chunk.type_ || self.format != chunk.format))
            || chunk.items > u32::MAX - self.items
        {
            return false;
        }
        if !self.append_bytes(chunk.data.as_deref().unwrap_or_default()) {
            return false;
        }
        self.type_ = chunk.type_;
        self.format = chunk.format;
        self.items += chunk.items;
        true
    }
}

/// 一次读取的最终格式（对应 `clipboard_job.format`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClipboardFormat {
    /// `CLIPBOARD_EMPTY`（`undefined` 之外的另一态：`null`）。
    Empty,
    /// `CLIPBOARD_LATIN1`（X11 `STRING`）。
    Latin1,
    /// `CLIPBOARD_UTF8`。
    Utf8,
    /// `CLIPBOARD_BUFFER`（图片）。
    Buffer,
}

/// `read_clipboard()` 的结果。
#[derive(Debug)]
pub(super) struct ReadResult {
    format: ClipboardFormat,
    data: Vec<u8>,
}

/// 私有线程的返回值：`Unavailable` 对应 `CLIPBOARD_UNAVAILABLE`，`Failed` 对应 `job->error`。
///
/// 3 秒等待超时**不在**这个枚举里：超时由 [`await_read`] 直接给出 `Unavailable`，迟到的
/// `Value`/`Failed` 被丢弃。两者在映射后都是 `undefined`，但到达路径不同。
#[derive(Debug)]
pub(super) enum ReadAttempt {
    Unavailable,
    Value(ReadResult),
    Failed(ClipboardError),
}

/// `read_clipboard(job)`。
///
/// `image` 只影响 target 优先级（`IMAGE_TYPES` 还是 `TEXT_TYPES`）与格式归类，不影响连接流程。
///
/// 边界：`open` 失败（`$DISPLAY` 解析、连接、建窗、intern atom 任一失败）→ `Unavailable`；
/// 选择读取失败（含 2 秒 deadline 超时、超过 50 MiB、INCR 元数据不一致）→
/// `Failed("Could not read X11 clipboard")`；`contents.data == None`（没有 owner、owner 不提供
/// 所需 target）→ `Empty`；图片请求只要拿到属性就按 `Buffer` 处理。
pub(super) fn read_clipboard(image: bool) -> ReadAttempt {
    let Some(clipboard) = X11Clipboard::open() else {
        return ReadAttempt::Unavailable;
    };
    let mut contents = PropertyData::default();
    if !clipboard.read_selection(image, &mut contents) {
        return ReadAttempt::Failed(ClipboardError::new("Could not read X11 clipboard"));
    }
    // 判定顺序有意义：先看有没有数据，再看是否为图片请求，最后才区分 X11 `STRING`
    // （ICCCM 里 `STRING` 是 Latin-1，其余文本 target 才是 UTF-8）。
    let format = match &contents.data {
        None => ClipboardFormat::Empty,
        Some(_) if image => ClipboardFormat::Buffer,
        Some(_) if contents.type_ == XCB_ATOM_STRING => ClipboardFormat::Latin1,
        Some(_) => ClipboardFormat::Utf8,
    };
    ReadAttempt::Value(ReadResult {
        format,
        data: contents.data.unwrap_or_default(),
    })
}

/// 文本 job 的三态映射：`null` → `Empty`，`STRING` → Latin-1，其余按 UTF-8。
///
/// `Failed` 映射为 `Err`（promise reject），与 `Unavailable`（`undefined`）严格区分；测试
/// `maps_failed_attempts_to_errors_and_unavailable_to_undefined` 锁定这一点。
///
/// Latin-1 分支把每个字节直接扩展成 `char`（U+0000..=U+00FF），不做 UTF-8 解码——X11 的
/// `STRING` 由 ICCCM 定义为 Latin-1，用 `from_utf8_lossy` 会破坏 `0x80..=0xFF`。
/// `Buffer` 落入 UTF-8 分支只是防御：文本请求不会产生它。
pub(super) fn text_value(attempt: ReadAttempt) -> Result<ClipboardValue<String>, ClipboardError> {
    match attempt {
        ReadAttempt::Unavailable => Ok(ClipboardValue::Unavailable),
        ReadAttempt::Failed(error) => Err(error),
        ReadAttempt::Value(result) => Ok(match result.format {
            ClipboardFormat::Empty => ClipboardValue::Empty,
            ClipboardFormat::Latin1 => {
                ClipboardValue::Value(result.data.iter().map(|byte| char::from(*byte)).collect())
            }
            // `napi_create_string_utf8` 的非法序列 → U+FFFD。
            ClipboardFormat::Utf8 | ClipboardFormat::Buffer => {
                ClipboardValue::Value(String::from_utf8_lossy(&result.data).into_owned())
            }
        }),
    }
}

/// 图片 job：`Buffer` → `Uint8Array`，空 → `null`。
///
/// 只要收到了属性（`data == Some`）就原样返回字节，内容可以为空；`format` 归类
/// （`Buffer`/`Latin1`/`Utf8`）都接受，`Buffer` 是 `read_clipboard(true)` 的常规结果，另外两种
/// 是防御性覆盖。只有“完全没有属性”（`Empty`）才映射为 `null`。
pub(super) fn image_value(attempt: ReadAttempt) -> Result<ClipboardValue<Vec<u8>>, ClipboardError> {
    match attempt {
        ReadAttempt::Unavailable => Ok(ClipboardValue::Unavailable),
        ReadAttempt::Failed(error) => Err(error),
        ReadAttempt::Value(result) => Ok(match result.format {
            ClipboardFormat::Empty => ClipboardValue::Empty,
            ClipboardFormat::Buffer | ClipboardFormat::Latin1 | ClipboardFormat::Utf8 => {
                ClipboardValue::Value(result.data)
            }
        }),
    }
}

/// `x11_clipboard`。
///
/// 一条 X11 连接 + 自建的事件窗口，只在私有线程内使用（本模块不把它跨线程共享），
/// 生命周期与一次 `read_clipboard` 相同，读完即随线程结束释放。
///
/// `property` 是接收 selection 数据的属性名（`KIANA_CLIPBOARD`）；`targets`/`incr` 是 intern
/// 后的 atom。结构体里的四个 atom（`clipboard`/`property`/`targets`/`incr`）在
/// [`X11Clipboard::open`] 时一次解析，任一失败即整体失败；目标类型表（`TEXT_TYPES`/
/// `IMAGE_TYPES`）的 atom 则在 [`X11Clipboard::preferred_target`] 中按需 `intern`（每次读取都
/// 重新 intern，文本回退还会再 intern `UTF8_STRING`）。
struct X11Clipboard {
    connection: RustConnection<DeadlineStream>,
    window: u32,
    clipboard: Atom,
    property: Atom,
    targets: Atom,
    incr: Atom,
}

impl X11Clipboard {
    /// `open_clipboard()`；任何失败都返回 `None`（调用方映射为 `Unavailable`）。
    ///
    /// 步骤（任一步失败都返回 `None`，不区分原因）：
    /// 1. `parse_display(None)` 解析 `$DISPLAY` 得到 screen 编号；未设置或格式非法即失败；
    /// 2. 遍历 `connect_instruction()` 给出的地址（Unix socket、TCP 等），对每个候选地址依次：
    ///    `DefaultStream::connect`（阻塞的 socket 连接）→ `get_auth` 取 MIT-MAGIC-COOKIE
    ///    （取不到就用空认证）→ 把 stream 包成 `DeadlineStream` → 用同一个 deadline 尝试
    ///    `RustConnection::connect_to_stream_with_auth_info`（X11 握手）。任一环节失败就继续
    ///    下一个地址；只有握手成功才保存连接并跳出循环，全部地址都失败才返回 `None`；
    /// 3. 在 root 上建一个 1x1 的输入窗口并订阅 `PropertyChange`——INCR 分块依赖
    ///    `PropertyNotify`；
    /// 4. intern `CLIPBOARD`/`KIANA_CLIPBOARD`/`TARGETS`/`INCR`，任一得到 `XCB_NONE` 即失败。
    ///
    /// `deadline` 在循环之前**一次性**设为 `now + 2000ms`，被循环里每一次成功建立的
    /// `DeadlineStream` 复用；它约束 X11 协议握手（`connect_to_stream_with_auth_info`）以及
    /// 此后在同一个连接上的读取步骤，多个候选地址共享同一份预算，前面地址耗时会吃掉后面的
    /// 额度。注意 `DefaultStream::connect` 发生在 `DeadlineStream` 构造之前，不会被该 deadline
    /// 中断，只由 OS 的 connect 行为决定；它的阻塞耗时仍计入同一份预算（deadline 的时间点在
    /// 循环之前固定）。它若长期阻塞，外层 3 秒等待只能让调用方先拿到 `Unavailable`，工作线程
    /// 仍会卡在 connect 里、`busy` 保持置位，直到 connect 返回、线程收尾才释放。
    fn open() -> Option<Self> {
        let deadline = Instant::now() + Duration::from_millis(CLIPBOARD_TIMEOUT_MS);
        let parsed = parse_display(None).ok()?;
        let screen = usize::from(parsed.screen);

        let mut connection = None;
        for address in parsed.connect_instruction() {
            let Ok((stream, (family, peer))) = DefaultStream::connect(&address) else {
                continue;
            };
            let (auth_name, auth_data) = get_auth(family, &peer, parsed.display)
                .ok()
                .flatten()
                .unwrap_or_default();
            let stream = DeadlineStream {
                inner: stream,
                deadline,
            };
            if let Ok(created) = RustConnection::connect_to_stream_with_auth_info(
                stream, screen, auth_name, auth_data,
            ) {
                connection = Some(created);
                break;
            }
        }
        let connection = connection?;

        let root = connection.setup().roots.get(screen)?.root;
        let window = connection.generate_id().ok()?;
        connection
            .create_window(
                x11rb::COPY_FROM_PARENT as u8,
                window,
                root,
                0,
                0,
                1,
                1,
                0,
                WindowClass::INPUT_OUTPUT,
                x11rb::COPY_FROM_PARENT,
                &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
            )
            .ok()?;

        let clipboard = intern_atom(&connection, "CLIPBOARD");
        let property = intern_atom(&connection, "KIANA_CLIPBOARD");
        let targets = intern_atom(&connection, "TARGETS");
        let incr = intern_atom(&connection, "INCR");
        if clipboard == XCB_NONE || property == XCB_NONE || targets == XCB_NONE || incr == XCB_NONE
        {
            return None;
        }

        Some(X11Clipboard {
            connection,
            window,
            clipboard,
            property,
            targets,
            incr,
        })
    }

    /// `read_property(clipboard, remove, result)`。
    ///
    /// 请求长度是 `MAX_CLIPBOARD_BYTES / 4`（`GetProperty` 的单位是 4 字节），意图一次取完
    /// 50 MiB 上限内的属性。以下条件**全部**满足才写入 `result`，否则返回 `false`：
    /// - `bytes_after == 0`：属性必须在一份回复里取完（INCR 的分块读取也走这里）；
    /// - `type_ != XCB_NONE`，且 `format` ∈ {8,16,32}；
    /// - 计算出的字节数 `value_len * (format/8)` 不超过 50 MiB，且不超过 `reply.length * 4`
    ///   （回复里的 `length` 以 4 字节为单位）；
    /// - `reply.value` 的实际长度不少于 `length`（防御被截断的回复）。
    ///
    /// 成功时**覆盖** `result` 的元数据（而不是累加），再用 `append_bytes` 追加数据。现有调用点
    /// 传入的都是空 `PropertyData`，真正的跨块合并由 INCR 循环里的 `append_property` 完成。
    ///
    /// 单位换算容易出错：`reply.length` 是 X11 的 4 字节单位，`value_len` 是元素个数，
    /// `format` 是每个元素的位数，三者不能直接比较。
    ///
    /// `remove` 只在 INCR 分块读取时为真：读取后属性即被删除。
    fn read_property(&self, remove: bool, result: &mut PropertyData) -> bool {
        let Ok(cookie) = self.connection.get_property(
            remove,
            self.window,
            self.property,
            AtomEnum::ANY,
            0,
            (MAX_CLIPBOARD_BYTES / 4) as u32,
        ) else {
            return false;
        };
        let Ok(reply) = cookie.reply() else {
            return false;
        };
        let valid_format = matches!(reply.format, 8 | 16 | 32);
        let length = u64::from(reply.value_len) * u64::from(reply.format / 8);
        if reply.bytes_after == 0
            && reply.type_ != XCB_NONE
            && valid_format
            && length <= MAX_CLIPBOARD_BYTES as u64
            && length <= u64::from(reply.length) * 4
            && reply.value.len() as u64 >= length
        {
            result.type_ = reply.type_;
            result.format = reply.format;
            result.items = reply.value_len;
            return result.append_bytes(&reply.value[..length as usize]);
        }
        false
    }

    /// `wait_for_event(clipboard, XCB_SELECTION_NOTIFY)`。
    ///
    /// 连接上可能混有其它窗口/其它请求的事件，不属于该类的事件直接跳过；`wait_for_event`
    /// 返回错误（包括 `DeadlineStream` 的 2000 ms 超时）时返回 `None`。
    fn wait_for_selection_notify(&self) -> Option<x11rb::protocol::xproto::SelectionNotifyEvent> {
        // C 里每次等待前都 `xcb_flush`；x11rb 的事件等待不会自己 flush。
        if self.connection.flush().is_err() {
            return None;
        }
        loop {
            match self.connection.wait_for_event() {
                Ok(Event::SelectionNotify(event)) => return Some(event),
                Ok(_) => continue,
                Err(_) => return None,
            }
        }
    }

    /// `wait_for_event(clipboard, XCB_PROPERTY_NOTIFY)`。
    ///
    /// 与 `wait_for_selection_notify` 相同：跳过无关事件，错误/超时返回 `None`。
    fn wait_for_property_notify(&self) -> Option<x11rb::protocol::xproto::PropertyNotifyEvent> {
        if self.connection.flush().is_err() {
            return None;
        }
        loop {
            match self.connection.wait_for_event() {
                Ok(Event::PropertyNotify(event)) => return Some(event),
                Ok(_) => continue,
                Err(_) => return None,
            }
        }
    }

    /// `request_selection(clipboard, target, result)`。
    ///
    /// 一次完整的选择转换，阶段如下：
    /// 1. 清空 `result`、删除旧属性（避免读到上一次请求的残留），再 `convert_selection`；
    /// 2. 循环等 `SelectionNotify`，只接受 `selection == CLIPBOARD` 且 `target` 匹配的事件；
    /// 3. `property == XCB_NONE` 表示没有 owner 或 owner 不提供该 target：返回 `true`，但
    ///    `result` 保持空（上层映射为 `Empty`）；
    /// 4. 否则 `GetProperty` 读一次；若类型是 `INCR`，丢弃这份内容并进入分块循环；
    /// 5. 分块循环只处理 `atom == property` 且 `state == NEW_VALUE` 的 `PropertyNotify`，
    ///    每块以 `remove=true` 读取并 `append_property`；`items == 0` 的零长度块表示结束。
    ///
    /// 任一等待/读取失败或分块元数据不一致 → `false`（上层转成
    /// `Err("Could not read X11 clipboard")`）。
    fn request_selection(&self, target: Atom, result: &mut PropertyData) -> bool {
        *result = PropertyData::default();
        // 先删掉旧属性：避免把上一次请求的残留当成这次的结果。
        let _ = self.connection.delete_property(self.window, self.property);
        let _ = self.connection.convert_selection(
            self.window,
            self.clipboard,
            target,
            self.property,
            x11rb::CURRENT_TIME,
        );

        loop {
            let Some(event) = self.wait_for_selection_notify() else {
                return false;
            };
            let matches = event.selection == self.clipboard && event.target == target;
            let received = event.property != XCB_NONE;
            if !matches {
                // 同一连接上可能有其它窗口/其它 selection 的事件，只认本次请求。
                continue;
            }
            if !received {
                // 没有 owner，或 owner 不提供该 target。
                return true;
            }
            if !self.read_property(false, result) {
                return false;
            }
            break;
        }

        if result.type_ != self.incr {
            return true;
        }

        // 首份回复只是 INCR 通知（真正的数据随后分块到达），丢弃它的内容重新累积。
        *result = PropertyData::default();
        let _ = self.connection.delete_property(self.window, self.property);

        loop {
            let Some(event) = self.wait_for_property_notify() else {
                return false;
            };
            if event.atom != self.property || event.state != Property::NEW_VALUE {
                // 只处理我们属性上的 NewValue；其它属性/删除事件跳过。
                continue;
            }

            let mut chunk = PropertyData::default();
            if !self.read_property(true, &mut chunk) {
                return false;
            }
            let appended = result.append_property(&chunk);
            let finished = chunk.items == 0;
            if !appended {
                return false;
            }
            if finished {
                return true;
            }
        }
    }

    /// `preferred_target(clipboard, image, target)`：返回要请求的 atom。
    ///
    /// `Some(XCB_NONE)` 表示 TS 里“返回 true 但 target 仍是 `XCB_NONE`”的分支（`read_selection`
    /// 会直接接受空结果）。
    ///
    /// 选择顺序：先把目标类型表全部 intern（任一失败 → `None`），再请求 `TARGETS`；随后按
    /// **表顺序**（不是 owner 返回的顺序）找第一个被提供的 atom。`TEXT_TYPES` 里
    /// `text/plain;charset=utf-8` 优先于 `UTF8_STRING`，`STRING` 排在最后。扫描前会校验
    /// TARGETS 回复：类型必须是 `ATOM`、format 为 32、`items == length / 4` 且 `length`
    /// 可被 4 整除。
    ///
    /// 回退规则：
    /// - 文本请求且 owner 拒绝 TARGETS（`type_ == XCB_NONE`）→ 直接试 `UTF8_STRING`（有些
    ///   owner 不实现 TARGETS 但提供文本）；
    /// - TARGETS 合法或为空 → `Some(XCB_NONE)`：确认“没有可用内容”，上层按 `Empty` 处理且
    ///   不发起读取；
    /// - 请求失败、TARGETS 元数据非法、intern 失败 → `None`（上层按读取失败处理）。
    fn preferred_target(&self, image: bool) -> Option<Atom> {
        let types: &[&str] = if image { &IMAGE_TYPES } else { &TEXT_TYPES };
        let mut wanted = Vec::with_capacity(types.len());
        for name in types {
            let atom = self.intern(name);
            if atom == XCB_NONE {
                return None;
            }
            wanted.push(atom);
        }

        let mut targets = PropertyData::default();
        let received = self.request_selection(self.targets, &mut targets);
        let valid = targets.type_ == XCB_ATOM_ATOM
            && targets.format == 32
            && u64::from(targets.items) == targets.length as u64 / 4
            && targets.length % 4 == 0;
        if received && valid {
            let offered = targets.data.as_deref().unwrap_or_default();
            for wanted_atom in &wanted {
                for index in 0..targets.items as usize {
                    let start = index * 4;
                    let Some(bytes) = offered.get(start..start + 4) else {
                        continue;
                    };
                    // xcb 的 `xcb_atom_t*` 强转：本机字节序。
                    if u32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) == *wanted_atom
                    {
                        return Some(*wanted_atom);
                    }
                }
            }
        }

        // 有些 owner 拒绝 TARGETS 但直接提供文本。
        if received && !image && targets.type_ == XCB_NONE {
            let atom = self.intern("UTF8_STRING");
            return if atom != XCB_NONE { Some(atom) } else { None };
        }
        if received && (valid || targets.type_ == XCB_NONE) {
            return Some(XCB_NONE);
        }
        None
    }

    /// `read_selection(clipboard, image, result)`。
    ///
    /// `preferred_target` 返回 `XCB_NONE` 时直接视为成功并保持空结果（`Empty`），不发起
    /// `ConvertSelection`。失败时把 `result` 清空，避免调用方把半截数据当结果。
    fn read_selection(&self, image: bool, result: &mut PropertyData) -> bool {
        let Some(target) = self.preferred_target(image) else {
            *result = PropertyData::default();
            return false;
        };
        let received = target == XCB_NONE || self.request_selection(target, result);
        if !received {
            *result = PropertyData::default();
        }
        received
    }

    /// `intern_atom(clipboard, name)`。
    fn intern(&self, name: &str) -> Atom {
        intern_atom(&self.connection, name)
    }
}

/// `intern_atom(clipboard, name)`：失败返回 `XCB_NONE`。
///
/// `only_if_exists = false`：atom 不存在时由 server 创建；读取路径只用已知名字，创建与否不
/// 影响语义。`XCB_NONE`（0）是 X11 的“无效 atom”，调用方据此判定失败。
fn intern_atom(connection: &RustConnection<DeadlineStream>, name: &str) -> Atom {
    let Ok(cookie) = connection.intern_atom(false, name.as_bytes()) else {
        return XCB_NONE;
    };
    cookie.reply().map(|reply| reply.atom).unwrap_or(XCB_NONE)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `clipboard-x11-test.c` 的 `metadata` 模式：INCR 分块的 format/type/items/length 必须与首块一致才累积；不一致说明传输损坏，必须丢弃。
    #[test]
    fn validates_x11_incremental_property_metadata_before_accumulating_bytes() {
        let atom = XCB_ATOM_STRING;
        let mut chunk = PropertyData {
            data: Some(atom.to_ne_bytes().to_vec()),
            length: std::mem::size_of::<Atom>(),
            items: 1,
            format: 32,
            type_: XCB_ATOM_ATOM,
        };
        let mut result = PropertyData::default();
        assert!(result.append_property(&chunk));
        assert!(result.append_property(&chunk));
        assert_eq!(result.length, 2 * std::mem::size_of::<Atom>());
        assert_eq!(result.items, 2);

        // format/items/length 不一致。
        chunk.format = 8;
        chunk.items = std::mem::size_of::<Atom>() as u32;
        assert!(!result.append_property(&chunk));
        // type 不一致。
        chunk.format = 32;
        chunk.items = 1;
        chunk.type_ = XCB_ATOM_STRING;
        assert!(!result.append_property(&chunk));
        // items * format / 8 != length。
        chunk.type_ = XCB_ATOM_ATOM;
        chunk.length -= 1;
        assert!(!result.append_property(&chunk));
        assert_eq!(result.length, 2 * std::mem::size_of::<Atom>());
        assert_eq!(result.items, 2);

        // 终止块也必须与之前的元数据一致。
        chunk.length = 0;
        chunk.items = 0;
        chunk.format = 8;
        assert!(!result.append_property(&chunk));
        chunk.format = 32;
        assert!(result.append_property(&chunk));
    }

    /// `XCB_NONE` 类型与非法 format 一律拒绝（`chunk.type == XCB_NONE` 分支）。
    #[test]
    fn rejects_properties_without_a_type_or_with_an_invalid_format() {
        let mut result = PropertyData::default();
        let none = PropertyData {
            data: Some(vec![1, 2, 3, 4]),
            length: 4,
            items: 1,
            format: 32,
            type_: XCB_NONE,
        };
        assert!(!result.append_property(&none));
        let bad_format = PropertyData {
            data: Some(vec![1, 2, 3]),
            length: 3,
            items: 3,
            format: 24,
            type_: XCB_ATOM_STRING,
        };
        assert!(!result.append_property(&bad_format));
        assert!(result.data.is_none());
    }

    /// `MAX_CLIPBOARD_BYTES`（50 MiB）按累积长度判定，不分配超限缓冲。
    #[test]
    fn caps_accumulated_bytes_at_fifty_mebibytes() {
        let mut result = PropertyData::default();
        assert!(result.append_bytes(&[0u8; 4]));
        result.length = MAX_CLIPBOARD_BYTES - 4;
        assert!(!result.append_bytes(&[0u8; 5]));
        assert!(result.append_bytes(&[0u8; 4]));
        assert_eq!(result.length, MAX_CLIPBOARD_BYTES);
    }

    /// `text_value`/`image_value`：`Failed` 变成 `Err`（promise reject），不是 `Unavailable`。
    #[test]
    fn maps_failed_attempts_to_errors_and_unavailable_to_undefined() {
        assert_eq!(
            text_value(ReadAttempt::Unavailable),
            Ok(ClipboardValue::Unavailable)
        );
        assert_eq!(
            image_value(ReadAttempt::Unavailable),
            Ok(ClipboardValue::Unavailable)
        );
        assert_eq!(
            text_value(ReadAttempt::Failed(ClipboardError::new(
                "Could not read X11 clipboard"
            ))),
            Err(ClipboardError::new("Could not read X11 clipboard"))
        );
        assert_eq!(
            text_value(ReadAttempt::Value(ReadResult {
                format: ClipboardFormat::Empty,
                data: Vec::new(),
            })),
            Ok(ClipboardValue::Empty)
        );
    }

    /// X11 `STRING` 按 Latin-1 解码（与 `napi_create_string_latin1` 一致）。
    #[test]
    fn decodes_latin1_string_bytes() {
        assert_eq!(
            text_value(ReadAttempt::Value(ReadResult {
                format: ClipboardFormat::Latin1,
                data: vec![b'c', b'a', b'f', 0xe9, b' ', 0xa3, 0xff],
            })),
            Ok(ClipboardValue::Value("café £ÿ".to_string()))
        );
    }
}
