//! 既定の再生デバイスの列挙と切替 (COM)。
//!
//! UI スレッドの COM は winit が OleInitialize (STA) のため、MTA を要求する処理は専用スレッドで呼ぶ。
//! 取得は snapshot() 1 回に畳み、書き込みは device_id を照合してから行う。

// COM の vtable 名は Windows SDK の公式名をそのまま使うため、このモジュールだけ命名規則を緩める。
mod policy_config {
    #![allow(non_snake_case)]

    use super::*;

    // windows 0.62.2 は IPolicyConfig 未収録。vtable 順序 = 宣言順なので省略不可。
    #[interface("f8679f50-850a-41cf-9c72-430f290290c8")]
    pub unsafe trait IPolicyConfig: IUnknown {
        pub unsafe fn GetMixFormat(
            &self,
            device_name: PCWSTR,
            format: *mut *mut WAVEFORMATEX,
        ) -> Result<()>;
        pub unsafe fn GetDeviceFormat(
            &self,
            device_name: PCWSTR,
            default: i32,
            format: *mut *mut WAVEFORMATEX,
        ) -> Result<()>;
        pub unsafe fn ResetDeviceFormat(&self, device_name: PCWSTR) -> Result<()>;
        pub unsafe fn SetDeviceFormat(
            &self,
            device_name: PCWSTR,
            endpoint: *const WAVEFORMATEX,
            mix: *const WAVEFORMATEX,
        ) -> Result<()>;
        pub unsafe fn GetProcessingPeriod(
            &self,
            device_name: PCWSTR,
            default: i32,
            period: *mut i64,
            min_period: *mut i64,
        ) -> Result<()>;
        pub unsafe fn SetProcessingPeriod(
            &self,
            device_name: PCWSTR,
            period: *const i64,
        ) -> Result<()>;
        pub unsafe fn GetShareMode(
            &self,
            device_name: PCWSTR,
            mode: *mut DeviceSharingMode,
        ) -> Result<()>;
        pub unsafe fn SetShareMode(
            &self,
            device_name: PCWSTR,
            mode: *const DeviceSharingMode,
        ) -> Result<()>;
        pub unsafe fn GetPropertyValue(
            &self,
            device_name: PCWSTR,
            key: *const PROPERTYKEY,
            fx_store: i32,
            value: *mut PROPVARIANT,
        ) -> Result<()>;
        pub unsafe fn SetPropertyValue(
            &self,
            device_name: PCWSTR,
            key: *const PROPERTYKEY,
            fx_store: i32,
            value: *const PROPVARIANT,
        ) -> Result<()>;
        pub unsafe fn SetDefaultEndpoint(&self, device_name: PCWSTR, role: ERole) -> Result<()>;
        pub unsafe fn SetEndpointVisibility(&self, device_name: PCWSTR, visible: i32)
            -> Result<()>;
    }
}

use std::collections::HashMap;
use std::path::Path;
use std::sync::{LazyLock, Mutex};

use windows::core::{
    interface, Error, IUnknown, IUnknown_Vtbl, Interface, Result, GUID, HSTRING, PCWSTR, PWSTR,
};
use windows::Devices::Custom::DeviceSharingMode;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{CloseHandle, E_UNEXPECTED, PROPERTYKEY, SIZE, S_OK};
use windows::Win32::Graphics::Gdi::{
    DeleteObject, GetDC, GetDIBits, ReleaseDC, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    eCommunications, eConsole, eMultimedia, eRender, AudioSessionStateExpired, ERole,
    IAudioSessionControl2, IAudioSessionManager2, IMMDevice, IMMDeviceEnumerator,
    ISimpleAudioVolume, MMDeviceEnumerator, DEVICE_STATE_ACTIVE, WAVEFORMATEX,
};
use windows::Win32::Storage::EnhancedStorage::PKEY_FileDescription;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::{
    IShellItem2, IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_ICONONLY,
};

const CLSID_CPOLICYCONFIGCLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

/// 上限 (exe パス種類数)。超過した新規キーはキャッシュしない。
const CACHE_MAX: usize = 200;

static CACHE: LazyLock<Mutex<HashMap<String, Cached>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// アクティブな再生エンドポイント 1 件。
#[derive(Clone, Debug)]
pub struct Endpoint {
    pub name: String,
    pub is_default: bool,
    pub id: String,
}

/// 音量 (0.0..=1.0) と Mute。
#[derive(Clone, Copy, Debug, Default)]
pub struct Level {
    pub volume: f32,
    pub muted: bool,
}

