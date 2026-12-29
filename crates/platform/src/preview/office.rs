//! OOXML strictly as data. Use Windows OPC, open only a small fixed set of XML parts.
//! No Office, external relationships, macro streams, formulas or embedded objects.
use super::{invalid, MAX_TEXT};
use windows::core::{Result, HSTRING};
use windows::Data::Xml::Dom::{IXmlNode, XmlDocument, XmlLoadSettings};
use windows::Win32::Storage::Packaging::Opc::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::SHCreateMemStream;

const MAX_PART: u64 = 3 * 1024 * 1024;

fn document(bytes: &[u8]) -> Result<XmlDocument> {
    let s = std::str::from_utf8(bytes).map_err(|_| invalid())?.trim_start_matches('\u{feff}');
    if bytes.len() as u64 > MAX_PART || s.contains("<!DOCTYPE") || s.contains("<!ENTITY") || s.contains('\0') {
        return Err(invalid());
    }
    let settings = XmlLoadSettings::new()?;
    settings.SetProhibitDtd(true)?;
    settings.SetResolveExternals(false)?;
    settings.SetValidateOnParse(false)?;
    settings.SetMaxElementDepth(64)?;
    let doc = XmlDocument::new()?;
    doc.LoadXmlWithSettings(&HSTRING::from(s), &settings)?;
    Ok(doc)
}

fn part(factory: &IOpcFactory, parts: &IOpcPartSet, name: &str) -> Result<XmlDocument> {
    unsafe {
        let uri = factory.CreatePartUri(&HSTRING::from(name))?;
        let stream = parts.GetPart(&uri)?.GetContentStream()?;
        let mut stat = STATSTG::default();
        stream.Stat(&mut stat, STATFLAG_NONAME)?;
        if stat.cbSize == 0 || stat.cbSize > MAX_PART {
            return Err(invalid());
        }
        let mut b = vec![0; stat.cbSize as usize];
        let mut read = 0;
        stream.Read(b.as_mut_ptr().cast(), b.len() as u32, Some(&mut read)).ok()?;
        if read != b.len() as u32 {
            return Err(invalid());
        }
        document(&b)
    }
}

// Reject ZIP64, huge declared entry sizes and oversized parts before OPC reads
// its manifest. This is only a budget check. OPC still validates and opens the package.
fn bounded_archive(data: &[u8]) -> Option<()> {
    let word = |p: usize| Some(u16::from_le_bytes(data.get(p..p + 2)?.try_into().ok()?) as usize);
    let dword = |p: usize| Some(u32::from_le_bytes(data.get(p..p + 4)?.try_into().ok()?) as usize);
    let end = data.windows(4).rposition(|magic| magic == b"PK\x05\x06")?;
    if end + 22 + word(end + 20)? != data.len() || dword(end + 4)? != 0 {
        return None;
    }
    let count = word(end + 10)?;
    let mut at = dword(end + 16)?;
    if count == 0 || count > 4096 || at + dword(end + 12)? != end {
        return None;
    }
    let mut total = 0;
    for _ in 0..count {
        if data.get(at..at + 4)? != b"PK\x01\x02" || word(at + 8)? & 1 != 0 {
            return None;
        }
        let size = dword(at + 24)?;
        let len = word(at + 28)?;
        let name = data.get(at + 46..at + 46 + len)?;
        total += size;
        if total > 192 * 1024 * 1024 || ((name == b"[Content_Types].xml" || name.ends_with(b".rels")) && size > 1024 * 1024) {
            return None;
        }
        at += 46 + len + word(at + 30)? + word(at + 32)?;
    }
    (at == end).then_some(())
}

// Resolve the first visible sheet by id. A target may name only a numbered
// worksheet in this package. Never open external files or arbitrary URIs.
fn sheet_name(factory: &IOpcFactory, parts: &IOpcPartSet) -> Result<String> {
    let workbook = part(factory, parts, "/xl/workbook.xml")?;
    let sheet = workbook.SelectSingleNode(&HSTRING::from("/*[local-name()='workbook']/*[local-name()='sheets']/*[local-name()='sheet'][not(@state) or @state='visible']"))?;
    let id = sheet.SelectSingleNode(&HSTRING::from("@*[local-name()='id']"))?.InnerText()?;
    let path = unsafe {
        let uri = factory.CreatePartUri(&HSTRING::from("/xl/workbook.xml"))?;
        let rel = parts.GetPart(&uri)?.GetRelationshipSet()?.GetRelationship(&id)?;
        if rel.GetTargetMode()? != OPC_URI_TARGET_MODE_INTERNAL {
            return Err(invalid());
        }
        rel.GetTargetUri()?.GetPath()?.to_string()
    };
    let file = path.strip_prefix("/xl/").unwrap_or(&path);
    let n = file.strip_prefix("worksheets/sheet").and_then(|s| s.strip_suffix(".xml")).ok_or_else(invalid)?;
    if n.is_empty() || n.len() > 9 || !n.bytes().all(|v| v.is_ascii_digit()) {
        return Err(invalid());
    }
    Ok(format!("/xl/{file}"))
}

