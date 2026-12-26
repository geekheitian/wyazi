use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};

use crate::archive;
use crate::fs_util::{self, Entry};
use crate::preview::{PreviewData, PreviewKey, PreviewPipeline};
use crate::vfs::{self, VfsLocation};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirTarget {
    Current,
    Parent,
}

pub struct DirRequest {
    pub sort: crate::sort::Sort,
    pub req_id: u64,
    pub tab_id: u64,
    pub location: VfsLocation,
    pub show_hidden: bool,
    pub target: DirTarget,
    pub ctx: Option<egui::Context>,
}

pub struct DirResponse {
    pub req_id: u64,
    pub tab_id: u64,
    pub location: VfsLocation,
    pub target: DirTarget,
    pub result: io::Result<Vec<Entry>>,
}

pub struct DirWorker {
    tx: Sender<DirRequest>,
    rx: Receiver<DirResponse>,
}

impl DirWorker {
    pub fn spawn() -> Self {
        let (tx_req, rx_req) = mpsc::channel();
        let (tx_resp, rx_resp) = mpsc::channel();
        std::thread::Builder::new()
            .name("wyazi-dir-worker".to_owned())
            .spawn(move || dir_worker_loop(rx_req, tx_resp))
            .expect("failed to spawn directory worker");
        Self {
            tx: tx_req,
            rx: rx_resp,
        }
    }

    pub fn submit(&self, request: DirRequest) {
        let _ = self.tx.send(request);
    }

    pub fn try_recv(&self) -> Result<DirResponse, mpsc::TryRecvError> {
        self.rx.try_recv()
    }
}

fn dir_worker_loop(rx: Receiver<DirRequest>, tx: Sender<DirResponse>) {
    let mut pending = std::collections::VecDeque::new();
    loop {
        let mut request = match pending.pop_front() {
            Some(request) => request,
            None => match rx.recv() {
                Ok(request) => request,
                Err(_) => break,
            },
        };
        while let Ok(next) = rx.try_recv() {
            pending.push_back(next);
        }
        let key = (request.tab_id, request.target);
        if let Some(index) = pending
            .iter()
            .rposition(|queued| (queued.tab_id, queued.target) == key)
            && let Some(newest) = pending.remove(index)
        {
            pending
                .retain(|queued| (queued.tab_id, queued.target) != key);
            request = newest;
        }
        let result = vfs::list_dir(&request.location, request.show_hidden, request.sort);
        let response = DirResponse {
            req_id: request.req_id,
            tab_id: request.tab_id,
            location: request.location,
            target: request.target,
            result,
        };
        if tx.send(response).is_err() {
            break;
        }
        if let Some(ctx) = request.ctx {
            ctx.request_repaint();
        }
    }
}

pub struct PreviewRequest {
    pub req_id: u64,
    pub entry: Entry,
    pub key: PreviewKey,
    pub show_hidden: bool,
    pub archive_source: Option<PathBuf>,
    pub page: usize,
    pub ctx: Option<egui::Context>,
}

pub struct PreviewResponse {
    pub req_id: u64,
    pub key: PreviewKey,
    pub data: PreviewData,
}

pub struct PreviewWorker {
    tx: Sender<PreviewRequest>,
    rx: Receiver<PreviewResponse>,
}

impl PreviewWorker {
    pub fn spawn(pipeline: Arc<PreviewPipeline>) -> Self {
        let (tx_req, rx_req) = mpsc::channel();
        let (tx_resp, rx_resp) = mpsc::channel();
        std::thread::Builder::new()
            .name("wyazi-preview-worker".to_owned())
            .spawn(move || preview_worker_loop(rx_req, tx_resp, pipeline))
            .expect("failed to spawn preview worker");
        Self {
            tx: tx_req,
            rx: rx_resp,
        }
    }

    pub fn submit(&self, request: PreviewRequest) {
        let _ = self.tx.send(request);
    }

    pub fn try_recv(&self) -> Result<PreviewResponse, mpsc::TryRecvError> {
        self.rx.try_recv()
    }
}

