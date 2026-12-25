use std::path::PathBuf;

use clipboard_rs::{Clipboard, ClipboardContext};

pub trait FileClipboard: Send + Sync {
    fn get_files(&self) -> Result<Vec<PathBuf>, String>;
    fn set_files(&self, paths: &[PathBuf]) -> Result<(), String>;
}

pub struct SystemFileClipboard;

impl FileClipboard for SystemFileClipboard {
    fn get_files(&self) -> Result<Vec<PathBuf>, String> {
        let ctx = ClipboardContext::new().map_err(|err| err.to_string())?;
        let raw = ctx.get_files().map_err(|err| err.to_string())?;
        let mut paths = Vec::new();
        for item in raw {
            let Some(path) = parse_clipboard_path(&item) else {
                continue;
            };
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
        Ok(paths)
    }

    fn set_files(&self, paths: &[PathBuf]) -> Result<(), String> {
        let ctx = ClipboardContext::new().map_err(|err| err.to_string())?;
        let files: Vec<String> = paths
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        ctx.set_files(files).map_err(|err| err.to_string())
    }
}

pub struct NoopFileClipboard;

impl FileClipboard for NoopFileClipboard {
    fn get_files(&self) -> Result<Vec<PathBuf>, String> {
        Ok(Vec::new())
    }

    fn set_files(&self, _paths: &[PathBuf]) -> Result<(), String> {
        Ok(())
    }
}

pub fn parse_clipboard_path(raw: &str) -> Option<PathBuf> {
    let trimmed = trim_quotes(raw.trim());
    if trimmed.is_empty() {
        return None;
    }
    let Some(rest) = trimmed.strip_prefix("file://") else {
        return Some(PathBuf::from(trimmed));
    };
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let decoded = percent_decode(rest)?;
    let normalized = strip_windows_drive_slash(&decoded);
    if normalized.is_empty() {
        return None;
    }
    Some(PathBuf::from(normalized))
}

fn trim_quotes(mut text: &str) -> &str {
    loop {
        let bytes = text.as_bytes();
        if bytes.len() < 2 {
            return text;
        }
        let first = bytes[0];
        let last = bytes[bytes.len() - 1];
        let matching = (first == b'"' && last == b'"')
            || (first == b'\'' && last == b'\'');
        if !matching {
            return text;
        }
        text = &text[1..text.len() - 1];
    }
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let high = hex_value(bytes[index + 1]);
            let low = hex_value(bytes[index + 2]);
            if let (Some(high), Some(low)) = (high, low) {
                out.push((high << 4) | low);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8(out).ok()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn strip_windows_drive_slash(path: &str) -> &str {
    let bytes = path.as_bytes();
    if bytes.len() >= 3
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b':'
    {
        &path[1..]
    } else {
        path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_plain_posix_and_windows_paths() {
        assert_eq!(
            parse_clipboard_path("/Users/me/notes.txt"),
            Some(PathBuf::from("/Users/me/notes.txt"))
        );
        assert_eq!(
            parse_clipboard_path("  /Users/me/notes.txt  "),
            Some(PathBuf::from("/Users/me/notes.txt"))
        );
        assert_eq!(
            parse_clipboard_path("\"/Users/me/notes.txt\""),
            Some(PathBuf::from("/Users/me/notes.txt"))
        );
        assert_eq!(
            parse_clipboard_path("C:\\Users\\me\\notes.txt"),
            Some(PathBuf::from("C:\\Users\\me\\notes.txt"))
        );
        assert_eq!(parse_clipboard_path("   "), None);
        assert_eq!(parse_clipboard_path("\"\""), None);
    }

    #[test]
    fn parses_file_uri_with_spaces_and_cjk() {
        assert_eq!(
            parse_clipboard_path("file:///Users/me/My%20Docs/a.txt"),
            Some(PathBuf::from("/Users/me/My Docs/a.txt"))
        );
        assert_eq!(
            parse_clipboard_path(
                "file:///tmp/%E4%B8%AD%E6%96%87%E6%96%87%E4%BB%B6.txt"
            ),
            Some(PathBuf::from("/tmp/中文文件.txt"))
        );
        assert_eq!(
            parse_clipboard_path("file://localhost/Users/me/a%20b.txt"),
            Some(PathBuf::from("/Users/me/a b.txt"))
        );
    }

    #[test]
    fn parses_windows_file_uri_drive() {
        assert_eq!(
            parse_clipboard_path("file:///C:/Users/me/notes.txt"),
            Some(PathBuf::from("C:/Users/me/notes.txt"))
        );
        assert_eq!(
            parse_clipboard_path("file:///c:/My%20Files/a.txt"),
            Some(PathBuf::from("c:/My Files/a.txt"))
        );
    }

    #[test]
    fn system_clipboard_type_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<SystemFileClipboard>();
        assert_send_sync::<NoopFileClipboard>();
    }

    #[test]
    fn noop_clipboard_returns_empty() {
        let clipboard = NoopFileClipboard;
        assert!(clipboard.get_files().unwrap().is_empty());
        assert!(clipboard.set_files(&[PathBuf::from("/tmp/a")]).is_ok());
    }
}
