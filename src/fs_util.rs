use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Dir,
    File,
    Link,
}

#[derive(Clone)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub kind: Kind,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub hidden: bool,
}

impl Entry {
    pub fn is_dir(&self) -> bool {
        self.kind == Kind::Dir
    }
}

pub fn home() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:\\"))
}

#[cfg(windows)]
pub fn drives() -> Vec<PathBuf> {
    let mut out = Vec::new();
    for letter in 'A'..='Z' {
        let path = PathBuf::from(format!("{letter}:\\"));
        if path.exists() {
            out.push(path);
        }
    }
    if out.is_empty() {
        out.push(PathBuf::from("/"));
    }
    out
}

#[cfg(target_os = "macos")]
pub fn drives() -> Vec<PathBuf> {
    collect_macos_volumes(Path::new("/Volumes"))
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn drives() -> Vec<PathBuf> {
    vec![PathBuf::from("/")]
}

/// Returns the root volume followed by mounted volumes under `volumes_dir`.
/// Symlinks that resolve to `/` (such as `Macintosh HD -> /`) are skipped.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
pub fn collect_macos_volumes(volumes_dir: &Path) -> Vec<PathBuf> {
    let root = PathBuf::from("/");
    let mut volumes = vec![root.clone()];
    let Ok(entries) = fs::read_dir(volumes_dir) else {
        return volumes;
    };
    let mut found: Vec<PathBuf> = Vec::new();
    for item in entries.flatten() {
        let path = item.path();
        if !path.is_dir() {
            continue;
        }
        let resolves_to_root = fs::canonicalize(&path)
            .map(|canon| canon == root)
            .unwrap_or(false);
        if resolves_to_root {
            continue;
        }
        found.push(path);
    }
    found.sort_by_key(|path| {
        path.file_name()
            .map(|name| name.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    });
    found.dedup();
    volumes.extend(found);
    volumes
}

pub fn read_dir(path: &Path, show_hidden: bool) -> std::io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for item in std::fs::read_dir(path)? {
        let Ok(item) = item else { continue };
        let name = item.file_name().to_string_lossy().into_owned();
        let meta = item.metadata().ok();
        let hidden = is_hidden(&name, meta.as_ref());
        if hidden && !show_hidden {
            continue;
        }
        let path = item.path();
        let kind = match item.file_type() {
            Ok(ft) if ft.is_symlink() => {
                if path.is_dir() {
                    Kind::Dir
                } else {
                    Kind::Link
                }
            }
            Ok(ft) if ft.is_dir() => Kind::Dir,
            _ => Kind::File,
        };
        entries.push(Entry {
            name,
            path,
            kind,
            size: meta.as_ref().map(|m| m.len()).unwrap_or(0),
            modified: meta.as_ref().and_then(|m| m.modified().ok()),
            hidden,
        });
    }
    entries.sort_by(|a, b| {
        let a_file = a.kind != Kind::Dir;
        let b_file = b.kind != Kind::Dir;
        a_file
            .cmp(&b_file)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(entries)
}

fn is_hidden(name: &str, meta: Option<&fs::Metadata>) -> bool {
    if name.starts_with('.') {
        return true;
    }
    let _ = meta;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
        if let Some(meta) = meta {
            return meta.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0;
        }
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt;
        const UF_HIDDEN: u32 = 0x8000;
        if let Some(meta) = meta {
            return meta.st_flags() & UF_HIDDEN != 0;
        }
    }
    false
}

pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "K", "M", "G", "T"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

pub fn age(time: Option<SystemTime>) -> String {
    let Some(time) = time else {
        return String::new();
    };
    let Ok(elapsed) = SystemTime::now().duration_since(time) else {
        return "now".to_owned();
    };
    let secs = elapsed.as_secs();
    match secs {
        0..=59 => "now".to_owned(),
        60..=3599 => format!("{}m", secs / 60),
        3600..=86_399 => format!("{}h", secs / 3600),
        86_400..=2_591_999 => format!("{}d", secs / 86_400),
        2_592_000..=31_535_999 => format!("{}mo", secs / 2_592_000),
        _ => format!("{}y", secs / 31_536_000),
    }
}

pub fn open_with_default(path: &Path) -> io::Result<()> {
    open::that(path).map_err(|err| io::Error::other(format!("{err}")))
}

pub fn validate_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.trim().is_empty() {
        return Err("名称不能为空".to_owned());
    }
    if name == "." || name == ".." {
        return Err("名称不能为 . 或 ..".to_owned());
    }
    if name.ends_with(' ') || name.ends_with('.') {
        return Err("名称不能以空格或点号结尾".to_owned());
    }
    if name.chars().any(|c| {
        matches!(c, '/' | '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*') || c.is_control()
    }) {
        return Err("名称包含非法字符".to_owned());
    }
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
    let upper = stem.to_ascii_uppercase();
    let reserved_device = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || upper.strip_prefix("COM").is_some_and(is_reserved_number)
        || upper.strip_prefix("LPT").is_some_and(is_reserved_number);
    if reserved_device {
        return Err("名称为 Windows 保留设备名".to_owned());
    }
    Ok(())
}

fn is_reserved_number(suffix: &str) -> bool {
    suffix.len() == 1 && matches!(suffix.as_bytes()[0], b'1'..=b'9')
}

fn path_exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn resolve_entry_path(path: &Path) -> io::Result<PathBuf> {
    let Some(name) = path.file_name() else {
        return fs::canonicalize(path);
    };
    if name == "." || name == ".." {
        return canonicalize_target(path);
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let parent_canon = canonicalize_target(parent)?;
    Ok(parent_canon.join(name))
}

fn canonicalize_target(path: &Path) -> io::Result<PathBuf> {
    if let Ok(canon) = fs::canonicalize(path) {
        return Ok(canon);
    }
    let Some(name) = path.file_name() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("无效路径: {}", path.display()),
        ));
    };
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let parent_canon = canonicalize_target(parent)?;
    Ok(parent_canon.join(name))
}

