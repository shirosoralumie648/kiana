//! 处理 Kitty 图片行与上传缓存，按限制淘汰屏外图片。
//! 帧渲染调用这里生成图片输出，终端生命周期调用这里生成清理序列。

use super::*;

/// Kitty 图片缓存项（TS `CachedKittyImage`）。
#[derive(Debug, Clone, Copy)]
pub(super) struct CachedKittyImage {
    transmission_generation: u64,
    transmission_bytes: usize,
    estimated_decoded_bytes: f64,
}

impl TuiAltScreen {
    /// `deleteKittyImages()`。
    pub(super) fn delete_kitty_images(&self) -> String {
        if self.state.borrow().image_protocol == Some(ImageProtocol::Kitty) {
            delete_all_kitty_images()
        } else {
            String::new()
        }
    }

    /// `prepareKittyScreen(screen)`：处理一帧里的 Kitty 图片行并维护上传缓存。
    ///
    /// 返回 `(处理后的行, 淘汰图片的删除序列)`：
    /// - 遍历屏幕行，记录可见的图片 id；缓存命中时先移出再插入，使 `IndexMap` 尾部为最近
    ///   使用项（迭代顺序即淘汰顺序）；
    /// - 若该图片的传输代次与缓存相同，用 `placement.replacement_line` 替换整行，否则保留
    ///   原行输出；
    /// - 统计不可见图的条目数/传输字节/估算解码字节，任一超过上限就从最久未使用的不可见图
    ///   开始淘汰，直到全部回到上限内。可见图片永远不会被淘汰。
    pub(super) fn prepare_kitty_screen(&self, screen: Vec<String>) -> (Vec<String>, String) {
        let mut state = self.state.borrow_mut();
        let mut visible_image_ids: HashSet<u64> = HashSet::new();
        let lines: Vec<String> = screen
            .into_iter()
            .map(|line| {
                let Some(placement) = get_kitty_image_placement(&line) else {
                    return line;
                };
                visible_image_ids.insert(placement.image_id);
                let cached = state
                    .uploaded_kitty_images
                    .get(&placement.image_id)
                    .copied();
                let next = CachedKittyImage {
                    transmission_generation: placement.transmission_generation,
                    transmission_bytes: placement.transmission_bytes,
                    estimated_decoded_bytes: placement.estimated_decoded_bytes,
                };
                // 缓存命中先删除再插入 = 移到 `IndexMap` 末尾（最近使用）。
                if cached.is_some() {
                    state
                        .uploaded_kitty_images
                        .shift_remove(&placement.image_id);
                }
                state.uploaded_kitty_images.insert(placement.image_id, next);
                if cached.map(|cached| cached.transmission_generation)
                    == Some(placement.transmission_generation)
                {
                    placement.replacement_line
                } else {
                    line
                }
            })
            .collect();

        let mut cached_offscreen_image_count = 0usize;
        let mut cached_offscreen_transmission_bytes = 0usize;
        let mut cached_offscreen_decoded_bytes = 0f64;
        for (image_id, cached) in &state.uploaded_kitty_images {
            if visible_image_ids.contains(image_id) {
                continue;
            }
            cached_offscreen_image_count += 1;
            cached_offscreen_transmission_bytes += cached.transmission_bytes;
            cached_offscreen_decoded_bytes += cached.estimated_decoded_bytes;
        }

        // 淘汰：从最久未使用（`IndexMap` 头部）开始，每次迭代都重新检查三个上限；全部达标
        // 即停止。可见图片跳过（但仍继续往后找可淘汰项），计数随淘汰递减。
        let mut evicted_image_deletion = String::new();
        let mut to_remove: Vec<u64> = Vec::new();
        for (image_id, cached) in &state.uploaded_kitty_images {
            if cached_offscreen_image_count <= MAX_CACHED_OFFSCREEN_KITTY_IMAGES
                && cached_offscreen_transmission_bytes
                    <= MAX_CACHED_OFFSCREEN_KITTY_TRANSMISSION_BYTES
                && cached_offscreen_decoded_bytes <= MAX_CACHED_OFFSCREEN_KITTY_DECODED_BYTES
            {
                break;
            }
            if visible_image_ids.contains(image_id) {
                continue;
            }
            evicted_image_deletion.push_str(&delete_kitty_image(*image_id));
            to_remove.push(*image_id);
            cached_offscreen_image_count -= 1;
            cached_offscreen_transmission_bytes -= cached.transmission_bytes;
            cached_offscreen_decoded_bytes -= cached.estimated_decoded_bytes;
        }
        // 迭代期间不能改 `IndexMap`，淘汰列表在循环结束后统一删除。
        for image_id in to_remove {
            state.uploaded_kitty_images.shift_remove(&image_id);
        }
        (lines, evicted_image_deletion)
    }
}
