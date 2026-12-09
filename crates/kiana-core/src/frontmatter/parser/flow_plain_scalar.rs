use super::{FlowContext, FlowKind, FrontmatterError, Parser};

impl Parser<'_> {
    /// 解析 flow 上下文里的 plain scalar。
    ///
    /// 终止条件：`,` `[` `]` `{` `}`、后跟空白或 flow 指示符的 `:`、注释、缩进不足的
    /// 续行。跨行折叠与 block plain scalar 相同（1 行折成空格，n 行折成 n-1 个换行）；
    /// 续行行首若是闭合括号且缩进符合 `context.allows_closer`，scalar 直接结束。
    pub(super) fn parse_flow_plain_scalar(
        &mut self,
        context: FlowContext,
        kind: FlowKind,
    ) -> Result<String, FrontmatterError> {
        let mut text = String::new();
        loop {
            let (segment, ended_by_comment) = self.scan_flow_plain_segment();
            text.push_str(segment.trim_end_matches([' ', '\t']));

            if ended_by_comment || self.eof() {
                return Ok(text);
            }
            if self.peek() != Some('\n') {
                return Ok(text);
            }

            // 换行折叠：一行折成空格，n 行折成 n-1 个换行。续行若是 flow 指示符
            // （闭合括号/逗号等）则 scalar 直接结束，不追加折行空格。
            self.advance();
            let mut breaks = 1usize;
            loop {
                let mut spaces = 0usize;
                while self.peek() == Some(' ') {
                    self.advance();
                    spaces += 1;
                }
                // 行首 tab：yaml 的 continueScalar 只用空格数做缩进判定；
                // 空格数足够时 tab 属于缩进空白（`a: [x\n  \ty]` → "x y"），
                // 不够时 scalar 在这一行之前结束。
                let mut tabbed = false;
                if self.peek() == Some('\t') {
                    tabbed = true;
                    while matches!(self.peek(), Some(' ') | Some('\t')) {
                        self.advance();
                    }
                }
                match self.peek() {
                    None => return Ok(text),
                    Some('\n') => {
                        // 空行继续（yaml 的 continueScalar 对 `\n` 无条件继续）；
                        // tab 开头且缩进不足时 scalar 结束。
                        if tabbed && !context.allows_content(spaces) {
                            return Ok(text);
                        }
                        breaks += 1;
                        self.advance();
                    }
                    Some('#') => return Ok(text),
                    Some(character) => {
                        let closer = matches!(character, ']' | '}');
                        if closer && context.allows_closer(spaces) {
                            return Ok(text);
                        }
                        if matches!(character, ',' | ']' | '}' | '[' | '{') {
                            if !context.allows_content(spaces) {
                                let position = self.position();
                                return Err(self.unclosed_flow_error(context, kind, position));
                            }
                            return Ok(text);
                        }
                        if character == ':'
                            && matches!(
                                self.peek_at(1),
                                None | Some(' ')
                                    | Some('\t')
                                    | Some('\n')
                                    | Some(',')
                                    | Some(']')
                                    | Some('}')
                                    | Some('[')
                                    | Some('{')
                            )
                        {
                            if !context.allows_content(spaces) {
                                let position = self.position();
                                return Err(self.unclosed_flow_error(context, kind, position));
                            }
                            return Ok(text);
                        }
                        if !context.allows_content(spaces) {
                            let position = self.position();
                            return Err(self.unclosed_flow_error(context, kind, position));
                        }
                        break;
                    }
                }
            }
            if breaks == 1 {
                text.push(' ');
            } else {
                for _ in 0..breaks - 1 {
                    text.push('\n');
                }
            }
        }
    }

    fn scan_flow_plain_segment(&mut self) -> (String, bool) {
        let mut segment = String::new();
        let mut ended_by_comment = false;
        loop {
            match self.peek() {
                None | Some('\n') => break,
                Some(',') | Some(']') | Some('}') | Some('[') | Some('{') => break,
                Some(':')
                    if matches!(
                        self.peek_at(1),
                        None | Some(' ')
                            | Some('\t')
                            | Some('\n')
                            | Some(',')
                            | Some(']')
                            | Some('}')
                            | Some('[')
                            | Some('{')
                    ) =>
                {
                    break;
                }
                Some('#')
                    if segment.is_empty()
                        || matches!(self.chars.get(self.pos - 1), Some(' ') | Some('\t')) =>
                {
                    ended_by_comment = true;
                    break;
                }
                Some(c) => {
                    segment.push(c);
                    self.advance();
                }
            }
        }
        (segment, ended_by_comment)
    }
}
