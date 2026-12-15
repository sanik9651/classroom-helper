use crate::config::TextbooksConfig;
use crate::db::Database;
use crate::google::extract_pdf_text_pdftotext;
use anyhow::Result;
use regex::Regex;
use serde::Serialize;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Serialize)]
pub struct TextbookInfo {
    pub filename: String,
    pub indexed: bool,
    pub size_mb: f64,
}

pub fn list_textbooks(cfg: &TextbooksConfig, db: &Database) -> Result<Vec<TextbookInfo>> {
    let dir = Path::new(&cfg.directory);
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) == Some("pdf") {
            let filename = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            let size_mb = entry.metadata()?.len() as f64 / (1024.0 * 1024.0);
            let indexed = db.is_textbook_indexed(&filename).unwrap_or(false);
            out.push(TextbookInfo {
                filename,
                indexed,
                size_mb,
            });
        }
    }
    out.sort_by(|a, b| a.filename.cmp(&b.filename));
    Ok(out)
}

pub fn index_all_textbooks(cfg: &TextbooksConfig, db: &Database) -> Result<usize> {
    let dir = Path::new(&cfg.directory);
    if !dir.exists() {
        return Ok(0);
    }
    let mut count = 0usize;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) == Some("pdf") {
            let filename = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            if db.is_textbook_indexed(&filename)? {
                continue;
            }
            if let Ok(full_text) = extract_pdf_text_pdftotext(&path.to_string_lossy()) {
                let pages: Vec<(usize, String)> = full_text
                    .split('\x0c')
                    .enumerate()
                    .map(|(idx, txt)| (idx + 1, txt.to_string()))
                    .filter(|(_, txt)| !txt.trim().is_empty())
                    .collect();
                if !pages.is_empty() {
                    db.replace_textbook_pages(&filename, &pages)?;
                    count += 1;
                }
            }
        }
    }
    Ok(count)
}

#[allow(dead_code)]
pub fn reindex_textbook(cfg: &TextbooksConfig, db: &Database, filename: &str) -> Result<usize> {
    let path = Path::new(&cfg.directory).join(filename);
    let full_text = extract_pdf_text_pdftotext(&path.to_string_lossy())?;
    let pages: Vec<(usize, String)> = full_text
        .split('\x0c')
        .enumerate()
        .map(|(idx, txt)| (idx + 1, txt.to_string()))
        .filter(|(_, txt)| !txt.trim().is_empty())
        .collect();
    let count = pages.len();
    db.replace_textbook_pages(filename, &pages)?;
    Ok(count)
}

pub fn find_matching_textbooks(
    cfg: &TextbooksConfig,
    course_name: &str,
    assignment_text: &str,
) -> Vec<String> {
    let lower_course = course_name.to_lowercase();
    let lower_text = assignment_text.to_lowercase();
    let mut matched = Vec::new();

    for (kw, pdf_name) in &cfg.subject_map {
        if lower_course.contains(&kw.to_lowercase()) {
            let p = Path::new(&cfg.directory).join(pdf_name);
            if p.exists() && !matched.contains(pdf_name) {
                matched.push(pdf_name.clone());
            }
        }
    }

    // In 11th grade Ukrainian Classroom, the course is often named simply "Математика"
    if lower_course.contains("математика") {
        let is_geom = [
            "геометр", "стереометр", "призм", "пірамід", "конус", "циліндр",
            "куля", "сфер", "многогран", "тіла обертання", "переріз", "вектор",
            "координат", "об'єм", "площа поверхн", "апофем", "твірн",
        ]
        .iter()
        .any(|k| lower_text.contains(k));

        let is_alg = [
            "алгебр", "функц", "похідн", "інтеграл", "первісн", "ймовірн",
            "комбінатор", "логарифм", "показников", "рівнян", "нерівн",
            "послідовн", "тригонометр",
        ]
        .iter()
        .any(|k| lower_text.contains(k));

        let candidates = if is_geom && !is_alg {
            vec!["geometriya_11.pdf", "algebra_11.pdf"]
        } else if is_alg && !is_geom {
            vec!["algebra_11.pdf", "geometriya_11.pdf"]
        } else {
            vec!["algebra_11.pdf", "geometriya_11.pdf"]
        };

        for pdf_name in candidates {
            let p = Path::new(&cfg.directory).join(pdf_name);
            if p.exists() && !matched.iter().any(|m| m == pdf_name) {
                matched.push(pdf_name.to_string());
            }
        }
    }

    matched
}

