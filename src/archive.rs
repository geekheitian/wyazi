use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use flate2::read::GzDecoder;

use crate::fs_util::{self, Entry, Kind};

pub const MAX_ARCHIVE_SCAN: usize = 20_000;
pub const MAX_EXTRACT_ENTRIES: usize = 10_000;
pub const MAX_EXTRACT_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchiveKind {
    Zip,
    Tar,
    TarGz,
}

impl ArchiveKind {
    pub fn label(self) -> &'static str {
        match self {
            ArchiveKind::Zip => "ZIP",
            ArchiveKind::Tar => "TAR",
            ArchiveKind::TarGz => "TAR.GZ",
        }
    }
}

pub fn detect_archive_kind(path: &Path) -> Option<ArchiveKind> {
    let name = path.file_name()?.to_string_lossy().to_ascii_lowercase();
    if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
        Some(ArchiveKind::TarGz)
    } else if name.ends_with(".zip") {
        Some(ArchiveKind::Zip)
    } else if name.ends_with(".tar") {
        Some(ArchiveKind::Tar)
    } else {
        None
    }
}

pub fn is_archive_path(path: &Path) -> bool {
    detect_archive_kind(path).is_some()
}

pub fn sanitize_archive_path(raw: &str) -> Option<String> {
    if raw.is_empty() || raw.contains('\0') {
        return None;
    }
    let normalized = raw.replace('\\', "/");
    if normalized.starts_with('/') {
        return None;
    }
    let bytes = normalized.as_bytes();
    if bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
    {
        return None;
    }
    let mut parts = Vec::new();
    for segment in normalized.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            return None;
        }
        parts.push(segment);
    }
    if parts.is_empty() {
        return None;
    }
    Some(parts.join("/"))
}

pub enum BoundedRead {
    Bytes(Vec<u8>),
    TooLarge(u64),
}

struct ArchiveEntryMeta {
    name: String,
    is_dir: bool,
    is_special: bool,
    size: u64,
}

enum VisitControl {
    Continue,
    Stop,
}

fn visit_entries(
    archive_path: &Path,
    visitor: &mut dyn FnMut(
        &ArchiveEntryMeta,
        &mut dyn Read,
    ) -> io::Result<VisitControl>,
) -> io::Result<()> {
    let kind = detect_archive_kind(archive_path).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("不支持的压缩包格式: {}", archive_path.display()),
        )
    })?;
    match kind {
        ArchiveKind::Zip => visit_zip(archive_path, visitor),
        ArchiveKind::Tar => {
            let file = File::open(archive_path)?;
            visit_tar(tar::Archive::new(file), visitor)
        }
        ArchiveKind::TarGz => {
            let file = File::open(archive_path)?;
            visit_tar(tar::Archive::new(GzDecoder::new(file)), visitor)
        }
    }
}

fn visit_zip(
    archive_path: &Path,
    visitor: &mut dyn FnMut(
        &ArchiveEntryMeta,
        &mut dyn Read,
    ) -> io::Result<VisitControl>,
) -> io::Result<()> {
    let file = File::open(archive_path)?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|err| io::Error::other(err.to_string()))?;
    for index in 0..archive.len() {
        let mut entry = match archive.by_index(index) {
            Ok(entry) => entry,
            Err(_) => continue,
        };
        let is_special = entry.unix_mode().is_some_and(|mode| {
            let file_type = mode & 0o170000;
            file_type != 0 && file_type != 0o100000 && file_type != 0o040000
        });
        let meta = ArchiveEntryMeta {
            name: entry.name().to_owned(),
            is_dir: entry.is_dir(),
            is_special,
            size: entry.size(),
        };
        if matches!(visitor(&meta, &mut entry)?, VisitControl::Stop) {
            break;
        }
    }
    Ok(())
}

fn visit_tar<R: Read>(
    mut archive: tar::Archive<R>,
    visitor: &mut dyn FnMut(
        &ArchiveEntryMeta,
        &mut dyn Read,
    ) -> io::Result<VisitControl>,
) -> io::Result<()> {
    let entries = archive.entries()?;
    for entry in entries {
        let mut entry = match entry {
            Ok(entry) => entry,
            Err(_) => continue,
        };
        let name = String::from_utf8_lossy(&entry.path_bytes()).into_owned();
        let entry_type = entry.header().entry_type();
        let is_dir = entry_type.is_dir();
        let is_special = !entry_type.is_file() && !is_dir;
        let size = entry.size();
        let meta = ArchiveEntryMeta {
            name,
            is_dir,
            is_special,
            size,
        };
        if matches!(visitor(&meta, &mut entry)?, VisitControl::Stop) {
            break;
        }
    }
    Ok(())
}

