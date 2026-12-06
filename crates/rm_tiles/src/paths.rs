//! Caminhos padrão de configuração e dados locais do `RustMaps`.

use directories::BaseDirs;
use std::path::PathBuf;

const APP_DIR_NAME: &str = "RustMaps";

/// Diretório de configuração do usuário (Windows: `%APPDATA%\RustMaps`).
#[must_use]
pub fn config_dir() -> PathBuf {
    BaseDirs::new().map_or_else(
        || PathBuf::from(".").join(APP_DIR_NAME),
        |dirs| dirs.config_dir().join(APP_DIR_NAME),
    )
}

/// Diretório de dados locais e cache (Windows: `%LOCALAPPDATA%\RustMaps`).
#[must_use]
pub fn local_data_dir() -> PathBuf {
    BaseDirs::new().map_or_else(
        || PathBuf::from(".").join(APP_DIR_NAME),
        |dirs| dirs.data_local_dir().join(APP_DIR_NAME),
    )
}

/// Caminho padrão do banco de cache de tiles (`%LOCALAPPDATA%\RustMaps\cache.sqlite`).
#[must_use]
pub fn default_cache_db_path() -> PathBuf {
    local_data_dir().join("cache.sqlite")
}

/// Caminho padrão do catálogo editável de basemaps (`%APPDATA%\RustMaps\basemaps.json`).
#[must_use]
pub fn default_basemaps_path() -> PathBuf {
    config_dir().join("basemaps.json")
}
