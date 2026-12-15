use crate::backup;
use crate::config::AppConfig;
use crate::db::{Assignment, Course, Database, MaterialItem};
use crate::google::GoogleClient;
use crate::solver::Solver;
use crate::textbooks;
use axum::extract::{DefaultBodyLimit, Multipart, Path as AxumPath, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Default)]
pub struct SyncStatus {
    pub syncing: bool,
    pub auto_solving: bool,
    pub last_sync: Option<String>,
    pub last_error: Option<String>,
    pub message: String,
}

pub struct AppState {
    pub config: RwLock<AppConfig>,
    pub config_path: PathBuf,
    pub db: Database,
    pub solver: Solver,
    pub sync_status: RwLock<SyncStatus>,
    pub local_ip: String,
    pub port: u16,
    pub pending_redirect_uri: RwLock<Option<String>>,
}

pub type SharedState = Arc<AppState>;

pub fn router(state: SharedState) -> Router {
    Router::new()
        .route("/", get(serve_index))
        .route("/mobile", get(serve_mobile))
        .route("/oauth2callback", get(api_oauth2_callback))
        .route("/style.css", get(serve_css))
        .route("/app.js", get(serve_js))
        .route("/api/status", get(api_status))
        .route("/api/config", get(api_get_config).post(api_save_config))
        .route("/api/google/auth", post(api_google_auth))
        .route("/api/google/auth-url", post(api_google_auth_url))
        .route("/api/google/sync", post(api_google_sync))
        .route("/api/courses", get(api_courses))
        .route("/api/assignments", get(api_assignments))
        .route("/api/assignments/manual", post(api_create_manual_assignment))
        .route("/api/assignments/:id", get(api_get_assignment))
        .route("/api/assignments/:id/context", post(api_update_context))
        .route("/api/assignments/:id/upload", post(api_upload_image))
        .route("/api/assignments/:id/solve", post(api_solve_assignment))
        .route("/api/assignments/:id/copied", post(api_toggle_copied))
        .route("/api/assignments/:id/chat", get(api_get_chat).post(api_post_chat))
        .route("/api/textbooks", get(api_list_textbooks))
        .route("/api/textbooks/index", post(api_index_textbooks))
        .route("/api/attachments/:filename", get(api_serve_attachment))
        .route("/api/generated/:filename", get(api_serve_generated))
        .layer(DefaultBodyLimit::max(250 * 1024 * 1024))
        .with_state(state)
}

async fn serve_index() -> Html<&'static str> {
    Html(include_str!("../static/index.html"))
}

async fn serve_mobile() -> Html<&'static str> {
    Html(include_str!("../static/mobile.html"))
}

async fn serve_css() -> Response {
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        include_str!("../static/style.css"),
    )
        .into_response()
}

async fn serve_js() -> Response {
    (
        [(header::CONTENT_TYPE, "application/javascript; charset=utf-8")],
        include_str!("../static/app.js"),
    )
        .into_response()
}

fn spawn_backup(state: &SharedState) {
    if backup::gist_configured().is_none() {
        return;
    }
    let st = state.clone();
    tokio::spawn(async move {
        let tokens_path = st.config.read().unwrap().google.tokens_path.clone();
        if let Err(e) = backup::push_to_gist(&st.db, &tokens_path).await {
            tracing::warn!("Gist backup failed: {}", e);
        }
    });
}

fn err_resp(status: StatusCode, msg: impl std::fmt::Display) -> (StatusCode, Json<serde_json::Value>) {
    (status, Json(json!({ "error": msg.to_string() })))
}

async fn api_status(State(state): State<SharedState>) -> impl IntoResponse {
    let cfg = state.config.read().unwrap().clone();
    let gc = GoogleClient::new(cfg.google.clone());
    let courses = state.db.list_courses().unwrap_or_default();
    let tb = textbooks::list_textbooks(&cfg.textbooks, &state.db).unwrap_or_default();

    let sync_status = state.sync_status.read().unwrap().clone();

    Json(json!({
        "google_configured": gc.is_configured(),
        "google_connected": gc.has_tokens(),
        "redirect_uri": gc.redirect_uri(),
        "ai_configured": cfg.ai.provider == "agy" || !cfg.ai.api_key.trim().is_empty(),
        "ai_provider": cfg.ai.provider,
        "ai_model": cfg.ai.model,
        "courses_count": courses.len(),
        "textbooks": tb,
        "sync_status": sync_status,
        "mobile_url": format!("http://{}:{}/mobile", state.local_ip, state.port),
    }))
}

