use crate::config::{AiConfig, StudentConfig};
use crate::db::{Assignment, ChatMessage, GeneratedArtifact, Solution, SolvedTask};
use crate::docgen::{build_artifacts, DeliverableSpec};
use anyhow::{anyhow, Result};
use base64::Engine;
use chrono::Utc;
use reqwest::Client;
use serde::Deserialize;
use serde_json::{json, Value};
use std::fs;
use std::path::Path;

pub struct ChatOutcome {
    pub reply: String,
    pub updated_solution: Option<Solution>,
}

pub struct Solver {
    http: Client,
}

impl Solver {
    pub fn new() -> Self {
        Self {
            http: Client::builder()
                .timeout(std::time::Duration::from_secs(120))
                .build()
                .unwrap_or_else(|_| Client::new()),
        }
    }

    async fn call_provider(
        &self,
        ai_cfg: &AiConfig,
        system_prompt: &str,
        user_prompt: &str,
        assignment: &Assignment,
        images: &[(String, String)],
    ) -> Result<String> {
        if ai_cfg.provider != "agy" && ai_cfg.api_key.trim().is_empty() {
            return Err(anyhow!(
                "API-ключ нейросети не задан. Откройте Настройки и укажите ключ или выберите провайдер agy."
            ));
        }

        let primary_res = match ai_cfg.provider.as_str() {
            "agy" => {
                self.call_agy(ai_cfg, system_prompt, user_prompt, assignment)
                    .await
            }
            "openai_compatible" => {
                self.call_openai_compatible(ai_cfg, system_prompt, user_prompt, images)
                    .await
            }
            _ => {
                self.call_gemini(ai_cfg, system_prompt, user_prompt, images)
                    .await
            }
        };

        if primary_res.is_ok() || ai_cfg.backup_api_key.trim().is_empty() {
            return primary_res;
        }

        // Failover to backup OpenAI-compatible provider (e.g. OpenRouter)
        let backup_cfg = AiConfig {
            provider: "openai_compatible".to_string(),
            api_key: ai_cfg.backup_api_key.clone(),
            model: ai_cfg.backup_model.clone(),
            openai_base_url: ai_cfg.backup_base_url.clone(),
            auto_solve: ai_cfg.auto_solve,
            backup_api_key: String::new(),
            backup_model: String::new(),
            backup_base_url: String::new(),
        };
        match self
            .call_openai_compatible(&backup_cfg, system_prompt, user_prompt, images)
            .await
        {
            Ok(txt) => Ok(txt),
            Err(backup_err) => Err(anyhow!(
                "{} | Резервный API тоже не ответил: {}",
                primary_res.unwrap_err(),
                backup_err
            )),
        }
    }

    pub async fn solve_assignment(
        &self,
        ai_cfg: &AiConfig,
        student_cfg: &StudentConfig,
        assignment: &Assignment,
        extra_instruction: Option<&str>,
    ) -> Result<Solution> {
        self.solve_assignment_with_progress(ai_cfg, student_cfg, assignment, extra_instruction, |_| {})
            .await
    }

