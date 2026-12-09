//! 按 TypeBox 规则计数字符串的字素簇。

fn is_high_surrogate(value: u32) -> bool {
    (0xD800..=0xDBFF).contains(&value)
}

fn is_combining_mark(value: u32) -> bool {
    (0x0300..=0x036F).contains(&value)
        || (0x1AB0..=0x1AFF).contains(&value)
        || (0x1DC0..=0x1DFF).contains(&value)
        || (0xFE20..=0xFE2F).contains(&value)
}

fn is_variation_selector(value: u32) -> bool {
    (0xFE00..=0xFE0F).contains(&value)
}

fn is_regional_indicator(value: u32) -> bool {
    (0x1F1E6..=0x1F1FF).contains(&value)
}

/// `IsGraphemeCodePoint`：只有 `>= 0x0300` 的码点才可能落在字素簇内部。
fn is_grapheme_code_point(value: u32) -> bool {
    value >= 0x0300
        && (is_high_surrogate(value)
            || is_combining_mark(value)
            || is_variation_selector(value)
            || value == 0x200D)
}

/// `String.prototype.length` 的 UTF-16 视图 + 逐码点的字素簇切分。
struct Graphemes {
    /// UTF-16 码元（`charCodeAt` 的取值域）。
    units: Vec<u16>,
    /// 每个码点：`(码点, UTF-16 起始位置)`。
    points: Vec<(u32, usize)>,
}

impl Graphemes {
    fn new(text: &str) -> Self {
        let units: Vec<u16> = text.encode_utf16().collect();
        let mut points = Vec::new();
        let mut offset = 0usize;
        for ch in text.chars() {
            points.push((ch as u32, offset));
            offset += ch.len_utf16();
        }
        Graphemes { units, points }
    }

    fn point(&self, index: usize) -> Option<u32> {
        self.points.get(index).map(|(value, _)| *value)
    }

    /// `ConsumeModifiers`：吞掉组合记号与变体选择符。
    fn consume_modifiers(&self, mut index: usize) -> usize {
        while let Some(point) = self.point(index) {
            if is_combining_mark(point) || is_variation_selector(point) {
                index += 1;
            } else {
                break;
            }
        }
        index
    }

    /// `NextGraphemeClusterIndex`。
    fn next_cluster(&self, start: usize) -> usize {
        let start_point = self.point(start).unwrap_or(0);
        let mut end = self.consume_modifiers(start + 1);
        // 多 ZWJ 序列（emoji 家庭等）。
        while end < self.points.len().saturating_sub(1) && self.point(end) == Some(0x200D) {
            end += 1 + usize::from(self.point(end + 1).is_some_and(|point| point > 0xFFFF));
            end = self.consume_modifiers(end);
        }
        // 区域指示符对（国旗）。
        if is_regional_indicator(start_point) && self.point(end).is_some_and(is_regional_indicator)
        {
            end += 1;
        }
        end
    }

    fn grapheme_count(&self) -> usize {
        let mut count = 0;
        let mut index = 0;
        while index < self.points.len() {
            index = self.next_cluster(index);
            count += 1;
        }
        count
    }

    /// `IsMinLengthFast`。
    fn is_min_length(&self, min_length: usize) -> bool {
        if min_length == 0 {
            return true;
        }
        // 码元数是字素数的上界。
        if self.units.len() < min_length {
            return false;
        }
        let mut index = 0;
        loop {
            // `charCodeAt` 越界返回 NaN，`IsGraphemeCodePoint(NaN)` 为 false。
            if self
                .units
                .get(index)
                .is_some_and(|unit| is_grapheme_code_point(*unit as u32))
            {
                return self.grapheme_count() >= min_length;
            }
            index += 1;
            if index >= min_length {
                return true;
            }
        }
    }

    /// `IsMaxLengthFast`。
    fn is_max_length(&self, max_length: usize) -> bool {
        if self.units.len() <= max_length {
            return true;
        }
        let mut index = 0;
        loop {
            if self
                .units
                .get(index)
                .is_some_and(|unit| is_grapheme_code_point(*unit as u32))
            {
                return self.grapheme_count() <= max_length;
            }
            index += 1;
            if index > max_length {
                return false;
            }
        }
    }
}

/// `Guard.IsMinLength`。
pub(super) fn is_min_length(text: &str, min_length: usize) -> bool {
    Graphemes::new(text).is_min_length(min_length)
}

/// `Guard.IsMaxLength`。
pub(super) fn is_max_length(text: &str, max_length: usize) -> bool {
    Graphemes::new(text).is_max_length(max_length)
}
