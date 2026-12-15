use crate::config::GoogleConfig;
use crate::db::{Assignment, Course, Database, MaterialItem};
use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, Duration, Utc};
use regex::Regex;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::path::Path;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use url::Url;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredTokens {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_at: DateTime<Utc>,
}

pub struct GoogleClient {
    http: Client,
    cfg: GoogleConfig,
}

impl GoogleClient {
    pub fn new(cfg: GoogleConfig) -> Self {
        Self {
            http: Client::builder()
                .timeout(std::time::Duration::from_secs(20))
                .build()
                .unwrap_or_else(|_| Client::new()),
            cfg,
        }
    }

    pub fn is_configured(&self) -> bool {
        !self.cfg.client_id.trim().is_empty() && !self.cfg.client_secret.trim().is_empty()
    }

    pub fn has_tokens(&self) -> bool {
        Path::new(&self.cfg.tokens_path).exists()
            || std::env::var("GOOGLE_REFRESH_TOKEN")
                .map(|v| !v.trim().is_empty())
                .unwrap_or(false)
    }

    pub fn redirect_uri(&self) -> String {
        format!("http://127.0.0.1:{}/oauth2callback", self.cfg.redirect_port)
    }

    pub fn build_auth_url_with_redirect(&self, redirect_uri: &str) -> Result<String> {
        if !self.is_configured() {
            return Err(anyhow!(
                "Google client_id и client_secret не настроены в Настройках"
            ));
        }
        let scopes = [
            "https://www.googleapis.com/auth/classroom.courses.readonly",
            "https://www.googleapis.com/auth/classroom.coursework.me.readonly",
            "https://www.googleapis.com/auth/classroom.student-submissions.me.readonly",
            "https://www.googleapis.com/auth/drive.readonly",
        ]
        .join(" ");

        let mut url = Url::parse("https://accounts.google.com/o/oauth2/v2/auth")?;
        url.query_pairs_mut()
            .append_pair("client_id", self.cfg.client_id.trim())
            .append_pair("redirect_uri", redirect_uri)
            .append_pair("response_type", "code")
            .append_pair("scope", &scopes)
            .append_pair("access_type", "offline")
            .append_pair("prompt", "consent");
        Ok(url.to_string())
    }

    pub fn build_auth_url(&self) -> Result<String> {
        self.build_auth_url_with_redirect(&self.redirect_uri())
    }

    pub async fn run_oauth_flow(&self) -> Result<StoredTokens> {
        let auth_url = self.build_auth_url()?;
        let addr = format!("127.0.0.1:{}", self.cfg.redirect_port);
        let listener = TcpListener::bind(&addr)
            .await
            .with_context(|| format!("Не удалось открыть порт {} для OAuth2", addr))?;

        let _ = open::that(&auth_url);

        let (mut socket, _) = tokio::time::timeout(
            std::time::Duration::from_secs(180),
            listener.accept(),
        )
        .await
        .map_err(|_| anyhow!("Время ожидания авторизации Google истекло (180 сек)"))??;

        let mut buf = [0u8; 4096];
        let n = socket.read(&mut buf).await?;
        let req_str = String::from_utf8_lossy(&buf[..n]);
        let first_line = req_str.lines().next().unwrap_or("");
        let path_part = first_line.split_whitespace().nth(1).unwrap_or("/");
        let full_url = format!("http://127.0.0.1{}", path_part);
        let parsed = Url::parse(&full_url)?;

        let mut code_opt = None;
        let mut err_opt = None;
        for (k, v) in parsed.query_pairs() {
            if k == "code" {
                code_opt = Some(v.to_string());
            } else if k == "error" {
                err_opt = Some(v.to_string());
            }
        }

        let html = if code_opt.is_some() {
            "<html><body style='font-family:sans-serif;text-align:center;padding:40px;'><h2>Авторизация успешна!</h2><p>Можете закрыть эту вкладку и вернуться в Classroom Helper.</p></body></html>"
        } else {
            "<html><body style='font-family:sans-serif;text-align:center;padding:40px;'><h2>Ошибка авторизации</h2><p>Проверьте настройки OAuth2.</p></body></html>"
        };
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\r\n{}",
            html.len(),
            html
        );
        let _ = socket.write_all(response.as_bytes()).await;

