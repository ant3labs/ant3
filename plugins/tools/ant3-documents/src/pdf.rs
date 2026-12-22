pub async fn public_pdf_text(data: std::sync::Arc<[u8]>) -> ant3_plugin_api::tool::Result<String> {
    let bytes = data.clone();
    let extracted = tokio::task::spawn_blocking(move || {
        crate::extract::extract(
            std::path::Path::new("public.pdf"),
            &bytes,
            &ant3_plugin_api::CancellationToken::new(),
        )
        .map(|doc| doc.text)
    })
    .await
    .map_err(|_| ant3_plugin_api::tool::Error::new("pdf_text_unavailable"))?;
    #[cfg(target_os = "macos")]
    if extracted.as_ref().map_or(true, |text| text.len() < 2048)
        && let Some(text) = pdfkit_text(&data).await
        && !text.trim().is_empty()
        && text.len() > extracted.as_ref().map_or(0, String::len)
    {
        return Ok(text);
    }
    extracted
}

// Some embedded fonts produce only a few characters with the portable reader.
// Send bytes through stdin only. The program is fixed and never opens a URL.
#[cfg(target_os = "macos")]
async fn pdfkit_text(bytes: &[u8]) -> Option<String> {
    use std::process::Stdio;
    use tokio::io::AsyncWriteExt;
    use tokio::process::Command;
    if !Command::new("/usr/bin/xcode-select")
        .arg("-p")
        .output()
        .await
        .ok()?
        .status
        .success()
    {
        return None;
    }
    const READER: &str = r#"import PDFKit
import Foundation
let input = FileHandle.standardInput.readDataToEndOfFile()
guard let doc = PDFDocument(data: input), !doc.isLocked else { exit(1) }
var data = Data()
for index in 0..<doc.pageCount {
    guard let text = doc.page(at: index)?.string else { continue }
    data.append(Data(("\n"+text+"\n").utf8))
    if data.count > 16777216 { exit(1) }
}
FileHandle.standardOutput.write(data)
"#;
    let mut child = Command::new("/usr/bin/swift")
        .args(["-e", READER])
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    let mut input = child.stdin.take()?;
    input.write_all(bytes).await.ok()?;
    drop(input);
    let result = child.wait_with_output().await.ok()?;
    if !result.status.success() {
        return None;
    }
    String::from_utf8(result.stdout).ok()
}
