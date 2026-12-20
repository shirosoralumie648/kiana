//! Only cache a complete native screen, never a scrollback file or the
//! entire byte stream (which includes clipboard requests). A partial frame
//! stays private until its synchronized update has ended.
const START: &[u8] = b"\x1b[?2026h";
const END: &[u8] = b"\x1b[?2026l";
const LIMIT: usize = 8 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Frame {
    pub latest: Vec<u8>,
    pending: Vec<u8>,
    painting: bool,
}
fn position(buffer: &[u8], needle: &[u8]) -> Option<usize> {
    buffer.windows(needle.len()).position(|p| p == needle)
}
impl Frame {
    pub fn feed(&mut self, bytes: &[u8]) {
        let mut offset = self.pending.len().saturating_sub(START.len());
        self.pending.extend_from_slice(bytes);
        loop {
            if !self.painting {
                let Some(start) = position(&self.pending, START) else {
                    let discard = self.pending.len().saturating_sub(START.len());
                    self.pending.drain(..discard);
                    break;
                };
                self.pending.drain(..start);
                self.painting = true;
                offset = 0;
            }
            let Some(end) = position(&self.pending[offset..], END) else {
                if self.pending.len() > LIMIT {
                    self.pending.clear();
                    self.painting = false;
                    self.latest.clear();
                }
                break;
            };
            let after = end + offset + END.len();
            self.latest.clear();
            if after <= LIMIT {
                self.latest.extend_from_slice(&self.pending[..after])
            }
            self.pending.drain(..after);
            self.painting = false;
            offset = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn split_frames_discard_preambles_and_unfinished_edits() {
        let mut cache = Frame::default();
        for byte in b"preface\x1b[?2026hfirst\x1b[?2026l\x1b]52;c;copy\x07\x1b[?2026hsecond" {
            cache.feed(&[*byte]);
        }
        assert_eq!(cache.latest, b"\x1b[?2026hfirst\x1b[?2026l");
        cache.feed(b"\x1b[?2026l\x1b[?2026hthird\x1b[?2026l");
        assert_eq!(cache.latest, b"\x1b[?2026hthird\x1b[?2026l");
    }
}
