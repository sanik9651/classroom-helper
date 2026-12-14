use crate::db::GeneratedArtifact;
use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;
use uuid::Uuid;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DeliverableSpec {
    /// "docx" | "pptx" | "infographic"
    pub kind: String,
    #[serde(default)]
    pub filename: String,
    #[serde(default)]
    pub title: String,
    /// For docx
    #[serde(default)]
    pub blocks: Vec<DocxBlock>,
    /// For pptx
    #[serde(default)]
    pub slides: Vec<PptxSlide>,
    /// For infographic
    pub svg: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DocxBlock {
    /// "heading" | "paragraph" | "table"
    #[serde(rename = "type")]
    pub block_type: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub headers: Vec<String>,
    #[serde(default)]
    pub rows: Vec<Vec<String>>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PptxSlide {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub bullets: Vec<String>,
}

pub fn build_artifacts(specs: &[DeliverableSpec]) -> Vec<GeneratedArtifact> {
    let _ = fs::create_dir_all("data/generated");
    let mut out = Vec::new();
    for spec in specs {
        let res = match spec.kind.as_str() {
            "docx" => build_docx(spec),
            "pptx" => build_pptx(spec),
            "infographic" => build_infographic(spec),
            _ => continue,
        };
        if let Ok(art) = res {
            out.push(art);
        }
    }
    out
}

fn safe_filename(raw: &str, ext: &str) -> String {
    let base: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = base.trim_matches('_');
    let stem = if trimmed.is_empty() {
        format!("work_{}", &Uuid::new_v4().to_string()[..8])
    } else {
        let short: String = trimmed.chars().take(40).collect();
        format!("{}_{}", short, &Uuid::new_v4().to_string()[..6])
    };
    format!("{}.{}", stem, ext)
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn build_docx(spec: &DeliverableSpec) -> Result<GeneratedArtifact> {
    let filename = safe_filename(&spec.filename, "docx");
    let out_path = Path::new("data/generated").join(&filename);
    let json_spec = serde_json::to_string(spec)?;

    let py_script = r#"
import sys, json, zipfile, html
from xml.sax.saxutils import escape

spec = json.loads(sys.argv[1])
out_path = sys.argv[2]

def rpr(bold=False):
    b = "<w:b/>" if bold else ""
    return f'<w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" w:cs="Times New Roman"/><w:sz w:val="28"/><w:szCs w:val="28"/>{b}</w:rPr>'

def para_xml(text, bold=False, center=False):
    jc = '<w:jc w:val="center"/>' if center else ''
    ppr = f'<w:pPr><w:spacing w:after="120" w:line="276" w:lineRule="auto"/>{jc}</w:pPr>'
    return f'<w:p>{ppr}<w:r>{rpr(bold)}<w:t xml:space="preserve">{escape(text)}</w:t></w:r></w:p>'

def table_xml(headers, rows):
    all_rows = []
    if headers:
        all_rows.append((headers, True))
    for r in rows:
        all_rows.append((r, False))
    if not all_rows:
        return ""
    ncols = max(len(r[0]) for r in all_rows)
    col_w = int(9000 / max(ncols, 1))
    grid = "".join(f'<w:gridCol w:w="{col_w}"/>' for _ in range(ncols))
    borders = '<w:tblBorders><w:top w:val="single" w:sz="4" w:space="0" w:color="000000"/><w:left w:val="single" w:sz="4" w:space="0" w:color="000000"/><w:bottom w:val="single" w:sz="4" w:space="0" w:color="000000"/><w:right w:val="single" w:sz="4" w:space="0" w:color="000000"/><w:insideH w:val="single" w:sz="4" w:space="0" w:color="000000"/><w:insideV w:val="single" w:sz="4" w:space="0" w:color="000000"/></w:tblBorders>'
    tbl_pr = f'<w:tblPr><w:tblW w:w="9000" w:type="dxa"/>{borders}</w:tblPr>'
    trs = []
    for row_cells, is_hdr in all_rows:
        tcs = []
        for idx in range(ncols):
            val = str(row_cells[idx]) if idx < len(row_cells) else ""
            shd = '<w:shd w:val="clear" w:color="auto" w:fill="F1F5F9"/>' if is_hdr else ''
            tc_pr = f'<w:tcPr><w:tcW w:w="{col_w}" w:type="dxa"/>{shd}</w:tcPr>'
            tcs.append(f'<w:tc>{tc_pr}{para_xml(val, bold=is_hdr)}</w:tc>')
        trs.append(f'<w:tr>{"".join(tcs)}</w:tr>')
    return f'<w:tbl>{tbl_pr}<w:tblGrid>{grid}</w:tblGrid>{"".join(trs)}</w:tbl><w:p/>'

body_parts = []
if spec.get("title"):
    body_parts.append(para_xml(spec["title"], bold=True, center=True))

for b in spec.get("blocks", []):
    bt = b.get("type", "paragraph")
    if bt == "heading":
        body_parts.append(para_xml(b.get("text", ""), bold=True))
    elif bt == "table":
        body_parts.append(table_xml(b.get("headers", []), b.get("rows", [])))
    else:
        for line in b.get("text", "").split("\n"):
            body_parts.append(para_xml(line))

doc_xml = f'''<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    {"".join(body_parts)}
    <w:sectPr>
      <w:pgSz w:w="11906" w:h="16838"/>
      <w:pgMar w:top="1134" w:right="850" w:bottom="1134" w:left="1701"/>
    </w:sectPr>
  </w:body>
</w:document>'''

content_types = '''<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
</Types>'''

rels = '''<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>'''

with zipfile.ZipFile(out_path, 'w', zipfile.ZIP_DEFLATED) as z:
    z.writestr('[Content_Types].xml', content_types)
    z.writestr('_rels/.rels', rels)
    z.writestr('word/document.xml', doc_xml)
"#;

    let output = std::process::Command::new("python3")
        .arg("-c")
        .arg(py_script)
        .arg(&json_spec)
        .arg(&out_path)
        .output()?;
    if !output.status.success() {
        return Err(anyhow!(
            "DOCX gen failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }

    // Build instant A4 HTML preview (Times New Roman 14pt)
    let mut preview = String::from("<div class='docx-preview-sheet'>");
    if !spec.title.is_empty() {
        preview.push_str(&format!(
            "<div class='docx-title'>{}</div>",
            html_escape(&spec.title)
        ));
    }
    for b in &spec.blocks {
        match b.block_type.as_str() {
            "heading" => preview.push_str(&format!(
                "<p class='docx-heading'>{}</p>",
                html_escape(&b.text)
            )),
            "table" => {
                preview.push_str("<table class='docx-table'>");
                if !b.headers.is_empty() {
                    preview.push_str("<thead><tr>");
                    for h in &b.headers {
                        preview.push_str(&format!("<th>{}</th>", html_escape(h)));
                    }
                    preview.push_str("</tr></thead>");
                }
                preview.push_str("<tbody>");
                for r in &b.rows {
                    preview.push_str("<tr>");
                    for c in r {
                        preview.push_str(&format!("<td>{}</td>", html_escape(c)));
                    }
                    preview.push_str("</tr>");
                }
                preview.push_str("</tbody></table>");
            }
            _ => {
                for line in b.text.lines() {
                    preview.push_str(&format!("<p>{}</p>", html_escape(line)));
                }
            }
        }
    }
    preview.push_str("</div>");

    Ok(GeneratedArtifact {
        kind: "docx".to_string(),
        filename: filename.clone(),
        title: if spec.title.is_empty() {
            filename.clone()
        } else {
            spec.title.clone()
        },
        download_url: format!("/api/generated/{}", filename),
        preview_html: preview,
    })
}

fn build_pptx(spec: &DeliverableSpec) -> Result<GeneratedArtifact> {
    let filename = safe_filename(&spec.filename, "pptx");
    let out_path = Path::new("data/generated").join(&filename);
    let json_spec = serde_json::to_string(spec)?;

    let py_script = r#"
import sys, json, zipfile
from xml.sax.saxutils import escape

spec = json.loads(sys.argv[1])
out_path = sys.argv[2]

slides = spec.get("slides", [])
if not slides:
    slides = [{"title": spec.get("title", "Презентация"), "bullets": []}]

def slide_xml(title, bullets):
    paras = []
    for b in bullets:
        paras.append(f'''<a:p><a:pPr lvl="0"/><a:r><a:rPr lang="uk-UA" sz="2000"><a:solidFill><a:srgbClr val="1E293B"/></a:solidFill></a:rPr><a:t>• {escape(str(b))}</a:t></a:r></a:p>''')
    body_paras = "".join(paras) if paras else '<a:p><a:r><a:t></a:t></a:r></a:p>'
    return f'''<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sld xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">
  <p:cSld>
    <p:spTree>
      <p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>
      <p:grpSpPr/>
      <p:sp>
        <p:nvSpPr><p:cNvPr id="2" name="Title"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr>
        <p:spPr><a:xfrm><a:off x="609600" y="457200"/><a:ext cx="10972800" cy="914400"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val="1E3A8A"/></a:solidFill></p:spPr>
        <p:txBody><a:bodyPr anchor="ctr" lIns="182880"/><a:lstStyle/><a:p><a:r><a:rPr lang="uk-UA" sz="2800" b="1"><a:solidFill><a:srgbClr val="FFFFFF"/></a:solidFill></a:rPr><a:t>{escape(str(title))}</a:t></a:r></a:p></p:txBody>
      </p:sp>
      <p:sp>
        <p:nvSpPr><p:cNvPr id="3" name="Content"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr>
        <p:spPr><a:xfrm><a:off x="609600" y="1600200"/><a:ext cx="10972800" cy="4800600"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr>
        <p:txBody><a:bodyPr wrap="square"/><a:lstStyle/>{body_paras}</p:txBody>
      </p:sp>
    </p:spTree>
  </p:cSld>
</p:sld>'''

sld_ids = "".join(f'<p:sldId id="{256+i}" r:id="rId{i+2}"/>' for i in range(len(slides)))
pres_xml = f'''<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:presentation xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">
  <p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst>
  <p:sldIdLst>{sld_ids}</p:sldIdLst>
  <p:sldSz cx="12192000" cy="6858000"/>
  <p:notesSz cx="6858000" cy="9144000"/>
</p:presentation>'''

pres_rels = ['<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster" Target="slideMasters/slideMaster1.xml"/>']
ct_overrides = ['<Override PartName="/ppt/presentation.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"/>',
                '<Override PartName="/ppt/slideMasters/slideMaster1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slideMaster+xml"/>',
                '<Override PartName="/ppt/slideLayouts/slideLayout1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml"/>']

for i in range(len(slides)):
    pres_rels.append(f'<Relationship Id="rId{i+2}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide{i+1}.xml"/>')
    ct_overrides.append(f'<Override PartName="/ppt/slides/slide{i+1}.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slide+xml"/>')

content_types = f'''<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  {"".join(ct_overrides)}
</Types>'''

root_rels = '''<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="ppt/presentation.xml"/>
</Relationships>'''

master_xml = '''<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sldMaster xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">
  <p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/></p:spTree></p:cSld>
  <p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/>
  <p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/></p:sldLayoutIdLst>
</p:sldMaster>'''

master_rels = '''<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" Target="../slideLayouts/slideLayout1.xml"/>
</Relationships>'''

layout_xml = '''<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sldLayout xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" type="blank">
  <p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/></p:spTree></p:cSld>
</p:sldLayout>'''

layout_rels = '''<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster" Target="../slideMasters/slideMaster1.xml"/>
</Relationships>'''

slide_rels = '''<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" Target="../slideLayouts/slideLayout1.xml"/>
</Relationships>'''

with zipfile.ZipFile(out_path, 'w', zipfile.ZIP_DEFLATED) as z:
    z.writestr('[Content_Types].xml', content_types)
    z.writestr('_rels/.rels', root_rels)
    z.writestr('ppt/presentation.xml', pres_xml)
    z.writestr('ppt/_rels/presentation.xml.rels', f'<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{"".join(pres_rels)}</Relationships>')
    z.writestr('ppt/slideMasters/slideMaster1.xml', master_xml)
    z.writestr('ppt/slideMasters/_rels/slideMaster1.xml.rels', master_rels)
    z.writestr('ppt/slideLayouts/slideLayout1.xml', layout_xml)
    z.writestr('ppt/slideLayouts/_rels/slideLayout1.xml.rels', layout_rels)
    for i, s in enumerate(slides):
        z.writestr(f'ppt/slides/slide{i+1}.xml', slide_xml(s.get("title", ""), s.get("bullets", [])))
        z.writestr(f'ppt/slides/_rels/slide{i+1}.xml.rels', slide_rels)
"#;

    let output = std::process::Command::new("python3")
        .arg("-c")
        .arg(py_script)
        .arg(&json_spec)
        .arg(&out_path)
        .output()?;
    if !output.status.success() {
        return Err(anyhow!(
            "PPTX gen failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }

    let mut preview = String::from("<div class='pptx-preview-grid'>");
    for (idx, s) in spec.slides.iter().enumerate() {
        preview.push_str("<div class='pptx-slide-card'>");
        preview.push_str(&format!(
            "<div class='pptx-slide-hdr'><span>{}. {}</span></div>",
            idx + 1,
            html_escape(&s.title)
        ));
        preview.push_str("<ul class='pptx-slide-bullets'>");
        for b in &s.bullets {
            preview.push_str(&format!("<li>{}</li>", html_escape(b)));
        }
        preview.push_str("</ul></div>");
    }
    preview.push_str("</div>");

    Ok(GeneratedArtifact {
        kind: "pptx".to_string(),
        filename: filename.clone(),
        title: if spec.title.is_empty() {
            filename.clone()
        } else {
            spec.title.clone()
        },
        download_url: format!("/api/generated/{}", filename),
        preview_html: preview,
    })
}

fn build_infographic(spec: &DeliverableSpec) -> Result<GeneratedArtifact> {
    let svg = spec
        .svg
        .as_ref()
        .filter(|s| s.contains("<svg") && s.contains("</svg>"))
        .ok_or_else(|| anyhow!("Missing valid SVG for infographic"))?;
    let filename = safe_filename(&spec.filename, "svg");
    let out_path = Path::new("data/generated").join(&filename);
    fs::write(&out_path, svg)?;

    Ok(GeneratedArtifact {
        kind: "infographic".to_string(),
        filename: filename.clone(),
        title: if spec.title.is_empty() {
            "Инфографика".to_string()
        } else {
            spec.title.clone()
        },
        download_url: format!("/api/generated/{}", filename),
        preview_html: format!("<div class='infographic-preview'>{}</div>", svg),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_build_docx_and_pptx() {
        let specs = vec![
            DeliverableSpec {
                kind: "docx".to_string(),
                filename: "test_physics".to_string(),
                title: "Лабораторна робота".to_string(),
                blocks: vec![
                    DocxBlock {
                        block_type: "paragraph".to_string(),
                        text: "Мета: дослідити F = m * a".to_string(),
                        headers: vec![],
                        rows: vec![],
                    },
                    DocxBlock {
                        block_type: "table".to_string(),
                        text: String::new(),
                        headers: vec!["№".to_string(), "m, кг".to_string()],
                        rows: vec![vec!["1".to_string(), "0.5".to_string()]],
                    },
                ],
                slides: vec![],
                svg: None,
            },
            DeliverableSpec {
                kind: "pptx".to_string(),
                filename: "test_pres".to_string(),
                title: "Інформатика".to_string(),
                blocks: vec![],
                slides: vec![PptxSlide {
                    title: "Слайд 1".to_string(),
                    bullets: vec!["Пункт 1".to_string(), "Пункт 2".to_string()],
                }],
                svg: None,
            },
        ];

        let arts = build_artifacts(&specs);
        assert_eq!(arts.len(), 2);
        assert!(arts[0].preview_html.contains("docx-table"));
        assert!(arts[1].preview_html.contains("pptx-slide-card"));
        for a in &arts {
            let p = Path::new("data/generated").join(&a.filename);
            assert!(p.exists());
            let _ = fs::remove_file(p);
        }
    }
}