/// 表示用のアプリ 1 セッション。
#[derive(Clone, Debug)]
pub struct AppVolume {
    /// `GetSessionInstanceIdentifier` の値。セッションインスタンスごとに一意
    pub instance_id: String,
    pub name: String,
    /// 32x32 RGBA。取得できなければ None。
    pub icon: Option<Vec<u8>>,
    pub level: Level,
}

/// 既定デバイス 1 回分のスナップショット。
#[derive(Clone, Debug)]
pub struct Snapshot {
    /// 既定 (＝表示していた値の出所)。書き込み時の照合に使う
    pub device_id: String,
    /// id 昇順
    pub devices: Vec<Endpoint>,
    pub master: Level,
    /// システム音セッションが無ければ None
    pub system: Option<Level>,
    /// instance id 昇順
    pub apps: Vec<AppVolume>,
}

/// キャッシュ 1 件。取得結果と「次にヒットしたら取り直すか」を持つ。
struct Cached {
    name: String,
    icon: Option<Vec<u8>>,
    /// true = 未確定。次にヒットしたら 1 度だけ取り直して false にする。
    refetch_next: bool,
}

/// 既定デバイスの全状態を 1 回の COM で取得する。専用スレッドで呼ぶ。
pub fn snapshot() -> std::result::Result<Snapshot, String> {
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    unsafe { snapshot_inner().map_err(|e| e.to_string()) }
}

unsafe fn snapshot_inner() -> Result<Snapshot> {
    let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    let default = enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?;
    let default_id = device_id(&default);

    let collection = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
    let mut devices = Vec::new();
    for i in 0..collection.GetCount()? {
        let device = collection.Item(i)?;
        let id = device_id(&device);
        let name = device
            .OpenPropertyStore(STGM_READ)?
            .GetValue(&PKEY_Device_FriendlyName)?
            .to_string();
        devices.push(Endpoint {
            name,
            is_default: id == default_id,
            id,
        });
    }
    devices.sort_by(|a, b| a.id.cmp(&b.id));

    let endpoint: IAudioEndpointVolume = default.Activate(CLSCTX_ALL, None)?;
    let master = Level {
        volume: endpoint.GetMasterVolumeLevelScalar()?,
        muted: endpoint.GetMute()?.as_bool(),
    };

    let manager: IAudioSessionManager2 = default.Activate(CLSCTX_ALL, None)?;
    let list = manager.GetSessionEnumerator()?;
    let mut system = None;
    let mut apps = Vec::new();
    for i in 0..list.GetCount()? {
        let control = list.GetSession(i)?;
        let control2: IAudioSessionControl2 = control.cast()?;
        // 終了したアプリのセッションは Expired で残ることがあるので除外する
        if control2.GetState()? == AudioSessionStateExpired {
            continue;
        }
        let volume: ISimpleAudioVolume = control.cast()?;
        let level = Level {
            volume: volume.GetMasterVolume()?,
            muted: volume.GetMute()?.as_bool(),
        };
        if control2.IsSystemSoundsSession() == S_OK {
            system = Some(level);
            continue;
        }
        let pid = control2.GetProcessId()?;
        let (name, icon) = match session_exe(pid) {
            Some(path) => lookup(&path, |exe| unsafe { (app_name(exe), icon_rgba(exe)) }),
            None => (format!("PID {pid}"), None),
        };
        apps.push(AppVolume {
            instance_id: pwstr_to_string(control2.GetSessionInstanceIdentifier()?),
            name,
            icon,
            level,
        });
    }
    apps.sort_by(|a, b| a.instance_id.cmp(&b.instance_id));

    Ok(Snapshot {
        device_id: default_id,
        devices,
        master,
        system,
        apps,
    })
}

/// 既定デバイスを `id` に切り替え、切替後の snapshot を返す。専用スレッドで呼ぶ。
pub fn set_default(id: &str) -> std::result::Result<Snapshot, String> {
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    unsafe {
        // 既定は ERole ごとに存在するため 3 役割すべてに設定する
        let policy: policy_config::IPolicyConfig =
            CoCreateInstance(&CLSID_CPOLICYCONFIGCLIENT, None, CLSCTX_ALL)
                .map_err(|e| e.to_string())?;
        let id = HSTRING::from(id);
        let ptr = PCWSTR(id.as_ptr());
        for role in [eConsole, eMultimedia, eCommunications] {
            policy
                .SetDefaultEndpoint(ptr, role)
                .map_err(|e| e.to_string())?;
        }
        snapshot_inner().map_err(|e| e.to_string())
    }
}

/// 既定デバイスを取得し、`expected` と照合する。不一致は Err (表示していた値と書き込み先のずれ)。
unsafe fn default_device(expected: &str) -> Result<IMMDevice> {
    let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?;
    if device_id(&device) != expected {
        return Err(Error::new(E_UNEXPECTED, "default device changed"));
    }
    Ok(device)
}

