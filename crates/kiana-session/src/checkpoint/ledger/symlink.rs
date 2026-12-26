//! 符号链接写入的账本记录与键解析。

use super::*;

impl AgentWriteLedger {
    /// 读取文件内容、计算 sha256 并记录（文件不存在/不可读返回 `Ok(None)`）。
    pub fn record_agent_write_file(
        &mut self,
        path: impl AsRef<Path>,
    ) -> Result<Option<String>, LedgerError> {
        let path = path.as_ref();
        let relative = normalize_relative(&self.workdir, path)?;
        let absolute = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.workdir.join(path)
        };
        let bytes = match fs::read(&absolute) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(LedgerError::Io(error)),
        };
        // 写入经过符号链接时记录真实目标，这样撤销/恢复能写回目标文件，而不是跳过链接。
        let relative = fs::canonicalize(&absolute)
            .ok()
            .and_then(|resolved| normalize_relative(&self.workdir, &resolved).ok())
            .unwrap_or(relative);
        let sha256 = sha256_hex(&bytes);
        self.entries.insert(
            relative.clone(),
            AgentWriteEntry {
                sha256,
                recorded_at_ms: now_millis(),
                bytes: bytes.len() as u64,
                deleted: false,
                moved_with: None,
            },
        );
        Ok(Some(relative))
    }

    /// 把相对路径解析到账本实际使用的键：写入经过符号链接时账本记录真实目标。
    pub(super) fn ledger_key_for(&self, relative: &str) -> String {
        fs::canonicalize(self.workdir.join(relative))
            .ok()
            .and_then(|resolved| normalize_relative(&self.workdir, &resolved).ok())
            .unwrap_or_else(|| relative.to_string())
    }
}