pub(super) fn excerpt(bytes: &[u8], excel: bool) -> Result<String> {
    if !bytes.starts_with(b"PK\x03\x04") {
        return Err(invalid());
    }
    bounded_archive(bytes).ok_or_else(invalid)?;
    let factory: IOpcFactory = unsafe { CoCreateInstance(&OpcFactory, None, CLSCTX_INPROC_SERVER)? };
    let input = unsafe { SHCreateMemStream(Some(bytes)) }.ok_or_else(invalid)?;
    let package = unsafe { factory.ReadPackageFromStream(&input, OPC_READ_DEFAULT)? };
    let parts = unsafe { package.GetPartSet()? };
    let xml = |name| part(&factory, &parts, name);
    let text = if excel {
        let sheet = part(&factory, &parts, &sheet_name(&factory, &parts)?)?;
        let shared = xml("/xl/sharedStrings.xml").ok();
        rows(&sheet, shared.as_ref())?
    } else {
        paragraphs(&xml("/word/document.xml")?)?
    };
    if text.trim().is_empty() {
        return Err(invalid());
    }
    Ok(text)
}

fn paragraphs(doc: &XmlDocument) -> Result<String> {
    let paras = doc.SelectNodes(&HSTRING::from("/*[local-name()='document']/*[local-name()='body']//*[local-name()='p']"))?;
    let mut text = String::new();
    let mut budget = 8192;
    for i in 0..paras.Length()?.min(800) {
        let t = paras.Item(i)?.SelectNodes(&HSTRING::from(".//*[local-name()='t']"))?;
        for k in 0..t.Length()?.min(budget) {
            append(&mut text, &t.Item(k)?.InnerText()?.to_string_lossy());
            budget -= 1;
            if text.len() >= MAX_TEXT || budget == 0 {
                return Ok(text);
            }
        }
        if !text.ends_with('\n') {
            text.push('\n');
        }
    }
    Ok(text)
}

fn append(out: &mut String, value: &str) {
    let mut limit = MAX_TEXT.saturating_sub(out.len()).min(value.len());
    while !value.is_char_boundary(limit) {
        limit -= 1;
    }
    out.push_str(&value[..limit]);
}

fn attr(node: &IXmlNode, key: &str) -> Option<String> {
    Some(node.Attributes().ok()?.GetNamedItem(&HSTRING::from(key)).ok()?.InnerText().ok()?.to_string_lossy())
}

fn rows(doc: &XmlDocument, shared: Option<&XmlDocument>) -> Result<String> {
    let strings = shared.map(|doc| doc.SelectNodes(&HSTRING::from("/*[local-name()='sst']/*[local-name()='si']"))).transpose()?;
    let rows = doc.SelectNodes(&HSTRING::from("/*[local-name()='worksheet']/*[local-name()='sheetData']/*[local-name()='row'][not(@hidden='1' or @hidden='true')]"))?;
    let mut text = String::new();
    for i in 0..rows.Length()?.min(150) {
        let cells = rows.Item(i)?.SelectNodes(&HSTRING::from("./*[local-name()='c']"))?;
        for k in 0..cells.Length()?.min(32) {
            let cell = cells.Item(k)?;
            let kind = attr(&cell, "t").unwrap_or_default();
            let xpath = if kind == "inlineStr" { "./*[local-name()='is']" } else { "./*[local-name()='v']" };
            let Ok(v) = cell.SelectSingleNode(&HSTRING::from(xpath)) else {
                continue;
            };
            let mut value = v.InnerText()?.to_string_lossy();
            if kind == "s" {
                let index = value.parse::<u32>().map_err(|_| invalid())?;
                let strings = strings.as_ref().ok_or_else(invalid)?;
                if index >= strings.Length()? {
                    return Err(invalid());
                }
                value = strings.Item(index)?.InnerText()?.to_string_lossy();
            }
            if value.is_empty() {
                continue;
            }
            if let Some(id) = attr(&cell, "r").filter(|s| s.len() <= 16 && s.bytes().all(|v| v.is_ascii_alphanumeric())) {
                text.push_str(&id);
                text.push_str("  ");
            }
            append(&mut text, &value.chars().take(512).collect::<String>().replace(['\n', '\r', '\t'], " "));
            if text.len() >= MAX_TEXT {
                return Ok(text);
            }
            text.push('\t');
        }
        if !text.ends_with('\n') {
            text.push('\n');
        }
    }
    Ok(text)
}
