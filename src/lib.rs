#![forbid(unsafe_code)]
// SPDX-License-Identifier: GPL-3.0-or-later
//! SigmaOS-module-blacklist: real kernel module blacklist management.
//!
//! Manages `blacklist <module>` / `install <module> /bin/false` /
//! `options <module> …` directives across `/etc/modprobe.d/*.conf`
//! (`SIGMAOS_MODPROBE_D_DIR` override). Reads existing rules,
//! adds/removes entries in a managed file
//! (`SIGMAOS_MODULE_BLACKLIST_FILE`, default
//! `zz-sigmaos-blacklist.conf`), and validates module names against
//! the kernel module naming rules.

use std::fmt;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub enum BlacklistError {
    Io(std::io::Error),
    InvalidModule(String),
    NotFound(String),
    Backend(&'static str),
}

impl fmt::Display for BlacklistError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "io error: {e}"),
            Self::InvalidModule(m) => write!(f, "invalid module name {m:?}"),
            Self::NotFound(m) => write!(f, "module {m:?} not blacklisted"),
            Self::Backend(t) => write!(f, "{t} not available"),
        }
    }
}

impl std::error::Error for BlacklistError {}

impl From<std::io::Error> for BlacklistError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// One directive found in a modprobe.d file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleRule {
    /// `blacklist`, `install`, `remove`, `options`, `softdep`, `alias`.
    pub directive: String,
    /// Module name the directive applies to.
    pub module: String,
    /// Remaining arguments (e.g. `/bin/false`, option key=vals).
    pub args: String,
    /// Source file name (basename).
    pub file: String,
    /// 1-based line number.
    pub line: usize,
}

/// Validate a kernel module name: `[a-zA-Z0-9_-]+`, no path chars.
pub fn validate_module(name: &str) -> Result<(), BlacklistError> {
    let n = name.trim();
    if n.is_empty()
        || n.len() > 64
        || !n
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(BlacklistError::InvalidModule(name.to_string()));
    }
    Ok(())
}

/// Blacklist manager over modprobe.d.
pub struct ModuleBlacklist {
    conf_dir: PathBuf,
    managed_file: PathBuf,
    modules_dir: PathBuf,
}

impl ModuleBlacklist {
    pub fn new() -> Self {
        let conf_dir = std::env::var_os("SIGMAOS_MODPROBE_D_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/etc/modprobe.d"));
        Self {
            managed_file: std::env::var_os("SIGMAOS_MODULE_BLACKLIST_FILE")
                .map(PathBuf::from)
                .unwrap_or_else(|| conf_dir.join("zz-sigmaos-blacklist.conf")),
            modules_dir: std::env::var_os("SIGMAOS_MODULES_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/lib/modules")),
            conf_dir,
        }
    }

    /// List all modules loadable on the running kernel
    /// (`/lib/modules/$(uname -r)`), if present.
    pub fn available_modules(&self) -> Vec<String> {
        let kernel = std::fs::read_to_string("/proc/sys/kernel/osrelease")
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let mut out = Vec::new();
        let base = self.modules_dir.join(&kernel);
        let Ok(entries) = std::fs::read_dir(&base) else {
            return out;
        };
        for ent in entries.flatten() {
            let p = ent.path();
            if p.extension().map(|e| e == "ko").unwrap_or(false)
                || p.to_string_lossy().ends_with(".ko.xz")
                || p.to_string_lossy().ends_with(".ko.zst")
            {
                if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                    out.push(stem.trim_end_matches(".ko").to_string());
                }
            }
        }
        out.sort();
        out
    }

    /// Parse all rules across conf_dir (and the managed file).
    pub fn rules(&self) -> Result<Vec<ModuleRule>, BlacklistError> {
        let mut out = Vec::new();
        let mut files: Vec<PathBuf> = std::fs::read_dir(&self.conf_dir)
            .map(|d| d.flatten().map(|e| e.path()).collect())
            .unwrap_or_default();
        files.sort();
        for path in &files {
            if path.extension().map(|e| e != "conf").unwrap_or(true) {
                continue;
            }
            let fname = path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            parse_conf(path, &fname, &mut out);
        }
        // Managed file may live outside conf_dir via env override.
        if !files.contains(&self.managed_file) {
            if let Some(fname) = self
                .managed_file
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
            {
                parse_conf(&self.managed_file, &fname, &mut out);
            }
        }
        Ok(out)
    }

    /// All `blacklist` rules (module names).
    pub fn blacklisted(&self) -> Result<Vec<String>, BlacklistError> {
        Ok(self
            .rules()?
            .into_iter()
            .filter(|r| r.directive == "blacklist")
            .map(|r| r.module)
            .collect())
    }

    /// Add `blacklist <module>` to the managed file.
    pub fn blacklist(&self, module: &str) -> Result<(), BlacklistError> {
        validate_module(module)?;
        let mut text = std::fs::read_to_string(&self.managed_file).unwrap_or_default();
        if text.lines().any(|l| {
            let t = l.trim();
            !t.starts_with('#')
                && t.split_whitespace().next() == Some("blacklist")
                && t.split_whitespace().nth(1) == Some(module)
        }) {
            return Ok(());
        }
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&format!("blacklist {module}\n"));
        if let Some(p) = self.managed_file.parent() {
            std::fs::create_dir_all(p)?;
        }
        std::fs::write(&self.managed_file, text)?;
        Ok(())
    }

    /// Remove `blacklist <module>` lines from the managed file.
    /// Returns number of lines removed.
    pub fn unblacklist(&self, module: &str) -> Result<usize, BlacklistError> {
        validate_module(module)?;
        let text = std::fs::read_to_string(&self.managed_file).unwrap_or_default();
        let mut kept = Vec::new();
        let mut removed = 0usize;
        for line in text.lines() {
            let t = line.trim();
            let is_target = !t.starts_with('#')
                && t.split_whitespace().next() == Some("blacklist")
                && t.split_whitespace().nth(1) == Some(module);
            if is_target {
                removed += 1;
            } else {
                kept.push(line.to_string());
            }
        }
        if removed > 0 {
            std::fs::write(&self.managed_file, kept.join("\n") + "\n")?;
        }
        if removed == 0 {
            return Err(BlacklistError::NotFound(module.to_string()));
        }
        Ok(removed)
    }

    /// Check whether `module` is blacklisted anywhere in modprobe.d.
    pub fn is_blacklisted(&self, module: &str) -> Result<bool, BlacklistError> {
        validate_module(module)?;
        Ok(self
            .rules()?
            .iter()
            .any(|r| r.directive == "blacklist" && r.module == module))
    }

    /// Check if a module is currently loaded (`/proc/modules`).
    pub fn is_loaded(&self, module: &str) -> bool {
        std::fs::read_to_string("/proc/modules")
            .map(|t| {
                t.lines()
                    .any(|l| l.split_whitespace().next() == Some(module))
            })
            .unwrap_or(false)
    }
}