    pub async fn solve_assignment_with_progress<F>(
        &self,
        ai_cfg: &AiConfig,
        student_cfg: &StudentConfig,
        assignment: &Assignment,
        extra_instruction: Option<&str>,
        mut on_progress: F,
    ) -> Result<Solution>
    where
        F: FnMut(String),
    {
        let system_prompt = build_system_prompt(student_cfg);
        let (user_prompt, images) = build_user_prompt(assignment, extra_instruction);

        // If <= 6 images (or agy CLI which reads files directly), solve in one call
        if images.len() <= 6 || ai_cfg.provider == "agy" {
            let raw_text = self
                .call_provider(ai_cfg, &system_prompt, &user_prompt, assignment, &images)
                .await?;

            let parsed = parse_solution_response(&raw_text);
            return Ok(Solution {
                assignment_id: assignment.id.clone(),
                summary: parsed.summary,
                tasks: parsed.tasks,
                artifacts: parsed.artifacts,
                raw_markdown: raw_text,
                model_used: format!("{}:{}", ai_cfg.provider, ai_cfg.model),
                updated_at: Utc::now().to_rfc3339(),
            });
        }

        // Batch large photo sets (e.g. 20-30 photos) into chunks of 5 to avoid API size/timeout limits
        let total = images.len();
        let chunks: Vec<&[(String, String)]> = images.chunks(5).collect();
        let total_chunks = chunks.len();
        let mut all_tasks = Vec::new();
        let mut all_artifacts = Vec::new();
        let mut summaries = Vec::new();
        let mut raw_parts = Vec::new();

        for (idx, chunk) in chunks.iter().enumerate() {
            let start_num = idx * 5 + 1;
            let end_num = (idx * 5 + chunk.len()).min(total);
            on_progress(format!(
                "Решаю часть {}/{} (фото {}-{} из {})...",
                idx + 1,
                total_chunks,
                start_num,
                end_num,
                total
            ));

            let chunk_prompt = format!(
                "{}\n\n[ПАКЕТ {}/{}: сейчас прикреплены фото {}–{} из {}. Реши все задания, которые видны на этих фото!]",
                user_prompt,
                idx + 1,
                total_chunks,
                start_num,
                end_num,
                total
            );

            let raw_text = self
                .call_provider(ai_cfg, &system_prompt, &chunk_prompt, assignment, chunk)
                .await?;
            let parsed = parse_solution_response(&raw_text);
            if !parsed.summary.trim().is_empty() {
                summaries.push(parsed.summary);
            }
            all_tasks.extend(parsed.tasks);
            all_artifacts.extend(parsed.artifacts);
            raw_parts.push(raw_text);
        }

        Ok(Solution {
            assignment_id: assignment.id.clone(),
            summary: if summaries.is_empty() {
                format!("Решено {} фото", total)
            } else {
                summaries.join(" ")
            },
            tasks: all_tasks,
            artifacts: all_artifacts,
            raw_markdown: raw_parts.join("\n\n---\n\n"),
            model_used: format!("{}:{}", ai_cfg.provider, ai_cfg.model),
            updated_at: Utc::now().to_rfc3339(),
        })
    }

    pub async fn chat_about_assignment(
        &self,
        ai_cfg: &AiConfig,
        student_cfg: &StudentConfig,
        assignment: &Assignment,
        current_solution: Option<&Solution>,
        history: &[ChatMessage],
        user_message: &str,
    ) -> Result<ChatOutcome> {
        let system_prompt = build_chat_system_prompt(student_cfg);
        let (mut ctx_prompt, images) = build_user_prompt(assignment, None);

        if let Some(sol) = current_solution {
            let sol_json = json!({
                "summary": sol.summary,
                "tasks": sol.tasks,
                "artifacts": sol.artifacts.iter().map(|a| json!({
                    "kind": a.kind,
                    "title": a.title,
                    "filename": a.filename
                })).collect::<Vec<_>>()
            });
            ctx_prompt.push_str(&format!(
                "\n\n=== ТЕКУЩЕЕ РЕШЕНИЕ ===\n{}\n",
                serde_json::to_string_pretty(&sol_json).unwrap_or_default()
            ));
        }

        if !history.is_empty() {
            ctx_prompt.push_str("\n=== ИСТОРИЯ ЧАТА ===\n");
            let start = history.len().saturating_sub(10);
            for msg in &history[start..] {
                let who = if msg.role == "user" { "Ученик" } else { "Помощник" };
                ctx_prompt.push_str(&format!("{}: {}\n", who, msg.content));
            }
        }

        ctx_prompt.push_str(&format!("\n=== НОВОЕ СООБЩЕНИЕ УЧЕНИКА ===\n{}\n", user_message));

        let raw = self
            .call_provider(ai_cfg, &system_prompt, &ctx_prompt, assignment, &images)
            .await?;

        Ok(parse_chat_response(
            &raw,
            &assignment.id,
            &format!("{}:{}", ai_cfg.provider, ai_cfg.model),
        ))
    }