pub fn ensure_valid_copy_dest(src: &Path, dst: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(src)?;
    ensure_valid_copy_dest_with_meta(src, dst, &meta)
}

fn ensure_valid_copy_dest_with_meta(
    src: &Path,
    dst: &Path,
    meta: &fs::Metadata,
) -> io::Result<()> {
    if meta.file_type().is_symlink() {
        if resolve_entry_path(src)? == resolve_entry_path(dst)? {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "不能将源复制到自身",
            ));
        }
        return Ok(());
    }
    if resolve_entry_path(src)? == resolve_entry_path(dst)? {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "不能将源复制到自身",
        ));
    }
    if meta.is_dir() {
        let src_canon = fs::canonicalize(src)?;
        let dst_canon = canonicalize_target(dst)?;
        if dst_canon.starts_with(&src_canon) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "不能将目录复制到其自身或子目录内",
            ));
        }
    }
    Ok(())
}

pub fn copy_recursive(src: &Path, dst: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(src)?;
    ensure_valid_copy_dest_with_meta(src, dst, &meta)?;
    copy_entry(src, dst, &meta)
}

fn copy_entry(src: &Path, dst: &Path, meta: &fs::Metadata) -> io::Result<()> {
    if meta.file_type().is_symlink() {
        return copy_symlink(src, dst);
    }
    if meta.is_dir() {
        fs::create_dir_all(dst)?;
        for child in fs::read_dir(src)? {
            let child = child?;
            let child_src = child.path();
            let child_dst = dst.join(child.file_name());
            let child_meta = fs::symlink_metadata(&child_src)?;
            copy_entry(&child_src, &child_dst, &child_meta)?;
        }
        return Ok(());
    }
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::copy(src, dst)?;
    Ok(())
}

