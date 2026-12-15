use crate::core::action::*;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub placement: Option<(i32, i32, u32, u32)>,
    #[serde(default)]
    pub recent: Vec<TargetIdentity>,
    pub light: bool,
    pub close_to_tray: bool,
    pub start_hidden: bool,
    pub log_level: String,
    pub hotkeys: Vec<String>,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            placement: None,
            recent: vec![],
            light: false,
            close_to_tray: false,
            start_hidden: false,
            log_level: "info".into(),
            hotkeys: default_hotkeys(),
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Catalog {
    pub version: u32,
    pub settings: Settings,
    pub profiles: Vec<Profile>,
    pub active: String,
}
impl Default for Catalog {
    fn default() -> Self {
        let p = Profile::fresh();
        Self {
            version: 1,
            settings: Settings::default(),
            active: p.id.clone(),
            profiles: vec![p],
        }
    }
}
pub struct Store {
    pub root: PathBuf,
}
impl Store {
    pub fn user() -> AppResult<Self> {
        let base = std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is unavailable")?;
        Self::at(PathBuf::from(base).join("AUTO_CLICK"))
    }
    pub fn at(root: PathBuf) -> AppResult<Self> {
        fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        Ok(Self { root })
    }
    pub fn load(&self) -> AppResult<(Catalog, Option<String>)> {
        let path = self.root.join("catalog.json");
        if !path.exists() {
            return Ok((Catalog::default(), None));
        }
        match read_catalog(&path) {
            Ok(c) => Ok((c, None)),
            Err(e) => {
                // Preserve the bad file before recovery, never silently overwrite it.
                let recovery = self.root.join(format!("catalog.corrupt-{}.json", id()));
                fs::copy(&path, &recovery).map_err(|e| e.to_string())?;
                let c = read_catalog(&self.root.join("catalog.backup.json")).unwrap_or_default();
                Ok((
                    c,
                    Some(format!(
                        "Recovered configuration: {e}. Original saved at {}",
                        recovery.display()
                    )),
                ))
            }
        }
    }
    pub fn save(&self, c: &Catalog) -> AppResult<()> {
        validate_catalog(c)?;
        let path = self.root.join("catalog.json");
        if path.exists() && read_catalog(&path).is_ok() {
            fs::copy(&path, self.root.join("catalog.backup.json")).map_err(|e| e.to_string())?;
        }
        atomic_write(&path, &serde_json::to_vec(c).map_err(|e| e.to_string())?)
    }
    pub fn import(path: &Path) -> AppResult<Profile> {
        let bytes = limited_read(path)?;
        let mut p: Profile =
            serde_json::from_slice(&bytes).map_err(|e| format!("Invalid profile JSON: {e}"))?;
        p.validate(&[])?;
        validate_hotkeys(&p.hotkeys)?;
        p.prepare();
        p.id = id();
        p.modified = now();
        Ok(p)
    }
    pub fn export(path: &Path, p: &Profile) -> AppResult<()> {
        p.validate(&[])?;
        atomic_write(path, &serde_json::to_vec(p).map_err(|e| e.to_string())?)
    }
}
fn limited_read(path: &Path) -> AppResult<Vec<u8>> {
    if fs::metadata(path).map_err(|e| e.to_string())?.len() > 32 * 1024 * 1024 {
        return Err("JSON file exceeds 32 MiB".into());
    }
    fs::read(path).map_err(|e| e.to_string())
}
fn read_catalog(path: &Path) -> AppResult<Catalog> {
    let mut c: Catalog = serde_json::from_slice(&limited_read(path)?).map_err(|e| e.to_string())?;
    validate_catalog(&c)?;
    let mut seen = std::collections::HashSet::new();
    for p in &mut c.profiles {
        p.prepare();
        if p.id.is_empty() || !seen.insert(p.id.clone()) {
            p.id = id();
        }
    }
    Ok(c)
}
fn validate_catalog(c: &Catalog) -> AppResult<()> {
    if c.version != 1 {
        return Err("Unsupported catalog version; migration is required".into());
    }
    if c.profiles.is_empty()
        || c.profiles.len() > 1000
        || !(6..=7).contains(&c.settings.hotkeys.len())
    {
        return Err("Invalid catalog".into());
    }
    for p in &c.profiles {
        p.validate(&[])?;
        validate_hotkeys(&p.hotkeys)?;
    }
    Ok(())
}
pub fn validate_hotkeys(keys: &[String]) -> AppResult<()> {
    let mut seen = vec![];
    for text in keys {
        let (mods, key) = crate::platform::parse_hotkey(text)?;
        if seen.contains(&(mods.0, key)) {
            return Err("Duplicate profile hotkeys".into());
        }
        seen.push((mods.0, key));
    }
    Ok(())
}
fn atomic_write(path: &Path, bytes: &[u8]) -> AppResult<()> {
    if bytes.len() > 32 * 1024 * 1024 {
        return Err("File exceeds 32 MiB. Export large profiles separately before saving.".into());
    }
    use std::io::Write;
    let temp = path.with_extension(format!("{}.tmp", id()));
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .map_err(|e| e.to_string())?;
    f.write_all(bytes)
        .and_then(|()| f.sync_all())
        .map_err(|e| e.to_string())?;
    drop(f);
    crate::platform::replace_file(&temp, path).inspect_err(|_| {
        let _ = fs::remove_file(&temp);
    })
}