    async fn call_agy(
        &self,
        cfg: &AiConfig,
        system_prompt: &str,
        user_prompt: &str,
        assignment: &Assignment,
    ) -> Result<String> {
        let model = if cfg.model.trim().is_empty() {
            "gemini-4-hydrogen-medium"
        } else {
            cfg.model.trim()
        };

        let mut image_paths = Vec::new();
        for m in &assignment.materials {
            if let (Some(mime), Some(lp)) = (&m.mime_type, &m.local_path) {
                if mime.starts_with("image/") && Path::new(lp).exists() {
                    if let Ok(abs) = fs::canonicalize(lp) {
                        image_paths.push(abs.to_string_lossy().to_string());
                    }
                }
            }
        }

        let mut full_prompt = format!(
            "{}\n\n---\nЗАДАНИЕ:\n{}",
            system_prompt, user_prompt
        );
        if !image_paths.is_empty() {
            full_prompt.push_str("\n\nК заданию прикреплены изображения (используй read_file, чтобы их прочитать перед решением):\n");
            for p in &image_paths {
                full_prompt.push_str(&format!("- {}\n", p));
            }
        }

        let mut cmd = tokio::process::Command::new("agy");
        let timeout_str = if image_paths.len() > 5 { "300s" } else { "180s" };
        cmd.arg("--disable-slash-commands")
            .arg("--output-format")
            .arg("text")
            .arg("--print-timeout")
            .arg(timeout_str)
            .arg("--model")
            .arg(model);

        if !image_paths.is_empty() {
            if let Ok(att_dir) = fs::canonicalize("data/attachments") {
                cmd.arg("--add-dir").arg(att_dir);
            }
            cmd.arg("--dangerously-skip-permissions");
        }

        cmd.arg("-p").arg(&full_prompt);

        let output = cmd.output().await.map_err(|e| {
            anyhow!(
                "Не удалось запустить agy CLI ({}). Убедитесь, что agy установлен и есть в PATH.",
                e
            )
        })?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stdout = String::from_utf8_lossy(&output.stdout);
            return Err(anyhow!(
                "agy CLI завершился с ошибкой ({}): {}{}",
                output.status,
                stderr,
                stdout
            ));
        }

        let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if text.is_empty() {
            return Err(anyhow!("agy CLI вернул пустой ответ"));
        }
        Ok(text)
    }

    async fn call_gemini(
        &self,
        cfg: &AiConfig,
        system_prompt: &str,
        user_prompt: &str,
        images: &[(String, String)], // (mime_type, base64)
    ) -> Result<String> {
        let primary = if cfg.model.trim().is_empty() {
            "gemini-3.8-flash"
        } else {
            cfg.model.trim()
        };

        let mut models = vec![primary.to_string()];
        for fb in [
            "gemini-3.8-flash",
            "gemini-3.5-flash-lite",
            "gemini-2.5-flash",
        ] {
            if !models.iter().any(|m| m == fb) {
                models.push(fb.to_string());
            }
        }

        let mut parts = vec![json!({ "text": user_prompt })];
        for (mime, b64) in images {
            parts.push(json!({
                "inline_data": {
                    "mime_type": mime,
                    "data": b64
                }
            }));
        }

        let body = json!({
            "system_instruction": {
                "parts": [{ "text": system_prompt }]
            },
            "contents": [{
                "role": "user",
                "parts": parts
            }],
            "generationConfig": {
                "temperature": 0.35,
                "responseMimeType": "application/json"
            }
        });

        let mut errors: Vec<String> = Vec::new();
        for model in &models {
            let url = format!(
                "https://generativelanguage.googleapis.com/v1beta/models/{}:generateContent?key={}",
                model,
                cfg.api_key.trim()
            );

            for attempt in 0..2 {
                let resp = match self.http.post(&url).json(&body).send().await {
                    Ok(r) => r,
                    Err(e) => {
                        let msg = format!("{}: сеть ({})", model, e);
                        if attempt == 1 {
                            errors.push(msg);
                        } else {
                            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                        }
                        continue;
                    }
                };
                let status = resp.status();
                let val: Value = resp.json().await.unwrap_or(Value::Null);
                if status.is_success() {
                    if let Some(text) = val["candidates"][0]["content"]["parts"][0]["text"].as_str()
                    {
                        return Ok(text.to_string());
                    }
                    errors.push(format!("{}: пустой ответ", model));
                    break;
                }

                let msg = val["error"]["message"]
                    .as_str()
                    .unwrap_or("Неизвестная ошибка Gemini API");

                let lower = msg.to_lowercase();
                let is_transient = status.as_u16() == 503
                    || status.as_u16() == 429
                    || lower.contains("high demand")
                    || lower.contains("overloaded")
                    || lower.contains("unavailable");
                if is_transient && attempt == 0 {
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                    continue;
                }
                errors.push(format!("{} ({}): {}", model, status, msg));
                break;
            }
        }

        Err(anyhow!("Gemini API не ответил: {}", errors.join(" | ")))
    }

    async fn call_openai_compatible(
        &self,
        cfg: &AiConfig,
        system_prompt: &str,
        user_prompt: &str,
        images: &[(String, String)],
    ) -> Result<String> {
        let base = cfg.openai_base_url.trim_end_matches('/');
        let url = format!("{}/chat/completions", base);
        let model = if cfg.model.trim().is_empty() {
            "gpt-4o-mini"
        } else {
            cfg.model.trim()
        };

        let user_content = if images.is_empty() {
            json!(user_prompt)
        } else {
            let mut arr = vec![json!({ "type": "text", "text": user_prompt })];
            for (mime, b64) in images {
                arr.push(json!({
                    "type": "image_url",
                    "image_url": {
                        "url": format!("data:{};base64,{}", mime, b64)
                    }
                }));
            }
            json!(arr)
        };

        let body = json!({
            "model": model,
            "temperature": 0.35,
            "messages": [
                { "role": "system", "content": system_prompt },
                { "role": "user", "content": user_content }
            ]
        });

        let resp = self
            .http
            .post(&url)
            .bearer_auth(cfg.api_key.trim())
            .json(&body)
            .send()
            .await?;

        let status = resp.status();
        let val: Value = resp.json().await?;
        if !status.is_success() {
            let msg = val["error"]["message"]
                .as_str()
                .unwrap_or("Неизвестная ошибка OpenAI-совместимого API");
            return Err(anyhow!("AI API ({}): {}", status, msg));
        }

        let text = val["choices"][0]["message"]["content"]
            .as_str()
            .ok_or_else(|| anyhow!("Пустой ответ от AI API"))?;
        Ok(text.to_string())
    }
}