fn insert_entry_path(
    map: &mut BTreeMap<String, (bool, u64)>,
    raw_name: &str,
    is_dir: bool,
    size: u64,
) {
    let Some(path) = sanitize_archive_path(raw_name) else {
        return;
    };
    let segments: Vec<&str> = path.split('/').collect();
    let mut prefix = String::new();
    for (index, segment) in segments.iter().enumerate() {
        if !prefix.is_empty() {
            prefix.push('/');
        }
        prefix.push_str(segment);
        if index + 1 < segments.len() {
            map.insert(prefix.clone(), (true, 0));
        } else {
            let existing = map
                .entry(prefix.clone())
                .or_insert((is_dir, if is_dir { 0 } else { size }));
            if is_dir {
                *existing = (true, 0);
            } else if !existing.0 {
                existing.1 = size;
            }
        }
    }
}

pub fn list_archive_dir(
    archive_path: &Path,
    inner: &str,
    show_hidden: bool,
) -> io::Result<Vec<Entry>> {
    list_sorted(archive_path, inner, show_hidden, Default::default())
}

pub fn list_sorted(
    archive_path: &Path,
    inner: &str,
    show_hidden: bool,
    sort: crate::sort::Sort,
) -> io::Result<Vec<Entry>> {
    let mut map: BTreeMap<String, (bool, u64)> = BTreeMap::new();
    let mut scanned = 0usize;
    visit_entries(archive_path, &mut |meta, _reader| {
        if scanned >= MAX_ARCHIVE_SCAN {
            return Ok(VisitControl::Stop);
        }
        scanned += 1;
        if meta.is_special {
            return Ok(VisitControl::Continue);
        }
        insert_entry_path(&mut map, &meta.name, meta.is_dir, meta.size);
        Ok(VisitControl::Continue)
    })?;

    let inner = inner.trim_matches('/');
    let prefix = if inner.is_empty() {
        String::new()
    } else {
        format!("{inner}/")
    };
    let mut entries = Vec::new();
    for (full_path, (is_dir, size)) in &map {
        let name = if prefix.is_empty() {
            if full_path.contains('/') {
                continue;
            }
            full_path.as_str()
        } else {
            let Some(rest) = full_path.strip_prefix(&prefix) else {
                continue;
            };
            if rest.is_empty() || rest.contains('/') {
                continue;
            }
            rest
        };
        let hidden = name.starts_with('.');
        if hidden && !show_hidden {
            continue;
        }
        entries.push(Entry {
            name: name.to_owned(),
            path: PathBuf::from(full_path),
            kind: if *is_dir { Kind::Dir } else { Kind::File },
            size: *size,
            modified: None,
            hidden,
        });
    }
    sort.apply(&mut entries);
    Ok(entries)
}

pub fn preview_archive_dir(
    archive_path: &Path,
    inner: &str,
    show_hidden: bool,
) -> io::Result<Vec<Entry>> {
    list_archive_dir(archive_path, inner, show_hidden)
}

pub fn read_archive_file_bounded(
    archive_path: &Path,
    inner: &str,
    limit: u64,
) -> io::Result<BoundedRead> {
    let target = sanitize_archive_path(inner).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("无效的压缩包内路径: {inner}"),
        )
    })?;
    let mut result = None;
    visit_entries(archive_path, &mut |meta, reader| {
        if meta.is_dir || meta.is_special {
            return Ok(VisitControl::Continue);
        }
        let Some(path) = sanitize_archive_path(&meta.name) else {
            return Ok(VisitControl::Continue);
        };
        if path != target {
            return Ok(VisitControl::Continue);
        }
        let mut bytes = Vec::new();
        let mut limited = reader.take(limit.saturating_add(1));
        limited.read_to_end(&mut bytes)?;
        if bytes.len() as u64 > limit {
            result = Some(BoundedRead::TooLarge(meta.size.max(bytes.len() as u64)));
        } else {
            result = Some(BoundedRead::Bytes(bytes));
        }
        Ok(VisitControl::Stop)
    })?;
    result.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("压缩包内未找到文件: {inner}"),
        )
    })
}

pub fn archive_stem(path: &Path) -> String {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let lower = name.to_ascii_lowercase();
    let cut = if lower.ends_with(".tar.gz") {
        name.len() - ".tar.gz".len()
    } else if lower.ends_with(".tgz") {
        name.len() - ".tgz".len()
    } else if lower.ends_with(".tar") {
        name.len() - ".tar".len()
    } else if lower.ends_with(".zip") {
        name.len() - ".zip".len()
    } else {
        name.len()
    };
    let stem = name[..cut].trim();
    if stem.is_empty() {
        "archive".to_owned()
    } else {
        stem.to_owned()
    }
}

