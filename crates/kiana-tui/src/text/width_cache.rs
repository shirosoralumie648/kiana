//! 唯一键是含 ANSI 的原始文本。每个线程独立，按插入顺序淘汰。
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

struct WidthCache {
    map: HashMap<Rc<str>, usize>,
    order: VecDeque<Rc<str>>,
}

impl WidthCache {
    fn new() -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    fn get(&self, key: &str) -> Option<usize> {
        self.map.get(key).copied()
    }

    fn insert(&mut self, key: &str, width: usize) {
        if let Some(existing) = self.map.get_mut(key) {
            *existing = width;
            return;
        }
        if self.map.len() >= WIDTH_CACHE_SIZE
            && let Some(first) = self.order.pop_front()
        {
            self.map.remove(&first);
        }
        let key: Rc<str> = Rc::from(key);
        self.order.push_back(key.clone());
        self.map.insert(key, width);
    }
}

const WIDTH_CACHE_SIZE: usize = 512;

thread_local! {
    static WIDTH_CACHE: RefCell<WidthCache> = RefCell::new(WidthCache::new());
    // 截断按 ANSI/TAB 切段再测量。visible_width 先去掉 ANSI 再分字素，不能混用。
    static LINE_WIDTHS: RefCell<WidthCache> = RefCell::new(WidthCache::new());
}

// 只保留整行测量过的短文本。不会缓存截断结果、前缀宽度或窗口尺寸。
const MAX_LINE_BYTES: usize = 2048;

pub(super) fn visible(text: &str) -> Option<usize> {
    WIDTH_CACHE.with(|cache| cache.borrow().get(text))
}

pub(super) fn record_visible(text: &str, width: usize) {
    WIDTH_CACHE.with(|cache| cache.borrow_mut().insert(text, width));
}

pub(super) fn measured_line(text: &str) -> Option<usize> {
    if text.len() > MAX_LINE_BYTES {
        return None;
    }
    LINE_WIDTHS.with(|cache| cache.borrow().get(text))
}

pub(super) fn record_line(text: &str, width: usize) {
    if text.len() <= MAX_LINE_BYTES {
        LINE_WIDTHS.with(|cache| cache.borrow_mut().insert(text, width));
    }
}