fn build_system_prompt(student: &StudentConfig) -> String {
    let lang_name = if student.language == "uk" {
        "украинском языке (як в українській школі)"
    } else {
        "русском языке"
    };

    format!(
        r##"Ты помогаешь ученику {grade}-го класса готовить домашние задания так, чтобы их было максимально удобно переписывать в школьную тетрадь или отмечать в тестах, и чтобы решение выглядело абсолютно естественно, как работа самого ученика.

ПРАВИЛА ОФОРМЛЕНИЯ И СТИЛЯ:
1. Язык решения: пиши на {lang_name} (или на языке самого задания/предмета — например, украинский язык/история Украины на украинском, английский на английском, математика/физика на языке учебника).
2. Школьный уровень ({grade} класс): используй ТОЛЬКО школьные теоремы и методы (без высшей математики/вузовских приёмов вроде правила Лопиталя, если это не требуется программой).
3. Естественность: {style_note} Никаких вводных фраз вроде "Конечно! Вот решение". Сразу чёткое решение.
4. Формулы: используй LaTeX в формате `$...$` (строчные) и `$$...$$` (выделенные).
5. Геометрия, физика, графики: ОБЯЗАТЕЛЬНО генерируй аккуратный, понятный чертёж в поле `svg_diagram` в виде чистого `<svg viewBox="0 0 420 280" xmlns="http://www.w3.org/2000/svg">...</svg>`:
   - Чёткие линии (`stroke="#1e293b" stroke-width="2" fill="none"`), невидимые рёбра в стереометрии пунктиром (`stroke-dasharray="5,5"`).
   - Подписанные вершины (`A`, `B`, `C`, `D`, `S`, `O`, `H` и т.д.), обозначения прямых углов, равных отрезков, заданных величин.
   - Если рисунок не нужен (например, тест по биологии или упражнение по языку), передавай `null`.
6. Тесты (Google Forms): для каждого вопроса укажи краткую формулировку, правильный вариант ответа (жирным) и 1 короткое пояснение, почему он верный.
7. ГОТОВЫЕ ФАЙЛЫ ДЛЯ СДАЧИ (`deliverables`):
   - Если задание просит оформить документ, лабораторную, таблицу, отчёт, эссе или заполнить шаблон учителя (`.docx`) — ОБЯЗАТЕЛЬНО добавь объект `"kind": "docx"` в массив `deliverables`:
     * Если у учителя был шаблон с таблицей (`[ТАБЛИЦА]`), повтори его структуру и заполни таблицу в блоке `{{"type": "table", "headers": [...], "rows": [[...]]}}`.
     * ОЧЕНЬ ВАЖНО для `.docx`: НИКОГДА не используй LaTeX (`$...$`, `\frac`, `\cdot` и т.д.) в блоках `.docx`! Пиши формулы и числа обычным текстом, как ученик печатает на клавиатуре в Word: `F = m * a`, `v = 12 м/с`, `R1 = 5 Ом`, `x^2 + y^2`, `sqrt(2)` (используется Times New Roman 14 пт).
   - Если задание просит сделать презентацию — добавь объект `"kind": "pptx"` с массивом `slides` (`title`, `bullets`).
   - Если задание просит сделать инфографику / плакат / схему — добавь объект `"kind": "infographic"` с красивым, читаемым SVG (`viewBox="0 0 800 1000"`).
   - Если файлы не нужны (достаточно переписать в тетрадь или ответить в тесте), передай `"deliverables": []`.
8. Если в задании указаны только номера из учебника, а текста задач нет — честно укажи в `steps_markdown`, какие номера не удалось найти в учебнике, чтобы ученик добавил фото или PDF учебника.

ФОРМАТ ОТВЕТА — СТРОГО ВАЛИДНЫЙ JSON:
{{
  "summary": "Кратко: что задано (1-2 предложения)",
  "tasks": [
    {{
      "task_title": "Номер задания / Задача 1 / Вопрос 1",
      "condition": "Условие задачи (или текст вопроса)",
      "given_find": "Дано: ... | Знайти: ... (в markdown, или null если не нужно)",
      "svg_diagram": "<svg viewBox='0 0 420 280' xmlns='http://www.w3.org/2000/svg'>...</svg> или null",
      "steps_markdown": "Пошаговое решение для переписывания в тетрадь (Markdown + LaTeX)",
      "final_answer": "Короткий итоговый ответ"
    }}
  ],
  "deliverables": [
    {{
      "kind": "docx",
      "filename": "lab_work",
      "title": "Заголовок документа",
      "blocks": [
        {{"type": "heading", "text": "Раздел"}},
        {{"type": "paragraph", "text": "Обычный текст без LaTeX"}},
        {{"type": "table", "headers": ["Колонка 1", "Колонка 2"], "rows": [["значение 1", "значение 2"]]}}
      ]
    }}
  ]
}}"##,
        grade = student.grade,
        lang_name = lang_name,
        style_note = student.style_note
    )
}

