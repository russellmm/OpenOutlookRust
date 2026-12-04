use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Standard cross-platform OpenOutlook directory layout.
///
/// - Linux/macOS:
///   - Config: `$XDG_CONFIG_HOME/OpenOutlook` (fallback `~/.config/OpenOutlook`)
///   - Data:   `$XDG_DATA_HOME/OpenOutlook` (fallback `~/.local/share/OpenOutlook`)
///   - State:  `$XDG_STATE_HOME/OpenOutlook` (fallback `~/.local/state/OpenOutlook`)
/// - Windows:
///   - Config: `%APPDATA%\OpenOutlook`
///   - Data:   `%LOCALAPPDATA%\OpenOutlook`
///   - State:  `%LOCALAPPDATA%\OpenOutlook\state`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub state_dir: PathBuf,
}

impl AppPaths {
    /// Resolves paths from standard OS environment variables.
    pub fn resolve() -> io::Result<Self> {
        #[cfg(target_os = "windows")]
        {
            let appdata = std::env::var_os("APPDATA")
                .map(PathBuf::from)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "APPDATA is not set"))?;
            let local_appdata = std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(|| appdata.clone());
            Ok(Self {
                config_dir: appdata.join("OpenOutlook"),
                data_dir: local_appdata.join("OpenOutlook"),
                state_dir: local_appdata.join("OpenOutlook").join("state"),
            })
        }

        #[cfg(not(target_os = "windows"))]
        {
            let home = std::env::var_os("HOME")
                .map(PathBuf::from)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "HOME is not set"))?;
            let config_base = env_non_empty_path("XDG_CONFIG_HOME")
                .unwrap_or_else(|| home.join(".config"));
            let data_base = env_non_empty_path("XDG_DATA_HOME")
                .unwrap_or_else(|| home.join(".local").join("share"));
            let state_base = env_non_empty_path("XDG_STATE_HOME")
                .unwrap_or_else(|| home.join(".local").join("state"));
            Ok(Self {
                config_dir: config_base.join("OpenOutlook"),
                data_dir: data_base.join("OpenOutlook"),
                state_dir: state_base.join("OpenOutlook"),
            })
        }
    }

    /// Creates an [`AppPaths`] rooted under a custom base directory (useful in tests).
    pub fn from_root(root: impl AsRef<Path>) -> Self {
        let root = root.as_ref();
        Self {
            config_dir: root.join("config"),
            data_dir: root.join("data"),
            state_dir: root.join("state"),
        }
    }

    pub fn settings_file(&self) -> PathBuf {
        self.config_dir.join("settings.json")
    }

    pub fn junk_keywords_file(&self) -> PathBuf {
        self.config_dir.join("junk-keywords.json")
    }

    pub fn junk_lists_file(&self) -> PathBuf {
        self.config_dir.join("junk-lists.json")
    }

    pub fn mirrors_dir(&self) -> PathBuf {
        self.data_dir.join("mirrors")
    }

    /// Ensures config, data, mirrors, and state directories exist with `0700` permissions on Unix.
    pub fn ensure_all(&self) -> io::Result<()> {
        ensure_private_dir(&self.config_dir)?;
        ensure_private_dir(&self.data_dir)?;
        ensure_private_dir(&self.mirrors_dir())?;
        ensure_private_dir(&self.state_dir)?;
        Ok(())
    }
}

#[cfg(not(target_os = "windows"))]
fn env_non_empty_path(key: &str) -> Option<PathBuf> {
    let val = std::env::var_os(key)?;
    if val.is_empty() {
        None
    } else {
        Some(PathBuf::from(val))
    }
}

/// Creates `path` (and parents) and restricts it to owner-only (`0700`) on Unix.
pub fn ensure_private_dir(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}
