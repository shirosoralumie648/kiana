//! Thread-local image transcoder and PNG result cache.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

/// 非 PNG 图片的转码器（TS `ImageTranscoder`）。
///
/// 参数是 `(base64 数据, MIME)`，返回 base64 编码的 PNG；`None` 表示无法转换。只在
/// “Kitty + MIME 不是 `image/png`”时调用，结果按 base64 数据缓存（见模块文档）。
pub type ImageTranscoder = Arc<dyn Fn(&str, &str) -> Option<String> + Send + Sync>;

thread_local! {
    /// TS 模块级 `let imageTranscoder`。
    static IMAGE_TRANSCODER: RefCell<Option<ImageTranscoder>> = const { RefCell::new(None) };
    /// TS 模块级 `const pngCache = new Map<string, string | null>()`（LRU，上限 32）。
    static PNG_CACHE: RefCell<PngCache> = RefCell::new(PngCache::default());
}

/// PNG 转码结果缓存（对应 TS 模块级 `pngCache`）。
///
/// 键是 base64 数据（不含 MIME），值 `None` 表示上次转码失败。`order` 维护 LRU 顺序，
/// 插入后超过 32 条时淘汰最旧的一条。
#[derive(Default)]
struct PngCache {
    map: HashMap<String, Option<String>>,
    /// `Map` 的插入顺序（delete + set 会移到末尾）。
    /// `get` 命中同样会移到末尾，因此实际维护的是 LRU 顺序。
    order: VecDeque<String>,
}

impl PngCache {
    /// 读取并提升为最新（LRU）；外层 `None` 表示键不存在，内层是缓存值。
    fn get(&mut self, key: &str) -> Option<Option<String>> {
        let value = self.map.get(key).cloned()?;
        // 命中后移动到最新。
        if let Some(position) = self.order.iter().position(|entry| entry == key) {
            self.order.remove(position);
        }
        self.order.push_back(key.to_string());
        Some(value)
    }

    /// 写入/更新并提升为最新；缓存超过 32 条时淘汰最旧的一条。
    fn set(&mut self, key: String, value: Option<String>) {
        if self.map.insert(key.clone(), value).is_none() {
            self.order.push_back(key);
        } else if let Some(position) = self.order.iter().position(|entry| *entry == key) {
            self.order.remove(position);
            self.order.push_back(key);
        }
        if self.map.len() > 32
            && let Some(oldest) = self.order.pop_front()
        {
            self.map.remove(&oldest);
        }
    }

    /// 清空缓存（替换转码器时调用）。
    fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }
}

/// 注册 Kitty 上非 PNG 图片的转码器（不注册时这类图片走文本兜底）。
///
/// 替换当前线程的转码器并清空 PNG 缓存（旧实现的结果不再可信）；传 `None` 移除转码器。
/// 此后在 Kitty 下，尚未成功转码（`png_data` 为 `None`）的非 PNG 图片会回退为文本；已经
/// 保存 `png_data` 的实例直接使用保存的结果（不再查询转码器），同宽渲染缓存命中的实例
/// 在缓存失效前也不受影响。
pub fn set_image_transcoder(transcoder: Option<ImageTranscoder>) {
    IMAGE_TRANSCODER.with(|current| *current.borrow_mut() = transcoder);
    PNG_CACHE.with(|cache| cache.borrow_mut().clear());
}

/// `toPng(base64Data, mimeType)`：带 LRU 缓存（含失败的 `None`）。
///
/// 没有注册转码器时直接返回 `None`（不查询也不写缓存）；命中缓存直接返回；否则调用
/// 转码器并把结果（包括失败）写回缓存。
#[doc(hidden)]
pub fn to_png(base64_data: &str, mime_type: &str) -> Option<String> {
    let transcoder = IMAGE_TRANSCODER.with(|current| current.borrow().clone())?;
    if let Some(cached) = PNG_CACHE.with(|cache| cache.borrow_mut().get(base64_data)) {
        return cached;
    }
    let png = transcoder(base64_data, mime_type);
    PNG_CACHE.with(|cache| cache.borrow_mut().set(base64_data.to_string(), png.clone()));
    png
}