pub fn extract_exercise_terms(text: &str) -> Vec<String> {
    let mut terms = Vec::new();
    // Match exercise numbers after №, номер, впр., завд. (NOT стр./с./§ which are page/section numbers)
    let re = Regex::new(r"(?i)(?:№|номер|впр\.?|завд\.?)\s*(\d+(?:\.\d+)?)").unwrap();
    for cap in re.captures_iter(text) {
        if let Some(m) = cap.get(1) {
            let num = m.as_str().to_string();
            terms.push(format!("{}.", num));
            terms.push(num);
        }
    }
    // Also catch comma-separated numbers right after № / номери / вправи, e.g. "№ 145, 148, 150"
    let re_list = Regex::new(r"(?i)(?:№|номера|номери|вправи)\s*([\d\.,\s;№]+)").unwrap();
    for cap in re_list.captures_iter(text) {
        if let Some(m) = cap.get(1) {
            for part in m.as_str().split(|c: char| c == ',' || c == ';' || c == '№' || c.is_whitespace()) {
                let p = part.trim().trim_end_matches('.');
                if !p.is_empty() && p.chars().all(|c| c.is_ascii_digit() || c == '.') {
                    terms.push(format!("{}.", p));
                    terms.push(p.to_string());
                }
            }
        }
    }
    // Also catch standalone dotted exercise numbers like 16.2, 16.11, 25.38
    let re_dotted = Regex::new(r"\b(\d{1,2}\.\d{1,3})\b").unwrap();
    for cap in re_dotted.captures_iter(text) {
        if let Some(m) = cap.get(1) {
            let num = m.as_str().to_string();
            terms.push(format!("{}.", num));
            terms.push(num);
        }
    }
    terms.sort();
    terms.dedup();
    terms
}

pub fn apply_paragraph_offset(terms: &[String], offset: i32) -> Vec<String> {
    if offset == 0 {
        return terms.to_vec();
    }
    let mut shifted = Vec::new();
    for t in terms {
        let clean = t.trim_start_matches("№ ").trim_end_matches('.');
        if let Some((chap_str, rest)) = clean.split_once('.') {
            if let Ok(chap) = chap_str.parse::<i32>() {
                let new_chap = chap + offset;
                if new_chap > 0 {
                    let new_num = format!("{}.{}", new_chap, rest);
                    shifted.push(format!("{}.", new_num));
                    shifted.push(new_num);
                    continue;
                }
            }
        }
        shifted.push(t.clone());
    }
    shifted.sort();
    shifted.dedup();
    shifted
}

pub fn lookup_textbook_snippets(
    cfg: &TextbooksConfig,
    db: &Database,
    course_name: &str,
    assignment_text: &str,
) -> Result<String> {
    let pdfs = find_matching_textbooks(cfg, course_name, assignment_text);
    if pdfs.is_empty() {
        return Ok(String::new());
    }
    let raw_terms = extract_exercise_terms(assignment_text);
    if raw_terms.is_empty() {
        return Ok(String::new());
    }

    let mut out = String::new();
    for pdf_name in pdfs {
        let offset = cfg.paragraph_offsets.get(&pdf_name).copied().unwrap_or(0);
        let terms = apply_paragraph_offset(&raw_terms, offset);
        let pages = db.search_textbook_pages(&pdf_name, &terms, 5)?;
        if pages.is_empty() {
            continue;
        }
        out.push_str(&format!("=== Фрагменты из учебника {} ===\n", pdf_name));
        if offset != 0 {
            out.push_str(&format!(
                "(ВАЖНО: в этом электронном учебнике нумерация тем сдвинута на {:+}. Например, № 15.2 в задании учителя соответствует № {} в PDF — решай именно задачи со сдвигом {:+}!)\n",
                offset,
                15 + offset,
                offset
            ));
        }
        for (page_num, content) in pages {
            let trimmed: String = content.chars().take(3500).collect();
            out.push_str(&format!("\n--- Страница PDF {} ---\n{}\n", page_num, trimmed));
        }
        // If first prioritized textbook already matched strongly, don't mix in the second one
        if out.len() > 200 {
            break;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_exercise_terms() {
        let terms = extract_exercise_terms("Зробити §12, №16.2, №16.4, №16.11, впр. 145");
        assert!(terms.contains(&"16.2".to_string()));
        assert!(terms.contains(&"16.4".to_string()));
        assert!(terms.contains(&"16.11".to_string()));
        assert!(terms.contains(&"145".to_string()));
        assert!(!terms.contains(&"12".to_string()));
    }

    #[test]
    fn test_apply_paragraph_offset() {
        let terms = extract_exercise_terms("№ 15.2, 15.4");
        let shifted = apply_paragraph_offset(&terms, 1);
        assert!(shifted.contains(&"16.2".to_string()));
        assert!(shifted.contains(&"16.4".to_string()));
    }
}