#[derive(Clone, Copy)]
struct ExtractLimits {
    max_entries: usize,
    max_bytes: u64,
}

impl Default for ExtractLimits {
    fn default() -> Self {
        Self {
            max_entries: MAX_EXTRACT_ENTRIES,
            max_bytes: MAX_EXTRACT_BYTES,
        }
    }
}

#[derive(Default)]
struct ExtractState {
    entries: usize,
    bytes: u64,
}

#[derive(Default, Debug)]
pub struct ExtractOutcome {
    pub completed: usize,
    pub skipped: usize,
    pub cancelled: bool,
    pub errors: Vec<String>,
}

#[allow(dead_code)]
pub fn extract_archive_cancellable(
    archive_path: &Path,
    inner_targets: &[String],
    dest_dir: &Path,
    cancel: &AtomicBool,
) -> io::Result<ExtractOutcome> {
    extract_archive_with_hook(
        archive_path,
        inner_targets,
        dest_dir,
        cancel,
        &mut |_, _, _| {},
    )
}

pub fn extract_archive_with_hook(
    archive_path: &Path,
    inner_targets: &[String],
    dest_dir: &Path,
    cancel: &AtomicBool,
    hook: &mut dyn FnMut(usize, usize, &str),
) -> io::Result<ExtractOutcome> {
    extract_archive_with_limits(
        archive_path,
        inner_targets,
        dest_dir,
        cancel,
        ExtractLimits::default(),
        hook,
    )
}

fn extract_archive_with_limits(
    archive_path: &Path,
    inner_targets: &[String],
    dest_dir: &Path,
    cancel: &AtomicBool,
    limits: ExtractLimits,
    hook: &mut dyn FnMut(usize, usize, &str),
) -> io::Result<ExtractOutcome> {
    if inner_targets.is_empty() {
        extract_whole_archive(archive_path, dest_dir, cancel, limits, hook)
    } else {
        extract_selected_targets(
            archive_path,
            inner_targets,
            dest_dir,
            cancel,
            limits,
            hook,
        )
    }
}

fn extract_whole_archive(
    archive_path: &Path,
    dest_dir: &Path,
    cancel: &AtomicBool,
    limits: ExtractLimits,
    hook: &mut dyn FnMut(usize, usize, &str),
) -> io::Result<ExtractOutcome> {
    let stem = archive_stem(archive_path);
    hook(0, 1, &stem);
    let root = fs_util::unique_dest(dest_dir, OsStr::new(&stem), true)?;
    fs::create_dir_all(&root)?;
    let mut state = ExtractState::default();
    let mut skipped = 0usize;
    let mut cancelled = false;
    let visit_result = visit_entries(archive_path, &mut |meta, reader| {
        if cancel.load(Ordering::Relaxed) {
            cancelled = true;
            return Ok(VisitControl::Stop);
        }
        if meta.is_special {
            skipped += 1;
            return Ok(VisitControl::Continue);
        }
        let Some(rel) = sanitize_archive_path(&meta.name) else {
            skipped += 1;
            return Ok(VisitControl::Continue);
        };
        if !has_safe_extract_segments(&rel) {
            skipped += 1;
            return Ok(VisitControl::Continue);
        }
        let dest = join_inner(&root, &rel);
        if !dest.starts_with(&root) {
            skipped += 1;
            return Ok(VisitControl::Continue);
        }
        extract_entry(
            meta,
            reader,
            &dest,
            &root,
            cancel,
            limits,
            &mut state,
        )?;
        Ok(VisitControl::Continue)
    });
    if let Err(err) = visit_result {
        cleanup_root(&root);
        if err.kind() == io::ErrorKind::Interrupted {
            return Ok(ExtractOutcome {
                completed: 0,
                skipped,
                cancelled: true,
                errors: Vec::new(),
            });
        }
        return Err(err);
    }
    if cancelled {
        cleanup_root(&root);
        return Ok(ExtractOutcome {
            completed: 0,
            skipped,
            cancelled: true,
            errors: Vec::new(),
        });
    }
    hook(1, 1, &stem);
    Ok(ExtractOutcome {
        completed: 1,
        skipped,
        cancelled: false,
        errors: Vec::new(),
    })
}

