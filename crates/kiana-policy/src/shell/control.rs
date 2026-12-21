//! A small, deliberately closed subset of shell control flow for the approval
//! card. This never authorizes a prefix, a persistent rule, or read-only mode.
//! A recognized script may only be remembered verbatim in the current session.
pub(crate) fn simple_control(source: &str) -> bool {
    if source.len() > 4096 || !source.contains([';', '\n', '(', '|', '&']) {
        return false;
    }
    let Some(tokens) = tokenize(source) else {
        return false;
    };
    let mut parser = Parser {
        tokens: &tokens,
        variables: Vec::new(),
        commands: 0,
    };
    parser.list(0, &[]) && parser.tokens.is_empty()
}

fn tokenize(s: &str) -> Option<Vec<&str>> {
    let mut rest = s;
    let mut tokens = Vec::new();
    while !rest.is_empty() {
        if tokens.len() >= 256 {
            return None;
        }
        if let Some(tail) = rest.strip_prefix([' ', '\t']) {
            rest = tail;
            continue;
        }
        if let Some(tail) = rest.strip_prefix('\n') {
            if !tokens.is_empty()
                && !matches!(
                    tokens.last(),
                    Some(&";" | &"&&" | &"||" | &"|" | &"(" | &"do" | &"then" | &"else")
                )
            {
                tokens.push(";");
            }
            rest = tail;
            continue;
        }
        let len = if rest.starts_with("&&") || rest.starts_with("||") {
            2
        } else if rest.starts_with([';', '(', ')', '|']) {
            1
        } else {
            rest.bytes()
                .take_while(|c| c.is_ascii_alphanumeric() || b"_+.-:,$/%=[]".contains(c))
                .count()
        };
        if len == 0 {
            return None;
        }
        tokens.push(&rest[..len]);
        rest = &rest[len..];
    }
    Some(tokens)
}

struct Parser<'a> {
    tokens: &'a [&'a str],
    variables: Vec<&'a str>,
    commands: usize,
}

impl<'a> Parser<'a> {
    fn take(&mut self) -> &'a str {
        let Some((first, tail)) = self.tokens.split_first() else {
            return "";
        };
        self.tokens = tail;
        first
    }

    fn list(&mut self, depth: usize, end: &[&str]) -> bool {
        if depth > 8 {
            return false;
        }
        loop {
            self.commands += 1;
            if self.commands > super::MAX_SUBCOMMANDS || !self.statement(depth + 1) {
                return false;
            }
            let next = self.tokens.first().copied().unwrap_or("");
            if next.is_empty() {
                return end.is_empty();
            }
            if next == ")" && end.contains(&next) {
                return true;
            }
            if !matches!(self.take(), ";" | "&&" | "||" | "|") {
                return false;
            }
            if next == ";" {
                let after = self.tokens.first().copied().unwrap_or("");
                if end.contains(&after) || end.is_empty() && after.is_empty() {
                    return true;
                }
            }
        }
    }

    fn statement(&mut self, depth: usize) -> bool {
        match self.take() {
            "(" => self.list(depth, &[")"]) && self.take() == ")",
            "for" => {
                let var = self.take();
                // No assignment to language or environment control variables.
                if var.len() != 1 || !var.as_bytes()[0].is_ascii_lowercase() || self.take() != "in"
                {
                    return false;
                }
                let mut items = 0;
                loop {
                    let value = self.take();
                    if value == ";" {
                        break;
                    }
                    if value.is_empty()
                        || !value
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || c == b'_')
                    {
                        return false;
                    }
                    items += 1;
                }
                self.variables.push(var);
                let ok = items > 0
                    && self.take() == "do"
                    && self.list(depth, &["done"])
                    && self.take() == "done";
                self.variables.pop();
                ok
            }
            "while" => {
                self.list(depth, &["do"])
                    && self.take() == "do"
                    && self.list(depth, &["done"])
                    && self.take() == "done"
            }
            "if" => {
                self.list(depth, &["then"])
                    && self.take() == "then"
                    && self.list(depth, &["else", "fi"])
                    && match self.take() {
                        "fi" => true,
                        "else" => self.list(depth, &["fi"]) && self.take() == "fi",
                        _ => false,
                    }
            }
            command => {
                let n = self
                    .tokens
                    .iter()
                    .position(|s| matches!(*s, ";" | "&&" | "||" | "|" | "(" | ")"))
                    .unwrap_or(self.tokens.len());
                let (args, tail) = self.tokens.split_at(n);
                self.tokens = tail;
                if !args.iter().all(|arg| {
                    !arg.contains('$')
                        || arg
                            .split_once('$')
                            .is_some_and(|(_, v)| self.variables.contains(&v))
                }) {
                    return false;
                }
                match command {
                    "true" | "false" | "pwd" | "whoami" | "date" | "uname" | "wc" | "cat"
                    | "sort" | "head" | "tail" => args.is_empty(),
                    "echo" => true,
                    "printf" => args.first().is_some_and(|fmt| {
                        !fmt.starts_with('-') && !fmt.contains("%n") && !fmt.contains('$')
                    }),
                    "sleep" => args.len() == 1 && args[0].parse::<u16>().is_ok_and(|n| n <= 60),
                    "test" => matches!(args, [_] | [_, "=" | "!=", _]),
                    "[" => matches!(args, [_, "]"] | [_, "=" | "!=", _, "]"]),
                    _ => false,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_flow_requires_every_branch_to_be_understood() {
        for command in [
            "for i in 1 2 3 4 5 6; do echo line $i; sleep 1; done",
            "for i in 1 2; do echo STREAM-$i; sleep 1; done",
            "if true; then (echo ok | wc); else false; fi",
            "while false; do (echo yes && pwd) || echo no; done",
        ] {
            assert!(simple_control(command), "{command}");
        }
        for command in [
            "for i in 1; do echo $i; rm file; done",
            "for i in 1; do echo $HOME; done",
            "if true; then echo ok; else env; fi",
            "(echo $(date))",
            "true && echo ok > out",
            "echo hi | sh",
            "true; echo $PATH",
            "echo hi; printf -v x",
            "echo foo; echo done &",
            "while true; do echo hello",
            "true || eval whoami",
        ] {
            assert!(!simple_control(command), "{command}");
        }
    }
}