/// Parse one modprobe.d file into rules, appending to `out`.
fn parse_conf(path: &Path, fname: &str, out: &mut Vec<ModuleRule>) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    for (i, line) in text.lines().enumerate() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let f: Vec<&str> = t.split_whitespace().collect();
        if f.len() < 2 {
            continue;
        }
        out.push(ModuleRule {
            directive: f[0].to_string(),
            module: f[1].to_string(),
            args: f[2..].join(" "),
            file: fname.to_string(),
            line: i + 1,
        });
    }
}

impl Default for ModuleBlacklist {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sigmaos-mbl-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn test_blacklist_roundtrip() {
        let d = make_dir("rt");
        let mb = ModuleBlacklist {
            conf_dir: d.clone(),
            managed_file: d.join("zz-sigmaos-blacklist.conf"),
            modules_dir: d.join("modules"),
        };
        mb.blacklist("snd_hda_intel").unwrap();
        mb.blacklist("nouveau").unwrap();
        // idempotent
        mb.blacklist("nouveau").unwrap();
        let bl = mb.blacklisted().unwrap();
        assert!(bl.contains(&"snd_hda_intel".to_string()));
        assert!(bl.contains(&"nouveau".to_string()));
        assert!(mb.is_blacklisted("nouveau").unwrap());
        assert_eq!(mb.unblacklist("nouveau").unwrap(), 1);
        assert!(!mb.is_blacklisted("nouveau").unwrap());
        assert!(mb.unblacklist("nouveau").is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn test_parse_existing_conf() {
        let d = make_dir("parse");
        std::fs::write(
            d.join("blacklist.conf"),
            "# comment\nblacklist pcspkr\ninstall snd_hda_intel /bin/false\noptions usbcore autosuspend=2\n",
        )
        .unwrap();
        let mb = ModuleBlacklist {
            conf_dir: d.clone(),
            managed_file: d.join("managed.conf"),
            modules_dir: d.join("modules"),
        };
        let rules = mb.rules().unwrap();
        assert_eq!(rules.len(), 3);
        assert!(rules.iter().any(|r| r.directive == "install"
            && r.module == "snd_hda_intel"
            && r.args == "/bin/false"));
        let bl = mb.blacklisted().unwrap();
        assert_eq!(bl, ["pcspkr"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn test_validate_module() {
        assert!(validate_module("snd_hda_intel").is_ok());
        assert!(validate_module("../evil").is_err());
        assert!(validate_module("a b").is_err());
        assert!(validate_module("").is_err());
    }
}
