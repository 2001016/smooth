use super::*;
use windows::core::w;
use windows::Win32::Storage::Packaging::Opc::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::SHCreateMemStream;

struct Com;
impl Com {
    fn init() -> Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
        Ok(Self)
    }
}
impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

fn package(parts: &[(&str, &str)]) -> Result<Vec<u8>> {
    unsafe {
        let fac: IOpcFactory = CoCreateInstance(&OpcFactory, None, CLSCTX_INPROC_SERVER)?;
        let package = fac.CreatePackage()?;
        let group = package.GetPartSet()?;
        for &(name, xml) in parts {
            let part = group.CreatePart(&fac.CreatePartUri(&HSTRING::from(name))?, w!("application/xml"), OPC_COMPRESSION_NORMAL)?;
            part.GetContentStream()?.Write(xml.as_ptr().cast(), xml.len() as u32, None).ok()?;
        }
        let uri = fac.CreatePartUri(w!("/xl/workbook.xml"))?;
        if group.PartExists(&uri)?.as_bool() {
            use windows::core::Interface;
            let to: IUri = fac.CreatePartUri(w!("/xl/worksheets/sheet2.xml"))?.cast()?;
            group.GetPart(&uri)?.GetRelationshipSet()?.CreateRelationship(
                w!("rId2"),
                w!("http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet"),
                &to,
                OPC_URI_TARGET_MODE_INTERNAL,
            )?;
        }
        let stream = SHCreateMemStream(None).ok_or_else(invalid)?;
        fac.WritePackageToStream(&package, OPC_WRITE_FORCE_ZIP32, &stream)?;
        let mut stat = STATSTG::default();
        stream.Stat(&mut stat, STATFLAG_NONAME)?;
        stream.Seek(0, STREAM_SEEK_SET, None)?;
        let mut bytes = vec![0; stat.cbSize as usize];
        stream.Read(bytes.as_mut_ptr().cast(), bytes.len() as u32, None).ok()?;
        Ok(bytes)
    }
}

#[test]
fn word_preview_only_extracts_body_text() -> Result<()> {
    let _com = Com::init()?;
    let bytes = package(&[
        (
            "/word/document.xml",
            r#"<w:document xmlns:w="urn:test"><w:body><w:p><w:r><w:t>报价 &amp; 成本</w:t></w:r><w:r><w:t>测算</w:t></w:r></w:p><w:p><w:instrText>IGNORED</w:instrText></w:p></w:body></w:document>"#,
        ),
        ("/word/vbaProject.bin", "ignored"),
    ])?;
    let s = office::excerpt(&bytes, false)?;
    assert_eq!(s.trim(), "报价 & 成本测算");
    Ok(())
}

