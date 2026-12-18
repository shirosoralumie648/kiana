//! Owner-only team endpoints. Both use the desk capability and origin gate.
//! A caller can change the local plan, never execute in a project directly.
use super::*;
use kiana_session::personal_home::team::{Change, Portable, templates};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum TemplateRequest {
    Export { team: String, revision: u64 },
    Preview { file: Portable },
}

impl Desk {
    pub(super) fn get_work(&self, known: Option<&str>) -> Response<ServerBody> {
        let Ok(board) = self.office.board() else {
            return text_response(
                StatusCode::CONFLICT,
                "无法打开本机团队记录，请检查档案、文件权限和版本。",
            );
        };
        let grants = self.grants.borrow_mut().owner(&board);
        let diagnostic = self.office.diagnostic().map(|s| {
            if s.contains(['/', '\\']) {
                "工作台未能读取本机记录，请检查文件权限。".into()
            } else {
                s
            }
        });
        if known == Some(board.revision.to_string().as_str()) {
            return json_status(
                StatusCode::OK,
                &json!({"unchanged":true,"diagnostic":diagnostic,"grants":grants}),
            );
        }
        let mut view = board.view();
        view["templates"] = json!(templates());
        view["diagnostic"] = json!(diagnostic);
        view["grants"] = grants;
        json_status(StatusCode::OK, &view)
    }

    pub(super) fn template(&self, bytes: &[u8]) -> Response<ServerBody> {
        let Ok(request) = serde_json::from_slice::<TemplateRequest>(bytes) else {
            return text_response(StatusCode::BAD_REQUEST, "无效的团队模板。");
        };
        let result = match request {
            TemplateRequest::Export { team, revision } => self
                .office
                .board()
                .map_err(|_| "无法读取当前团队。".to_owned())
                .and_then(|b| {
                    if revision == b.revision {
                        b.team(&team).map(|t| json!({"file":t.export()}))
                    } else {
                        Err("当前团队已变化，请刷新后再导出。".into())
                    }
                }),
            TemplateRequest::Preview { file } => file.preview().map(|t| json!({"team":t})),
        };
        match result {
            Ok(data) => json_status(StatusCode::OK, &data),
            Err(reason) => json_status(StatusCode::CONFLICT, &json!({"problem":reason})),
        }
    }

    pub(super) fn change_work(&self, bytes: &[u8]) -> Response<ServerBody> {
        let Ok(change) = serde_json::from_slice::<Change>(bytes) else {
            return text_response(StatusCode::BAD_REQUEST, "请核对团队配置和操作字段。");
        };
        match self.office.apply(change) {
            Ok(id) => json_status(StatusCode::OK, &json!({"id":id})),
            Err(reason) => {
                let safe = if reason.contains('/') || reason.contains('\\') {
                    "写入失败，请核对团队记录和本机权限。"
                } else {
                    &reason
                };
                json_status(StatusCode::CONFLICT, &json!({"problem":safe}))
            }
        }
    }
}