#[cfg(unix)]
fn copy_symlink(src: &Path, dst: &Path) -> io::Result<()> {
    use std::os::unix::fs::symlink;
    let target = fs::read_link(src)?;
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    symlink(target, dst)
}

#[cfg(windows)]
fn copy_symlink(src: &Path, dst: &Path) -> io::Result<()> {
    use std::os::windows::fs::{symlink_dir, symlink_file};
    let target = fs::read_link(src)?;
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    let is_dir = fs::metadata(src).map(|m| m.is_dir()).unwrap_or(false);
    if is_dir {
        symlink_dir(target, dst)
    } else {
        symlink_file(target, dst)
    }
}

#[cfg(not(any(unix, windows)))]
fn copy_symlink(src: &Path, dst: &Path) -> io::Result<()> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::copy(src, dst).map(|_| ())
}

pub fn unique_dest(dir: &Path, name: &OsStr, is_dir: bool) -> io::Result<PathBuf> {
    let first = dir.join(name);
    if !path_exists(&first) {
        return Ok(first);
    }
    let name = name.to_string_lossy();
    let name_text = name.clone().into_owned();
    let (stem, ext) = if is_dir {
        (name_text.clone(), String::new())
    } else {
        match name.rfind('.') {
            Some(i) if i > 0 => (name[..i].to_owned(), name[i..].to_owned()),
            _ => (name_text.clone(), String::new()),
        }
    };
    for n in 1u64..1000 {
        let dest = dir.join(format!("{stem} ({n}){ext}"));
        if !path_exists(&dest) {
            return Ok(dest);
        }
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for attempt in 0u64..1000 {
        let suffix = if attempt == 0 {
            format!("{stamp}")
        } else {
            format!("{stamp}-{attempt}")
        };
        let dest = dir.join(format!("{stem} ({suffix}){ext}"));
        if !path_exists(&dest) {
            return Ok(dest);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!("无法为 {} 生成唯一目标路径", dir.join(&name_text).display()),
    ))
}

pub fn rename_path(src: &Path, dst: &Path) -> io::Result<()> {
    if src == dst {
        return Ok(());
    }
    if path_exists(dst) {
        let src_meta = fs::symlink_metadata(src)?;
        let dst_meta = fs::symlink_metadata(dst)?;
        if !same_rename_entry(src, &src_meta, dst, &dst_meta) {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("目标已存在: {}", dst.display()),
            ));
        }
    }
    fs::rename(src, dst)
}