fn preview_worker_loop(
    rx: Receiver<PreviewRequest>,
    tx: Sender<PreviewResponse>,
    pipeline: Arc<PreviewPipeline>,
) {
    while let Ok(mut request) = rx.recv() {
        while let Ok(next) = rx.try_recv() {
            request = next;
        }
        let data = match &request.archive_source {
            Some(archive_path) => crate::preview::preview_archive_entry(
                archive_path,
                &request.entry,
                request.show_hidden,
                request.page,
            ),
            None => pipeline
                .preview_page(&request.entry, request.show_hidden, request.page)
                .unwrap_or_else(|| {
                    PreviewData::Error("没有可用的预览器".to_owned())
                }),
        };
        let response = PreviewResponse {
            req_id: request.req_id,
            key: request.key,
            data,
        };
        if tx.send(response).is_err() {
            break;
        }
        if let Some(ctx) = request.ctx {
            ctx.request_repaint();
        }
    }
}

pub struct SizeRequest {
    pub req_id: u64,
    pub paths: Vec<PathBuf>,
    pub cancel: Arc<AtomicBool>,
    pub ctx: Option<egui::Context>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SizeEvent {
    Progress {
        req_id: u64,
        bytes: u64,
        files: usize,
        dirs: usize,
    },
    Finished {
        req_id: u64,
        bytes: u64,
        files: usize,
        dirs: usize,
        errors: usize,
        cancelled: bool,
    },
}

pub struct SizeWorker {
    tx: Sender<SizeRequest>,
    rx: Receiver<SizeEvent>,
}

impl SizeWorker {
    pub fn spawn() -> Self {
        let (tx_req, rx_req) = mpsc::channel();
        let (tx_event, rx_event) = mpsc::channel();
        std::thread::Builder::new()
            .name("wyazi-size-worker".to_owned())
            .spawn(move || size_worker_loop(rx_req, tx_event))
            .expect("failed to spawn size worker");
        Self {
            tx: tx_req,
            rx: rx_event,
        }
    }

    pub fn submit(&self, request: SizeRequest) {
        let _ = self.tx.send(request);
    }

    pub fn try_recv(&self) -> Result<SizeEvent, mpsc::TryRecvError> {
        self.rx.try_recv()
    }
}

fn size_worker_loop(rx: Receiver<SizeRequest>, tx: Sender<SizeEvent>) {
    while let Ok(mut request) = rx.recv() {
        while let Ok(newer) = rx.try_recv() {
            request = newer;
        }
        let outcome = walk_sizes(&request, &tx);
        let event = SizeEvent::Finished {
            req_id: request.req_id,
            bytes: outcome.bytes,
            files: outcome.files,
            dirs: outcome.dirs,
            errors: outcome.errors,
            cancelled: outcome.cancelled,
        };
        if tx.send(event).is_err() {
            break;
        }
        if let Some(ctx) = &request.ctx {
            ctx.request_repaint();
        }
    }
}

struct SizeOutcome {
    bytes: u64,
    files: usize,
    dirs: usize,
    errors: usize,
    cancelled: bool,
}

fn walk_sizes(request: &SizeRequest, tx: &Sender<SizeEvent>) -> SizeOutcome {
    let mut outcome = SizeOutcome {
        bytes: 0,
        files: 0,
        dirs: 0,
        errors: 0,
        cancelled: false,
    };
    let mut stack: Vec<PathBuf> = request.paths.iter().rev().cloned().collect();
    let mut items = 0usize;
    while let Some(path) = stack.pop() {
        if items.is_multiple_of(64) && request.cancel.load(Ordering::Relaxed) {
            outcome.cancelled = true;
            break;
        }
        items += 1;
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(_) => {
                outcome.errors += 1;
                continue;
            }
        };
        let file_type = meta.file_type();
        if file_type.is_symlink() || meta.is_file() {
            outcome.bytes = outcome.bytes.saturating_add(meta.len());
            outcome.files += 1;
        } else if file_type.is_dir() {
            outcome.dirs += 1;
            match std::fs::read_dir(&path) {
                Ok(entries) => {
                    for entry in entries {
                        match entry {
                            Ok(entry) => stack.push(entry.path()),
                            Err(_) => outcome.errors += 1,
                        }
                    }
                }
                Err(_) => outcome.errors += 1,
            }
        } else {
            outcome.files += 1;
        }
        if items.is_multiple_of(256) {
            let _ = tx.send(SizeEvent::Progress {
                req_id: request.req_id,
                bytes: outcome.bytes,
                files: outcome.files,
                dirs: outcome.dirs,
            });
            if let Some(ctx) = &request.ctx {
                ctx.request_repaint();
            }
        }
    }
    outcome
}

