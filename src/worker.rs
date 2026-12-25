use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use crate::fs_util::{self, Entry};
use crate::preview::{PreviewData, PreviewKey, PreviewPipeline};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirTarget {
    Current,
    Parent,
}

pub struct DirRequest {
    pub req_id: u64,
    pub tab_index: usize,
    pub path: PathBuf,
    pub show_hidden: bool,
    pub target: DirTarget,
    pub ctx: Option<egui::Context>,
}

pub struct DirResponse {
    pub req_id: u64,
    pub tab_index: usize,
    pub path: PathBuf,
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
        let key = (request.tab_index, request.target);
        if let Some(index) = pending
            .iter()
            .rposition(|queued| (queued.tab_index, queued.target) == key)
            && let Some(newest) = pending.remove(index)
        {
            pending
                .retain(|queued| (queued.tab_index, queued.target) != key);
            request = newest;
        }
        let result = fs_util::read_dir(&request.path, request.show_hidden);
        let response = DirResponse {
            req_id: request.req_id,
            tab_index: request.tab_index,
            path: request.path,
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
        let data = pipeline
            .preview(&request.entry, request.show_hidden)
            .unwrap_or_else(|| PreviewData::Error("没有可用的预览器".to_owned()));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::App;
    use crate::fs_util::Kind;
    use crate::preview::Preview;
    use std::fs;
    use std::path::Path;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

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
            req_id: 7,
            tab_index: 0,
            path: tmp.path().to_path_buf(),
            show_hidden: false,
            target: DirTarget::Current,
            ctx: None,
        });
        let response = worker
            .rx
            .recv_timeout(Duration::from_secs(5))
            .expect("dir worker should respond");
        assert_eq!(response.req_id, 7);
        assert_eq!(response.tab_index, 0);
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
        let current = app.active_tab().dir_req_id;
        let stale_id = current - 1;
        let junk = entry_for(&tmp.path().join("stale.txt"));
        app.handle_dir_response(DirResponse {
            req_id: stale_id,
            tab_index: 0,
            path: tmp.path().to_path_buf(),
            target: DirTarget::Current,
            result: Ok(vec![junk]),
        });
        let tab = app.active_tab();
        assert_eq!(tab.entries.len(), 1);
        assert_eq!(tab.entries[0].name, "a.txt");

        let fresh = entry_for(&tmp.path().join("fresh.txt"));
        app.handle_dir_response(DirResponse {
            req_id: current,
            tab_index: 0,
            path: tmp.path().to_path_buf(),
            target: DirTarget::Current,
            result: Ok(vec![fresh]),
        });
        let tab = app.active_tab();
        assert_eq!(tab.entries.len(), 1);
        assert_eq!(tab.entries[0].name, "fresh.txt");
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
}