        if let Some(err) = err_opt {
            return Err(anyhow!("Google OAuth вернул ошибку: {}", err));
        }
        let code = code_opt.ok_or_else(|| anyhow!("Код авторизации не получен"))?;

        let tokens = self.exchange_code(&code).await?;
        self.save_tokens(&tokens)?;
        Ok(tokens)
    }

    pub async fn complete_oauth_code(&self, code: &str, redirect_uri: &str) -> Result<StoredTokens> {
        let tokens = self.exchange_code_with_redirect(code, redirect_uri).await?;
        self.save_tokens(&tokens)?;
        Ok(tokens)
    }

    async fn exchange_code(&self, code: &str) -> Result<StoredTokens> {
        self.exchange_code_with_redirect(code, &self.redirect_uri()).await
    }

    async fn exchange_code_with_redirect(&self, code: &str, redirect_uri: &str) -> Result<StoredTokens> {
        #[derive(Deserialize)]
        struct TokenResp {
            access_token: String,
            refresh_token: Option<String>,
            expires_in: i64,
        }

        let resp = self
            .http
            .post("https://oauth2.googleapis.com/token")
            .form(&[
                ("code", code),
                ("client_id", self.cfg.client_id.trim()),
                ("client_secret", self.cfg.client_secret.trim()),
                ("redirect_uri", redirect_uri),
                ("grant_type", "authorization_code"),
            ])
            .send()
            .await?;

        if !resp.status().is_success() {
            let txt = resp.text().await.unwrap_or_default();
            return Err(anyhow!("Ошибка обмена кода на токен: {}", txt));
        }

        let tr: TokenResp = resp.json().await?;
        Ok(StoredTokens {
            access_token: tr.access_token,
            refresh_token: tr.refresh_token,
            expires_at: Utc::now() + Duration::seconds(tr.expires_in - 60),
        })
    }

    async fn refresh_access_token(&self, refresh_token: &str) -> Result<StoredTokens> {
        #[derive(Deserialize)]
        struct RefreshResp {
            access_token: String,
            expires_in: i64,
        }

        let resp = self
            .http
            .post("https://oauth2.googleapis.com/token")
            .form(&[
                ("refresh_token", refresh_token),
                ("client_id", self.cfg.client_id.trim()),
                ("client_secret", self.cfg.client_secret.trim()),
                ("grant_type", "refresh_token"),
            ])
            .send()
            .await?;

        if !resp.status().is_success() {
            let txt = resp.text().await.unwrap_or_default();
            return Err(anyhow!("Не удалось обновить токен: {}", txt));
        }

        let rr: RefreshResp = resp.json().await?;
        Ok(StoredTokens {
            access_token: rr.access_token,
            refresh_token: Some(refresh_token.to_string()),
            expires_at: Utc::now() + Duration::seconds(rr.expires_in - 60),
        })
    }

    fn save_tokens(&self, tokens: &StoredTokens) -> Result<()> {
        if let Some(parent) = Path::new(&self.cfg.tokens_path).parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        fs::write(&self.cfg.tokens_path, serde_json::to_string_pretty(tokens)?)?;
        Ok(())
    }

    pub async fn get_valid_access_token(&self) -> Result<String> {
        if !Path::new(&self.cfg.tokens_path).exists() {
            if let Ok(rt) = std::env::var("GOOGLE_REFRESH_TOKEN") {
                if !rt.trim().is_empty() {
                    let new_tokens = self.refresh_access_token(rt.trim()).await?;
                    self.save_tokens(&new_tokens)?;
                    return Ok(new_tokens.access_token);
                }
            }
        }
        let raw = fs::read_to_string(&self.cfg.tokens_path)
            .context("Токены Google не найдены. Сначала нажмите 'Войти в Google'")?;
        let tokens: StoredTokens = serde_json::from_str(&raw)?;
        if Utc::now() < tokens.expires_at {
            return Ok(tokens.access_token);
        }
        let refresh = tokens
            .refresh_token
            .ok_or_else(|| anyhow!("Токен истёк и нет refresh_token. Войдите заново."))?;
        let new_tokens = self.refresh_access_token(&refresh).await?;
        self.save_tokens(&new_tokens)?;
        Ok(new_tokens.access_token)
    }

    pub async fn sync_classroom(&self, db: &Database) -> Result<(usize, usize)> {
        let token = self.get_valid_access_token().await?;
        let courses_resp: Value = self
            .http
            .get("https://classroom.googleapis.com/v1/courses")
            .query(&[("courseStates", "ACTIVE"), ("pageSize", "50")])
            .bearer_auth(&token)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;

        let courses_arr = courses_resp["courses"]
            .as_array()
            .cloned()
            .unwrap_or_default();

        let mut synced_courses = 0usize;
        let mut synced_assignments = 0usize;

        for c in courses_arr {
            let cid = c["id"].as_str().unwrap_or_default().to_string();
            let cname = c["name"].as_str().unwrap_or("Без названия").to_string();
            let section = c["section"].as_str().unwrap_or("").to_string();
            let link = c["alternateLink"].as_str().unwrap_or("").to_string();
            if cid.is_empty() {
                continue;
            }
            let lower_cname = cname.to_lowercase();
            let is_old_grade = (lower_cname.starts_with("9-")
                || lower_cname.starts_with("9 ")
                || lower_cname.starts_with("10-")
                || lower_cname.starts_with("10 "))
                && !lower_cname.contains("11");
            if is_old_grade {
                continue;
            }
            db.upsert_course(&Course {
                id: cid.clone(),
                name: cname.clone(),
                section,
                alternate_link: link,
                synced_at: Utc::now().to_rfc3339(),
            })?;
            synced_courses += 1;

            let cw_url = format!(
                "https://classroom.googleapis.com/v1/courses/{}/courseWork",
                cid
            );
            let cw_resp = self
                .http
                .get(&cw_url)
                .query(&[("pageSize", "8"), ("orderBy", "updateTime desc")])
                .bearer_auth(&token)
                .send()
                .await?;

            if !cw_resp.status().is_success() {
                continue;
            }
            let cw_json: Value = cw_resp.json().await?;
            let works = cw_json["courseWork"].as_array().cloned().unwrap_or_default();

            let sub_map = self
                .fetch_course_submissions(&token, &cid)
                .await
                .unwrap_or_default();

            for w in works {
                let wid = w["id"].as_str().unwrap_or_default().to_string();
                if wid.is_empty() {
                    continue;
                }
                let title = w["title"].as_str().unwrap_or("Задание").to_string();
                let description = w["description"].as_str().unwrap_or("").to_string();
                let alt_link = w["alternateLink"].as_str().unwrap_or("").to_string();
                let due_date = parse_due_date(&w["dueDate"]);

                let submission_state = sub_map
                    .get(&wid)
                    .cloned()
                    .unwrap_or_else(|| "NEW".to_string());

                let existing = db.get_assignment(&wid)?;
                let is_turned_in = submission_state == "TURNED_IN" || submission_state == "RETURNED";
                let mut materials = Vec::new();
                if let Some(mats) = w["materials"].as_array() {
                    for m in mats {
                        // Reuse already-extracted material if present and non-empty
                        let reused = existing.as_ref().and_then(|ex| {
                            let fid = m.get("driveFile")
                                .and_then(|v| v.get("driveFile"))
                                .and_then(|df| df["id"].as_str());
                            let link_url = m.get("link").and_then(|l| l["url"].as_str())
                                .or_else(|| m.get("form").and_then(|f| f["formUrl"].as_str()));
                            ex.materials.iter().find(|em| {
                                let same_id = fid.is_some() && em.file_id.as_deref() == fid;
                                let same_url = link_url.is_some() && em.url == link_url.unwrap();
                                (same_id || same_url)
                                    && (em.extracted_text.as_ref().is_some_and(|t| !t.trim().is_empty())
                                        || em.local_path.as_ref().is_some_and(|p| Path::new(p).exists()))
                            }).cloned()
                        });

                        if let Some(item) = reused {
                            materials.push(item);
                        } else if is_turned_in {
                            // Skip downloading Drive files/forms for already turned-in assignments
                            if let Some(df) = m.get("driveFile").and_then(|v| v.get("driveFile")) {
                                if let Some(fid) = df["id"].as_str() {
                                    materials.push(MaterialItem {
                                        kind: "drive_file".to_string(),
                                        title: df["title"].as_str().unwrap_or("Файл Drive").to_string(),
                                        url: df["alternateLink"].as_str().unwrap_or("").to_string(),
                                        mime_type: None,
                                        file_id: Some(fid.to_string()),
                                        local_path: None,
                                        extracted_text: None,
                                    });
                                }
                            }
                        } else if let Some(item) = self.extract_material(&token, m).await {
                            materials.push(item);
                        }
                    }
                }

                let assignment = Assignment {
                    id: wid,
                    course_id: cid.clone(),
                    course_name: cname.clone(),
                    title,
                    description,
                    due_date,
                    alternate_link: alt_link,
                    materials,
                    manual_context: existing
                        .as_ref()
                        .map(|e| e.manual_context.clone())
                        .unwrap_or_default(),
                    textbook_context: existing
                        .as_ref()
                        .map(|e| e.textbook_context.clone())
                        .unwrap_or_default(),
                    submission_state,
                    copied_to_notebook: existing
                        .as_ref()
                        .map(|e| e.copied_to_notebook)
                        .unwrap_or(false),
                    has_solution: existing.as_ref().map(|e| e.has_solution).unwrap_or(false),
                    updated_at: Utc::now().to_rfc3339(),
                };
                db.upsert_assignment(&assignment)?;
                synced_assignments += 1;
            }
        }

        Ok((synced_courses, synced_assignments))
    }

    pub async fn hydrate_materials(&self, materials: &mut [MaterialItem]) -> bool {
        let mut changed = false;
        let mut token_opt: Option<String> = None;

        for m in materials.iter_mut() {
            let needs_extract = m
                .extracted_text
                .as_ref()
                .map(|t| t.trim().is_empty())
                .unwrap_or(true);
            let has_local = m
                .local_path
                .as_ref()
                .map(|p| Path::new(p).exists())
                .unwrap_or(false);

            if !needs_extract && (has_local || m.kind != "drive_file") {
                continue;
            }

            // If already downloaded locally (e.g. .pptx/.pdf/.docx), extract text directly
            if has_local {
                if let Some(lp) = &m.local_path {
                    let lower = lp.to_lowercase();
                    let extracted = if lower.ends_with(".pptx") {
                        extract_pptx_text(lp).ok()
                    } else if lower.ends_with(".docx") {
                        extract_docx_text(lp).ok()
                    } else if lower.ends_with(".pdf") {
                        extract_pdf_text_pdftotext(lp).ok()
                    } else {
                        None
                    };
                    if let Some(txt) = extracted {
                        if !txt.trim().is_empty() {
                            m.extracted_text = Some(txt);
                            changed = true;
                            continue;
                        }
                    }
                }
            }

            // Otherwise, download/export from Google Drive if file_id is present
            if m.kind == "drive_file" {
                if let Some(fid) = &m.file_id {
                    if token_opt.is_none() {
                        token_opt = self.get_valid_access_token().await.ok();
                    }
                    if let Some(token) = &token_opt {
                        let (mime, local_path, extracted_text) =
                            self.download_or_export_drive_file(token, fid, &m.title).await;
                        if mime.is_some() {
                            m.mime_type = mime;
                        }
                        if local_path.is_some() {
                            m.local_path = local_path;
                        }
                        if extracted_text.is_some() {
                            m.extracted_text = extracted_text;
                        }
                        changed = true;
                    }
                }
            }
        }
        changed
    }

    async fn fetch_course_submissions(
        &self,
        token: &str,
        course_id: &str,
    ) -> Result<std::collections::HashMap<String, String>> {
        let url = format!(
            "https://classroom.googleapis.com/v1/courses/{}/courseWork/-/studentSubmissions",
            course_id
        );
        let resp: Value = self
            .http
            .get(&url)
            .query(&[("userId", "me"), ("pageSize", "100")])
            .bearer_auth(token)
            .send()
            .await?
            .json()
            .await?;
        let mut map = std::collections::HashMap::new();
        if let Some(arr) = resp["studentSubmissions"].as_array() {
            for s in arr {
                if let (Some(wid), Some(st)) =
                    (s["courseWorkId"].as_str(), s["state"].as_str())
                {
                    map.insert(wid.to_string(), st.to_string());
                }
            }
        }
        Ok(map)
    }

    async fn extract_material(&self, token: &str, m: &Value) -> Option<MaterialItem> {
        if let Some(df) = m.get("driveFile").and_then(|v| v.get("driveFile")) {
            let file_id = df["id"].as_str()?.to_string();
            let title = df["title"].as_str().unwrap_or("Файл Drive").to_string();
            let url = df["alternateLink"].as_str().unwrap_or("").to_string();

            let (mime_type, local_path, extracted_text) =
                self.download_or_export_drive_file(token, &file_id, &title).await;

            return Some(MaterialItem {
                kind: "drive_file".to_string(),
                title,
                url,
                mime_type,
                file_id: Some(file_id),
                local_path,
                extracted_text,
            });
        }

        if let Some(form) = m.get("form") {
            let url = form["formUrl"].as_str().unwrap_or("").to_string();
            let title = form["title"].as_str().unwrap_or("Google Форма").to_string();
            let extracted_text = fetch_and_parse_google_form(&self.http, &url).await.ok();
            return Some(MaterialItem {
                kind: "form".to_string(),
                title,
                url,
                mime_type: None,
                file_id: None,
                local_path: None,
                extracted_text,
            });
        }

        if let Some(link) = m.get("link") {
            let url = link["url"].as_str().unwrap_or("").to_string();
            let title = link["title"].as_str().unwrap_or(&url).to_string();
            let is_form = url.contains("docs.google.com/forms") || url.contains("forms.gle");
            let extracted_text = if is_form {
                fetch_and_parse_google_form(&self.http, &url).await.ok()
            } else {
                None
            };
            return Some(MaterialItem {
                kind: if is_form { "form" } else { "link" }.to_string(),
                title,
                url,
                mime_type: None,
                file_id: None,
                local_path: None,
                extracted_text,
            });
        }

        if let Some(yt) = m.get("youtubeVideo") {
            let url = yt["alternateLink"].as_str().unwrap_or("").to_string();
            let title = yt["title"].as_str().unwrap_or("YouTube видео").to_string();
            return Some(MaterialItem {
                kind: "youtube".to_string(),
                title,
                url,
                mime_type: None,
                file_id: None,
                local_path: None,
                extracted_text: None,
            });
        }

        None
    }

    async fn download_or_export_drive_file(
        &self,
        token: &str,
        file_id: &str,
        title: &str,
    ) -> (Option<String>, Option<String>, Option<String>) {
        let meta_url = format!(
            "https://www.googleapis.com/drive/v3/files/{}?fields=id,name,mimeType",
            file_id
        );
        let meta_resp = match self.http.get(&meta_url).bearer_auth(token).send().await {
            Ok(r) if r.status().is_success() => r.json::<Value>().await.ok(),
            _ => None,
        };

        let mime = meta_resp
            .as_ref()
            .and_then(|v| v["mimeType"].as_str())
            .map(|s| s.to_string());
        let name_lower = meta_resp
            .as_ref()
            .and_then(|v| v["name"].as_str())
            .unwrap_or(title)
            .to_lowercase();

        let mime_str = mime.as_deref().unwrap_or("");
        if mime_str == "application/vnd.google-apps.presentation"
            || mime_str == "application/vnd.google-apps.document"
        {
            let export_url = format!(
                "https://www.googleapis.com/drive/v3/files/{}/export?mimeType=text/plain",
                file_id
            );
            if let Ok(r) = self.http.get(&export_url).bearer_auth(token).send().await {
                if r.status().is_success() {
                    if let Ok(txt) = r.text().await {
                        return (mime, None, Some(txt));
                    }
                }
            }
        } else if mime_str == "application/pdf" || name_lower.ends_with(".pdf") {
            if let Some(path) = self.download_drive_media(token, file_id, "pdf").await {
                let extracted = extract_pdf_text_pdftotext(&path).ok();
                return (mime, Some(path), extracted);
            }
        } else if mime_str == "application/vnd.openxmlformats-officedocument.presentationml.presentation"
            || name_lower.ends_with(".pptx")
        {
            if let Some(path) = self.download_drive_media(token, file_id, "pptx").await {
                let extracted = extract_pptx_text(&path).ok();
                return (mime, Some(path), extracted);
            }
        } else if mime_str == "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
            || name_lower.ends_with(".docx")
        {
            if let Some(path) = self.download_drive_media(token, file_id, "docx").await {
                let extracted = extract_docx_text(&path).ok();
                return (mime, Some(path), extracted);
            }
        } else if mime_str.starts_with("image/") {
            let ext = match mime_str {
                "image/png" => "png",
                "image/webp" => "webp",
                _ => "jpg",
            };
            if let Some(path) = self.download_drive_media(token, file_id, ext).await {
                return (mime, Some(path), None);
            }
        }

        (mime, None, None)
    }

    async fn download_drive_media(&self, token: &str, file_id: &str, ext: &str) -> Option<String> {
        let dl_url = format!(
            "https://www.googleapis.com/drive/v3/files/{}?alt=media",
            file_id
        );
        let r = self.http.get(&dl_url).bearer_auth(token).send().await.ok()?;
        if !r.status().is_success() {
            return None;
        }
        let bytes = r.bytes().await.ok()?;
        let path = format!("data/attachments/{}.{}", file_id, ext);
        fs::write(&path, &bytes).ok()?;
        Some(path)
    }
}

