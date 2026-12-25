use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::keymap::{action_from_name, parse_key_spec};

pub const MIN_FONT_SIZE: f32 = 10.0;
pub const MAX_FONT_SIZE: f32 = 24.0;
pub const DEFAULT_FONT_SIZE: f32 = 14.0;

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Default, Deserialize, Serialize,
)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Config {
    pub theme: ThemeMode,
    pub font_size: f32,
    pub show_hidden: bool,
    pub three_pane: bool,
    pub keys: BTreeMap<String, String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: ThemeMode::Dark,
            font_size: DEFAULT_FONT_SIZE,
            show_hidden: false,
            three_pane: false,
            keys: BTreeMap::new(),
        }
    }
}

impl Config {
    pub fn load_from(path: &Path) -> (Config, Option<String>) {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return (Config::default(), None);
            }
            Err(err) => {
                return (
                    Config::default(),
                    Some(format!(
                        "无法读取配置文件 {}: {err}，已使用默认配置",
                        path.display()
                    )),
                );
            }
        };
        let mut config: Config = match toml::from_str(&text) {
            Ok(config) => config,
            Err(err) => {
                return (
                    Config::default(),
                    Some(format!(
                        "配置文件解析失败，已使用默认配置: {err}"
                    )),
                );
            }
        };
        config.font_size = clamp_font_size(config.font_size);
        let mut invalid = Vec::new();
        config.keys.retain(|name, spec| {
            if action_from_name(name).is_none() {
                invalid.push(format!("未知动作 `{name}`"));
                return false;
            }
            if parse_key_spec(spec).is_none() {
                invalid.push(format!(
                    "动作 `{name}` 的键位 `{spec}` 无效"
                ));
                return false;
            }
            true
        });
        let warning = if invalid.is_empty() {
            None
        } else {
            Some(format!(
                "配置文件中的部分键位已忽略: {}",
                invalid.join("；")
            ))
        };
        (config, warning)
    }
}

pub fn clamp_font_size(size: f32) -> f32 {
    if size.is_finite() {
        size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE)
    } else {
        DEFAULT_FONT_SIZE
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keymap::parse_key_spec;
    use egui::{Key, Modifiers};
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "wyazi-config-test-{}-{id}",
                std::process::id()
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn parses_valid_toml_with_keys() {
        let tmp = TempDir::new();
        let path = tmp.0.join("wyazi.toml");
        fs::write(
            &path,
            r#"
theme = "light"
font_size = 16.0
show_hidden = true
three_pane = true

[keys]
new_tab = "n"
toggle_three_pane = "\\"
"#,
        )
        .unwrap();
        let (config, warning) = Config::load_from(&path);
        assert!(warning.is_none());
        assert_eq!(config.theme, ThemeMode::Light);
        assert_eq!(config.font_size, 16.0);
        assert!(config.show_hidden);
        assert!(config.three_pane);
        assert_eq!(config.keys.get("new_tab").map(String::as_str), Some("n"));
        assert_eq!(
            config.keys.get("toggle_three_pane").map(String::as_str),
            Some("\\")
        );
    }

    #[test]
    fn missing_file_returns_default_without_warning() {
        let tmp = TempDir::new();
        let path = tmp.0.join("does-not-exist.toml");
        let (config, warning) = Config::load_from(&path);
        assert!(warning.is_none());
        assert_eq!(config, Config::default());
        assert_eq!(config.theme, ThemeMode::Dark);
        assert_eq!(config.font_size, 14.0);
        assert!(!config.show_hidden);
        assert!(!config.three_pane);
    }

    #[test]
    fn clamps_font_size_into_supported_range() {
        let tmp = TempDir::new();
        let path = tmp.0.join("wyazi.toml");
        fs::write(&path, "font_size = 99.0\n").unwrap();
        let (config, warning) = Config::load_from(&path);
        assert!(warning.is_none());
        assert_eq!(config.font_size, 24.0);

        fs::write(&path, "font_size = 2.0\n").unwrap();
        let (config, _) = Config::load_from(&path);
        assert_eq!(config.font_size, 10.0);

        fs::write(&path, "font_size = 18.5\n").unwrap();
        let (config, _) = Config::load_from(&path);
        assert_eq!(config.font_size, 18.5);
    }

    #[test]
    fn invalid_toml_falls_back_to_default_with_warning() {
        let tmp = TempDir::new();
        let path = tmp.0.join("wyazi.toml");
        fs::write(&path, "theme = [not valid\n").unwrap();
        let (config, warning) = Config::load_from(&path);
        assert_eq!(config, Config::default());
        let warning = warning.expect("warning expected");
        assert!(warning.contains("解析失败"));
    }

    #[test]
    fn invalid_key_is_skipped_while_other_config_is_kept() {
        let tmp = TempDir::new();
        let path = tmp.0.join("wyazi.toml");
        fs::write(
            &path,
            r#"
theme = "light"
font_size = 18.0

[keys]
new_tab = "n"
open_history = "Ctrl+NotAKey"
unknown_action = "x"
open_bookmarks = "b"
"#,
        )
        .unwrap();
        let (config, warning) = Config::load_from(&path);
        let warning = warning.expect("warning expected");
        assert!(warning.contains("open_history"));
        assert!(warning.contains("unknown_action"));
        assert_eq!(config.theme, ThemeMode::Light);
        assert_eq!(config.font_size, 18.0);
        assert_eq!(config.keys.get("new_tab").map(String::as_str), Some("n"));
        assert_eq!(config.keys.get("open_bookmarks").map(String::as_str), Some("b"));
        assert!(!config.keys.contains_key("open_history"));
        assert!(!config.keys.contains_key("unknown_action"));
    }

    #[test]
    fn key_spec_parses_single_shift_and_ctrl_shift() {
        let plain = parse_key_spec("j").expect("single key");
        assert_eq!(plain.key, Key::J);
        assert!(!plain.ctrl && !plain.shift && !plain.alt);

        let shifted = parse_key_spec("G").expect("shift key");
        assert_eq!(shifted.key, Key::G);
        assert!(shifted.shift && !shifted.ctrl && !shifted.alt);

        let combo = parse_key_spec("Ctrl+Shift+t").expect("combo");
        assert_eq!(combo.key, Key::T);
        assert!(combo.ctrl && combo.shift && !combo.alt);

        let ctrl_only = parse_key_spec("Ctrl+r").expect("ctrl combo");
        assert_eq!(ctrl_only.key, Key::R);
        assert!(ctrl_only.ctrl && !ctrl_only.shift && !ctrl_only.alt);

        let alt = parse_key_spec("Alt+b").expect("alt combo");
        assert_eq!(alt.key, Key::B);
        assert!(alt.alt && !alt.ctrl && !alt.shift);

        let space = parse_key_spec("Space").expect("space");
        assert_eq!(space.key, Key::Space);
        assert_eq!(space.modifiers(), Modifiers::NONE);

        let backslash = parse_key_spec("\\").expect("backslash");
        assert_eq!(backslash.key, Key::Backslash);

        assert!(parse_key_spec("").is_none());
        assert!(parse_key_spec("Ctrl+").is_none());
        assert!(parse_key_spec("Hyper+x").is_none());
        assert!(parse_key_spec("Ctrl+NotAKey").is_none());
    }
}
