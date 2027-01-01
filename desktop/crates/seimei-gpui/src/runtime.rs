//! Dedicated Tokio runtime bridge for seimei-gpui.

use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, OnceLock};

use seimei_client::api::SeimeiClient;
use seimei_client::cache::{ChatCacheWriter, UiPrefs, write_prefs_async};
use seimei_client::models::{EventRecord, StreamEvent};
use tokio::runtime::Runtime;
use tokio::sync::{Notify, mpsc, oneshot};

static SHARED_RUNTIME: OnceLock<Arc<AppRuntime>> = OnceLock::new();

/// Cheap O(1)-clonable map from server image/file paths to cached local files on disk.
#[derive(Clone, Default)]
pub struct MediaMap(pub Arc<HashMap<String, PathBuf>>);

impl MediaMap {
    pub fn get(&self, key: &str) -> Option<PathBuf> {
        self.0.get(key).cloned()
    }
}

pub struct AppRuntime {
    rt: Runtime,
    cache_dir: PathBuf,
    stream_wake: Mutex<Option<Arc<Notify>>>,
    stream_error: Arc<Mutex<Option<String>>>,
    chat_cache: ChatCacheWriter,
}

impl AppRuntime {
    pub fn boot(cache_dir: PathBuf) -> Self {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(4)
            .thread_stack_size(512 * 1024)
            .thread_name("seimei-runtime")
            .enable_all()
            .build()
            .expect("tokio runtime builds");
        let _ = std::fs::create_dir_all(&cache_dir);
        AppRuntime {
            rt,
            cache_dir,
            stream_wake: Mutex::new(None),
            stream_error: Arc::new(Mutex::new(None)),
            chat_cache: ChatCacheWriter::default(),
        }
    }

    /// Returns the process-wide shared runtime, booting it once if needed.
    /// Sharing one runtime avoids spinning up duplicate thread pools when reopening a window from tray.
    pub fn shared(cache_dir: PathBuf) -> Arc<Self> {
        SHARED_RUNTIME.get_or_init(|| Arc::new(Self::boot(cache_dir))).clone()
    }

    pub fn cache_dir(&self) -> &PathBuf {
        &self.cache_dir
    }

    /// Runs a Tokio future on the background runtime and returns a runtime-agnostic oneshot receiver.
    pub fn dispatch<T, F>(&self, fut: F) -> oneshot::Receiver<Result<T, String>>
    where
        T: Send + 'static,
        F: Future<Output = Result<T, String>> + Send + 'static,
    {
        let (tx, rx) = oneshot::channel();
        self.rt.spawn(async move {
            let _ = tx.send(fut.await);
        });
        rx
    }

    /// Spawns a fire-and-forget task on the Tokio runtime.
    pub fn spawn<F>(&self, fut: F) -> tokio::task::JoinHandle<()>
    where
        F: Future<Output = ()> + Send + 'static,
    {
        self.rt.spawn(fut)
    }

    /// Reports view and window focus to `/api/presence` for cookie or no-login sessions.
    pub fn report_presence(&self, client: SeimeiClient, view: impl Into<String>, focused: bool) {
        let view = view.into();
        self.rt.spawn(async move {
            let _ = client.presence(&view, focused).await;
        });
    }

    /// Starts the persistent SSE stream loop and also returns the `Notify` handle for immediate reconnects.
    pub fn start_stream_with_wake(
        &self,
        client: SeimeiClient,
        last_id: Arc<AtomicU64>,
    ) -> (mpsc::UnboundedReceiver<StreamEvent>, tokio::task::JoinHandle<()>, Arc<Notify>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let wake = Arc::new(Notify::new());
        *self.stream_wake.lock().unwrap() = Some(wake.clone());
        *self.stream_error.lock().unwrap() = None;
        let handle = self.rt.spawn(seimei_client::stream::run_stream_full(
            client,
            last_id,
            tx,
            wake.clone(),
            Some(self.stream_error.clone()),
        ));
        (rx, handle, wake)
    }

    /// Wakes a sleeping SSE reconnect loop immediately (for `"Try now"` or window focus/resume).
    pub fn wake_stream(&self) {
        if let Some(w) = self.stream_wake.lock().unwrap().as_ref() {
            w.notify_one();
        }
    }

    /// Returns the latest non-transient SSE HTTP error (`421`/`403`), cleared once the stream is back online.
    pub fn last_stream_error(&self) -> Option<String> {
        self.stream_error.lock().unwrap().clone()
    }

    /// Schedules a debounced background `chat-cache.json` write so SSE bursts never `fsync` on the UI thread.
    pub fn schedule_chat_cache(&self, dir: PathBuf, events: Arc<[EventRecord]>) {
        self.chat_cache.schedule(self.rt.handle(), dir, events);
    }

    /// Flushes any pending debounced chat cache snapshot synchronously (called on hide/quit).
    pub fn flush_chat_cache(&self) {
        self.chat_cache.flush();
    }

    /// Persists UI preferences on the background blocking pool instead of fsyncing on the UI thread.
    pub fn write_prefs(&self, dir: PathBuf, prefs: UiPrefs) {
        write_prefs_async(self.rt.handle(), dir, prefs);
    }
}

pub async fn await_task<T>(rx: oneshot::Receiver<Result<T, String>>) -> Result<T, String> {
    match rx.await {
        Ok(res) => res,
        Err(_) => Err("Background task cancelled.".into()),
    }
}