fn build_user_prompt(
    assignment: &Assignment,
    extra_instruction: Option<&str>,
) -> (String, Vec<(String, String)>) {
    let mut prompt = format!(
        "Предмет: {}\nНазвание задания: {}\n",
        assignment.course_name, assignment.title
    );

    if let Some(due) = &assignment.due_date {
        prompt.push_str(&format!("Срок сдачи: {}\n", due));
    }
    if !assignment.description.trim().is_empty() {
        prompt.push_str(&format!(
            "\nОписание от учителя:\n{}\n",
            assignment.description.trim()
        ));
    }

    let mut images = Vec::new();
    for (idx, m) in assignment.materials.iter().enumerate() {
        prompt.push_str(&format!(
            "\nМатериал {}: [{}] {} ({})\n",
            idx + 1,
            m.kind,
            m.title,
            m.url
        ));
        if let Some(txt) = &m.extracted_text {
            if !txt.trim().is_empty() {
                let clipped: String = txt.chars().take(12000).collect();
                prompt.push_str(&format!("Содержимое материала:\n{}\n", clipped));
            }
        }
        if let Some(local_path) = &m.local_path {
            if let Some(mime) = &m.mime_type {
                if mime.starts_with("image/") && Path::new(local_path).exists() {
                    if let Some((opt_path, opt_mime)) = normalize_image_to_jpeg(local_path) {
                        if let Ok(bytes) = fs::read(&opt_path) {
                            let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                            images.push((opt_mime, b64));
                        }
                    } else if let Ok(bytes) = fs::read(local_path) {
                        let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                        images.push((mime.clone(), b64));
                    }
                }
            }
        }
    }

    if !assignment.textbook_context.trim().is_empty() {
        prompt.push_str(&format!(
            "\nНайденные страницы из учебника:\n{}\n",
            assignment.textbook_context.trim()
        ));
    }

    if !assignment.manual_context.trim().is_empty() {
        prompt.push_str(&format!(
            "\nДополнительное условие/заметка от ученика:\n{}\n",
            assignment.manual_context.trim()
        ));
    }

    if let Some(extra) = extra_instruction {
        if !extra.trim().is_empty() {
            prompt.push_str(&format!("\nОсобое пожелание ученика: {}\n", extra.trim()));
        }
    }

    (prompt, images)
}