fn extract_selected_targets(
    archive_path: &Path,
    inner_targets: &[String],
    dest_dir: &Path,
    cancel: &AtomicBool,
    limits: ExtractLimits,
    hook: &mut dyn FnMut(usize, usize, &str),
) -> io::Result<ExtractOutcome> {
    let total = inner_targets.len();
    let mut outcome = ExtractOutcome::default();
    let mut state = ExtractState::default();
    for (index, raw_target) in inner_targets.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            outcome.cancelled = true;
            break;
        }
        let Some(target) = sanitize_archive_path(raw_target) else {
            outcome
                .errors
                .push(format!("无效的压缩包内路径: {raw_target}"));
            continue;
        };
        if !has_safe_extract_segments(&target) {
            outcome.skipped += 1;
            continue;
        }
        let base = target.rsplit('/').next().unwrap_or(&target).to_owned();
        hook(index, total, &base);
        let is_dir = match archive_target_kind(archive_path, &target) {
            Ok(Some(ArchiveTargetKind::Dir)) => true,
            Ok(Some(ArchiveTargetKind::File)) => false,
            Ok(Some(ArchiveTargetKind::Special)) => {
                outcome.skipped += 1;
                continue;
            }
            Ok(None) => {
                outcome.errors.push(format!("压缩包内未找到: {target}"));
                continue;
            }
            Err(err) => {
                outcome.errors.push(format!("{target}: {err}"));
                continue;
            }
        };
        let root = match fs_util::unique_dest(dest_dir, OsStr::new(&base), is_dir) {
            Ok(root) => root,
            Err(err) => {
                outcome.errors.push(format!("{target}: {err}"));
                continue;
            }
        };
        if is_dir && let Err(err) = fs::create_dir_all(&root) {
            outcome.errors.push(format!("{target}: {err}"));
            continue;
        }
        let mut target_cancelled = false;
        let subtree_prefix = format!("{target}/");
        let visit_result = visit_entries(archive_path, &mut |meta, reader| {
            if cancel.load(Ordering::Relaxed) {
                target_cancelled = true;
                return Ok(VisitControl::Stop);
            }
            if meta.is_special {
                return Ok(VisitControl::Continue);
            }
            let Some(path) = sanitize_archive_path(&meta.name) else {
                return Ok(VisitControl::Continue);
            };
            let rel = if is_dir {
                if path == target {
                    return Ok(VisitControl::Continue);
                }
                match path.strip_prefix(&subtree_prefix) {
                    Some(rest) if has_safe_extract_segments(rest) => {
                        rest.to_owned()
                    }
                    _ => return Ok(VisitControl::Continue),
                }
            } else {
                if path != target {
                    return Ok(VisitControl::Continue);
                }
                String::new()
            };
            let dest = if is_dir {
                join_inner(&root, &rel)
            } else {
                root.clone()
            };
            if !dest.starts_with(&root) {
                return Ok(VisitControl::Continue);
            }
            extract_entry(
                meta,
                reader,
                &dest,
                &root,
                cancel,
                limits,
                &mut state,
            )?;
            if !is_dir {
                return Ok(VisitControl::Stop);
            }
            Ok(VisitControl::Continue)
        });
        if let Err(err) = visit_result {
            cleanup_root(&root);
            if err.kind() == io::ErrorKind::Interrupted {
                outcome.cancelled = true;
                break;
            }
            return Err(err);
        }
        if target_cancelled {
            cleanup_root(&root);
            outcome.cancelled = true;
            break;
        }
        outcome.completed += 1;
        hook(index + 1, total, &base);
    }
    Ok(outcome)
}

enum ArchiveTargetKind {
    Dir,
    File,
    Special,
}

fn archive_target_kind(
    archive_path: &Path,
    target: &str,
) -> io::Result<Option<ArchiveTargetKind>> {
    let prefix = format!("{target}/");
    let mut found: Option<ArchiveTargetKind> = None;
    visit_entries(archive_path, &mut |meta, _reader| {
        let Some(path) = sanitize_archive_path(&meta.name) else {
            return Ok(VisitControl::Continue);
        };
        if path == target {
            found = Some(if meta.is_special {
                ArchiveTargetKind::Special
            } else if meta.is_dir {
                ArchiveTargetKind::Dir
            } else {
                ArchiveTargetKind::File
            });
            return Ok(VisitControl::Stop);
        }
        if path.starts_with(&prefix) {
            found = Some(ArchiveTargetKind::Dir);
            return Ok(VisitControl::Stop);
        }
        Ok(VisitControl::Continue)
    })?;
    Ok(found)
}

fn has_safe_extract_segments(rel: &str) -> bool {
    rel.split('/')
        .all(|segment| fs_util::validate_name(segment).is_ok())
}

fn join_inner(root: &Path, rel: &str) -> PathBuf {
    let mut path = root.to_path_buf();
    for segment in rel.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        path.push(segment);
    }
    path
}

