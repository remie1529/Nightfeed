//! Reads and manages Nightfeed's shared Addons directory (`%APPDATA%\Nightfeed\addons\`).
//! Preserves Electron's `state.json` and `settings.json` losslessly so switching between
//! Stable (Electron) and Beta (Rust) keeps every installed addon and its configuration intact.

use crate::store::app_data_dir;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

const CATALOG_URL: &str =
    "https://raw.githubusercontent.com/remie1529/Nightfeed/main/addons/catalog.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordedAddon {
    pub id: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_store")]
    pub source: String,
    #[serde(default)]
    pub dir_name: String,
}

fn default_true() -> bool {
    true
}
fn default_store() -> String {
    "store".into()
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct AddonsStateFile {
    #[serde(default)]
    addons: Vec<RecordedAddon>,
}

#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
struct AddonManifest {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    author: String,
}

#[derive(Debug, Clone)]
pub struct InstalledAddonInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub author: String,
    pub enabled: bool,
    pub source: String,
}

#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
pub struct CatalogAddonInfo {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author: String,
}

pub fn addons_dir() -> PathBuf {
    app_data_dir().join("addons")
}

fn state_path() -> PathBuf {
    addons_dir().join("state.json")
}

fn settings_path() -> PathBuf {
    addons_dir().join("settings.json")
}

pub fn list_installed_addons() -> Vec<InstalledAddonInfo> {
    let raw = match std::fs::read_to_string(state_path()) {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };
    let state: AddonsStateFile = serde_json::from_str(&raw).unwrap_or_default();
    let mut out = Vec::new();
    for rec in state.addons {
        let dir_name = if rec.dir_name.trim().is_empty() {
            rec.id.clone()
        } else {
            rec.dir_name.clone()
        };
        let manifest_path = addons_dir().join(&dir_name).join("addon.json");
        let manifest = std::fs::read_to_string(&manifest_path)
            .ok()
            .and_then(|s| serde_json::from_str::<AddonManifest>(&s).ok());
        out.push(InstalledAddonInfo {
            id: rec.id.clone(),
            name: manifest
                .as_ref()
                .map(|m| m.name.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| rec.id.clone()),
            version: manifest
                .as_ref()
                .map(|m| m.version.clone())
                .unwrap_or_else(|| "—".into()),
            description: manifest
                .as_ref()
                .map(|m| m.description.clone())
                .unwrap_or_default(),
            author: manifest
                .as_ref()
                .map(|m| m.author.clone())
                .unwrap_or_default(),
            enabled: rec.enabled,
            source: rec.source,
        });
    }
    out
}

pub fn set_addon_enabled(id: &str, enabled: bool) -> Result<()> {
    let raw = std::fs::read_to_string(state_path()).unwrap_or_else(|_| r#"{"addons":[]}"#.into());
    let mut state: AddonsStateFile = serde_json::from_str(&raw).unwrap_or_default();
    for rec in &mut state.addons {
        if rec.id == id {
            rec.enabled = enabled;
        }
    }
    let _ = std::fs::create_dir_all(addons_dir());
    std::fs::write(state_path(), serde_json::to_string_pretty(&state)?)?;
    Ok(())
}

pub fn read_addon_settings() -> HashMap<String, HashMap<String, String>> {
    std::fs::read_to_string(settings_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn write_addon_settings(all: &HashMap<String, HashMap<String, String>>) -> Result<()> {
    let _ = std::fs::create_dir_all(addons_dir());
    std::fs::write(settings_path(), serde_json::to_string_pretty(all)?)?;
    Ok(())
}

pub fn set_addon_setting(addon_id: &str, key: &str, value: &str) -> Result<()> {
    let mut all = read_addon_settings();
    let entry = all.entry(addon_id.to_string()).or_default();
    if value.is_empty() {
        entry.remove(key);
    } else {
        entry.insert(key.to_string(), value.to_string());
    }
    write_addon_settings(&all)
}

pub async fn fetch_catalog() -> Result<Vec<CatalogAddonInfo>> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .user_agent("Nightfeed/3.0")
        .build()?;
    let val: serde_json::Value = client
        .get(CATALOG_URL)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let list_val = val
        .get("addons")
        .cloned()
        .unwrap_or(val);
    let parsed: Vec<CatalogAddonInfo> = serde_json::from_value(list_val).unwrap_or_default();
    Ok(parsed)
}