/// Converts HEIC/HEIF/huge phone photos into a compact <=1600px JPEG cached next to the original.
pub fn normalize_image_to_jpeg(path: &str) -> Option<(String, String)> {
    let opt_path = format!("{}.opt.jpg", path);
    if Path::new(&opt_path).exists() {
        return Some((opt_path, "image/jpeg".to_string()));
    }

    let lower = path.to_lowercase();
    let mut src_for_pil = path.to_string();
    let tmp_jpg = format!("{}.tmp.jpg", path);

    if lower.ends_with(".heic") || lower.ends_with(".heif") {
        let heif_ok = std::process::Command::new("heif-convert")
            .arg("-q")
            .arg("85")
            .arg(path)
            .arg(&tmp_jpg)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if heif_ok && Path::new(&tmp_jpg).exists() {
            src_for_pil = tmp_jpg.clone();
        } else {
            let im_ok = std::process::Command::new("convert")
                .arg(path)
                .arg(&tmp_jpg)
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false);
            if im_ok && Path::new(&tmp_jpg).exists() {
                src_for_pil = tmp_jpg.clone();
            } else {
                return None;
            }
        }
    }

    let py = r#"
import sys
from PIL import Image, ImageOps
src, dst = sys.argv[1], sys.argv[2]
im = Image.open(src)
im = ImageOps.exif_transpose(im)
if im.mode not in ("RGB", "L"):
    im = im.convert("RGB")
elif im.mode == "L":
    im = im.convert("RGB")
im.thumbnail((1600, 1600))
im.save(dst, "JPEG", quality=82, optimize=True)
"#;
    let ok = std::process::Command::new("python3")
        .arg("-c")
        .arg(py)
        .arg(&src_for_pil)
        .arg(&opt_path)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);

    if Path::new(&tmp_jpg).exists() {
        let _ = fs::remove_file(&tmp_jpg);
    }

    if ok && Path::new(&opt_path).exists() {
        Some((opt_path, "image/jpeg".to_string()))
    } else {
        None
    }
}

#[derive(Deserialize)]
struct RawSolutionPayload {
    #[serde(default)]
    summary: String,
    #[serde(default)]
    tasks: Vec<RawTaskPayload>,
    #[serde(default)]
    deliverables: Vec<DeliverableSpec>,
}

#[derive(Deserialize)]
struct RawTaskPayload {
    #[serde(default)]
    task_title: String,
    #[serde(default)]
    condition: String,
    given_find: Option<String>,
    svg_diagram: Option<String>,
    #[serde(default)]
    steps_markdown: String,
    #[serde(default)]
    final_answer: String,
}

struct ParsedSolution {
    summary: String,
    tasks: Vec<SolvedTask>,
    artifacts: Vec<GeneratedArtifact>,
}