/// 既定デバイスのマスター音量を設定する。専用スレッドで呼ぶ。
pub fn set_master_volume(expected: &str, value: f32) -> std::result::Result<(), String> {
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    unsafe {
        let device = default_device(expected).map_err(|e| e.to_string())?;
        let volume: IAudioEndpointVolume = device
            .Activate(CLSCTX_ALL, None)
            .map_err(|e| e.to_string())?;
        volume
            .SetMasterVolumeLevelScalar(value, std::ptr::null())
            .map_err(|e| e.to_string())
    }
}

/// 既定デバイスのマスター Mute を設定し、読み戻した状態を返す。専用スレッドで呼ぶ。
pub fn set_master_mute(expected: &str, muted: bool) -> std::result::Result<bool, String> {
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    unsafe {
        let device = default_device(expected).map_err(|e| e.to_string())?;
        let volume: IAudioEndpointVolume = device
            .Activate(CLSCTX_ALL, None)
            .map_err(|e| e.to_string())?;
        volume
            .SetMute(muted, std::ptr::null())
            .map_err(|e| e.to_string())?;
        Ok(volume.GetMute().map_err(|e| e.to_string())?.as_bool())
    }
}

/// 対象セッション (None はシステム音) の音量を設定する。専用スレッドで呼ぶ。
pub fn set_session_volume(
    expected: &str,
    session: Option<&str>,
    value: f32,
) -> std::result::Result<(), String> {
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    unsafe {
        let device = default_device(expected).map_err(|e| e.to_string())?;
        let volume = find_session(&device, session)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "audio session not found".to_string())?;
        volume
            .SetMasterVolume(value, std::ptr::null())
            .map_err(|e| e.to_string())
    }
}

/// 対象セッション (None はシステム音) の Mute を設定し、読み戻した状態を返す。専用スレッドで呼ぶ。
pub fn set_session_mute(
    expected: &str,
    session: Option<&str>,
    muted: bool,
) -> std::result::Result<bool, String> {
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    unsafe {
        let device = default_device(expected).map_err(|e| e.to_string())?;
        let volume = find_session(&device, session)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "audio session not found".to_string())?;
        volume
            .SetMute(muted, std::ptr::null())
            .map_err(|e| e.to_string())?;
        Ok(volume.GetMute().map_err(|e| e.to_string())?.as_bool())
    }
}

/// デバイスのセッションから対象を 1 つ探す (None はシステム音、Some は instance id 一致)。
unsafe fn find_session(
    device: &IMMDevice,
    instance_id: Option<&str>,
) -> Result<Option<ISimpleAudioVolume>> {
    let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
    let list = manager.GetSessionEnumerator()?;
    for i in 0..list.GetCount()? {
        let control = list.GetSession(i)?;
        let control2: IAudioSessionControl2 = control.cast()?;
        let matched = match instance_id {
            None => control2.IsSystemSoundsSession() == S_OK,
            Some(id) => {
                // 終了したセッションは対象にしない
                control2.GetState()? != AudioSessionStateExpired
                    && pwstr_to_string(control2.GetSessionInstanceIdentifier()?) == id
            }
        };
        if matched {
            return Ok(Some(control.cast()?));
        }
    }
    Ok(None)
}

/// `IMMDevice::GetId` は CoTaskMem 確保の文字列: コピー後に解放する。
unsafe fn device_id(device: &IMMDevice) -> String {
    pwstr_to_string(device.GetId().unwrap_or_default())
}

/// CoTaskMem 確保の PWSTR を String にコピーして解放する。
unsafe fn pwstr_to_string(raw: PWSTR) -> String {
    let s = raw.to_string().unwrap_or_default();
    if !raw.is_null() {
        CoTaskMemFree(Some(raw.0 as *const std::ffi::c_void));
    }
    s
}

/// セッションの PID から exe パスを得る。権限を変えて再試行する。
unsafe fn session_exe(pid: u32) -> Option<std::path::PathBuf> {
    for access in [PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_QUERY_INFORMATION] {
        if let Ok(handle) = OpenProcess(access, false, pid) {
            let mut buf = vec![0u16; 1024];
            let mut size = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_WIN32,
                PWSTR(buf.as_mut_ptr()),
                &mut size,
            );
            let _ = CloseHandle(handle);
            if ok.is_ok() {
                let path = String::from_utf16_lossy(&buf[..size as usize]);
                return Some(std::path::PathBuf::from(path));
            }
        }
    }
    None
}