#[derive(Clone, Debug)]
pub enum FileOpKind {
    Copy {
        srcs: Vec<PathBuf>,
        dest_dir: PathBuf,
        clear_yank: bool,
    },
    Move { srcs: Vec<PathBuf>, dest_dir: PathBuf },
    Trash { paths: Vec<PathBuf> },
    UndoMove { pairs: Vec<(PathBuf, PathBuf)> },
    ExtractArchive {
        archive: PathBuf,
        inner_targets: Vec<String>,
        dest_dir: PathBuf,
    },
}

impl FileOpKind {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Copy { .. } | Self::Move { .. } => "粘贴",
            Self::Trash { .. } => "删除",
            Self::UndoMove { .. } => "撤销移动",
            Self::ExtractArchive { .. } => "解压",
        }
    }

    pub fn total(&self) -> usize {
        match self {
            Self::Copy { srcs, .. } | Self::Move { srcs, .. } => srcs.len(),
            Self::Trash { paths } => paths.len(),
            Self::UndoMove { pairs } => pairs.len(),
            Self::ExtractArchive { inner_targets, .. } => {
                inner_targets.len().max(1)
            }
        }
    }
}

pub struct FileOpRequest {
    pub task_id: u64,
    pub kind: FileOpKind,
    pub cancel: Arc<AtomicBool>,
    pub ctx: Option<egui::Context>,
}

pub enum FileOpEvent {
    Progress {
        task_id: u64,
        completed: usize,
        total: usize,
        current_name: String,
    },
    Finished {
        task_id: u64,
        label: &'static str,
        completed: usize,
        skipped: usize,
        cancelled: bool,
        errors: Vec<String>,
        clear_yank: bool,
        moved_pairs: Vec<(PathBuf, PathBuf)>,
    },
}

pub struct FileOpWorker {
    tx: Sender<FileOpRequest>,
    rx: Receiver<FileOpEvent>,
}

impl FileOpWorker {
    pub fn spawn() -> Self {
        let (tx_req, rx_req) = mpsc::channel();
        let (tx_event, rx_event) = mpsc::channel();
        std::thread::Builder::new()
            .name("wyazi-file-op-worker".to_owned())
            .spawn(move || file_op_worker_loop(rx_req, tx_event))
            .expect("failed to spawn file operation worker");
        Self {
            tx: tx_req,
            rx: rx_event,
        }
    }

    pub fn submit(&self, request: FileOpRequest) {
        let _ = self.tx.send(request);
    }

    pub fn try_recv(&self) -> Result<FileOpEvent, mpsc::TryRecvError> {
        self.rx.try_recv()
    }
}

struct OpProgress<'a> {
    task_id: u64,
    tx: &'a Sender<FileOpEvent>,
    ctx: &'a Option<egui::Context>,
}

impl OpProgress<'_> {
    fn report(&self, completed: usize, total: usize, current_name: String) {
        let _ = self.tx.send(FileOpEvent::Progress {
            task_id: self.task_id,
            completed,
            total,
            current_name,
        });
        if let Some(ctx) = self.ctx {
            ctx.request_repaint();
        }
    }
}

fn file_op_worker_loop(rx: Receiver<FileOpRequest>, tx: Sender<FileOpEvent>) {
    while let Ok(request) = rx.recv() {
        let label = request.kind.label();
        let progress = OpProgress {
            task_id: request.task_id,
            tx: &tx,
            ctx: &request.ctx,
        };
        let (completed, skipped, cancelled, errors, clear_yank, moved_pairs) =
            match &request.kind {
                FileOpKind::Copy {
                    srcs,
                    dest_dir,
                    clear_yank,
                } => process_transfer(
                    srcs,
                    dest_dir,
                    false,
                    *clear_yank,
                    &request.cancel,
                    &progress,
                ),
                FileOpKind::Move { srcs, dest_dir } => process_transfer(
                    srcs,
                    dest_dir,
                    true,
                    true,
                    &request.cancel,
                    &progress,
                ),
                FileOpKind::Trash { paths } => {
                    process_trash(paths, &request.cancel, &progress)
                }
                FileOpKind::UndoMove { pairs } => {
                    process_undo_move(pairs, &request.cancel, &progress)
                }
                FileOpKind::ExtractArchive {
                    archive,
                    inner_targets,
                    dest_dir,
                } => process_extract(
                    archive,
                    inner_targets,
                    dest_dir,
                    &request.cancel,
                    &progress,
                ),
            };
        let event = FileOpEvent::Finished {
            task_id: request.task_id,
            label,
            completed,
            skipped,
            cancelled,
            errors,
            clear_yank,
            moved_pairs,
        };
        if tx.send(event).is_err() {
            break;
        }
        if let Some(ctx) = &request.ctx {
            ctx.request_repaint();
        }
    }
}

