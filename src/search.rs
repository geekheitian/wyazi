use crate::fs_util;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
    },
    thread,
};
use walkdir::WalkDir;

pub fn fuzzy(text: &str, query: &str) -> bool {
    let mut chars = text.chars();
    query.chars().all(|c| chars.any(|x| x == c))
}

pub const LIMIT: usize = 10_000;
pub struct Scan {
    pub rx: Receiver<PathBuf>,
    stop: Arc<AtomicBool>,
    pub errors: Arc<std::sync::atomic::AtomicUsize>,
}
impl Drop for Scan {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}
impl Scan {
    pub fn start(root: PathBuf, query: &str, hidden: bool) -> Result<Self, glob::PatternError> {
        let q = query.trim().to_lowercase();
        let pattern = if q.contains(['*', '?', '[']) {
            Some(glob::Pattern::new(&q)?)
        } else {
            None
        };
        let (tx, rx) = mpsc::sync_channel(256);
        let scan = Self {
            rx,
            stop: Arc::default(),
            errors: Arc::default(),
        };
        let stop = scan.stop.clone();
        let errors = scan.errors.clone();
        thread::spawn(move || {
            let mut count = 0;
            let mut walk = WalkDir::new(root)
                .min_depth(1)
                .follow_links(false)
                .into_iter();
            while !stop.load(Ordering::Relaxed) {
                let Some(item) = walk.next() else { break };
                let Ok(item) = item else {
                    errors.fetch_add(1, Ordering::Relaxed);
                    continue;
                };
                let name = item.file_name().to_string_lossy();
                if !hidden && hidden_entry(&item, &name) {
                    if item.file_type().is_dir() {
                        walk.skip_current_dir();
                    }
                    continue;
                }
                let name = name.to_lowercase();
                let matched = match &pattern {
                    Some(p) => p.matches(&name),
                    None => fuzzy(&name, &q),
                };
                if matched {
                    if tx.send(item.into_path()).is_err() {
                        break;
                    }
                    count += 1;
                    if count == LIMIT {
                        break;
                    }
                }
            }
        });
        Ok(scan)
    }
}
fn hidden_entry(_item: &walkdir::DirEntry, name: &str) -> bool {
    #[cfg(any(windows, target_os = "macos"))]
    let meta = _item.metadata().ok();
    #[cfg(not(any(windows, target_os = "macos")))]
    let meta = None;
    fs_util::is_hidden(name, meta.as_ref())
}

pub fn summary(path: &Path) -> std::io::Result<String> {
    use std::io::Read;
    let meta = path.symlink_metadata()?;
    if meta.is_dir() {
        return Ok("目录".into());
    }
    if !meta.is_file() {
        return Ok("链接或特殊文件".into());
    }
    let mut bytes = vec![];
    std::fs::File::open(path)?
        .take(4096)
        .read_to_end(&mut bytes)?;
    let mut result = format!("{} bytes", meta.len());
    if !bytes.contains(&0) {
        result.push_str("\n\n");
        result.push_str(&String::from_utf8_lossy(&bytes));
    }
    Ok(result)
}