/// exe パス -> アプリ表示名 (`PKEY_FileDescription`)。取れなければ None。
unsafe fn app_name(exe: &std::path::Path) -> Option<String> {
    let hpath = HSTRING::from(exe.as_os_str());
    let item: IShellItem2 = SHCreateItemFromParsingName(&hpath, None).ok()?;
    let name = pwstr_to_string(item.GetString(&PKEY_FileDescription).ok()?); // PWSTR
    (!name.is_empty()).then_some(name)
}

/// exe パス -> 32x32 RGBA。取得できなければ None。
unsafe fn icon_rgba(exe: &std::path::Path) -> Option<Vec<u8>> {
    const PX: i32 = 32;
    let hpath = HSTRING::from(exe.as_os_str());
    let factory: IShellItemImageFactory = SHCreateItemFromParsingName(&hpath, None).ok()?;
    let hbm = factory
        .GetImage(SIZE { cx: PX, cy: PX }, SIIGBF_ICONONLY)
        .ok()?;

    let hdc = GetDC(None);
    let mut bi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: PX,
            biHeight: -PX, // 負値 = トップダウン
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut buf = vec![0u8; (PX * PX * 4) as usize];
    let ok = GetDIBits(
        hdc,
        hbm,
        0,
        PX as u32,
        Some(buf.as_mut_ptr() as *mut std::ffi::c_void),
        &mut bi,
        DIB_RGB_COLORS,
    );
    let _ = ReleaseDC(None, hdc);
    let _ = DeleteObject(hbm.into());
    if ok == 0 {
        return None;
    }
    for p in buf.as_chunks_mut::<4>().0 {
        p.swap(0, 2); // BGRA -> RGBA
    }
    Some(buf)
}

/// exe パス -> (表示名, 32x32 RGBA) をプロセス寿命でキャッシュする。ロックは検索と挿入の瞬間だけ持ち、取得中は離す。
///
/// ponytail: 無効化なし (アイコン/名前の更新は再起動時にしか拾わない)、
/// 上限超過の exe は毎回取得、アイコンは clone で返す (必要になったら Arc 化)。
fn lookup(
    exe: &Path,
    fetch: impl FnOnce(&Path) -> (Option<String>, Option<Vec<u8>>),
) -> (String, Option<Vec<u8>>) {
    // Windows のパスは大小文字を区別しないのでキーは小文字に揃える
    let key = exe.to_string_lossy().to_ascii_lowercase();

    let retrying = {
        let cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        match cache.get(&key) {
            // 確定済みはそのまま使う (2 回目以降は取得しない)
            Some(c) if !c.refetch_next => return (c.name.clone(), c.icon.clone()),
            // 未確定: 取り直す
            Some(_) => true,
            None => false,
        }
    };

    let (name, icon) = fetch(exe);
    // 失敗は 1 度だけ取り直す。リトライ後は結果に関係なく確定させる
    let refetch_next = (name.is_none() || icon.is_none()) && !retrying;
    let cached = Cached {
        // 表示名が取れなければ拡張子なしファイル名にする
        name: name.unwrap_or_else(|| {
            exe.file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        }),
        icon,
        refetch_next,
    };
    let out = (cached.name.clone(), cached.icon.clone());

    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    // 上限超過の新規キーはキャッシュしない (retrying は既存キーなので通す)
    if retrying || cache.len() < CACHE_MAX {
        cache.insert(key, cached);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    // 成功した結果は 1 度の取得で確定し、2 回目以降は取得しない
    #[test]
    fn cache_keeps_success() {
        let calls = Cell::new(0);
        let fetch = |_: &Path| {
            calls.set(calls.get() + 1);
            (Some("ok".to_string()), Some(vec![0u8; 4]))
        };
        let exe = Path::new(r"C:\volemon-test\ok.exe");
        let first = lookup(exe, fetch);
        let second = lookup(exe, fetch);
        assert_eq!(calls.get(), 1);
        assert_eq!(first, second);
        assert_eq!(first.0, "ok");
    }

    // 失敗した結果は 1 度だけ取り直し、以降はファイル名フォールバックで確定する
    #[test]
    fn cache_retries_failure_once() {
        let calls = Cell::new(0);
        let fetch = |_: &Path| {
            calls.set(calls.get() + 1);
            (None, None)
        };
        let exe = Path::new(r"C:\volemon-test\fail.exe");
        assert_eq!(lookup(exe, fetch).0, "fail");
        assert_eq!(lookup(exe, fetch).0, "fail");
        assert_eq!(calls.get(), 2);
        assert_eq!(lookup(exe, fetch).0, "fail");
        assert_eq!(calls.get(), 2);
    }
}