fn parse_due_date(v: &Value) -> Option<String> {
    let year = v["year"].as_i64()?;
    let month = v["month"].as_i64()?;
    let day = v["day"].as_i64()?;
    Some(format!("{:04}-{:02}-{:02}", year, month, day))
}

pub fn extract_pdf_text_pdftotext(path: &str) -> Result<String> {
    let output = std::process::Command::new("pdftotext")
        .arg("-layout")
        .arg(path)
        .arg("-")
        .output()
        .context("Не удалось запустить pdftotext")?;
    if !output.status.success() {
        return Err(anyhow!("pdftotext завершился с ошибкой"));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

pub fn extract_pptx_text(path: &str) -> Result<String> {
    let py_script = r#"
import sys, re, zipfile, xml.etree.ElementTree as ET
path = sys.argv[1]
out = []
with zipfile.ZipFile(path, 'r') as z:
    slides = [n for n in z.namelist() if re.match(r'^ppt/slides/slide\d+\.xml$', n)]
    slides.sort(key=lambda n: int(re.search(r'(\d+)\.xml$', n).group(1)))
    for s in slides:
        num = re.search(r'(\d+)\.xml$', s).group(1)
        root = ET.fromstring(z.read(s))
        texts = [el.text for el in root.iter() if el.tag.endswith('}t') and el.text]
        if texts:
            out.append(f"--- Слайд {num} ---\n" + " ".join(texts))
print("\n\n".join(out))
"#;
    let output = std::process::Command::new("python3")
        .arg("-c")
        .arg(py_script)
        .arg(path)
        .output()
        .context("Не удалось запустить python3 для чтения pptx")?;
    if !output.status.success() {
        return Err(anyhow!("Не удалось извлечь текст из pptx"));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

pub fn extract_docx_text(path: &str) -> Result<String> {
    let py_script = r#"
import sys, zipfile, xml.etree.ElementTree as ET
path = sys.argv[1]
def para_text(p):
    return "".join(el.text for el in p.iter() if el.tag.endswith('}t') and el.text).strip()

with zipfile.ZipFile(path, 'r') as z:
    if 'word/document.xml' not in z.namelist():
        sys.exit(1)
    root = ET.fromstring(z.read('word/document.xml'))
    body = next((el for el in root if el.tag.endswith('}body')), root)
    out = []
    for child in body:
        if child.tag.endswith('}p'):
            t = para_text(child)
            if t:
                out.append(t)
        elif child.tag.endswith('}tbl'):
            rows = []
            for tr in child:
                if tr.tag.endswith('}tr'):
                    cells = []
                    for tc in tr:
                        if tc.tag.endswith('}tc'):
                            cell_lines = [para_text(p) for p in tc if p.tag.endswith('}p')]
                            cells.append(" ".join([c for c in cell_lines if c]))
                    if cells:
                        rows.append("| " + " | ".join(cells) + " |")
            if rows:
                out.append("\n[ТАБЛИЦА]\n" + "\n".join(rows) + "\n[/ТАБЛИЦА]")
print("\n".join(out))
"#;
    let output = std::process::Command::new("python3")
        .arg("-c")
        .arg(py_script)
        .arg(path)
        .output()
        .context("Не удалось запустить python3 для чтения docx")?;
    if !output.status.success() {
        return Err(anyhow!("Не удалось извлечь текст из docx"));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Parses public Google Forms HTML (`FB_PUBLIC_LOAD_DATA_`) to extract questions and options.
pub async fn fetch_and_parse_google_form(http: &Client, url: &str) -> Result<String> {
    let html = http
        .get(url)
        .header("User-Agent", "Mozilla/5.0")
        .send()
        .await?
        .text()
        .await?;

    let re = Regex::new(r"var FB_PUBLIC_LOAD_DATA_\s*=\s*(\[[\s\S]*?\]);\s*</script>")?;
    let caps = re
        .captures(&html)
        .ok_or_else(|| anyhow!("Форма закрыта для просмотра без входа или формат не распознан"))?;
    let json_str = caps.get(1).map(|m| m.as_str()).unwrap_or("[]");
    let data: Value = serde_json::from_str(json_str)?;

    let form_title = data
        .get(1)
        .and_then(|v| v.get(8))
        .and_then(|v| v.as_str())
        .unwrap_or("Тест Google Forms");

    let items = data
        .get(1)
        .and_then(|v| v.get(1))
        .and_then(|v| v.as_array())
        .ok_or_else(|| anyhow!("Не найдены вопросы в Google Forms"))?;

    let mut out = format!("=== Google Form: {} ===\n", form_title);
    let mut q_num = 1usize;

    for item in items {
        let title = item.get(1).and_then(|v| v.as_str()).unwrap_or("").trim();
        if title.is_empty() {
            continue;
        }
        out.push_str(&format!("\nВопрос {}: {}\n", q_num, title));
        q_num += 1;

        if let Some(sub_items) = item.get(4).and_then(|v| v.as_array()) {
            for sub in sub_items {
                if let Some(choices) = sub.get(1).and_then(|v| v.as_array()) {
                    for choice in choices {
                        if let Some(opt_text) = choice.get(0).and_then(|v| v.as_str()) {
                            if !opt_text.trim().is_empty() {
                                out.push_str(&format!("  - {}\n", opt_text.trim()));
                            }
                        }
                    }
                }
            }
        }
    }

    Ok(out)
}
