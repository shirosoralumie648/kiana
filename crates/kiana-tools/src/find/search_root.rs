use super::*;

pub(super) async fn inside_git_repo(search_path: &Path) -> bool {
    let mut current = search_path;
    loop {
        let marker = current.join(".git");
        if let Ok(metadata) = tokio::fs::metadata(&marker).await
            && (metadata.is_file() || path_exists(marker.join("HEAD")).await)
        {
            return true;
        }
        let Some(parent) = current.parent() else {
            return false;
        };
        current = parent;
    }
}
