use std::io::IsTerminal;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use dmsender_core::{AppResult, SendHandle};

/// 终端键盘监听桥接器：将 p / c / q 按键转换为 `SendHandle` 控制指令
pub struct KeyboardListener {
    stop_flag: Arc<AtomicBool>,
    handle: tokio::task::JoinHandle<()>,
}

impl KeyboardListener {
    pub fn spawn(send_handle: SendHandle) -> Option<Self> {
        if !std::io::stdin().is_terminal() {
            return None;
        }

        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_for_thread = Arc::clone(&stop_flag);

        let handle = tokio::task::spawn_blocking(move || {
            while !stop_for_thread.load(Ordering::Relaxed) && !send_handle.is_closed() {
                match event::poll(Duration::from_millis(100)) {
                    Ok(true) => match event::read() {
                        Ok(Event::Key(key))
                            if key.kind == KeyEventKind::Press
                                && !key
                                    .modifiers
                                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                        {
                            if let KeyCode::Char(c) = key.code {
                                match c {
                                    'p' | 'P' if send_handle.pause().is_ok() => {
                                        println!("\n暂停信号已接收，等待当前操作完成...");
                                    }
                                    'c' | 'C' if send_handle.resume().is_ok() => {
                                        println!("\n▶  继续发送...");
                                    }
                                    'q' | 'Q' => {
                                        if send_handle.stop().is_ok() {
                                            println!("\n🛑 退出信号已接收...");
                                        }
                                        break;
                                    }
                                    _ => {}
                                }
                            }
                        }
                        Ok(_) => {}
                        Err(_) => break,
                    },
                    Ok(false) => {}
                    Err(_) => break,
                }
            }
        });

        Some(Self { stop_flag, handle })
    }

    pub async fn stop(listener: &mut Option<Self>) {
        if let Some(l) = listener.take() {
            l.stop_flag.store(true, Ordering::Relaxed);
            let _ = l.handle.await;
        }
    }

    /// 临时停止键盘监听，在阻塞线程池中执行交互式终端提示，结束后恢复监听
    pub async fn pause_during<T, F>(
        listener: &mut Option<Self>,
        send_handle: &SendHandle,
        prompt_fn: F,
    ) -> AppResult<T>
    where
        T: Send + 'static,
        F: FnOnce() -> AppResult<T> + Send + 'static,
    {
        Self::stop(listener).await;
        let result = tokio::task::spawn_blocking(prompt_fn)
            .await
            .map_err(|e| dmsender_core::AppError::Cancelled(format!("终端交互线程异常: {e}")))?;
        if listener.is_none() && !send_handle.is_closed() {
            *listener = Self::spawn(send_handle.clone());
        }
        result
    }
}
