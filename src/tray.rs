//! トレイアイコンと単一インスタンス（表示要求の IPC）。
//!
//! tray-icon はアイコンを作成したスレッドで Win32 メッセージループを回す必要があるため、
//! 専用スレッドを 1 本立ててアイコン作成・IPC 窓・メッセージループをその中で完結させる。
//! 2 個目の起動は名前付きミューテックスで検出し、IPC 窓へ WM_APP_SHOW を投げて終了する。
//! 1 個目はそれを受けて `Tray::Show` をチャネルに流し、iced 側の Subscription が拾う。
//! アイコンの左クリックで表示、右クリックでポップアップメニューを開く。
//! メニューはネイティブ (TrackPopupMenu) ではなく iced の別ウィンドウで描く
//! (ネイティブメニューは Windows の IME / UIA 一式をロードして約 10MB 増えるため)。

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;

use iced::futures::channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{CreateMutexW, GetCurrentThreadId};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, DispatchMessageW, FindWindowW,
    GetMessageW, GetWindowThreadProcessId, PeekMessageW, PostMessageW, PostThreadMessageW,
    RegisterClassW, TranslateMessage, MSG, PM_NOREMOVE, WM_APP, WNDCLASSW, WS_EX_TOOLWINDOW,
};

/// アプリ名（ツールチップ）
const APP_NAME: &str = "volemon";
/// 単一インスタンス判定用のミューテックス（ユーザーセッション単位）
const MUTEX_NAME: &str = "Local\\volemon-single-instance";
/// 表示要求を受け取る不可視ウィンドウのクラス名
const IPC_CLASS: &str = "VolemonIpc";
/// 2 個目の起動からの表示要求
const WM_APP_SHOW: u32 = WM_APP + 1;
/// トレイスレッドを止めるためのスレッドメッセージ
const WM_APP_QUIT: u32 = WM_APP + 2;
/// 2 個目の起動が 1 個目を探す上限（50ms x 60 = 3 秒）
const FIND_RETRIES: usize = 60;

static SENDER: OnceLock<UnboundedSender<Tray>> = OnceLock::new();
static RECEIVER: Mutex<Option<UnboundedReceiver<Tray>>> = Mutex::new(None);
static TRAY_THREAD_ID: AtomicU32 = AtomicU32::new(0);

/// トレイ / 起動要求から iced 側へ渡すイベント
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Tray {
    /// ウィンドウを表示する（2 個目の起動 / アイコンの左クリック）
    Show,
    /// ポップアップメニューを開く（アイコンの右クリック）。座標は物理ピクセル
    Menu { x: f64, y: f64 },
}

/// 1 個目だけが持つミューテックス。プロセス終了まで保持する
pub struct Instance(HANDLE);