fn extract_entry(
    meta: &ArchiveEntryMeta,
    reader: &mut dyn Read,
    dest: &Path,
    root: &Path,
    cancel: &AtomicBool,
    limits: ExtractLimits,
    state: &mut ExtractState,
) -> io::Result<()> {
    if cancel.load(Ordering::Relaxed) {
        return Err(cancelled_error());
    }
    if !dest.starts_with(root) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("目标路径越界: {}", dest.display()),
        ));
    }
    if state.entries >= limits.max_entries {
        return Err(io::Error::other(format!(
            "解压条目数超过上限 ({})",
            limits.max_entries
        )));
    }
    state.entries += 1;
    if meta.is_dir {
        fs::create_dir_all(dest)?;
        return Ok(());
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut output = File::create(dest)?;
    let remaining = limits.max_bytes.saturating_sub(state.bytes);
    let mut limited = reader.take(remaining.saturating_add(1));
    let mut buffer = [0u8; 64 * 1024];
    let mut written = 0u64;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(cancelled_error());
        }
        let read = limited.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        written += read as u64;
        if written > remaining {
            return Err(io::Error::other(format!(
                "解压总大小超过上限 ({} 字节)",
                limits.max_bytes
            )));
        }
        io::Write::write_all(&mut output, &buffer[..read])?;
    }
    state.bytes += written;
    Ok(())
}

fn cancelled_error() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "已取消")
}

fn cleanup_root(root: &Path) {
    let Ok(meta) = fs::symlink_metadata(root) else {
        return;
    };
    if meta.is_dir() {
        let _ = fs::remove_dir_all(root);
    } else {
        let _ = fs::remove_file(root);
    }
}

#[cfg(test)]
pub(crate) mod test_helpers {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    pub fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let file = File::create(path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        let options = SimpleFileOptions::default();
        for (name, data) in entries {
            if name.ends_with('/') {
                writer.add_directory(*name, options).unwrap();
            } else {
                writer.start_file(*name, options).unwrap();
                writer.write_all(data).unwrap();
            }
        }
        writer.finish().unwrap();
    }

    pub fn write_zip_with_symlink(
        path: &Path,
        entries: &[(&str, &[u8])],
        link_name: &str,
        target: &str,
    ) {
        let file = File::create(path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        let options = SimpleFileOptions::default();
        for (name, data) in entries {
            if name.ends_with('/') {
                writer.add_directory(*name, options).unwrap();
            } else {
                writer.start_file(*name, options).unwrap();
                writer.write_all(data).unwrap();
            }
        }
        writer
            .add_symlink(link_name, target, SimpleFileOptions::default())
            .unwrap();
        writer.finish().unwrap();
    }

    fn tar_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        for (name, data) in entries {
            let mut header = tar::Header::new_gnu();
            if name.ends_with('/') {
                header.set_entry_type(tar::EntryType::Directory);
                header.set_size(0);
                header.set_mode(0o755);
                builder
                    .append_data(&mut header, *name, io::empty())
                    .unwrap();
            } else {
                header.set_entry_type(tar::EntryType::Regular);
                header.set_size(data.len() as u64);
                header.set_mode(0o644);
                builder.append_data(&mut header, *name, *data).unwrap();
            }
        }
        builder.into_inner().unwrap()
    }

    pub fn write_tar(path: &Path, entries: &[(&str, &[u8])]) {
        fs::write(path, tar_bytes(entries)).unwrap();
    }

