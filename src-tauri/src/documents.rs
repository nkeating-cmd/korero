//! Kōrero 1.54 (D-018, Proposed): a Word, text or Markdown file to Markdown,
//! on this computer, for Audio briefs (and anything else that wants the text).
//!
//! - Word (.docx): read `word/document.xml` from the zip (`zip`, reading only, with
//!   a size cap so a zip bomb cannot fill memory) and walk it with `quick-xml`:
//!   headings (by style or outline level), bold and italic, bullet lists with
//!   their level, tables, line breaks and tabs.
//! - PDF: held out of 1.54 (Nic, 29 Nov 2026). The PDF library decompresses
//!   streams without a limit, and an out-of-memory abort cannot be caught in
//!   process; PDF returns when it is converted in a separate, limited process.
//! - Text and Markdown: read as UTF-8.
//!
//! The user picks the file; nothing is written and nothing leaves the computer.

use std::io::Read;
use std::path::Path;

use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use serde::{Deserialize, Serialize};
use specta::Type;

/// Files larger than this are refused before they are read.
const MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;
/// The unpacked Word body may not exceed this (zip bomb guard).
const MAX_XML_BYTES: u64 = 40 * 1024 * 1024;
/// Markdown longer than this is cut, with a note.
const MAX_MARKDOWN_CHARS: usize = 400_000;
/// While converting, stop once the output passes this many bytes. The character cap above is
/// applied at the end; this bound stops a small crafted file growing into gigabytes first.
const MAX_BUILD_BYTES: usize = MAX_MARKDOWN_CHARS * 4;
/// Word tables wider or longer than this are cut (a crafted file can declare thousands).
const MAX_TABLE_COLS: usize = 64;
const MAX_TABLE_ROWS: usize = 20_000;
/// Paragraphs inside text boxes inside paragraphs: deeper than this is cut.
const MAX_PARA_NESTING: usize = 32;

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ImportedDocument {
    /// The file name, without the folder.
    pub name: String,
    /// "docx", "txt" or "md".
    pub kind: String,
    pub markdown: String,
    pub words: u32,
    /// Plain-language notes about what could not be carried over.
    pub notes: Vec<String>,
}

/// Turn the file the user picked into Markdown.
#[tauri::command]
#[specta::specta]
pub async fn document_to_markdown(
    caller: tauri::Window,
    path: String,
) -> Result<ImportedDocument, String> {
    crate::commands::require_main_window(&caller)?;
    tauri::async_runtime::spawn_blocking(move || convert_path(Path::new(&path)))
        .await
        .map_err(|e| format!("The conversion stopped: {e}"))?
}

pub(crate) fn convert_path(path: &Path) -> Result<ImportedDocument, String> {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("document").to_string();
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let meta = std::fs::metadata(path).map_err(|e| format!("Could not open {name}: {e}"))?;
    if !meta.is_file() {
        return Err(format!("{name} is not a file."));
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err(format!("{name} is larger than 50 MB; Kōrero reads files up to 50 MB."));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("Could not read {name}: {e}"))?;
    let (kind, mut markdown, mut notes) = match ext.as_str() {
        "docx" => {
            let (md, n) = docx_to_markdown(&bytes)?;
            ("docx", md, n)
        }
        "pdf" => return Err("PDF files can't be imported yet. Save it as a Word document, or copy the text and paste it here.".to_string()),
        "md" | "markdown" => ("md", text_of(&bytes), Vec::new()),
        "txt" | "text" => ("txt", text_of(&bytes), Vec::new()),
        "doc" => {
            return Err("Old Word files (.doc) cannot be read. Open it in Word and save it as .docx first.".to_string())
        }
        other => {
            return Err(format!(
                "Kōrero cannot read .{other} files yet. It reads Word (.docx), text and Markdown."
            ))
        }
    };
    if markdown.chars().count() > MAX_MARKDOWN_CHARS {
        markdown = markdown.chars().take(MAX_MARKDOWN_CHARS).collect();
        notes.push("The document was very long, so only its first 400,000 characters were kept.".to_string());
    }
    let markdown = markdown.trim().to_string();
    if markdown.is_empty() {
        return Err(format!("{name} has no text in it."));
    }
    let words = markdown.split_whitespace().count() as u32;
    Ok(ImportedDocument { name, kind: kind.to_string(), markdown, words, notes })
}