impl Drop for Instance {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// 単一インスタンスを確保する。既に常駐中なら None を返す
pub fn acquire_instance() -> Option<Instance> {
    let name = wide(MUTEX_NAME);
    unsafe {
        let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        if handle.is_null() {
            // 取得できなくても起動は続ける（二重起動の抑止はできない）
            return Some(Instance(handle));
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(handle);
            None
        } else {
            Some(Instance(handle))
        }
    }
}

/// 既に常駐している 1 個目に表示要求を送る。届かなければ何も表示せず終了する
pub fn request_show() -> ! {
    let class = wide(IPC_CLASS);
    for _ in 0..FIND_RETRIES {
        unsafe {
            let hwnd = FindWindowW(class.as_ptr(), std::ptr::null());
            if !hwnd.is_null() {
                // 1 個目は前景権を持たないので、前景権を委譲してから表示要求を投げる (前面に出すため)
                let mut pid = 0;
                GetWindowThreadProcessId(hwnd, &mut pid);
                let _ = AllowSetForegroundWindow(pid);
                let _ = PostMessageW(hwnd, WM_APP_SHOW, 0, 0);
                std::process::exit(0);
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // 1 個目が応答しない。無言で終了する
    std::process::exit(1);
}

/// トレイスレッドを起動する。トレイアイコンを作れなかったときは None
pub fn spawn(config_error: bool) -> Option<JoinHandle<()>> {
    let (sender, receiver) = mpsc::unbounded();
    let _ = SENDER.set(sender);
    *RECEIVER.lock().unwrap() = Some(receiver);

    // アイコン作成の成否を受け取ってから戻る（失敗時は iced を起動しない）
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let thread = std::thread::spawn(move || run(ready_tx, config_error));

    match ready_rx.recv() {
        Ok(true) => Some(thread),
        _ => {
            let _ = thread.join();
            None
        }
    }
}

/// iced の Subscription 用。1 度だけ receiver を返す
pub fn receiver() -> UnboundedReceiver<Tray> {
    match RECEIVER.lock().unwrap().take() {
        Some(receiver) => receiver,
        // 2 度目以降の呼び出しでは何も流れないチャネルを返す
        None => mpsc::unbounded().1,
    }
}

/// トレイスレッドを止め、アイコンを消してから戻る
pub fn shutdown(thread: JoinHandle<()>) {
    let tid = TRAY_THREAD_ID.load(Ordering::Relaxed);
    if tid != 0 {
        // スレッドのメッセージキューができるまで数回試す
        for _ in 0..20 {
            let posted = unsafe { PostThreadMessageW(tid, WM_APP_QUIT, 0, 0) };
            if posted != 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    let _ = thread.join();
}

fn send(event: Tray) {
    if let Some(sender) = SENDER.get() {
        let _ = sender.unbounded_send(event);
    }
}

/// トレイスレッド本体。アイコン作成 → メッセージループ
fn run(ready: std::sync::mpsc::Sender<bool>, config_error: bool) {
    TRAY_THREAD_ID.store(unsafe { GetCurrentThreadId() }, Ordering::Relaxed);

    unsafe {
        // IPC 窓（不可視・タスクバーに出さない）
        let class = wide(IPC_CLASS);
        let instance = GetModuleHandleW(std::ptr::null());
        let wc = WNDCLASSW {
            lpfnWndProc: Some(ipc_proc),
            hInstance: instance,
            lpszClassName: class.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassW(&wc);
        let ipc = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class.as_ptr(),
            class.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        );
        if ipc.is_null() {
            let _ = ready.send(false);
            return;
        }

        // トレイアイコン（ここで失敗したら常駐できないので起動を中止する）
        let Some(tray) = create_tray(config_error) else {
            let _ = ready.send(false);
            return;
        };

        // メッセージキューを作ってから準備完了を伝える（PostThreadMessageW の取りこぼし防止）
        let mut msg: MSG = std::mem::zeroed();
        PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
        let _ = ready.send(true);

        loop {
            let ret = GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0);
            if ret == 0 || ret == -1 || msg.message == WM_APP_QUIT {
                break;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        // drop で Shell_NotifyIcon(NIM_DELETE) と DestroyWindow が走る
        drop(tray);
    }
}

/// 表示要求だけを拾う IPC 窓のウィンドウプロシージャ
unsafe extern "system" fn ipc_proc(
    hwnd: *mut std::ffi::c_void,
    msg: u32,
    wparam: usize,
    lparam: isize,
) -> isize {
    if msg == WM_APP_SHOW {
        send(Tray::Show);
        return 0;
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn create_tray(config_error: bool) -> Option<TrayIcon> {
    // 左クリックで表示、右クリックでポップアップメニュー。押した瞬間ではなく離した瞬間で判定する
    TrayIconEvent::set_event_handler(Some(|event: TrayIconEvent| {
        let TrayIconEvent::Click {
            button,
            button_state,
            position,
            ..
        } = event
        else {
            return;
        };
        if button_state != MouseButtonState::Up {
            return;
        }
        match button {
            MouseButton::Left => send(Tray::Show),
            MouseButton::Right => send(Tray::Menu {
                x: position.x,
                y: position.y,
            }),
            _ => {}
        }
    }));

    TrayIconBuilder::new()
        .with_tooltip(tooltip(config_error))
        .with_icon(tray_icon()?)
        .build()
        .ok()
}

/// トレイのツールチップ。設定を読めなかったときはメニューと同じ文言を添える
fn tooltip(config_error: bool) -> String {
    if config_error {
        format!("{APP_NAME} - {}", crate::config::parse_error_message())
    } else {
        APP_NAME.to_string()
    }
}

/// トレイアイコン。exe に埋め込んだ .ico の 32x32 を流用する (取れなければ常駐できないので None)
fn tray_icon() -> Option<Icon> {
    let png = crate::ico_png(include_bytes!("../ui/icons/volemon.ico"), 32)?;
    let image = ::image::load_from_memory(png).ok()?.into_rgba8();
    if image.dimensions() != (32, 32) {
        return None;
    }
    Icon::from_rgba(image.into_raw(), 32, 32).ok()
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_is_nul_terminated() {
        assert_eq!(
            wide("Quit"),
            vec![b'Q' as u16, b'u' as u16, b'i' as u16, b't' as u16, 0]
        );
    }
}
