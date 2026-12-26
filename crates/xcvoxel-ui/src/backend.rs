//! Connects the interface with the launcher, whose work runs on Tokio.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context as TaskContext, Poll};
use std::time::Duration;

use gpui_kit::{App, BorrowAppContext as _, Context, Global, Task, Window};
use tokio::runtime::Runtime;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use xcvoxel_app::Launcher;
use xcvoxel_net::{DownloadProgress, from_disk};

struct Backend {
    launcher: Launcher,
    runtime: Runtime,
}

impl Global for Backend {}

pub fn runtime() -> std::io::Result<Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .thread_name("xcvoxel-bg")
        .build()
}

/// Make the launcher available to all views.
pub fn install(launcher: Launcher, runtime: Runtime, cx: &mut App) {
    cx.set_global(Backend { launcher, runtime });
}

/// Cancel all work when the launcher closes. What is moving files right now may finish.
pub fn shut_down(cx: &mut App) {
    cx.update_global(|backend: &mut Backend, _| {
        let idle = tokio::runtime::Builder::new_current_thread().build();
        if let Ok(idle) = idle {
            let runtime = std::mem::replace(&mut backend.runtime, idle);
            runtime.shutdown_timeout(Duration::from_secs(10));
        }
    });
}

pub fn launcher(cx: &App) -> Launcher {
    cx.global::<Backend>().launcher.clone()
}

/// Something that runs on Tokio. Dropping it cancels it.
pub struct Work<T>(JoinHandle<T>);

impl<T> Future for Work<T> {
    type Output = T;

    fn poll(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<T> {
        match Pin::new(&mut self.0).poll(cx) {
            Poll::Ready(Ok(value)) => Poll::Ready(value),
            Poll::Ready(Err(err)) if err.is_panic() => {
                std::panic::resume_unwind(err.into_panic());
            }
            // Cancelled, which only happens when the launcher closes: nobody waits any more.
            Poll::Ready(Err(_)) | Poll::Pending => Poll::Pending,
        }
    }
}

impl<T> Drop for Work<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub fn start<T: Send + 'static>(
    cx: &App,
    work: impl Future<Output = T> + Send + 'static,
) -> Work<T> {
    Work(cx.global::<Backend>().runtime.spawn(work))
}

/// Run `work` in the background and hand its result to the view. Dropping the task cancels it.
pub fn run<V: 'static, T: Send + 'static>(
    cx: &mut Context<V>,
    work: impl Future<Output = T> + Send + 'static,
    done: impl FnOnce(&mut V, T, &mut Context<V>) + 'static,
) -> Task<()> {
    let work = start(cx, work);
    cx.spawn(async move |this, cx| {
        let result = work.await;
        let _ = this.update(cx, |view, cx| {
            done(view, result, cx);
            cx.notify();
        });
    })
}

/// Ask stores something. What they said the last time is there at once and comes first, then
/// what they say now, after `pause`. The view is told whether an answer is the new one.
pub fn ask<V: 'static, T: Send + 'static, F: Future<Output = T> + Send + 'static>(
    cx: &mut Context<V>,
    pause: Duration,
    question: impl Fn() -> F,
    answered: impl Fn(&mut V, T, bool, &mut Context<V>) + 'static,
) -> Task<()> {
    let old = start(cx, from_disk(question()));
    let question = question();
    let new = start(cx, async move {
        tokio::time::sleep(pause).await;
        question.await
    });
    cx.spawn(async move |this, cx| {
        for (answer, is_new) in [(old, false), (new, true)] {
            let answer = answer.await;
            let _ = this.update(cx, |view, cx| {
                answered(view, answer, is_new, cx);
                cx.notify();
            });
        }
    })
}

/// Like [`run`], for results that need the window.
pub fn run_in<V: 'static, T: Send + 'static>(
    window: &Window,
    cx: &mut Context<V>,
    work: impl Future<Output = T> + Send + 'static,
    done: impl FnOnce(&mut V, T, &mut Window, &mut Context<V>) + 'static,
) -> Task<()> {
    let work = start(cx, work);
    cx.spawn_in(window, async move |this, cx| {
        let result = work.await;
        let _ = this.update_in(cx, |view, window, cx| {
            done(view, result, window, cx);
            cx.notify();
        });
    })
}

/// Run something that reads files or blocks in another way.
pub fn run_blocking<V: 'static, T: Send + 'static>(
    cx: &mut Context<V>,
    work: impl FnOnce(Launcher) -> T + Send + 'static,
    done: impl FnOnce(&mut V, T, &mut Context<V>) + 'static,
) -> Task<()> {
    let launcher = launcher(cx);
    let work = async move {
        match tokio::task::spawn_blocking(move || work(launcher)).await {
            Ok(value) => value,
            Err(err) if err.is_panic() => std::panic::resume_unwind(err.into_panic()),
            Err(_) => std::future::pending().await,
        }
    };
    run(cx, work, done)
}

/// Reports how far a job is. Only the newest state is kept, so it can be called often.
#[derive(Clone)]
pub struct ProgressSender(Arc<watch::Sender<DownloadProgress>>);

impl ProgressSender {
    pub fn new() -> (Self, watch::Receiver<DownloadProgress>) {
        let (tx, rx) = watch::channel(DownloadProgress::default());
        (Self(Arc::new(tx)), rx)
    }

    pub fn send(&self, progress: DownloadProgress) {
        self.0.send_replace(progress);
    }

    /// In the form the launcher's functions expect.
    pub fn callback(self) -> impl Fn(DownloadProgress) + Send + Sync + Clone + 'static {
        move |progress| self.send(progress)
    }
}
