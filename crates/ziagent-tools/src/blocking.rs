use ziagent_core::tool::ToolExecutionError;

use crate::process::Scope;

pub async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, ToolExecutionError> + Send + 'static,
) -> Result<T, ToolExecutionError> {
    let scope = Scope::default();
    let inside = scope.clone();
    let mut stop = StopOnDrop(Some(scope));
    let handle = match tokio::runtime::Handle::try_current() {
        Ok(handle) => handle,
        Err(_) => {
            // 同步 Harness/直接工具调用同样复用一个有界池，不为每次操作新建线程。
            static FALLBACK: std::sync::OnceLock<tokio::runtime::Runtime> =
                std::sync::OnceLock::new();
            if FALLBACK.get().is_none() {
                let runtime = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(1)
                    .max_blocking_threads(32)
                    .thread_stack_size(1024 * 1024)
                    .thread_keep_alive(std::time::Duration::from_secs(10))
                    .thread_name("ziagent-tool")
                    .build()
                    .map_err(|e| ToolExecutionError::other(format!("tool worker pool failed: {e}")))?;
                let _ = FALLBACK.set(runtime);
            }
            FALLBACK.get().unwrap().handle().clone()
        }
    };
    let answer = handle.spawn_blocking(move || inside.enter(work)).await;
    stop.0 = None;
    answer.map_err(|e| ToolExecutionError::other(format!("tool worker exited abnormally: {e}")))?
}

struct StopOnDrop(Option<Scope>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        if let Some(scope) = &self.0 {
            scope.stop();
        }
    }
}
