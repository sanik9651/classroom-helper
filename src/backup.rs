use crate::db::{BackupData, Database};
use anyhow::{anyhow, Result};
use reqwest::Client;
use serde_json::{json, Value};

pub fn gist_configured() -> Option<(String, String)> {
    let token = std::env::var("GITHUB_TOKEN")
        .or_else(|_| std::env::var("BACKUP_GITHUB_TOKEN"))
        .ok()?
        .trim()
        .to_string();
    let gist_id = std::env::var("GITHUB_GIST_ID")
        .or_else(|_| std::env::var("BACKUP_GIST_ID"))
        .ok()?
        .trim()
        .to_string();
    if token.is_empty() || gist_id.is_empty() {
        None
    } else {
        Some((token, gist_id))
    }
}

pub async fn restore_from_gist(db: &Database, tokens_path: &str) -> Result<bool> {
    let Some((token, gist_id)) = gist_configured() else {
        return Ok(false);
    };

    let client = Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()?;
    let url = format!("https://api.github.com/gists/{}", gist_id);
    let resp = client
        .get(&url)
        .header("User-Agent", "classroom-helper")
        .bearer_auth(&token)
        .send()
        .await?;

    if !resp.status().is_success() {
        return Err(anyhow!("GitHub Gist GET {}", resp.status()));
    }

    let val: Value = resp.json().await?;
    let Some(content) = val["files"]["classroom_backup.json"]["content"].as_str() else {
        return Ok(false);
    };
    if content.trim().is_empty() {
        return Ok(false);
    }

    let backup: BackupData = serde_json::from_str(content)?;
    db.import_backup(&backup, tokens_path)?;
    Ok(true)
}

pub async fn push_to_gist(db: &Database, tokens_path: &str) -> Result<()> {
    let Some((token, gist_id)) = gist_configured() else {
        return Ok(());
    };

    let data = db.export_backup(tokens_path)?;
    let content = serde_json::to_string(&data)?;

    let client = Client::builder()
        .timeout(std::time::Duration::from_secs(25))
        .build()?;
    let url = format!("https://api.github.com/gists/{}", gist_id);
    let body = json!({
        "files": {
            "classroom_backup.json": {
                "content": content
            }
        }
    });

    let resp = client
        .patch(&url)
        .header("User-Agent", "classroom-helper")
        .bearer_auth(&token)
        .json(&body)
        .send()
        .await?;

    if !resp.status().is_success() {
        return Err(anyhow!("GitHub Gist PATCH {}", resp.status()));
    }
    Ok(())
}