    pub fn write_tar_gz(path: &Path, entries: &[(&str, &[u8])]) {
        let mut encoder = flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::default(),
        );
        encoder.write_all(&tar_bytes(entries)).unwrap();
        let compressed = encoder.finish().unwrap();
        fs::write(path, compressed).unwrap();
    }

    pub fn write_tar_with_symlink(
        path: &Path,
        entries: &[(&str, &[u8])],
        link_name: &str,
        target: &str,
    ) {
        let mut builder = tar::Builder::new(Vec::new());
        for (name, data) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Regular);
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            builder.append_data(&mut header, *name, *data).unwrap();
        }
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        header.set_mode(0o777);
        header.set_link_name(target).unwrap();
        builder
            .append_data(&mut header, link_name, io::empty())
            .unwrap();
        let bytes = builder.into_inner().unwrap();
        fs::write(path, bytes).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::test_helpers::*;
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "wyazi-archive-test-{}-{id}",
                std::process::id()
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn detects_archive_kinds_case_insensitively() {
        assert_eq!(
            detect_archive_kind(Path::new("/tmp/a.ZIP")),
            Some(ArchiveKind::Zip)
        );
        assert_eq!(
            detect_archive_kind(Path::new("/tmp/a.tar")),
            Some(ArchiveKind::Tar)
        );
        assert_eq!(
            detect_archive_kind(Path::new("/tmp/a.TAR.GZ")),
            Some(ArchiveKind::TarGz)
        );
        assert_eq!(
            detect_archive_kind(Path::new("/tmp/a.TGZ")),
            Some(ArchiveKind::TarGz)
        );
        assert_eq!(detect_archive_kind(Path::new("/tmp/a.txt")), None);
        assert!(is_archive_path(Path::new("x.zip")));
        assert!(!is_archive_path(Path::new("x.rar")));
    }

    #[test]
    fn archive_stem_strips_supported_suffixes() {
        assert_eq!(archive_stem(Path::new("/tmp/foo.tar.gz")), "foo");
        assert_eq!(archive_stem(Path::new("/tmp/bar.tgz")), "bar");
        assert_eq!(archive_stem(Path::new("/tmp/baz.zip")), "baz");
        assert_eq!(archive_stem(Path::new("/tmp/qux.TAR")), "qux");
        assert_eq!(archive_stem(Path::new("/tmp/.zip")), "archive");
    }

    #[test]
    fn sanitize_rejects_traversal_absolute_drive_and_nul() {
        for bad in [
            "",
            "../evil",
            "a/../../evil",
            "/etc/passwd",
            "C:\\evil",
            "c:/evil",
            "a\0b",
            "..",
            "a/..",
        ] {
            assert!(
                sanitize_archive_path(bad).is_none(),
                "expected rejected: {bad:?}"
            );
        }
    }

    #[test]
    fn sanitize_accepts_and_normalizes_normal_paths() {
        assert_eq!(
            sanitize_archive_path("a/b/c.txt").as_deref(),
            Some("a/b/c.txt")
        );
        assert_eq!(
            sanitize_archive_path("a\\b\\c.txt").as_deref(),
            Some("a/b/c.txt")
        );
        assert_eq!(
            sanitize_archive_path("./a//b/./c.txt").as_deref(),
            Some("a/b/c.txt")
        );
        assert_eq!(sanitize_archive_path("a/").as_deref(), Some("a"));
    }

    #[test]
    fn list_archive_dir_lists_root_nested_implicit_dirs_and_hidden() {
        let tmp = TempDir::new();
        let zip_path = tmp.path().join("sample.zip");
        write_zip(
            &zip_path,
            &[
                ("a/b/c.txt", b"c"),
                ("a/b/d.txt", b"d"),
                ("root.txt", b"r"),
                (".hidden", b"h"),
                (".secret/x.txt", b"x"),
            ],
        );
        let root = list_archive_dir(&zip_path, "", false).unwrap();
        let names: Vec<&str> = root.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["a", "root.txt"]);
        assert_eq!(root[0].kind, Kind::Dir);
        assert_eq!(root[0].path, PathBuf::from("a"));

        let a_entries = list_archive_dir(&zip_path, "a", false).unwrap();
        assert_eq!(a_entries.len(), 1);
        assert_eq!(a_entries[0].name, "b");
        assert_eq!(a_entries[0].kind, Kind::Dir);
        assert_eq!(a_entries[0].path, PathBuf::from("a/b"));

        let b_entries = list_archive_dir(&zip_path, "a/b", false).unwrap();
        let names: Vec<&str> = b_entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["c.txt", "d.txt"]);
        assert_eq!(b_entries[0].kind, Kind::File);

        let hidden_root = list_archive_dir(&zip_path, "", true).unwrap();
        let names: Vec<&str> =
            hidden_root.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec![".secret", "a", ".hidden", "root.txt"]);
        assert!(hidden_root[0].hidden);
        assert!(hidden_root[2].hidden);
    }

    #[test]
    fn list_archive_dir_works_for_tar_and_tar_gz() {
        let tmp = TempDir::new();
        let entries: &[(&str, &[u8])] = &[
            ("dir/inner.txt", b"hello"),
            ("top.txt", b"top"),
        ];
        let tar_path = tmp.path().join("a.tar");
        write_tar(&tar_path, entries);
        let tgz_path = tmp.path().join("b.tar.gz");
        write_tar_gz(&tgz_path, entries);
        for path in [&tar_path, &tgz_path] {
            let root = list_archive_dir(path, "", false).unwrap();
            let names: Vec<&str> = root.iter().map(|e| e.name.as_str()).collect();
            assert_eq!(names, vec!["dir", "top.txt"]);
            let inner = list_archive_dir(path, "dir", false).unwrap();
            assert_eq!(inner.len(), 1);
            assert_eq!(inner[0].name, "inner.txt");
        }
    }

    #[test]
    fn read_archive_file_bounded_respects_limit_and_missing_file() {
        let tmp = TempDir::new();
        let zip_path = tmp.path().join("read.zip");
        write_zip(&zip_path, &[("a/note.txt", b"0123456789")]);
        match read_archive_file_bounded(&zip_path, "a/note.txt", 5).unwrap() {
            BoundedRead::TooLarge(size) => assert!(size >= 10),
            BoundedRead::Bytes(_) => panic!("expected too large"),
        }
        match read_archive_file_bounded(&zip_path, "a/note.txt", 10).unwrap() {
            BoundedRead::Bytes(bytes) => assert_eq!(bytes, b"0123456789"),
            BoundedRead::TooLarge(_) => panic!("expected bytes"),
        }
        assert!(read_archive_file_bounded(&zip_path, "missing.txt", 10).is_err());
        assert!(read_archive_file_bounded(&zip_path, "../x", 10).is_err());
    }

    #[test]
    fn extract_whole_archive_uses_unique_dest_and_nested_paths() {
        let tmp = TempDir::new();
        let zip_path = tmp.path().join("foo.zip");
        write_zip(
            &zip_path,
            &[("a/b/c.txt", b"c"), ("root.txt", b"root")],
        );
        let dest = tmp.path().join("out");
        fs::create_dir_all(&dest).unwrap();
        let cancel = AtomicBool::new(false);
        let outcome =
            extract_archive_cancellable(&zip_path, &[], &dest, &cancel).unwrap();
        assert_eq!(outcome.completed, 1);
        assert!(!outcome.cancelled);
        assert!(outcome.errors.is_empty());
        assert_eq!(
            fs::read_to_string(dest.join("foo/a/b/c.txt")).unwrap(),
            "c"
        );
        assert_eq!(
            fs::read_to_string(dest.join("foo/root.txt")).unwrap(),
            "root"
        );

        let outcome =
            extract_archive_cancellable(&zip_path, &[], &dest, &cancel).unwrap();
        assert_eq!(outcome.completed, 1);
        assert_eq!(
            fs::read_to_string(dest.join("foo (1)/root.txt")).unwrap(),
            "root"
        );
    }

    #[test]
    fn extract_selected_file_and_dir_never_overwrite_existing() {
        let tmp = TempDir::new();
        let zip_path = tmp.path().join("pick.zip");
        write_zip(
            &zip_path,
            &[
                ("root.txt", b"from-archive"),
                ("a/b/c.txt", b"nested"),
            ],
        );
        let dest = tmp.path().join("out");
        fs::create_dir_all(dest.join("a")).unwrap();
        fs::write(dest.join("root.txt"), b"keep").unwrap();
        let cancel = AtomicBool::new(false);
        let outcome = extract_archive_cancellable(
            &zip_path,
            &["root.txt".to_owned()],
            &dest,
            &cancel,
        )
        .unwrap();
        assert_eq!(outcome.completed, 1);
        assert_eq!(fs::read_to_string(dest.join("root.txt")).unwrap(), "keep");
        assert_eq!(
            fs::read_to_string(dest.join("root (1).txt")).unwrap(),
            "from-archive"
        );

        let outcome = extract_archive_cancellable(
            &zip_path,
            &["a".to_owned()],
            &dest,
            &cancel,
        )
        .unwrap();
        assert_eq!(outcome.completed, 1);
        assert_eq!(
            fs::read_to_string(dest.join("a (1)/b/c.txt")).unwrap(),
            "nested"
        );
    }

    #[test]
    fn zip_slip_entry_is_rejected_and_never_written_outside_root() {
        let tmp = TempDir::new();
        let zip_path = tmp.path().join("slip.zip");
        write_zip(
            &zip_path,
            &[("../escape.txt", b"evil"), ("safe.txt", b"safe")],
        );
        let dest = tmp.path().join("out");
        fs::create_dir_all(&dest).unwrap();
        let cancel = AtomicBool::new(false);
        let outcome =
            extract_archive_cancellable(&zip_path, &[], &dest, &cancel).unwrap();
        assert_eq!(outcome.completed, 1);
        assert!(outcome.skipped >= 1);
        assert!(!dest.parent().unwrap().join("escape.txt").exists());
        assert!(!dest.join("escape.txt").exists());
        assert_eq!(
            fs::read_to_string(dest.join("slip/safe.txt")).unwrap(),
            "safe"
        );
    }

    #[test]
    fn tar_symlink_entry_is_skipped_and_never_created() {
        let tmp = TempDir::new();
        let tar_path = tmp.path().join("links.tar");
        write_tar_with_symlink(
            &tar_path,
            &[("real.txt", b"real")],
            "link.txt",
            "real.txt",
        );
        let dest = tmp.path().join("out");
        fs::create_dir_all(&dest).unwrap();
        let cancel = AtomicBool::new(false);
        let outcome =
            extract_archive_cancellable(&tar_path, &[], &dest, &cancel).unwrap();
        assert_eq!(outcome.completed, 1);
        assert!(outcome.skipped >= 1);
        assert_eq!(
            fs::read_to_string(dest.join("links/real.txt")).unwrap(),
            "real"
        );
        assert!(fs::symlink_metadata(dest.join("links/link.txt")).is_err());
    }

    #[test]
    fn zip_symlink_entry_is_skipped_and_never_created() {
        let tmp = TempDir::new();
        let zip_path = tmp.path().join("links.zip");
        write_zip_with_symlink(
            &zip_path,
            &[("real.txt", b"real")],
            "link.txt",
            "real.txt",
        );
        let dest = tmp.path().join("out");
        fs::create_dir_all(&dest).unwrap();
        let cancel = AtomicBool::new(false);
        let outcome =
            extract_archive_cancellable(&zip_path, &[], &dest, &cancel).unwrap();
        assert_eq!(outcome.completed, 1);
        assert!(outcome.skipped >= 1);
        assert_eq!(
            fs::read_to_string(dest.join("links/real.txt")).unwrap(),
            "real"
        );
        assert!(fs::symlink_metadata(dest.join("links/link.txt")).is_err());
    }

    #[test]
    fn extract_aborts_when_byte_cap_is_exceeded_without_runaway_write() {
        let tmp = TempDir::new();
        let zip_path = tmp.path().join("bomb.zip");
        let big = vec![b'x'; 4096];
        write_zip(&zip_path, &[("big.bin", &big)]);
        let dest = tmp.path().join("out");
        fs::create_dir_all(&dest).unwrap();
        let cancel = AtomicBool::new(false);
        let limits = ExtractLimits {
            max_entries: MAX_EXTRACT_ENTRIES,
            max_bytes: 64,
        };
        let result = extract_archive_with_limits(
            &zip_path,
            &[],
            &dest,
            &cancel,
            limits,
            &mut |_, _, _| {},
        );
        assert!(result.is_err());
        assert_eq!(fs::read_dir(&dest).unwrap().count(), 0);
    }

    #[test]
    fn extract_aborts_when_entry_cap_is_exceeded() {
        let tmp = TempDir::new();
        let zip_path = tmp.path().join("many.zip");
        write_zip(
            &zip_path,
            &[("a.txt", b"a"), ("b.txt", b"b"), ("c.txt", b"c")],
        );
        let dest = tmp.path().join("out");
        fs::create_dir_all(&dest).unwrap();
        let cancel = AtomicBool::new(false);
        let limits = ExtractLimits {
            max_entries: 2,
            max_bytes: MAX_EXTRACT_BYTES,
        };
        let result = extract_archive_with_limits(
            &zip_path,
            &[],
            &dest,
            &cancel,
            limits,
            &mut |_, _, _| {},
        );
        assert!(result.is_err());
        assert_eq!(fs::read_dir(&dest).unwrap().count(), 0);
    }

    #[test]
    fn extract_honours_cancel_flag() {
        let tmp = TempDir::new();
        let zip_path = tmp.path().join("cancel.zip");
        write_zip(&zip_path, &[("a.txt", b"a")]);
        let dest = tmp.path().join("out");
        fs::create_dir_all(&dest).unwrap();
        let cancel = AtomicBool::new(true);
        let outcome =
            extract_archive_cancellable(&zip_path, &[], &dest, &cancel).unwrap();
        assert!(outcome.cancelled);
        assert_eq!(outcome.completed, 0);
        assert_eq!(fs::read_dir(&dest).unwrap().count(), 0);
    }

    #[test]
    fn list_archive_dir_preserves_file_sizes_and_extract_skips_reserved_names() {
        let tmp = TempDir::new();
        let zip_path = tmp.path().join("sizes.zip");
        write_zip(
            &zip_path,
            &[("hello.txt", b"hello world"), ("CON.txt", b"reserved")],
        );
        let entries = list_archive_dir(&zip_path, "", false).unwrap();
        let hello = entries.iter().find(|e| e.name == "hello.txt").unwrap();
        assert_eq!(hello.size, 11);

        let dest = tmp.path().join("out");
        fs::create_dir_all(&dest).unwrap();
        let cancel = AtomicBool::new(false);
        let outcome =
            extract_archive_cancellable(&zip_path, &[], &dest, &cancel).unwrap();
        assert_eq!(outcome.completed, 1);
        assert_eq!(outcome.skipped, 1);
        assert!(dest.join("sizes").join("hello.txt").exists());
        assert!(!dest.join("sizes").join("CON.txt").exists());
    }
}
