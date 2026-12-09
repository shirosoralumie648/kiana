//! Command-line entry point for the local two-client integration fixture.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use kiana_server::dual_client_fixture::DualClientFixture;

pub(crate) fn run(path: &Path) -> io::Result<()> {
    let workspace = path.with_added_extension("state");
    fs::create_dir(&workspace)?;
    let workspace = workspace.canonicalize()?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    tokio::task::LocalSet::new().block_on(&runtime, async {
        let fixture = DualClientFixture::start(&workspace, 100).await?;
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?;
        output.write_all(kiana_json::js_object::stringify(&fixture.data).as_bytes())?;
        drop(output);
        // 驱动关闭 stdin 后停止接受连接并取消当前请求。
        tokio::io::copy(&mut tokio::io::stdin(), &mut tokio::io::sink()).await?;
        fixture.stop().await
    })
}
