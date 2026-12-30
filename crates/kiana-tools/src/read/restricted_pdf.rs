//! Render restricted PDF reads from backend-provided bytes.

use super::*;

impl ReadExecute {
    pub(super) async fn read_restricted_pdf_file(
        &self,
        absolute_path: &Path,
        pages: Option<&str>,
        options: PdfRenderOptions,
        signal: Option<&CancellationToken>,
        vision_note: Option<&str>,
    ) -> Result<AgentToolResult<JsonValue>, AgentToolError> {
        let bytes = match self.operations.read_file(absolute_path).await {
            Ok(bytes) => bytes,
            Err(error) => return Ok(read_failure(error)),
        };
        let dir = tempfile::tempdir()
            .map_err(|error| operation_error(ToolOperationError::new(error.to_string())))?;
        let snapshot = dir.path().join("source.pdf");
        if let Err(error) = tokio::fs::write(&snapshot, bytes).await {
            return Ok(read_failure(ToolOperationError::from_io(
                "write", &snapshot, error,
            )));
        }
        match read_pdf_pages_detailed(&snapshot, pages, options, &self.pdf, signal, None).await {
            Ok(outcome) => {
                let mut content = outcome.content;
                append_pdf_vision_note(&mut content, vision_note);
                Ok(read_success(content, None))
            }
            Err(failure) => Ok(read_failure(ToolOperationError::with_code(
                "pdf_read_failed",
                failure.message,
            ))),
        }
    }
}