async fn api_get_config(State(state): State<SharedState>) -> impl IntoResponse {
    let cfg = state.config.read().unwrap().clone();
    Json(cfg)
}

async fn api_save_config(
    State(state): State<SharedState>,
    Json(new_cfg): Json<AppConfig>,
) -> impl IntoResponse {
    if let Err(e) = new_cfg.ensure_dirs() {
        return err_resp(StatusCode::INTERNAL_SERVER_ERROR, e).into_response();
    }
    if let Err(e) = new_cfg.save(&state.config_path) {
        return err_resp(StatusCode::INTERNAL_SERVER_ERROR, e).into_response();
    }
    *state.config.write().unwrap() = new_cfg;
    Json(json!({ "ok": true })).into_response()
}

async fn api_google_auth(State(state): State<SharedState>) -> impl IntoResponse {
    let cfg = state.config.read().unwrap().google.clone();
    let gc = GoogleClient::new(cfg);
    match gc.run_oauth_flow().await {
        Ok(_) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err_resp(StatusCode::BAD_REQUEST, e).into_response(),
    }
}

#[derive(Deserialize)]
struct AuthUrlReq {
    redirect_uri: String,
}

async fn api_google_auth_url(
    State(state): State<SharedState>,
    Json(req): Json<AuthUrlReq>,
) -> impl IntoResponse {
    let cfg = state.config.read().unwrap().google.clone();
    let gc = GoogleClient::new(cfg);
    match gc.build_auth_url_with_redirect(&req.redirect_uri) {
        Ok(auth_url) => {
            *state.pending_redirect_uri.write().unwrap() = Some(req.redirect_uri);
            Json(json!({ "auth_url": auth_url })).into_response()
        }
        Err(e) => err_resp(StatusCode::BAD_REQUEST, e).into_response(),
    }
}

#[derive(Deserialize)]
struct OAuthCallbackQuery {
    code: Option<String>,
    error: Option<String>,
}

async fn api_oauth2_callback(
    State(state): State<SharedState>,
    Query(q): Query<OAuthCallbackQuery>,
) -> Html<String> {
    if let Some(err) = q.error {
        return Html(format!(
            "<html><body style='font-family:sans-serif;background:#090a10;color:#f9f8ff;text-align:center;padding:50px;'><h2>Ошибка авторизации Google</h2><p>{}</p><a href='/' style='color:#ad80ff;'>Вернуться в Classroom Helper</a></body></html>",
            err
        ));
    }
    let Some(code) = q.code else {
        return Html("<html><body style='font-family:sans-serif;background:#090a10;color:#f9f8ff;text-align:center;padding:50px;'><h2>Код авторизации не получен</h2><a href='/' style='color:#ad80ff;'>Вернуться</a></body></html>".to_string());
    };

    let redirect_uri = state
        .pending_redirect_uri
        .read()
        .unwrap()
        .clone()
        .unwrap_or_else(|| "http://127.0.0.1:8080/oauth2callback".to_string());

    let cfg = state.config.read().unwrap().google.clone();
    let gc = GoogleClient::new(cfg);
    match gc.complete_oauth_code(&code, &redirect_uri).await {
        Ok(_) => {
            spawn_backup(&state);
            Html(
                "<html><body style='font-family:sans-serif;background:#090a10;color:#f9f8ff;text-align:center;padding:50px;'><h2>✅ Google аккаунт подключён!</h2><p>Перенаправляю обратно...</p><script>setTimeout(()=>window.location.href='/',1200);</script></body></html>".to_string(),
            )
        }
        Err(e) => Html(format!(
            "<html><body style='font-family:sans-serif;background:#090a10;color:#f9f8ff;text-align:center;padding:50px;'><h2>Ошибка обмена токена</h2><p>{}</p><a href='/' style='color:#ad80ff;'>Вернуться</a></body></html>",
            e
        )),
    }
}