fn text_of(bytes: &[u8]) -> String {
    let b = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    String::from_utf8_lossy(b).replace("\r\n", "\n")
}

// ---------------------------------------------------------------------------
// Word (.docx)

fn docx_to_markdown(bytes: &[u8]) -> Result<(String, Vec<String>), String> {
    let not_word = || "This file is not a Word document Kōrero can open (.docx).".to_string();
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|_| not_word())?;
    let entry = archive.by_name("word/document.xml").map_err(|_| not_word())?;
    if entry.size() > MAX_XML_BYTES {
        return Err("This Word document is too large to read here.".to_string());
    }
    let mut xml = String::new();
    // `take` caps what is unpacked even if the size in the zip header lies.
    entry
        .take(MAX_XML_BYTES + 1)
        .read_to_string(&mut xml)
        .map_err(|_| "This Word document could not be unpacked.".to_string())?;
    if xml.len() as u64 > MAX_XML_BYTES {
        return Err("This Word document is too large to read here.".to_string());
    }
    word_xml_to_markdown(&xml)
}

fn attr(e: &BytesStart, key: &str) -> Option<String> {
    e.try_get_attribute(key)
        .ok()
        .flatten()
        .and_then(|a| a.normalized_value(quick_xml::XmlVersion::Implicit1_0).ok().map(|v| v.into_owned()))
}

/// A switch like `<w:b/>` is on unless its value says otherwise.
fn on(e: &BytesStart) -> bool {
    !matches!(attr(e, "w:val").as_deref(), Some("0" | "false" | "none" | "off"))
}

#[derive(Default, Clone, Copy, PartialEq)]
struct Fmt {
    bold: bool,
    italic: bool,
}

#[derive(Default)]
struct Para {
    style: String,
    outline: Option<u8>,
    list_level: Option<u8>,
    segments: Vec<(String, Fmt)>,
}

impl Para {
    fn push(&mut self, text: &str, fmt: Fmt) {
        if text.is_empty() {
            return;
        }
        match self.segments.last_mut() {
            Some((t, f)) if *f == fmt => t.push_str(text),
            _ => self.segments.push((text.to_string(), fmt)),
        }
    }

    fn plain(&self) -> String {
        self.segments.iter().map(|(t, _)| t.as_str()).collect::<String>().trim().to_string()
    }

    fn heading_level(&self) -> Option<usize> {
        let s = self.style.to_ascii_lowercase().replace(' ', "");
        if s == "title" {
            return Some(1);
        }
        if s == "subtitle" {
            return Some(2);
        }
        if let Some(n) = s.strip_prefix("heading").and_then(|d| d.parse::<usize>().ok()) {
            return Some(n.clamp(1, 6));
        }
        self.outline.map(|o| (o as usize + 1).clamp(1, 6))
    }

    /// Markdown for the paragraph's runs, with bold and italic, spaces kept outside the marks.
    fn inline(&self) -> String {
        let mut out = String::new();
        for (text, f) in &self.segments {
            let mark = match (f.bold, f.italic) {
                (true, true) => "***",
                (true, false) => "**",
                (false, true) => "*",
                _ => "",
            };
            let core = text.trim();
            if mark.is_empty() || core.is_empty() {
                out.push_str(text);
                continue;
            }
            let lead = &text[..text.len() - text.trim_start().len()];
            let trail = &text[text.trim_end().len()..];
            out.push_str(lead);
            out.push_str(mark);
            out.push_str(core);
            out.push_str(mark);
            out.push_str(trail);
        }
        out.trim().to_string()
    }

    fn markdown(&self) -> Option<String> {
        let plain = self.plain();
        if plain.is_empty() {
            return None;
        }
        if let Some(h) = self.heading_level() {
            return Some(format!("{} {}", "#".repeat(h), plain));
        }
        if let Some(level) = self.list_level {
            return Some(format!("{}- {}", "  ".repeat(level as usize), self.inline()));
        }
        if self.style.to_ascii_lowercase().contains("quote") {
            return Some(format!("> {}", self.inline()));
        }
        Some(self.inline())
    }
}