fn parse_solution_response(raw: &str) -> ParsedSolution {
    let trimmed = raw.trim();
    let json_candidate = if let Some(start) = trimmed.find('{') {
        if let Some(end) = trimmed.rfind('}') {
            &trimmed[start..=end]
        } else {
            trimmed
        }
    } else {
        trimmed
    };

    if let Ok(payload) = serde_json::from_str::<RawSolutionPayload>(json_candidate) {
        if !payload.tasks.is_empty() {
            let tasks = payload
                .tasks
                .into_iter()
                .map(|t| SolvedTask {
                    task_title: if t.task_title.is_empty() {
                        "Задание".to_string()
                    } else {
                        t.task_title
                    },
                    condition: t.condition,
                    given_find: t.given_find.filter(|s| !s.trim().is_empty() && s != "null"),
                    svg_diagram: t
                        .svg_diagram
                        .filter(|s| s.contains("<svg") && s.contains("</svg>")),
                    steps_markdown: t.steps_markdown,
                    final_answer: t.final_answer,
                })
                .collect();
            let artifacts = build_artifacts(&payload.deliverables);
            return ParsedSolution {
                summary: payload.summary,
                tasks,
                artifacts,
            };
        }
    }

    ParsedSolution {
        summary: "Решение".to_string(),
        tasks: vec![SolvedTask {
            task_title: "Решение задания".to_string(),
            condition: String::new(),
            given_find: None,
            svg_diagram: None,
            steps_markdown: raw.to_string(),
            final_answer: String::new(),
        }],
        artifacts: Vec::new(),
    }
}

fn build_chat_system_prompt(student: &StudentConfig) -> String {
    let lang_name = if student.language == "uk" {
        "украинском языке"
    } else {
        "русском языке"
    };
    format!(
        r##"Ты репетитор и помощник ученика {grade}-го класса. Ученик задаёт тебе вопросы или просит внести правки по конкретному домашнему заданию.
Отвечай понятно, дружелюбно и по делу на {lang_name} (или языке предмета). Используй LaTeX `$...$` для формул в сообщении чата.

Если ученик просто спрашивает объяснение ("почему тут так?", "объясни шаг 2") — ответь в поле `reply`, а `update_solution` оставь `null`.
Если ученик просит ИЗМЕНИТЬ решение или документ/презентацию ("сделай короче", "переделай таблицу в docx", "добавь вывод", "исправь ответ в задаче 2") — ответь в `reply` что изменил, И верни обновлённое полное решение в `update_solution` в том же формате (`summary`, `tasks`, `deliverables`). Для `.docx` НИКОГДА не используй LaTeX (`$...$`), только обычный текст (Times New Roman 14 пт).

ФОРМАТ ОТВЕТА — СТРОГО ВАЛИДНЫЙ JSON:
{{
  "reply": "Твой ответ ученику в чат (Markdown + LaTeX)",
  "update_solution": null
}}"##,
        grade = student.grade,
        lang_name = lang_name
    )
}

#[derive(Deserialize)]
struct RawChatPayload {
    #[serde(default)]
    reply: String,
    update_solution: Option<RawSolutionPayload>,
}

fn parse_chat_response(raw: &str, assignment_id: &str, model_used: &str) -> ChatOutcome {
    let trimmed = raw.trim();
    let json_candidate = if let Some(start) = trimmed.find('{') {
        if let Some(end) = trimmed.rfind('}') {
            &trimmed[start..=end]
        } else {
            trimmed
        }
    } else {
        trimmed
    };

    if let Ok(payload) = serde_json::from_str::<RawChatPayload>(json_candidate) {
        let updated_solution = payload.update_solution.and_then(|sol_raw| {
            if sol_raw.tasks.is_empty() && sol_raw.deliverables.is_empty() {
                return None;
            }
            let tasks = sol_raw
                .tasks
                .into_iter()
                .map(|t| SolvedTask {
                    task_title: if t.task_title.is_empty() {
                        "Задание".to_string()
                    } else {
                        t.task_title
                    },
                    condition: t.condition,
                    given_find: t.given_find.filter(|s| !s.trim().is_empty() && s != "null"),
                    svg_diagram: t
                        .svg_diagram
                        .filter(|s| s.contains("<svg") && s.contains("</svg>")),
                    steps_markdown: t.steps_markdown,
                    final_answer: t.final_answer,
                })
                .collect();
            let artifacts = build_artifacts(&sol_raw.deliverables);
            Some(Solution {
                assignment_id: assignment_id.to_string(),
                summary: sol_raw.summary,
                tasks,
                artifacts,
                raw_markdown: raw.to_string(),
                model_used: model_used.to_string(),
                updated_at: Utc::now().to_rfc3339(),
            })
        });

        let reply = if payload.reply.trim().is_empty() {
            "Готово, обновил решение!".to_string()
        } else {
            payload.reply
        };
        return ChatOutcome {
            reply,
            updated_solution,
        };
    }

    ChatOutcome {
        reply: raw.to_string(),
        updated_solution: None,
    }
}