fn same_rename_entry(
    src: &Path,
    src_meta: &fs::Metadata,
    dst: &Path,
    dst_meta: &fs::Metadata,
) -> bool {
    if !same_parent_and_case_only_name(src, dst) {
        return false;
    }
    let src_link = src_meta.file_type().is_symlink();
    let dst_link = dst_meta.file_type().is_symlink();
    if src_link || dst_link {
        return same_symlink_entry(src, src_meta, dst, dst_meta);
    }
    match (fs::canonicalize(src), fs::canonicalize(dst)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn same_parent_and_case_only_name(src: &Path, dst: &Path) -> bool {
    let src_parent = entry_parent(src);
    let dst_parent = entry_parent(dst);
    let same_parent = match (fs::canonicalize(&src_parent), fs::canonicalize(&dst_parent)) {
        (Ok(a), Ok(b)) => a == b,
        _ => src_parent == dst_parent,
    };
    if !same_parent {
        return false;
    }
    match (src.file_name(), dst.file_name()) {
        (Some(a), Some(b)) => a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy()),
        _ => false,
    }
}

fn entry_parent(path: &Path) -> PathBuf {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .to_path_buf()
}

#[cfg(unix)]
fn same_symlink_entry(
    _src: &Path,
    src_meta: &fs::Metadata,
    _dst: &Path,
    dst_meta: &fs::Metadata,
) -> bool {
    use std::os::unix::fs::MetadataExt;
    src_meta.dev() == dst_meta.dev() && src_meta.ino() == dst_meta.ino()
}

#[cfg(windows)]
fn same_symlink_entry(
    src: &Path,
    src_meta: &fs::Metadata,
    dst: &Path,
    dst_meta: &fs::Metadata,
) -> bool {
    if !src_meta.file_type().is_symlink() || !dst_meta.file_type().is_symlink() {
        return false;
    }
    match (fs::read_link(src), fs::read_link(dst)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

#[cfg(not(any(unix, windows)))]
fn same_symlink_entry(
    _src: &Path,
    _src_meta: &fs::Metadata,
    _dst: &Path,
    _dst_meta: &fs::Metadata,
) -> bool {
    false
}

pub fn move_path(src: &Path, dst: &Path) -> io::Result<()> {
    ensure_valid_copy_dest(src, dst)?;
    match fs::rename(src, dst) {
        Ok(()) => Ok(()),
        Err(err) if is_cross_device(&err) => {
            copy_recursive(src, dst)?;
            let meta = fs::symlink_metadata(src)?;
            remove_entry(src, &meta)
        }
        Err(err) => Err(err),
    }
}

fn remove_entry(path: &Path, meta: &fs::Metadata) -> io::Result<()> {
    if meta.is_dir() {
        return fs::remove_dir_all(path);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
        if meta.file_type().is_symlink()
            && (meta.file_attributes() & FILE_ATTRIBUTE_DIRECTORY) != 0
        {
            return fs::remove_dir(path);
        }
    }
    fs::remove_file(path)
}

fn is_cross_device(err: &io::Error) -> bool {
    #[cfg(windows)]
    {
        err.kind() == io::ErrorKind::CrossesDevices || err.raw_os_error() == Some(17)
    }
    #[cfg(not(windows))]
    {
        err.kind() == io::ErrorKind::CrossesDevices
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "wyazi-fs-util-test-{}-{id}",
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
    fn unique_dest_handles_files_and_directories() {
        let tmp = TempDir::new();
        fs::write(tmp.path().join("notes.txt"), b"a").unwrap();
        let file_dest = unique_dest(tmp.path(), OsStr::new("notes.txt"), false).unwrap();
        assert_eq!(file_dest, tmp.path().join("notes (1).txt"));
        fs::write(&file_dest, b"b").unwrap();
        let next_file_dest = unique_dest(tmp.path(), OsStr::new("notes.txt"), false).unwrap();
        assert_eq!(next_file_dest, tmp.path().join("notes (2).txt"));

        fs::create_dir(tmp.path().join("v1.2.3")).unwrap();
        let dir_dest = unique_dest(tmp.path(), OsStr::new("v1.2.3"), true).unwrap();
        assert_eq!(dir_dest, tmp.path().join("v1.2.3 (1)"));
    }

    #[test]
    fn unique_dest_falls_back_when_numbered_slots_collide() {
        let tmp = TempDir::new();
        fs::write(tmp.path().join("dup.bin"), b"0").unwrap();
        for n in 1..1000 {
            fs::write(tmp.path().join(format!("dup ({n}).bin")), b"x").unwrap();
        }
        let dest = unique_dest(tmp.path(), OsStr::new("dup.bin"), false).unwrap();
        assert!(!path_exists(&dest));
        let name = dest.file_name().unwrap().to_string_lossy();
        assert!(name.starts_with("dup ("));
        assert!(name.ends_with(").bin"));
    }

    #[test]
    fn copy_recursive_copies_tree_and_preserves_symlinks() {
        let tmp = TempDir::new();
        let src = tmp.path().join("src");
        fs::create_dir_all(src.join("nested")).unwrap();
        fs::write(src.join("nested").join("a.txt"), b"hello").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            symlink(&src, src.join("loop")).unwrap();
        }
        let dst = tmp.path().join("dst");
        copy_recursive(&src, &dst).unwrap();
        assert_eq!(
            fs::read_to_string(dst.join("nested").join("a.txt")).unwrap(),
            "hello"
        );
        #[cfg(unix)]
        {
            let link_meta = fs::symlink_metadata(dst.join("loop")).unwrap();
            assert!(link_meta.file_type().is_symlink());
        }
    }

    #[test]
    fn copy_recursive_rejects_copy_into_itself() {
        let tmp = TempDir::new();
        let src = tmp.path().join("src");
        fs::create_dir_all(src.join("child")).unwrap();
        fs::write(src.join("a.txt"), b"data").unwrap();

        assert!(copy_recursive(&src, &src).is_err());
        let nested = src.join("child").join("copy");
        let err = copy_recursive(&src, &nested).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert!(!nested.exists());
    }

    #[cfg(unix)]
    #[test]
    fn rename_path_refuses_symlink_pointing_to_target() {
        use std::os::unix::fs::symlink;
        let tmp = TempDir::new();
        let target = tmp.path().join("target.txt");
        let link = tmp.path().join("link_a");
        fs::write(&target, b"keep").unwrap();
        symlink(&target, &link).unwrap();

        let err = rename_path(&link, &target).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&target).unwrap(), "keep");
        assert_eq!(fs::read_link(&link).unwrap(), target);
    }

    #[test]
    fn validate_name_rejects_invalid_and_reserved_names() {
        for valid in ["notes.txt", "v1.2.3", "中文名.md", ".hidden", "COM10.txt"] {
            assert!(validate_name(valid).is_ok(), "expected valid: {valid}");
        }
        for invalid in [
            "",
            "   ",
            ".",
            "..",
            "a/b",
            "a\\b",
            "bad*name",
            "bad?name",
            "bad|name",
            "bad:name",
            "bad\"name",
            "bad<name",
            "bad>name",
            "trailing ",
            "trailing.",
            "bad\tname",
            "CON",
            "con.txt",
            "Prn",
            "aux.log",
            "NUL",
            "COM1",
            "com9.log",
            "LPT1.txt",
            "lpt9",
        ] {
            assert!(validate_name(invalid).is_err(), "expected invalid: {invalid:?}");
        }
    }

    #[test]
    fn human_size_formats_units() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(1023), "1023 B");
        assert_eq!(human_size(1024), "1.0 K");
        assert_eq!(human_size(1536), "1.5 K");
        assert_eq!(human_size(1024 * 1024), "1.0 M");
        assert_eq!(human_size(1024u64.pow(4)), "1.0 T");
    }

    #[test]
    fn collect_macos_volumes_lists_root_then_sorted_mounts() {
        let tmp = TempDir::new();
        let volumes = tmp.path().join("Volumes");
        fs::create_dir_all(volumes.join("USB")).unwrap();
        fs::create_dir_all(volumes.join("Backup")).unwrap();
        fs::write(volumes.join("not-a-volume.txt"), b"x").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            symlink("/", volumes.join("Macintosh HD")).unwrap();
        }

        let got = collect_macos_volumes(&volumes);
        assert_eq!(got[0], PathBuf::from("/"));
        assert_eq!(
            got[1..].to_vec(),
            vec![volumes.join("Backup"), volumes.join("USB")]
        );

        let missing = tmp.path().join("missing");
        assert_eq!(collect_macos_volumes(&missing), vec![PathBuf::from("/")]);
    }

    #[test]
    fn age_formats_elapsed_time() {
        assert_eq!(age(None), "");
        let now = SystemTime::now();
        assert_eq!(age(Some(now)), "now");
        assert_eq!(age(Some(now - Duration::from_secs(120))), "2m");
        assert_eq!(age(Some(now - Duration::from_secs(2 * 3600))), "2h");
        assert_eq!(age(Some(now - Duration::from_secs(2 * 86_400))), "2d");
        assert_eq!(age(Some(now - Duration::from_secs(40 * 86_400))), "1mo");
        assert_eq!(age(Some(now - Duration::from_secs(2 * 31_536_000))), "2y");
    }
}