/// Walk `word/document.xml`. Public to the crate for tests.
pub(crate) fn word_xml_to_markdown(xml: &str) -> Result<(String, Vec<String>), String> {
    let mut reader = Reader::from_str(xml);
    let mut blocks: Vec<String> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    let mut para: Option<Para> = None;
    let mut run = Fmt::default();
    let mut in_rpr = false;
    let mut in_text = false;
    // Tables: rows of cells; each cell's paragraphs joined by spaces.
    let mut table_depth = 0usize;
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut cell: Option<String> = None;
    let mut images = 0usize;
    let mut skip_row = false;
    let mut cut_table = false;
    let mut built = 0usize;
    let mut cut_doc = false;
    // A text box's paragraphs sit inside a run of an outer paragraph; the outer one waits here.
    let mut outer: Vec<Para> = Vec::new();
    // Depth inside mc:Fallback, the older copy Word saves of every text box and shape.
    let mut fallback = 0usize;

    loop {
        if built > MAX_BUILD_BYTES {
            cut_doc = true;
            break;
        }
        let ev = reader.read_event().map_err(|e| format!("The Word document could not be read: {e}"))?;
        // Read mc:Choice and skip the mc:Fallback copy, so a text box's text is not repeated.
        if fallback > 0 {
            match &ev {
                Event::Start(e) if e.local_name().as_ref() == "Fallback" => fallback += 1,
                Event::End(e) if e.local_name().as_ref() == "Fallback" => fallback -= 1,
                Event::Eof => break,
                _ => {}
            }
            continue;
        }
        if let Event::Start(e) = &ev {
            if e.local_name().as_ref() == "Fallback" {
                fallback = 1;
                continue;
            }
        }
        let empty = matches!(ev, Event::Empty(_));
        match ev {
            Event::Start(e) | Event::Empty(e) => {
                let name = e.local_name();
                match name.as_ref() {
                    "p" if !empty => {
                        if let Some(o) = para.take() {
                            // Kōrero 1.57 (security review, F31): real text boxes
                            // nest a few paragraphs deep. A crafted file of millions
                            // of unclosed <w:p> would otherwise grow this stack to a
                            // gigabyte without ever charging the build budget.
                            if outer.len() >= MAX_PARA_NESTING {
                                cut_doc = true;
                                break;
                            }
                            outer.push(o);
                        }
                        para = Some(Para::default());
                    }
                    "p" => {} // an empty <w:p/> holds nothing
                    "pStyle" => {
                        if let (Some(p), Some(v)) = (para.as_mut(), attr(&e, "w:val")) {
                            p.style = v;
                        }
                    }
                    "outlineLvl" => {
                        if let (Some(p), Some(v)) = (para.as_mut(), attr(&e, "w:val")) {
                            p.outline = v.parse::<u8>().ok().filter(|l| *l < 9);
                        }
                    }
                    "numPr" => {
                        if let Some(p) = para.as_mut() {
                            p.list_level.get_or_insert(0);
                        }
                    }
                    "ilvl" => {
                        if let (Some(p), Some(v)) = (para.as_mut(), attr(&e, "w:val")) {
                            p.list_level = Some(v.parse::<u8>().unwrap_or(0).min(8));
                        }
                    }
                    "r" => run = Fmt::default(),
                    "rPr" if !empty => in_rpr = true,
                    "b" if in_rpr => run.bold = on(&e),
                    "i" if in_rpr => run.italic = on(&e),
                    "t" if !empty => in_text = true,
                    "tab" if !in_rpr => {
                        if let Some(p) = para.as_mut() {
                            p.push(" ", run);
                        }
                    }
                    "br" | "cr" => {
                        if let Some(p) = para.as_mut() {
                            p.push(" ", run);
                        }
                    }
                    "tbl" if !empty => {
                        table_depth += 1;
                        if table_depth == 1 {
                            rows.clear();
                        }
                    }
                    "tr" if !empty && table_depth == 1 => {
                        skip_row = rows.len() >= MAX_TABLE_ROWS;
                        if skip_row {
                            cut_table = true;
                        } else {
                            rows.push(Vec::new());
                        }
                    }
                    "tc" if !empty && table_depth == 1 => cell = Some(String::new()),
                    "drawing" | "pict" => images += 1,
                    _ => {}
                }
            }
            Event::Text(t) if in_text => {
                if let Some(p) = para.as_mut() {
                    p.push(&t.xml10_content(), run);
                }
            }
            Event::GeneralRef(r) if in_text => {
                let s = match r.resolve_char_ref() {
                    Ok(Some(c)) => c.to_string(),
                    _ => match r.into_inner().as_ref() {
                        "amp" => "&".to_string(),
                        "lt" => "<".to_string(),
                        "gt" => ">".to_string(),
                        "quot" => "\"".to_string(),
                        "apos" => "'".to_string(),
                        _ => String::new(),
                    },
                };
                if let Some(p) = para.as_mut() {
                    p.push(&s, run);
                }
            }
            Event::End(e) => match e.local_name().as_ref() {
                "t" => in_text = false,
                "rPr" => in_rpr = false,
                "p" => {
                    if let Some(p) = para.take() {
                        if let Some(c) = cell.as_mut() {
                            let text = p.plain();
                            if !text.is_empty() {
                                if !c.is_empty() {
                                    c.push(' ');
                                }
                                c.push_str(&text);
                            }
                        } else if table_depth == 0 {
                            if let Some(md) = p.markdown() {
                                built += md.len() + 2;
                                blocks.push(md);
                            }
                        }
                    }
                    // Back to the paragraph a text box sat in, if any.
                    para = outer.pop();
                }
                "tc" if table_depth == 1 => {
                    if let (Some(c), Some(row)) = (cell.take(), rows.last_mut()) {
                        if skip_row {
                            // a row past MAX_TABLE_ROWS: dropped (noted)
                        } else if row.len() < MAX_TABLE_COLS {
                            row.push(c.replace('|', "\\|"));
                        } else {
                            cut_table = true;
                        }
                    }
                }
                "tbl" => {
                    table_depth = table_depth.saturating_sub(1);
                    if table_depth == 0 {
                        if let Some(t) = table_markdown(&rows, MAX_BUILD_BYTES.saturating_sub(built)) {
                            built += t.len() + 2;
                            blocks.push(t);
                        }
                        rows.clear();
                    }
                }
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
    }
    if images > 0 {
        notes.push(format!("{images} picture(s) or drawing(s) were left out; only text comes across."));
    }
    if cut_table {
        notes.push(format!(
            "A table was larger than {MAX_TABLE_COLS} columns or {MAX_TABLE_ROWS} rows, so only that much of it was kept."
        ));
    }
    if cut_doc {
        notes.push("The document was very long, so only its first part was kept.".to_string());
    }
    // Keep list items together; everything else is separated by a blank line.
    let mut md = String::new();
    for (i, b) in blocks.iter().enumerate() {
        if i > 0 {
            let both_list = b.trim_start().starts_with("- ") && blocks[i - 1].trim_start().starts_with("- ");
            md.push_str(if both_list { "\n" } else { "\n\n" });
        }
        md.push_str(b);
    }
    Ok((md, notes))
}

/// A Markdown table, stopping once it passes `budget` bytes.
fn table_markdown(rows: &[Vec<String>], budget: usize) -> Option<String> {
    let width = rows.iter().map(|r| r.len()).max().unwrap_or(0).min(MAX_TABLE_COLS);
    if width == 0 {
        return None;
    }
    let line = |r: &Vec<String>| {
        let mut cells: Vec<String> = r.iter().map(|c| c.trim().to_string()).collect();
        cells.resize(width, String::new());
        format!("| {} |", cells.join(" | "))
    };
    let mut out = vec![line(&rows[0]), format!("|{}", " --- |".repeat(width))];
    let mut size: usize = out.iter().map(|l| l.len() + 1).sum();
    for r in rows.iter().skip(1) {
        if size > budget {
            break;
        }
        let l = line(r);
        size += l.len() + 1;
        out.push(l);
    }
    Some(out.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>
<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Programme review</w:t></w:r></w:p>
<w:p><w:r><w:t xml:space="preserve">Harbour Rescue Trust confirmed </w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>$42,500</w:t></w:r><w:r><w:t xml:space="preserve"> for training &amp; support.</w:t></w:r></w:p>
<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>First action</w:t></w:r></w:p>
<w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:rPr><w:i/></w:rPr><w:t>Detail</w:t></w:r></w:p>
<w:p><w:r><w:rPr><w:b w:val="0"/></w:rPr><w:t>Not bold</w:t></w:r><w:r><w:tab/><w:t>after tab</w:t></w:r></w:p>
<w:tbl><w:tr><w:tc><w:p><w:r><w:t>Owner</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Due</w:t></w:r></w:p></w:tc></w:tr>
<w:tr><w:tc><w:p><w:r><w:t>Mere | Tuhoe</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>28 Feb</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
<w:p><w:r><w:drawing/></w:r></w:p>
<w:p><w:pPr><w:outlineLvl w:val="1"/></w:pPr><w:r><w:t>By outline</w:t></w:r></w:p>
</w:body></w:document>"#;

    #[test]
    fn word_xml_becomes_markdown() {
        let (md, notes) = word_xml_to_markdown(W).unwrap();
        assert!(md.starts_with("# Programme review\n\n"), "{md}");
        assert!(md.contains("Harbour Rescue Trust confirmed **$42,500** for training & support."), "{md}");
        assert!(md.contains("- First action\n  - *Detail*"), "{md}");
        assert!(md.contains("Not bold after tab"), "{md}");
        assert!(md.contains("| Owner | Due |\n| --- | --- |\n| Mere \\| Tuhoe | 28 Feb |"), "{md}");
        assert!(md.contains("## By outline"), "{md}");
        assert_eq!(notes.len(), 1, "{notes:?}");
    }

    #[test]
    fn broken_or_hostile_word_input_is_an_error_not_a_panic() {
        // Malformed XML returns Ok or Err; the point is that it returns.
        let _ = word_xml_to_markdown("<w:document><w:p><w:t>unclosed");
        let _ = word_xml_to_markdown("<w:p><w:t>&bogus;&#0;</w:t></w:p></w:x>");
        assert!(docx_to_markdown(b"not a zip").is_err());
        assert!(docx_to_markdown(&[0x50, 0x4b, 0x03, 0x04, 0, 0]).is_err());
    }

    #[test]
    fn a_real_docx_zip_round_trips() {
        use std::io::Write;
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut z = zip::ZipWriter::new(&mut buf);
            z.start_file("word/document.xml", zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(W.as_bytes()).unwrap();
            z.finish().unwrap();
        }
        let (md, _) = docx_to_markdown(buf.get_ref()).unwrap();
        assert!(md.contains("# Programme review"));
    }

    #[test]
    fn a_text_box_keeps_its_paragraph_and_is_read_once() {
        // Code review of PR #34: the box's inner paragraph used to replace the outer one, the rest
        // of the sentence was dropped, and the mc:Fallback copy repeated the box text.
        let xml = r#"<w:document xmlns:w="w" xmlns:mc="mc" xmlns:wps="wps" xmlns:v="v"><w:body>
<w:p><w:r><w:t xml:space="preserve">Budget: </w:t></w:r><w:r><mc:AlternateContent><mc:Choice><w:drawing><wps:txbx><w:txbxContent><w:p><w:r><w:t>Approved</w:t></w:r></w:p></w:txbxContent></wps:txbx></w:drawing></mc:Choice><mc:Fallback><w:pict><v:textbox><w:txbxContent><w:p><w:r><w:t>Approved</w:t></w:r></w:p></w:txbxContent></v:textbox></w:pict></mc:Fallback></mc:AlternateContent></w:r><w:r><w:t xml:space="preserve"> confirmed for training.</w:t></w:r></w:p>
<w:p/><w:p><w:r><w:t>Next paragraph.</w:t></w:r></w:p>
</w:body></w:document>"#;
        let (md, notes) = word_xml_to_markdown(xml).unwrap();
        assert_eq!(md.matches("Approved").count(), 1, "{md}");
        assert!(md.contains("Budget:") && md.contains("confirmed for training."), "{md}");
        assert!(md.contains("Next paragraph."), "{md}");
        assert!(notes.iter().any(|n| n.starts_with("1 picture")), "{notes:?}");
    }

    #[test]
    fn a_crafted_word_table_cannot_blow_up_memory() {
        // Review finding (29 Nov): one row of 50,000 cells then 50,000 empty rows used to be
        // padded to 2.5 billion cells. Now it is cut while converting, with a note.
        let mut xml = String::from("<w:document xmlns:w=\"w\"><w:body><w:tbl><w:tr>");
        xml.push_str(&"<w:tc></w:tc>".repeat(50_000));
        xml.push_str("</w:tr>");
        xml.push_str(&"<w:tr></w:tr>".repeat(50_000));
        xml.push_str("</w:tbl></w:body></w:document>");
        let started = std::time::Instant::now();
        let (md, notes) = word_xml_to_markdown(&xml).unwrap();
        assert!(md.len() <= MAX_BUILD_BYTES + 1_000, "{} bytes", md.len());
        assert!(md.lines().next().unwrap().matches('|').count() == MAX_TABLE_COLS + 1);
        assert!(notes.iter().any(|n| n.starts_with("A table was larger than")), "{notes:?}");
        assert!(started.elapsed().as_secs() < 10);
    }

    #[test]
    fn nested_paragraphs_cannot_blow_up_memory() {
        // Security review F31 (1.57): two million unclosed <w:p> (6 MB here, about
        // 6 KB zipped) used to push one waiting paragraph each onto a stack that no
        // budget charged. Now the walk stops at MAX_PARA_NESTING, with a note.
        let mut xml =
            String::from("<w:document xmlns:w=\"w\"><w:body><w:p><w:r><w:t>Kept</w:t></w:r>");
        xml.push_str(&"<w:p>".repeat(2_000_000));
        xml.push_str("</w:body></w:document>");
        let started = std::time::Instant::now();
        let (md, notes) = word_xml_to_markdown(&xml).unwrap();
        assert!(md.len() < 1_000, "{} bytes", md.len());
        assert!(
            notes.iter().any(|n| n.contains("only its first part")),
            "{notes:?}"
        );
        assert!(started.elapsed().as_secs() < 5);
    }

    #[test]
    fn a_long_document_stops_at_the_build_budget() {
        let para = format!("<w:p><w:r><w:t>{}</w:t></w:r></w:p>", "word ".repeat(2_000));
        let xml = format!("<w:document xmlns:w=\"w\"><w:body>{}</w:body></w:document>", para.repeat(400));
        let (md, notes) = word_xml_to_markdown(&xml).unwrap();
        assert!(md.len() <= MAX_BUILD_BYTES + 20_000, "{} bytes", md.len());
        assert!(notes.iter().any(|n| n.contains("only its first part")), "{notes:?}");
    }

    #[test]
    fn unsupported_and_missing_files_say_so() {
        let dir = std::env::temp_dir().join("korero-doc-test");
        let _ = std::fs::create_dir_all(&dir);
        let f = dir.join("a.xlsx");
        std::fs::write(&f, b"x").unwrap();
        assert!(convert_path(&f).unwrap_err().contains("cannot read .xlsx"));
        let t = dir.join("b.md");
        std::fs::write(&t, "\u{feff}# Hi\r\nthere").unwrap();
        let d = convert_path(&t).unwrap();
        assert_eq!(d.markdown, "# Hi\nthere");
        assert_eq!(d.words, 3);
        assert!(convert_path(&dir.join("missing.pdf")).is_err());
        // PDF is held out of 1.54: refused with a way forward, never parsed.
        let pdf = dir.join("c.pdf");
        std::fs::write(&pdf, b"%PDF-1.7 not parsed").unwrap();
        assert!(convert_path(&pdf).unwrap_err().starts_with("PDF files can't be imported yet"));
    }
}