type OpOutcome = (
    usize,
    usize,
    bool,
    Vec<String>,
    bool,
    Vec<(PathBuf, PathBuf)>,
);

fn process_transfer(
    srcs: &[PathBuf],
    dest_dir: &Path,
    cut: bool,
    clear_yank: bool,
    cancel: &AtomicBool,
    progress: &OpProgress<'_>,
) -> OpOutcome {
    let total = srcs.len();
    let mut completed = 0usize;
    let mut skipped = 0usize;
    let mut cancelled = false;
    let mut errors = Vec::new();
    let mut moved_pairs = Vec::new();
    for src in srcs {
        if cancel.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        let current_name = src
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| src.display().to_string());
        progress.report(completed, total, current_name);
        let Some(name) = src.file_name() else {
            continue;
        };
        if cut && same_directory(src.parent(), dest_dir) {
            skipped += 1;
            continue;
        }
        let meta = match std::fs::symlink_metadata(src) {
            Ok(meta) => meta,
            Err(err) => {
                errors.push(format!("{}: {err}", src.display()));
                continue;
            }
        };
        let dest = match fs_util::unique_dest(dest_dir, name, meta.is_dir()) {
            Ok(dest) => dest,
            Err(err) => {
                errors.push(format!("{}: {err}", src.display()));
                continue;
            }
        };
        if let Err(err) = fs_util::ensure_valid_copy_dest(src, &dest) {
            errors.push(format!("{}: {err}", src.display()));
            continue;
        }
        let result = if cut {
            fs_util::move_path_cancellable(src, &dest, cancel)
        } else {
            fs_util::copy_recursive_cancellable(src, &dest, cancel)
        };
        match result {
            Ok(()) => {
                completed += 1;
                if cut {
                    moved_pairs.push((src.clone(), dest.clone()));
                }
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {
                cancelled = true;
                break;
            }
            Err(err) => errors.push(format!("{}: {err}", src.display())),
        }
    }
    (completed, skipped, cancelled, errors, clear_yank, moved_pairs)
}

fn process_trash(
    paths: &[PathBuf],
    cancel: &AtomicBool,
    progress: &OpProgress<'_>,
) -> OpOutcome {
    let total = paths.len();
    let mut completed = 0usize;
    let mut cancelled = false;
    let mut errors = Vec::new();
    for path in paths {
        if cancel.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        let current_name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        progress.report(completed, total, current_name);
        match trash::delete(path) {
            Ok(()) => completed += 1,
            Err(err) => errors.push(format!("{}: {err}", path.display())),
        }
    }
    (completed, 0, cancelled, errors, false, Vec::new())
}

fn process_undo_move(
    pairs: &[(PathBuf, PathBuf)],
    cancel: &AtomicBool,
    progress: &OpProgress<'_>,
) -> OpOutcome {
    let total = pairs.len();
    let mut completed = 0usize;
    let mut cancelled = false;
    let mut errors = Vec::new();
    for (orig_src, moved_dst) in pairs.iter().rev() {
        if cancel.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        let current_name = moved_dst
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| moved_dst.display().to_string());
        progress.report(completed, total, current_name);
        if std::fs::symlink_metadata(moved_dst).is_err() {
            errors.push(format!(
                "无法撤销移动：目标已不存在: {}",
                moved_dst.display()
            ));
            continue;
        }
        if std::fs::symlink_metadata(orig_src).is_ok() {
            errors.push(format!(
                "无法撤销移动：原路径已被占用: {}",
                orig_src.display()
            ));
            continue;
        }
        if !orig_src.parent().is_some_and(Path::is_dir) {
            errors.push(format!(
                "无法撤销移动：原目录不存在: {}",
                orig_src.display()
            ));
            continue;
        }
        match fs_util::move_path_cancellable(moved_dst, orig_src, cancel) {
            Ok(()) => completed += 1,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {
                cancelled = true;
                break;
            }
            Err(err) => errors.push(format!("{}: {err}", moved_dst.display())),
        }
    }
    (completed, 0, cancelled, errors, false, Vec::new())
}

