use ant3::{CancellationToken, Error, Result};
use quick_xml::{Reader, events::Event};
use std::io::{Cursor, Read};
use std::path::Path;

const MAX_EXPANDED: usize = 16 * 1024 * 1024;

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

pub(super) fn supported(path: &Path) -> bool {
    matches!(
        extension(path).as_str(),
        "zip" | "docx" | "xlsx" | "pptx" | "pdf"
    )
}

fn xml_text(bytes: &[u8], output: &mut String) -> Result<()> {
    let mut reader = Reader::from_reader(bytes);
    loop {
        match reader
            .read_event()
            .map_err(|_| Error::new("office_invalid_xml"))?
        {
            Event::Eof => break,
            Event::Text(text) => output.push_str(
                &text
                    .decode()
                    .map_err(|_| Error::new("office_invalid_encoding"))?,
            ),
            Event::GeneralRef(reference) => {
                let name = reference
                    .decode()
                    .map_err(|_| Error::new("office_invalid_encoding"))?;
                if let Some(ch) = reference
                    .resolve_char_ref()
                    .map_err(|_| Error::new("office_invalid_xml"))?
                {
                    output.push(ch);
                } else if let Some(value) = quick_xml::escape::resolve_predefined_entity(&name) {
                    output.push_str(value);
                }
            }
            Event::End(tag) => match tag.local_name().as_ref() {
                b"p" | b"row" | b"si" => output.push('\n'),
                b"c" => output.push('\t'),
                _ => {}
            },
            Event::DocType(_) => return Err(Error::new("office_doctype_unsupported")),
            _ => {}
        }
    }
    Ok(())
}

#[derive(Debug)]
pub(super) struct Extraction {
    pub text: String,
    pub skipped_binary: usize,
}

pub(super) fn extract(path: &Path, data: &[u8], cancel: &CancellationToken) -> Result<Extraction> {
    let format = extension(path);
    if format == "pdf" {
        let text = std::panic::catch_unwind(|| pdf_extract::extract_text_from_mem(data))
            .ok()
            .and_then(|result| result.ok())
            .filter(|text| !text.trim().is_empty())
            .ok_or_else(|| {
                Error::new("pdf_text_unavailable").explain(
                    "No readable text layer. Ask for an unlocked text copy or page images.",
                    serde_json::Value::Null,
                )
            })?;
        if text.len() > MAX_EXPANDED {
            return Err(Error::new("document_too_large"));
        }
        return Ok(Extraction { text, skipped_binary: 0 });
    }
    let mut archive =
        zip::ZipArchive::new(Cursor::new(data)).map_err(|_| Error::new("invalid_archive"))?;
    if archive.len() > 1024 {
        return Err(Error::new("archive_too_many_entries"));
    }
    let mut remaining = MAX_EXPANDED;
    let mut output = String::new();
    let mut skipped_binary = 0;
    for index in 0..archive.len() {
        if cancel.is_cancelled() {
            return Err(Error::new("cancelled"));
        }
        let file = archive
            .by_index(index)
            .map_err(|_| Error::new("archive_entry_unreadable"))?;
        if file.is_dir() {
            continue;
        }
        if file.enclosed_name().is_none() || file.is_symlink() {
            return Err(Error::new("unsafe_archive_entry"));
        }
        let name = file.name();
        let selected = match format.as_str() {
            "docx" => name == "word/document.xml",
            "xlsx" => {
                name == "xl/sharedStrings.xml"
                    || (name.starts_with("xl/worksheets/sheet") && name.ends_with(".xml"))
            }
            "pptx" => name.starts_with("ppt/slides/slide") && name.ends_with(".xml"),
            _ => !name.starts_with("__MACOSX/"),
        };
        if !selected {
            continue;
        }
        if file.size() > remaining as u64 {
            return Err(Error::new("archive_expansion_limit"));
        }
        output.push_str(&format!("\n--- {name:?} ---\n"));
        let mut bytes = Vec::new();
        file.take(remaining as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| Error::new("archive_read_failed"))?;
        remaining = remaining
            .checked_sub(bytes.len())
            .ok_or_else(|| Error::new("archive_expansion_limit"))?;
        if format == "zip" {
            match std::str::from_utf8(&bytes) {
                Ok(text) if !text.contains('\0') => output.push_str(text),
                _ => {
                    skipped_binary += 1;
                    output.push_str("[binary entry; content not read]");
                }
            }
        } else {
            xml_text(&bytes, &mut output)?;
        }
        if output.len() > MAX_EXPANDED {
            return Err(Error::new("document_too_large"));
        }
    }
    if output.is_empty() {
        return Err(Error::new("document_text_unavailable"));
    }
    Ok(Extraction { text: output, skipped_binary })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn read_entry(name: &str, body: &str, path: &str) -> Result<Extraction> {
        let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
        archive
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        archive.write_all(body.as_bytes()).unwrap();
        extract(
            Path::new(path),
            &archive.finish().unwrap().into_inner(),
            &CancellationToken::new(),
        )
    }

    #[test]
    fn archive_text_is_read_without_extraction() {
        assert_eq!(read_entry("image.png", "\0data", "mixed.zip").unwrap().skipped_binary, 1);
        assert!(
            read_entry("聊天记录.txt", "sample claim", "chat.zip")
                .unwrap()
                .text.contains("sample claim")
        );
        assert_eq!(
            read_entry("../escape", "data", "chat.zip")
                .unwrap_err()
                .code,
            "unsafe_archive_entry"
        );
        assert!(
            read_entry(
                "word/document.xml",
                "<w:p><w:t>A &amp; B</w:t></w:p>",
                "note.docx"
            )
            .unwrap()
            .text.contains("A & B")
        );
    }
}