pub async fn run_background_sync(state: SharedState) {
    {
        let mut st = state.sync_status.write().unwrap();
        if st.syncing {
            return;
        }
        st.syncing = true;
        st.last_error = None;
        st.message = "Синхронизация с Classroom...".to_string();
    }

    let cfg = state.config.read().unwrap().clone();
    let gc = GoogleClient::new(cfg.google.clone());

    let sync_res = gc.sync_classroom(&state.db).await;
    match sync_res {
        Ok((courses_count, assignments_count)) => {
            let _ = textbooks::index_all_textbooks(&cfg.textbooks, &state.db);
            if let Ok(assignments) = state.db.list_assignments(None) {
                for a in assignments {
                    let mut combined =
                        format!("{}\n{}\n{}", a.title, a.description, a.manual_context);
                    for m in &a.materials {
                        if let Some(txt) = &m.extracted_text {
                            combined.push('\n');
                            combined.push_str(txt);
                        }
                    }
                    if let Ok(snippet) = textbooks::lookup_textbook_snippets(
                        &cfg.textbooks,
                        &state.db,
                        &a.course_name,
                        &combined,
                    ) {
                        if !snippet.is_empty() {
                            let _ = state
                                .db
                                .update_assignment_context(&a.id, None, Some(&snippet));
                        }
                    }
                }
            }

            {
                let mut st = state.sync_status.write().unwrap();
                st.syncing = false;
                st.last_sync = Some(Utc::now().to_rfc3339());
                st.message = format!(
                    "Синхронизировано: {} предметов, {} заданий",
                    courses_count, assignments_count
                );
            }

            // Auto-solve only if explicitly enabled in config (disabled by default to save tokens)
            if cfg.ai.auto_solve {
                auto_solve_pending(state.clone()).await;
            }
            spawn_backup(&state);
        }
        Err(e) => {
            let mut st = state.sync_status.write().unwrap();
            st.syncing = false;
            st.last_error = Some(e.to_string());
            st.message = format!("Ошибка синхронизации: {}", e);
        }
    }
}

async fn auto_solve_pending(state: SharedState) {
    let cfg = state.config.read().unwrap().clone();
    if cfg.ai.provider != "agy" && cfg.ai.api_key.trim().is_empty() {
        return;
    }

    let pending: Vec<Assignment> = state
        .db
        .list_assignments(None)
        .unwrap_or_default()
        .into_iter()
        .filter(|a| !a.has_solution && !a.copied_to_notebook && a.submission_state != "TURNED_IN")
        .take(5)
        .collect();

    if pending.is_empty() {
        return;
    }

    {
        let mut st = state.sync_status.write().unwrap();
        st.auto_solving = true;
    }

    for (idx, a) in pending.iter().enumerate() {
        {
            let mut st = state.sync_status.write().unwrap();
            st.message = format!(
                "Решаю ДЗ ({}/{}): {}...",
                idx + 1,
                pending.len(),
                a.title
            );
        }
        if let Ok(sol) = state
            .solver
            .solve_assignment(&cfg.ai, &cfg.student, a, None)
            .await
        {
            let _ = state.db.save_solution(&sol);
        }
    }

    let mut st = state.sync_status.write().unwrap();
    st.auto_solving = false;
    st.message = format!("Готово! Решено новых ДЗ: {}", pending.len());
}

async fn api_google_sync(State(state): State<SharedState>) -> impl IntoResponse {
    let already = state.sync_status.read().unwrap().syncing;
    if !already {
        let st_clone = state.clone();
        tokio::spawn(async move {
            run_background_sync(st_clone).await;
        });
    }
    Json(json!({ "ok": true, "started": !already })).into_response()
}