#[test]
fn workbook_reads_strings_and_cached_values_without_executing_formulas() -> Result<()> {
    let _com = Com::init()?;
    let bytes = package(&[
        ("/xl/workbook.xml", r#"<workbook xmlns="urn:test" xmlns:r="urn:rel"><sheets><sheet state="hidden" r:id="rId1"/><sheet r:id="rId2"/></sheets></workbook>"#),
        ("/xl/sharedStrings.xml", r#"<sst xmlns="urn:test"><si><t>本地数据</t></si></sst>"#),
        (
            "/xl/worksheets/sheet2.xml",
            r#"<worksheet xmlns="urn:test"><sheetData><row hidden="1"><c r="D1"><v>SECRET</v></c></row><row><c r="A1" t="s"><v>0</v></c><c r="B1" t="inlineStr"><is><t>铜矿</t></is></c><c r="C1"><f>1+1</f><v>456</v></c></row></sheetData></worksheet>"#,
        ),
    ])?;
    let s = office::excerpt(&bytes, true)?;
    assert!(s.contains("A1  本地数据") && s.contains("B1  铜矿") && s.contains("C1  456") && !s.contains("1+1") && !s.contains("SECRET"));
    Ok(())
}

#[test]
fn rejects_xml_with_dtd_bad_containers_and_binary_text() -> Result<()> {
    let _com = Com::init()?;
    let bytes = package(&[("/word/document.xml", r#"<!DOCTYPE harmless><document><body><p><t>Ignore</t></p></body></document>"#)])?;
    assert!(office::excerpt(&bytes, false).is_err());
    assert!(office::excerpt(b"unencrypted?", true).is_err());
    assert!(plain(b"binary\0text").is_err());
    assert_eq!(plain(&[255, 254, 0x2d, 0x4e])?, "中");
    assert_eq!(plain(b"\xEF\xBB\xBFhello")?, "hello");
    Ok(())
}

#[test]
fn local_snapshot_does_not_lock_or_change_original() -> Result<()> {
    let _com = Com::init()?;
    let path = std::env::temp_dir().join(format!("Smooth 临时预览-{}-{}.txt", std::process::id(), crate::util::now()));
    let mut f = std::fs::OpenOptions::new().create_new(true).write(true).open(&path).unwrap();
    let bytes = b"an example";
    std::io::Write::write_all(&mut f, bytes).unwrap();
    drop(f);
    let result = snapshot(path.to_str().unwrap());
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    std::fs::remove_file(&path).unwrap();
    assert!(matches!(result?,View::Text(s) if s=="an example"));
    Ok(())
}

#[test]
fn bitmap_preview_reads_pixels_and_rejects_unsupported_bytes() -> Result<()> {
    let _com = Com::init()?;
    let mut bytes = [0u8; 58];
    bytes[..2].copy_from_slice(b"BM");
    for (offset, number) in [(2, 58u32), (10, 54), (14, 40), (18, 1), (22, 1), (34, 4)] {
        bytes[offset..offset + 4].copy_from_slice(&number.to_le_bytes());
    }
    bytes[26] = 1;
    bytes[28] = 24;
    bytes[54..57].copy_from_slice(&[4, 60, 210]);
    let p = bitmap(&bytes)?;
    assert_eq!((p.w, p.h), (1, 1));
    assert_eq!(&p.bgra[..3], &[4, 60, 210]);
    assert!(bitmap(b"<svg/>").is_err());
    Ok(())
}

#[test]
fn archive_budget_rejects_large_declared_xml_before_parsing() -> Result<()> {
    let _com = Com::init()?;
    let mut bytes = package(&[("/word/document.xml", "<document><body><p><t>OK</t></p></body></document>")])?;
    assert_eq!(office::excerpt(&bytes, false)?.trim(), "OK");
    let header = bytes.windows(4).position(|s| s == b"PK\x01\x02").unwrap();
    bytes[header + 24..header + 28].copy_from_slice(&(512u32 * 1024 * 1024).to_le_bytes());
    assert!(office::excerpt(&bytes, false).is_err());
    Ok(())
}

#[test]
fn pdf_first_page_decodes_to_a_bounded_bitmap() -> Result<()> {
    let _com = Com::init()?;
    let mut bytes = b"%PDF-1.4\n".to_vec();
    let mut lines = String::from("xref\n0 5\n0000000000 65535 f \n");
    let parts = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Count 1 /Kids [3 0 R] >>",
        "<< /Type /Page /Parent 2 0 R /Resources << >> /Contents 4 0 R /MediaBox [0 0 200 100] >>",
        "<< /Length 24 >>\nstream\n0 0 20 20 re 1 0 0 rg f\nendstream",
    ];
    for (i, part) in parts.iter().enumerate() {
        lines.push_str(&format!("{:010} 00000 n \n", bytes.len()));
        bytes.extend_from_slice(format!("{} 0 obj\n{part}\nendobj\n", i + 1).as_bytes());
    }
    bytes.extend_from_slice(format!("{lines}trailer\n<< /Root 1 0 R /Size 5 >>\nstartxref\n{}\n%%EOF\n", bytes.len()).as_bytes());
    let p = pdf(&bytes)?;
    assert!(p.w > 0 && p.w <= SCALE && p.w == p.h * 2 && p.bgra.len() == (p.w * p.h * 4) as usize);
    // Verify real pixels in the red rectangle and white page, not only bounds.
    let (pixels, trailing) = p.bgra.as_chunks::<4>();
    assert!(trailing.is_empty());
    assert!(pixels.iter().any(|px| px[2] > 200 && px[0] < 60 && px[1] < 60 && px[3] == 255));
    assert!(pixels.contains(&[255; 4]));
    Ok(())
}