fn process_extract(
    archive: &Path,
    inner_targets: &[String],
    dest_dir: &Path,
    cancel: &AtomicBool,
    progress: &OpProgress<'_>,
) -> OpOutcome {
    let mut hook = |completed: usize, total: usize, name: &str| {
        progress.report(completed, total, name.to_owned());
    };
    match archive::extract_archive_with_hook(
        archive,
        inner_targets,
        dest_dir,
        cancel,
        &mut hook,
    ) {
        Ok(outcome) => (
            outcome.completed,
            outcome.skipped,
            outcome.cancelled,
            outcome.errors,
            false,
            Vec::new(),
        ),
        Err(err) => (
            0,
            0,
            err.kind() == io::ErrorKind::Interrupted,
            vec![err.to_string()],
            false,
            Vec::new(),
        ),
    }
}

fn same_directory(src_parent: Option<&Path>, cwd: &Path) -> bool {
    let Some(src_parent) = src_parent else {
        return false;
    };
    match (std::fs::canonicalize(src_parent), std::fs::canonicalize(cwd)) {
        (Ok(a), Ok(b)) => a == b,
        _ => src_parent == cwd,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::App;
    use crate::fs_util::Kind;
    use crate::preview::Preview;
    use std::fs;
    use std::path::Path;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "wyazi-worker-test-{}-{id}",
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

    fn entry_for(path: &Path) -> Entry {
        let meta = fs::metadata(path).ok();
        Entry {
            name: path.file_name().unwrap().to_string_lossy().into_owned(),
            path: path.to_path_buf(),
            kind: Kind::File,
            size: meta.as_ref().map(|m| m.len()).unwrap_or(0),
            modified: meta.as_ref().and_then(|m| m.modified().ok()),
            hidden: false,
        }
    }

    #[test]
    fn dir_worker_returns_directory_entries() {
        let tmp = TempDir::new();
        fs::write(tmp.path().join("a.txt"), b"a").unwrap();
        let worker = DirWorker::spawn();
        worker.submit(DirRequest {
            sort: Default::default(),
            req_id: 7,
            tab_id: 42,
            location: VfsLocation::Local(tmp.path().to_path_buf()),
            show_hidden: false,
            target: DirTarget::Current,
            ctx: None,
        });
        let response = worker
            .rx
            .recv_timeout(Duration::from_secs(5))
            .expect("dir worker should respond");
        assert_eq!(response.req_id, 7);
        assert_eq!(response.tab_id, 42);
        assert_eq!(response.target, DirTarget::Current);
        let entries = response.result.unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "a.txt");
    }

    #[test]
    fn preview_worker_returns_text_preview() {
        let tmp = TempDir::new();
        let path = tmp.path().join("sample.rs");
        fs::write(&path, b"fn main() {}\n").unwrap();
        let entry = entry_for(&path);
        let key = PreviewKey::from_entry(&entry, false);
        let worker = PreviewWorker::spawn(Arc::new(PreviewPipeline::default_pipeline()));
        worker.submit(PreviewRequest {
            req_id: 3,
            entry,
            key,
            show_hidden: false,
            archive_source: None,
            page: 0,
            ctx: None,
        });
        let response = worker
            .rx
            .recv_timeout(Duration::from_secs(5))
            .expect("preview worker should respond");
        assert_eq!(response.req_id, 3);
        match response.data {
            PreviewData::Text {
                content,
                language,
                encoding,
            } => {
                assert_eq!(content, "fn main() {}\n");
                assert_eq!(language, "rs");
                assert_eq!(encoding, "UTF-8");
            }
            _ => panic!("expected text preview"),
        }
    }

    #[test]
    fn stale_dir_response_is_discarded() {
        let tmp = TempDir::new();
        fs::write(tmp.path().join("a.txt"), b"a").unwrap();
        let mut app = App::with_cwd(tmp.path().to_path_buf());
        app.reload();
        let tab_id = app.active_tab().id;
        let current = app.active_tab().dir_req_id;
        let stale_id = current - 1;
        let junk = entry_for(&tmp.path().join("stale.txt"));
        app.handle_dir_response(DirResponse {
            req_id: stale_id,
            tab_id,
            location: VfsLocation::Local(tmp.path().to_path_buf()),
            target: DirTarget::Current,
            result: Ok(vec![junk]),
        });
        let tab = app.active_tab();
        assert_eq!(tab.entries.len(), 1);
        assert_eq!(tab.entries[0].name, "a.txt");

        let fresh = entry_for(&tmp.path().join("fresh.txt"));
        app.handle_dir_response(DirResponse {
            req_id: current,
            tab_id,
            location: VfsLocation::Local(tmp.path().to_path_buf()),
            target: DirTarget::Current,
            result: Ok(vec![fresh]),
        });
        let tab = app.active_tab();
        assert_eq!(tab.entries.len(), 1);
        assert_eq!(tab.entries[0].name, "fresh.txt");
    }

    #[test]
    fn file_op_worker_copies_batch_and_reports_progress() {
        let tmp = TempDir::new();
        let src_dir = tmp.path().join("src");
        let dst_dir = tmp.path().join("dst");
        fs::create_dir_all(&src_dir).unwrap();
        fs::create_dir_all(&dst_dir).unwrap();
        let mut srcs = Vec::new();
        for name in ["a.txt", "b.txt", "c.txt"] {
            let path = src_dir.join(name);
            fs::write(&path, name.as_bytes()).unwrap();
            srcs.push(path);
        }
        let worker = FileOpWorker::spawn();
        let cancel = Arc::new(AtomicBool::new(false));
        worker.submit(FileOpRequest {
            task_id: 9,
            kind: FileOpKind::Copy {
                srcs,
                dest_dir: dst_dir.clone(),
                clear_yank: true,
            },
            cancel: cancel.clone(),
            ctx: None,
        });
        let mut progress_events = Vec::new();
        loop {
            let event = worker
                .rx
                .recv_timeout(Duration::from_secs(5))
                .expect("file worker should emit events");
            match event {
                FileOpEvent::Progress {
                    completed,
                    total,
                    current_name,
                    ..
                } => progress_events.push((completed, total, current_name)),
                FileOpEvent::Finished {
                    completed,
                    skipped,
                    cancelled,
                    errors,
                    label,
                    clear_yank,
                    ..
                } => {
                    assert_eq!(completed, 3);
                    assert_eq!(skipped, 0);
                    assert!(!cancelled);
                    assert!(errors.is_empty());
                    assert_eq!(label, "粘贴");
                    assert!(clear_yank);
                    break;
                }
            }
        }
        assert_eq!(progress_events.len(), 3);
        assert_eq!(progress_events[0].0, 0);
        assert_eq!(progress_events[0].1, 3);
        assert_eq!(progress_events[1].0, 1);
        assert_eq!(progress_events[2].0, 2);
        for name in ["a.txt", "b.txt", "c.txt"] {
            assert_eq!(
                fs::read_to_string(dst_dir.join(name)).unwrap(),
                name
            );
        }
    }

    #[test]
    fn file_op_worker_honours_preset_cancel() {
        let tmp = TempDir::new();
        let src = tmp.path().join("a.txt");
        let dst_dir = tmp.path().join("dst");
        fs::write(&src, b"a").unwrap();
        fs::create_dir_all(&dst_dir).unwrap();
        let worker = FileOpWorker::spawn();
        let cancel = Arc::new(AtomicBool::new(true));
        worker.submit(FileOpRequest {
            task_id: 4,
            kind: FileOpKind::Copy {
                srcs: vec![src],
                dest_dir: dst_dir.clone(),
                clear_yank: true,
            },
            cancel,
            ctx: None,
        });
        let event = worker
            .rx
            .recv_timeout(Duration::from_secs(5))
            .expect("file worker should finish");
        match event {
            FileOpEvent::Finished {
                cancelled,
                completed,
                errors,
                ..
            } => {
                assert!(cancelled);
                assert_eq!(completed, 0);
                assert!(errors.is_empty());
            }
            FileOpEvent::Progress { .. } => panic!("expected finished event"),
        }
        assert!(!dst_dir.join("a.txt").exists());
    }

    #[test]
    fn stale_preview_response_does_not_replace_current_state() {
        let tmp = TempDir::new();
        let path = tmp.path().join("a.txt");
        fs::write(&path, b"hello").unwrap();
        let mut app = App::with_cwd(tmp.path().to_path_buf());
        let ctx = egui::Context::default();
        app.tick_preview(&ctx);
        let current = app.preview_req_id;
        let stale_id = current - 1;
        let entry = entry_for(&path);
        let key = PreviewKey::from_entry(&entry, false);
        app.handle_preview_response(
            &ctx,
            PreviewResponse {
                req_id: stale_id,
                key: key.clone(),
                data: PreviewData::Text {
                    content: "stale".to_owned(),
                    language: "txt",
                    encoding: "UTF-8",
                },
            },
        );
        assert!(app.preview.is_none());
        assert_eq!(app.preview_cache.len(), 0);

        app.handle_preview_response(
            &ctx,
            PreviewResponse {
                req_id: current,
                key,
                data: PreviewData::Text {
                    content: "fresh".to_owned(),
                    language: "txt",
                    encoding: "UTF-8",
                },
            },
        );
        match &app.preview {
            Some(Preview::Text { content, .. }) => assert_eq!(content, "fresh"),
            _ => panic!("expected fresh text preview"),
        }
        assert_eq!(app.preview_cache.len(), 1);
    }

    #[test]
    fn size_worker_sums_nested_files_and_dirs() {
        let tmp = TempDir::new();
        let root = tmp.path().join("root");
        let sub = root.join("sub");
        fs::create_dir_all(&sub).unwrap();
        fs::write(root.join("top.bin"), vec![b'a'; 5]).unwrap();
        fs::write(root.join("a.bin"), vec![b'b'; 10]).unwrap();
        fs::write(sub.join("b.bin"), vec![b'c'; 20]).unwrap();
        let worker = SizeWorker::spawn();
        worker.submit(SizeRequest {
            req_id: 11,
            paths: vec![root],
            cancel: Arc::new(AtomicBool::new(false)),
            ctx: None,
        });
        let event = wait_for_size_finished(&worker);
        match event {
            SizeEvent::Finished {
                req_id,
                bytes,
                files,
                dirs,
                errors,
                cancelled,
            } => {
                assert_eq!(req_id, 11);
                assert_eq!(bytes, 35);
                assert_eq!(files, 3);
                assert_eq!(dirs, 2);
                assert_eq!(errors, 0);
                assert!(!cancelled);
            }
            SizeEvent::Progress { .. } => panic!("expected finished event"),
        }
    }

    fn wait_for_size_finished(worker: &SizeWorker) -> SizeEvent {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match worker
                .rx
                .recv_timeout(Duration::from_secs(5))
                .expect("size worker should respond")
            {
                event @ SizeEvent::Finished { .. } => return event,
                SizeEvent::Progress { .. } => {
                    assert!(Instant::now() < deadline, "size walk timed out");
                }
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn size_worker_does_not_follow_directory_symlink_cycles() {
        let tmp = TempDir::new();
        let root = tmp.path().join("root");
        let sub = root.join("sub");
        fs::create_dir_all(&sub).unwrap();
        fs::write(root.join("a.bin"), vec![b'a'; 12]).unwrap();
        std::os::unix::fs::symlink(&root, sub.join("loop")).unwrap();
        let worker = SizeWorker::spawn();
        worker.submit(SizeRequest {
            req_id: 12,
            paths: vec![root],
            cancel: Arc::new(AtomicBool::new(false)),
            ctx: None,
        });
        match wait_for_size_finished(&worker) {
            SizeEvent::Finished {
                bytes,
                files,
                dirs,
                cancelled,
                ..
            } => {
                assert_eq!(dirs, 2);
                assert_eq!(files, 2);
                assert!(bytes >= 12);
                assert!(!cancelled);
            }
            SizeEvent::Progress { .. } => panic!("expected finished event"),
        }
    }

    #[test]
    fn size_worker_honours_cancel_flag() {
        let tmp = TempDir::new();
        let path = tmp.path().join("a.bin");
        fs::write(&path, vec![b'a'; 16]).unwrap();
        let worker = SizeWorker::spawn();
        worker.submit(SizeRequest {
            req_id: 13,
            paths: vec![path],
            cancel: Arc::new(AtomicBool::new(true)),
            ctx: None,
        });
        match wait_for_size_finished(&worker) {
            SizeEvent::Finished {
                cancelled,
                bytes,
                files,
                dirs,
                ..
            } => {
                assert!(cancelled);
                assert_eq!(bytes, 0);
                assert_eq!(files, 0);
                assert_eq!(dirs, 0);
            }
            SizeEvent::Progress { .. } => panic!("expected finished event"),
        }
    }
}
