//! Mods que s'instal·len dins del joc, per als jocs on un trainer de memòria no serveix
//! (p. ex. els Electron, on els valors són al heap de V8 i es mouen). Els fitxers van dins
//! de l'executable de Trainer Lab i s'escriuen a la carpeta de mods del joc.

use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;
use ts_rs::TS;

use crate::error::{AppError, AppResult};
use crate::games::GameEntry;

struct GameMod {
    id: &'static str,
    name: &'static str,
    steam_app_id: &'static str,
    /// Carpeta del mod, relativa a la del joc
    dest: &'static str,
    keys: &'static [(&'static str, &'static str)],
    files: &'static [(&'static str, &'static str)],
}

const MODS: &[GameMod] = &[GameMod {
    id: "cookie-clicker",
    name: "Cookie Clicker",
    steam_app_id: "1454400",
    dest: r"resources\app\mods\local\trainerLab",
    keys: &[
        ("F5", "+1 milió de galetes"),
        ("F6", "Galetes infinites (activa/desactiva)"),
        ("F7", "Apareix una galeta daurada"),
    ],
    files: &[
        ("info.txt", include_str!("../../mods/cookie-clicker/info.txt")),
        ("main.js", include_str!("../../mods/cookie-clicker/main.js")),
    ],
}];

#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GameModView {
    pub id: String,
    pub name: String,
    /// Tecla i què fa, dins del joc
    pub keys: Vec<(String, String)>,
    /// Carpeta del joc, si està instal·lat
    pub game_dir: Option<String>,
    /// La versió actual del mod ja és a la carpeta del joc
    pub installed: bool,
}

fn game_dir(m: &GameMod, games: &[GameEntry]) -> Option<PathBuf> {
    let id = format!("steam:{}", m.steam_app_id);
    games.iter().find(|g| g.id == id).map(|g| PathBuf::from(&g.install_dir))
}

fn is_installed(m: &GameMod, dir: &Path) -> bool {
    let dest = dir.join(m.dest);
    m.files.iter().all(|(name, body)| fs::read_to_string(dest.join(name)).is_ok_and(|s| s == *body))
}

pub fn list(games: &[GameEntry]) -> Vec<GameModView> {
    MODS.iter()
        .map(|m| {
            let dir = game_dir(m, games);
            GameModView {
                id: m.id.into(),
                name: m.name.into(),
                keys: m.keys.iter().map(|(k, a)| (k.to_string(), a.to_string())).collect(),
                installed: dir.as_deref().is_some_and(|d| is_installed(m, d)),
                game_dir: dir.map(|d| d.display().to_string()),
            }
        })
        .collect()
}

pub fn install(id: &str, games: &[GameEntry]) -> AppResult<()> {
    let m = MODS.iter().find(|m| m.id == id).ok_or_else(|| AppError::InvalidValue(format!("mod desconegut «{id}»")))?;
    let dir = game_dir(m, games).ok_or_else(|| AppError::InvalidValue(format!("{} no està instal·lat", m.name)))?;
    let dest = dir.join(m.dest);
    let io = |e: std::io::Error| AppError::Os(format!("{}: {e}", dest.display()));
    fs::create_dir_all(&dest).map_err(io)?;
    for (name, body) in m.files {
        fs::write(dest.join(name), body).map_err(io)?;
    }
    tracing::info!(mod_id = id, dest = %dest.display(), "mod instal·lat");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::games::Store;

    #[test]
    fn install_writes_files_and_list_reports_it() {
        let dir = std::env::temp_dir().join(format!("trainerlab-mod-{}", std::process::id()));
        let games = [GameEntry::new(Store::Steam, "1454400", "Cookie Clicker", &dir, None)];

        assert!(!list(&games)[0].installed);
        assert!(!list(&[])[0].installed && list(&[])[0].game_dir.is_none());
        assert!(install("cookie-clicker", &[]).is_err());

        install("cookie-clicker", &games).unwrap();
        assert!(list(&games)[0].installed);
        assert!(dir.join(r"resources\app\mods\local\trainerLab\main.js").exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