async fn api_courses(State(state): State<SharedState>) -> impl IntoResponse {
    match state.db.list_courses() {
        Ok(c) => Json(c).into_response(),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

#[derive(Deserialize)]
struct AssignmentQuery {
    course_id: Option<String>,
}

async fn api_assignments(
    State(state): State<SharedState>,
    Query(q): Query<AssignmentQuery>,
) -> impl IntoResponse {
    match state.db.list_assignments(q.course_id.as_deref()) {
        Ok(list) => Json(list).into_response(),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

async fn api_get_assignment(
    State(state): State<SharedState>,
    AxumPath(id): AxumPath<String>,
) -> impl IntoResponse {
    let assignment = match state.db.get_assignment(&id) {
        Ok(Some(a)) => a,
        Ok(None) => return err_resp(StatusCode::NOT_FOUND, "Задание не найдено").into_response(),
        Err(e) => return err_resp(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    };
    let solution = state.db.get_solution(&id).unwrap_or(None);
    Json(json!({
        "assignment": assignment,
        "solution": solution
    }))
    .into_response()
}

#[derive(Deserialize)]
struct ManualAssignmentReq {
    course_name: String,
    title: String,
    description: String,
    due_date: Option<String>,
}

async fn api_create_manual_assignment(
    State(state): State<SharedState>,
    Json(req): Json<ManualAssignmentReq>,
) -> impl IntoResponse {
    let course_id = if req.course_name == "Математика дополнительные" {
        "custom_math_extra".to_string()
    } else if req.course_name == "Английский дополнительные" {
        "custom_english_extra".to_string()
    } else {
        format!(
            "manual_{}",
            req.course_name
                .to_lowercase()
                .chars()
                .map(|c| if c.is_alphanumeric() { c } else { '_' })
                .collect::<String>()
        )
    };
    let _ = state.db.upsert_course(&Course {
        id: course_id.clone(),
        name: req.course_name.clone(),
        section: "Вручную".to_string(),
        alternate_link: String::new(),
        synced_at: Utc::now().to_rfc3339(),
    });

    let cfg = state.config.read().unwrap().clone();
    let _ = textbooks::index_all_textbooks(&cfg.textbooks, &state.db);
    let combined = format!("{}\n{}", req.title, req.description);
    let textbook_context = textbooks::lookup_textbook_snippets(
        &cfg.textbooks,
        &state.db,
        &req.course_name,
        &combined,
    )
    .unwrap_or_default();

    let id = format!("manual_{}", Uuid::new_v4());
    let assignment = Assignment {
        id: id.clone(),
        course_id,
        course_name: req.course_name,
        title: req.title,
        description: req.description,
        due_date: req.due_date.filter(|s| !s.trim().is_empty()),
        alternate_link: String::new(),
        materials: Vec::new(),
        manual_context: String::new(),
        textbook_context,
        submission_state: "MANUAL".to_string(),
        copied_to_notebook: false,
        has_solution: false,
        updated_at: Utc::now().to_rfc3339(),
    };

    if let Err(e) = state.db.upsert_assignment(&assignment) {
        return err_resp(StatusCode::INTERNAL_SERVER_ERROR, e).into_response();
    }
    spawn_backup(&state);
    Json(assignment).into_response()
}

#[derive(Deserialize)]
struct UpdateContextReq {
    manual_context: String,
}

async fn api_update_context(
    State(state): State<SharedState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<UpdateContextReq>,
) -> impl IntoResponse {
    if let Err(e) = state
        .db
        .update_assignment_context(&id, Some(&req.manual_context), None)
    {
        return err_resp(StatusCode::INTERNAL_SERVER_ERROR, e).into_response();
    }
    Json(json!({ "ok": true })).into_response()
}

async fn api_upload_image(
    State(state): State<SharedState>,
    AxumPath(id): AxumPath<String>,
    mut multipart: Multipart,
) -> impl IntoResponse {
    let mut assignment = match state.db.get_assignment(&id) {
        Ok(Some(a)) => a,
        Ok(None) => return err_resp(StatusCode::NOT_FOUND, "Задание не найдено").into_response(),
        Err(e) => return err_resp(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    };

    let mut added = 0usize;
    while let Ok(Some(field)) = multipart.next_field().await {
        let filename = field.file_name().unwrap_or("upload.png").to_string();
        let content_type = field
            .content_type()
            .unwrap_or("image/png")
            .to_string();
        if let Ok(bytes) = field.bytes().await {
            let ext = Path::new(&filename)
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("png");
            let saved_name = format!("upload_{}.{}", Uuid::new_v4(), ext);
            let local_path = format!("data/attachments/{}", saved_name);
            if fs::write(&local_path, &bytes).is_ok() {
                assignment.materials.push(MaterialItem {
                    kind: "local_file".to_string(),
                    title: filename,
                    url: format!("/api/attachments/{}", saved_name),
                    mime_type: Some(content_type),
                    file_id: None,
                    local_path: Some(local_path),
                    extracted_text: None,
                });
                added += 1;
            }
        }
    }

    if let Err(e) = state
        .db
        .update_assignment_materials(&id, &assignment.materials)
    {
        return err_resp(StatusCode::INTERNAL_SERVER_ERROR, e).into_response();
    }

    Json(json!({ "ok": true, "added": added })).into_response()
}

#[derive(Deserialize, Default)]
struct SolveReq {
    extra_instruction: Option<String>,
}

async fn api_solve_assignment(
    State(state): State<SharedState>,
    AxumPath(id): AxumPath<String>,
    body: Option<Json<SolveReq>>,
) -> impl IntoResponse {
    let mut assignment = match state.db.get_assignment(&id) {
        Ok(Some(a)) => a,
        Ok(None) => return err_resp(StatusCode::NOT_FOUND, "Задание не найдено").into_response(),
        Err(e) => return err_resp(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    };

    let cfg = state.config.read().unwrap().clone();

    // 1. Download & extract any attached Drive files (e.g. .pptx, .pdf, .docx) if not yet extracted
    let gc = GoogleClient::new(cfg.google.clone());
    if gc.hydrate_materials(&mut assignment.materials).await {
        let _ = state
            .db
            .update_assignment_materials(&id, &assignment.materials);
    }

    // 2. Ensure all PDF textbooks in textbooks/ are indexed, then look up exercises
    let _ = textbooks::index_all_textbooks(&cfg.textbooks, &state.db);
    {
        let mut combined = format!(
            "{}\n{}\n{}",
            assignment.title, assignment.description, assignment.manual_context
        );
        for m in &assignment.materials {
            if let Some(txt) = &m.extracted_text {
                combined.push('\n');
                combined.push_str(txt);
            }
        }
        if let Ok(snippet) = textbooks::lookup_textbook_snippets(
            &cfg.textbooks,
            &state.db,
            &assignment.course_name,
            &combined,
        ) {
            if !snippet.is_empty() {
                assignment.textbook_context = snippet.clone();
                let _ = state
                    .db
                    .update_assignment_context(&id, None, Some(&snippet));
            }
        }
    }

    let extra = body.and_then(|b| b.0.extra_instruction);
    {
        let mut st = state.sync_status.write().unwrap();
        if st.auto_solving {
            return Json(json!({ "ok": true, "already_running": true })).into_response();
        }
        st.auto_solving = true;
        st.last_error = None;
        st.message = format!("Решаю: {}...", assignment.title);
    }

    let bg_state = state.clone();
    tokio::spawn(async move {
        let st_prog = bg_state.clone();
        let res = bg_state
            .solver
            .solve_assignment_with_progress(
                &cfg.ai,
                &cfg.student,
                &assignment,
                extra.as_deref(),
                |msg| {
                    let mut st = st_prog.sync_status.write().unwrap();
                    st.message = msg;
                },
            )
            .await;

        match res {
            Ok(sol) => {
                let _ = bg_state.db.save_solution(&sol);
                spawn_backup(&bg_state);
                let mut st = bg_state.sync_status.write().unwrap();
                st.auto_solving = false;
                st.last_error = None;
                st.message = format!("Готово! Решено: {}", assignment.title);
            }
            Err(e) => {
                let mut st = bg_state.sync_status.write().unwrap();
                st.auto_solving = false;
                st.last_error = Some(e.to_string());
                st.message = format!("Ошибка: {}", e);
            }
        }
    });

    Json(json!({ "ok": true, "started": true })).into_response()
}

#[derive(Deserialize)]
struct CopiedReq {
    copied: bool,
}

async fn api_toggle_copied(
    State(state): State<SharedState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<CopiedReq>,
) -> impl IntoResponse {
    if let Err(e) = state.db.set_copied_to_notebook(&id, req.copied) {
        return err_resp(StatusCode::INTERNAL_SERVER_ERROR, e).into_response();
    }
    spawn_backup(&state);
    Json(json!({ "ok": true, "copied": req.copied })).into_response()
}

async fn api_get_chat(
    State(state): State<SharedState>,
    AxumPath(id): AxumPath<String>,
) -> impl IntoResponse {
    match state.db.list_chat_messages(&id) {
        Ok(msgs) => Json(msgs).into_response(),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

#[derive(Deserialize)]
struct ChatPostReq {
    message: String,
}

async fn api_post_chat(
    State(state): State<SharedState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<ChatPostReq>,
) -> impl IntoResponse {
    let msg_text = req.message.trim();
    if msg_text.is_empty() {
        return err_resp(StatusCode::BAD_REQUEST, "Сообщение не может быть пустым").into_response();
    }
    let assignment = match state.db.get_assignment(&id) {
        Ok(Some(a)) => a,
        Ok(None) => return err_resp(StatusCode::NOT_FOUND, "Задание не найдено").into_response(),
        Err(e) => return err_resp(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    };

    let history = state.db.list_chat_messages(&id).unwrap_or_default();
    let current_sol = state.db.get_solution(&id).unwrap_or(None);
    let cfg = state.config.read().unwrap().clone();

    let user_msg = match state.db.add_chat_message(&id, "user", msg_text) {
        Ok(m) => m,
        Err(e) => return err_resp(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    };

    match state
        .solver
        .chat_about_assignment(
            &cfg.ai,
            &cfg.student,
            &assignment,
            current_sol.as_ref(),
            &history,
            msg_text,
        )
        .await
    {
        Ok(outcome) => {
            if let Some(ref sol) = outcome.updated_solution {
                let _ = state.db.save_solution(sol);
            }
            spawn_backup(&state);
            let assistant_msg = state
                .db
                .add_chat_message(&id, "assistant", &outcome.reply)
                .unwrap_or_else(|_| crate::db::ChatMessage {
                    id: 0,
                    assignment_id: id.clone(),
                    role: "assistant".to_string(),
                    content: outcome.reply.clone(),
                    created_at: Utc::now().to_rfc3339(),
                });
            Json(json!({
                "user_msg": user_msg,
                "assistant_msg": assistant_msg,
                "updated_solution": outcome.updated_solution
            }))
            .into_response()
        }
        Err(e) => err_resp(StatusCode::BAD_REQUEST, e).into_response(),
    }
}

async fn api_list_textbooks(State(state): State<SharedState>) -> impl IntoResponse {
    let cfg = state.config.read().unwrap().textbooks.clone();
    match textbooks::list_textbooks(&cfg, &state.db) {
        Ok(list) => Json(list).into_response(),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

#[derive(Serialize)]
struct IndexResp {
    newly_indexed: usize,
}

async fn api_index_textbooks(State(state): State<SharedState>) -> impl IntoResponse {
    let cfg = state.config.read().unwrap().textbooks.clone();
    match textbooks::index_all_textbooks(&cfg, &state.db) {
        Ok(n) => Json(IndexResp { newly_indexed: n }).into_response(),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

async fn api_serve_generated(AxumPath(filename): AxumPath<String>) -> impl IntoResponse {
    let safe_name = Path::new(&filename)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let path = PathBuf::from("data/generated").join(safe_name);
    match fs::read(&path) {
        Ok(bytes) => {
            let mime = if safe_name.ends_with(".docx") {
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
            } else if safe_name.ends_with(".pptx") {
                "application/vnd.openxmlformats-officedocument.presentationml.presentation"
            } else if safe_name.ends_with(".svg") {
                "image/svg+xml"
            } else {
                "application/octet-stream"
            };
            let disp = format!("attachment; filename=\"{}\"", safe_name);
            (
                [
                    (header::CONTENT_TYPE, mime.to_string()),
                    (header::CONTENT_DISPOSITION, disp),
                ],
                bytes,
            )
                .into_response()
        }
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn api_serve_attachment(AxumPath(filename): AxumPath<String>) -> impl IntoResponse {
    let safe_name = Path::new(&filename)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let path = PathBuf::from("data/attachments").join(safe_name);
    match fs::read(&path) {
        Ok(bytes) => {
            let mime = if safe_name.ends_with(".png") {
                "image/png"
            } else if safe_name.ends_with(".webp") {
                "image/webp"
            } else if safe_name.ends_with(".pdf") {
                "application/pdf"
            } else {
                "image/jpeg"
            };
            ([(header::CONTENT_TYPE, mime)], bytes).into_response()
        }
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}
