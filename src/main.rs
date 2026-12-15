mod backup;
mod config;
mod db;
mod docgen;
mod google;
mod solver;
mod textbooks;
mod web;

use anyhow::Result;
use config::AppConfig;
use db::Database;
use solver::Solver;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use tracing_subscriber::EnvFilter;
use web::AppState;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let config_path = PathBuf::from("config.toml");
    let cfg = AppConfig::load_or_create(&config_path)?;
    cfg.ensure_dirs()?;

    let db = Database::open(&PathBuf::from("data/classroom.db"))?;
    if db.list_assignments(None).map(|v| v.is_empty()).unwrap_or(true) {
        match backup::restore_from_gist(&db, &cfg.google.tokens_path).await {
            Ok(true) => println!("Восстановлена база из GitHub Gist!"),
            Ok(false) => {}
            Err(e) => eprintln!("Не удалось восстановить бэкап из Gist: {}", e),
        }
    }
    db.ensure_custom_courses()?;
    let env_port = std::env::var("PORT")
        .ok()
        .and_then(|v| v.parse::<u16>().ok());
    let port = env_port.unwrap_or(cfg.port);
    let open_browser = cfg.open_browser && env_port.is_none();
    let local_ip = detect_local_ip().unwrap_or_else(|| "127.0.0.1".to_string());

    let state = Arc::new(AppState {
        config: RwLock::new(cfg),
        config_path,
        db,
        solver: Solver::new(),
        sync_status: RwLock::new(web::SyncStatus::default()),
        local_ip: local_ip.clone(),
        port,
        pending_redirect_uri: RwLock::new(None),
    });

    // Auto-sync on startup and every 20 minutes if Google Classroom is connected
    {
        let bg_state = state.clone();
        tokio::spawn(async move {
            loop {
                let has_tokens = {
                    let c = bg_state.config.read().unwrap().google.clone();
                    google::GoogleClient::new(c).has_tokens()
                };
                if has_tokens {
                    web::run_background_sync(bg_state.clone()).await;
                }
                tokio::time::sleep(std::time::Duration::from_secs(20 * 60)).await;
            }
        });
    }

    let app = web::router(state);
    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    let url = format!("http://127.0.0.1:{}", port);
    let mobile_url = format!("http://{}:{}/mobile", local_ip, port);

    println!("==========================================");
    println!("  Classroom Helper (11 класс) запущен!");
    println!("  На ПК:       {}", url);
    println!("  С телефона:  {}", mobile_url);
    println!("==========================================");

    if open_browser {
        let _ = open::that(&url);
    }

    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app).await?;
    Ok(())
}

fn detect_local_ip() -> Option<String> {
    let sock = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("8.8.8.8:80").ok()?;
    Some(sock.local_addr().ok()?.ip().to_string())
}
