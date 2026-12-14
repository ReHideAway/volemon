// 既定デバイスの選択、マスター音量、システム音 + アプリ一覧の GUI。音量と Mute は devices.rs 経由。
// 並びは下から デバイス一覧 / マスター音量 / 区切り線 / システム音 / アプリ一覧 (各 ID 昇順)。
// ホイールは 1 ノッチ 1% (mouse_area + on_scroll)。
//
// GUI サブシステムにしてコンソール (Windows Terminal) を開かせない。
#![windows_subsystem = "windows"]

mod config;
mod devices;
mod tray;

use std::ffi::c_void;
use std::mem::size_of;
use std::sync::LazyLock;

use iced::border::Radius;
use iced::keyboard;
use iced::mouse::ScrollDelta;
use iced::widget::{button, container, image, mouse_area, row, slider, text, Column, Row};
use iced::window;
use iced::{
    clipboard, Alignment, Border, Color, Element, Length, Point, Subscription, Task, Theme,
};

use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, GetCursorPos, GetForegroundWindow, GetWindowRect, IsIconic, SetWindowPos,
    SWP_NOACTIVATE, SWP_NOZORDER,
};

// 文字サイズ (iced の既定 16px から -2px)。音量の % 表示も同じ
const DEVICE_LIST_FONT_SIZE: f32 = 14.0;
// プリセットボタンの文字サイズ (現在値の % 表示より小さく)
const PRESET_FONT_SIZE: f32 = 11.0;
// ホイール 1 ノッチで動かす量 (%)
const WHEEL_STEP: f32 = 1.0;

// ウィンドウ幅と行の高さ・余白。高さは行数から計算して resize する (幅は設定ファイルから)
const PADDING: f32 = 6.0;
const ROW_SPACING: f32 = 4.0;
// アプリ行は 16px アイコンに合わせて高さ・余白を詰める
const APP_ROW_HEIGHT: f32 = 62.0;
const APP_ROW_PADDING: u16 = 4;
const MASTER_ROW_HEIGHT: f32 = 40.0;
const DEVICE_ROW_HEIGHT: f32 = 36.0;
const SEPARATOR_HEIGHT: f32 = 1.0;

// トレイの右クリックで出すポップアップメニュー (ネイティブメニューの代わり)
// 幅はエラー行 (Parse error: volemon.json) を Quit と同じ文字サイズで 1 行に収める値
const MENU_WIDTH: f32 = 190.0;
const MENU_FONT_SIZE: f32 = 14.0;
const MENU_PADDING: u16 = 4;
const MENU_SPACING: f32 = 2.0;
// メニュー項目 1 行の高さ (14px の文字 + 上下余白)
const MENU_ITEM_HEIGHT: f32 = 24.0;
// 外寸: 上下余白 + 項目 2 個 (Copy display names / Quit) と行間。エラー行があるときは 1 行増える
const MENU_HEIGHT: f32 = 2.0 * MENU_PADDING as f32 + 2.0 * MENU_ITEM_HEIGHT + MENU_SPACING;
// 設定を読めなかったときのエラー行の高さ (14px x 行間 1.3 + 上下余白 4)
const MENU_ERROR_HEIGHT: f32 = 23.0;

// コマンドライン引数 /tray (--tray, -tray, 大小無視) でトレイ常駐だけで起動する
const TRAY_ONLY_ARG: &str = "tray";

// 32x32 の PNG。配布時にパスへ依存しないよう埋め込む
const SPEAKER_ICON: &[u8] = include_bytes!("../ui/icons/fluent--speaker-2-24-regular.png");
const MUTE_ICON: &[u8] = include_bytes!("../ui/icons/fluent--speaker-mute-24-regular.png");
const APP_ICON: &[u8] = include_bytes!("../ui/icons/fluent--app-generic-24-regular.png");

static ICONS: LazyLock<Icons> = LazyLock::new(|| Icons {
    speaker: image::Handle::from_bytes(SPEAKER_ICON),
    mute: image::Handle::from_bytes(MUTE_ICON),
    app: image::Handle::from_bytes(APP_ICON),
});

// テーマに無い色。起動時に 1 回だけ決めて持つ (実行中にテーマは変わらない)
#[derive(Debug, Clone, Copy)]
struct Colors {
    // Mute 中の文字 / アイコン / スライダーのアクセント
    muted_fg: Color,
    // Mute 中のスライダーの未充填側
    muted_track: Color,
    // メニュー項目 / プリセットボタンのホバー / 押下の重ね色
    hover: Color,
    pressed: Color,
}

// 固定アイコンは Handle を 1 回だけ作って使い回す。
// view() の中で Handle::from_bytes を呼ぶと Id が毎回変わり、レンダラのキャッシュに
// 新しいエントリが増える (描画されない窓では trim されず蓄積する)。
// clone() は Id を引き継ぐので、同じ 1 エントリを再利用できる。
struct Icons {
    speaker: image::Handle,
    mute: image::Handle,
    app: image::Handle,
}

// GUI 側の音量 (%) と Mute
#[derive(Clone, Copy, Debug, Default)]
struct Level {
    volume: f32,
    muted: bool,
}

#[derive(Default)]
struct App {
    // 起動時に 1 回読む設定 (テーマ / 幅 / アプリ別プリセット)
    config: config::Config,
    // 設定の読み込みに失敗して既定値で動いている (メニュー / ツールチップに出す)
    config_error: bool,
    // テーマ依存の色。起動時に 1 回だけ決める
    colors: Colors,
    // 表示していた値の出所。書き込み時の照合に使う
    device_id: String,
    // id 昇順
    devices: Vec<devices::Endpoint>,
    // マスター / システム音 / 各アプリの音量はスライダーに合わせて 0.0..=100.0 (%) で持つ
    master: Level,
    system: Option<Level>,
    // マスター (既定デバイス) / システム音のプリセット (%)。設定の規則で決まる
    master_presets: Vec<f32>,
    system_presets: Vec<f32>,
    apps: Vec<AppRow>,
    // 音量の書き込みを 1 本ずつに直列化する (スライダーは 1 操作で複数回発火するため)
    volume_in_flight: bool,
    pending_volume: Vec<(Target, f32)>,
    // 行数に合わせてウィンドウを resize するために保持する
    window_id: Option<window::Id>,
    // ウィンドウが表示中か
    visible: bool,
    // トレイの右クリックで使うポップアップメニューのウィンドウ (開閉のたびに作り直さない)
    menu: Option<window::Id>,
    // メニューを表示中か。ウィンドウは使い回すので表示状態は別に持つ
    menu_open: bool,
}

// アプリ 1 行分の表示状態
struct AppRow {
    instance_id: String, // 並びの固定と対象指定に使う (表示はしない)
    name: String,
    icon: Option<image::Handle>,
    level: Level,
    // 設定ファイル由来のプリセット (%)。未設定なら既定値
    presets: Vec<f32>,
}

// 音量 / Mute の対象。アプリは instance id で指定する
#[derive(Clone, Debug, PartialEq)]
enum Target {
    Master,
    System,
    App(String),
}

#[derive(Debug, Clone)]
enum Message {
    // 一覧取得の結果 (第 2 引数 = 取得後に表示するか)
    Snapshot(Result<devices::Snapshot, String>, bool),
    // クリックされたデバイスを既定にする
    SetDefault(String),
    // スライダー操作 (0.0..=100.0) とホイール (増減量)
    VolumeChanged(Target, f32),
    Scroll(Target, f32),
    // Mute ボタン
    MuteToggled(Target),
    // 書き込み結果。Some = Mute の読み戻し値、None = 音量
    Written(Target, Result<Option<bool>, String>),
    // resize 用のウィンドウ id
    WindowReady(Option<window::Id>),
    // フォーカスを失ったウィンドウ (最小化なら再クリック扱い、それ以外は閉じる)
    Unfocused(window::Id),
    // Unfocused 時点の最小化可否と実際の前景 (最小化 = タスクバーアイコンの再クリック)
    UnfocusedChecked(window::Id, Option<bool>, bool),
    // 閉じるボタン (exit_on_close_request = false なので自分で隠す)
    CloseRequested(window::Id),
    // トレイ / 2 個目の起動からの要求
    Tray(tray::Tray),
    // ポップアップメニューが開いた (メニューウィンドウの id)
    MenuOpened(window::Id),
    // ポップアップメニューを閉じる (Esc / フォーカス喪失)
    MenuEscape,
    // ポップアップメニューの Quit
    Quit,
    // ポップアップメニューの Copy display names (GUI の表示名を雛型用にコピー)
    CopyNames,
}

impl Colors {
    fn from_theme(theme: &Theme) -> Self {
        let dark = theme.extended_palette().is_dark;
        // 暗い背景には白、明るい背景には黒を薄く重ねる
        let (r, g, b) = if dark {
            (1.0, 1.0, 1.0)
        } else {
            (0.0, 0.0, 0.0)
        };
        Self {
            muted_fg: if dark {
                Color::from_rgb(0.55, 0.55, 0.55)
            } else {
                Color::from_rgb(0.42, 0.42, 0.42)
            },
            muted_track: if dark {
                Color::from_rgb(0.28, 0.28, 0.28)
            } else {
                Color::from_rgb(0.82, 0.82, 0.82)
            },
            hover: Color::from_rgba(r, g, b, 0.10),
            pressed: Color::from_rgba(r, g, b, 0.16),
        }
    }
}

impl Default for Colors {
    fn default() -> Self {
        Self::from_theme(&theme_of(config::Choice::default()))
    }
}

impl Icons {
    // Mute 状態に合わせたスピーカー アイコン (clone なので Id は変わらない)
    fn speaker(&self, muted: bool) -> image::Handle {
        if muted {
            self.mute.clone()
        } else {
            self.speaker.clone()
        }
    }
}

impl App {
    fn new(config: config::Config, config_error: bool) -> (Self, Task<Message>) {
        // daemon は初期ウィンドウを持たないので、ここでメインウィンドウを開く
        // タイトルバーのアイコンは exe に埋め込んだ .ico の 32x32 PNG から作る (失敗時は既定のまま)
        let icon = ico_png(include_bytes!("../ui/icons/volemon.ico"), 32)
            .and_then(|png| ::image::load_from_memory(png).ok())
            .map(|img| img.into_rgba8())
            .and_then(|img| {
                let (w, h) = img.dimensions();
                window::icon::from_rgba(img.into_raw(), w, h).ok()
            });
        let settings = window::Settings {
            size: iced::Size::new(config.width, 300.0),
            icon,
            // 起動時は隠したまま初期化だけ済ませる (表示はデータ取得後)
            visible: false,
            // 閉じるボタンは「隠す」に使う
            exit_on_close_request: false,
            ..window::Settings::default()
        };
        let (id, open) = window::open(settings);
        let ready = open.map(move |_| Message::WindowReady(Some(id)));
        // /tray 指定時はトレイ常駐のみ (データ取得もしない)
        let tray_only = std::env::args().skip(1).any(|a| {
            a.trim_start_matches(['-', '/'])
                .eq_ignore_ascii_case(TRAY_ONLY_ARG)
        });
        // システム音の表示名は設定で決まるので、プリセットも起動時に 1 回引いておく
        let system_presets = presets_of(&config, &config.system_sounds);
        let state = Self {
            colors: Colors::from_theme(&theme_of(config.theme)),
            config,
            config_error,
            system_presets,
            window_id: Some(id),
            ..Self::default()
        };
        // 表示する場合は、取得と高さの確定を待ってから出す (WindowReady → SessionsLoaded の順)
        let fetch = if tray_only {
            Task::none()
        } else {
            state.reload(true)
        };
        (state, Task::batch([ready, fetch]))
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Snapshot(result, present) => match result {
                Ok(s) => {
                    if present {
                        self.apply_snapshot(s);
                        self.present()
                    } else {
                        Task::none()
                    }
                }
                Err(e) => {
                    eprintln!("snapshot failed: {e}");
                    // 表示要求なら今の内容で表示し直す
                    if present {
                        self.present()
                    } else {
                        Task::none()
                    }
                }
            },
            // 表示中の操作なので、切替後は取得して表示し直す
            Message::SetDefault(id) => {
                Task::perform(fetch_set_default(id), move |r| Message::Snapshot(r, true))
            }
            Message::VolumeChanged(target, value) => self.set_volume(target, value),
            Message::Scroll(target, delta) => {
                let value = self.level(&target).map_or(0.0, |l| l.volume) + delta * WHEEL_STEP;
                self.set_volume(target, value)
            }
            Message::Written(target, result) => {
                let reload = match &result {
                    // Mute は読み戻し値で対象 1 件だけ更新する (音量は書き込み前に反映済み)
                    Ok(Some(muted)) => {
                        if let Some(level) = self.level_mut(&target) {
                            level.muted = *muted;
                        }
                        None
                    }
                    Ok(None) => None,
                    Err(e) => {
                        eprintln!("write failed: {e}");
                        Some(self.reload_after_error())
                    }
                };
                let cont = if self.pending_volume.is_empty() {
                    self.volume_in_flight = false;
                    Task::none()
                } else {
                    let (t, v) = self.pending_volume.remove(0);
                    self.write_next(t, v)
                };
                match reload {
                    Some(r) => Task::batch([cont, r]),
                    None => cont,
                }
            }
            Message::MuteToggled(target) => {
                let muted = !self.level(&target).is_some_and(|l| l.muted);
                let t = target.clone();
                let device_id = self.device_id.clone();
                Task::perform(write_mute(device_id, target, muted), move |r| {
                    Message::Written(t, r)
                })
            }
            Message::WindowReady(id) => {
                self.window_id = id;
                self.fit_window()
            }
            // フォーカス喪失: 最小化ならタスクバーアイコンの再クリックとして出し直す。
            // それ以外は、実際に前景を失っていれば隠す (表示直後に届く古いイベントは前景が自分なので無視できる)
            Message::Unfocused(id) => {
                // ポップアップメニューはフォーカスを失ったら閉じる
                if self.menu == Some(id) {
                    return self.close_menu();
                }
                window::run(id, move |w| {
                    let hwnd = hwnd_of(w);
                    let minimized = hwnd.map(|h| unsafe { IsIconic(h).as_bool() });
                    let foreground = hwnd.is_some_and(|h| unsafe { GetForegroundWindow() == h });
                    Message::UnfocusedChecked(id, minimized, foreground)
                })
            }
            Message::UnfocusedChecked(_, Some(true), _) => self.reload(true),
            Message::UnfocusedChecked(id, _, false) => self.hide_window(id),
            Message::UnfocusedChecked(_, _, true) => Task::none(),
            // 閉じるボタン: メニューは閉じ、メインは閉じずに隠す
            Message::CloseRequested(id) => {
                if self.menu == Some(id) {
                    self.close_menu()
                } else {
                    self.hide_window(id)
                }
            }
            Message::Tray(tray::Tray::Show) => self.reload(true),
            Message::Tray(tray::Tray::Menu { x, y }) => self.open_menu(x, y),
            Message::MenuOpened(id) => {
                self.menu = Some(id);
                window::gain_focus(id)
            }
            Message::MenuEscape => self.close_menu(),
            Message::Quit => iced::exit(),
            Message::CopyNames => {
                Task::batch([self.close_menu(), clipboard::write(self.display_names())])
            }
        }
    }

    fn theme(&self, _window: window::Id) -> Theme {
        theme_of(self.config.theme)
    }

    fn view(&self, window: window::Id) -> Element<'_, Message> {
        // ポップアップメニューのウィンドウだけ別の内容を描く
        if self.menu == Some(window) {
            return self.menu_view();
        }

        // 上から アプリ一覧 / システム音 / 区切り線 / マスター音量 / デバイス一覧。下端寄せなので増えても下段は動かない
        let mut rows: Vec<Element<'_, Message>> =
            self.apps.iter().map(|a| app_row(a, self.colors)).collect();
        if self.system.is_some() {
            rows.push(self.system_row());
        }
        rows.push(
            container("")
                .height(Length::Fixed(SEPARATOR_HEIGHT))
                .width(Length::Fill)
                .style(|theme: &Theme| container::Style {
                    background: Some(theme.extended_palette().background.strong.color.into()),
                    ..container::Style::default()
                })
                .into(),
        );
        rows.push(self.master_row());
        rows.extend(self.devices.iter().map(|d| {
            let name = button(text(d.name.as_str()).size(DEVICE_LIST_FONT_SIZE))
                .on_press(Message::SetDefault(d.id.clone()))
                .style(device_button_style(d.is_default))
                .width(Length::Fill)
                .height(Length::Fixed(DEVICE_ROW_HEIGHT));
            // 既定デバイスの行だけマスター音量のプリセットを右端に出す
            if d.is_default {
                row![
                    name,
                    preset_row(
                        Target::Master,
                        &self.master_presets,
                        self.master.muted,
                        self.colors,
                    )
                ]
                .spacing(2)
                .align_y(Alignment::Center)
                .height(Length::Fixed(DEVICE_ROW_HEIGHT))
                .into()
            } else {
                name.into()
            }
        }));

        container(Column::with_children(rows).spacing(ROW_SPACING))
            .padding(PADDING as u16)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_y(Alignment::End)
            .into()
    }

    // 右クリックメニューの Copy display names 用。GUI の順に雛型の行を並べる
    // 内容は GUI 表示時に取得したもの (右クリックでは取り直さない)
    fn display_names(&self) -> String {
        let mut lines: Vec<String> = self
            .apps
            .iter()
            .map(|a| name_line(&a.name, &a.presets))
            .collect();
        if self.system.is_some() {
            lines.push(name_line(&self.config.system_sounds, &self.system_presets));
        }
        for d in &self.devices {
            let presets = presets_of(&self.config, &d.name);
            lines.push(name_line(&d.name, &presets));
        }
        lines.join(",\r\n")
    }

    // トレイの右クリックで出すポップアップメニュー (ネイティブメニューの代わり)
    fn menu_view(&self) -> Element<'_, Message> {
        let colors = self.colors;
        let copy = button(text("Copy display names").size(MENU_FONT_SIZE))
            .on_press(Message::CopyNames)
            .width(Length::Fill)
            .height(Length::Fixed(MENU_ITEM_HEIGHT))
            .padding([2, 10])
            .style(move |t: &Theme, s: button::Status| menu_item_style(t, colors, s));

        let quit = button(text("Quit").size(MENU_FONT_SIZE))
            .on_press(Message::Quit)
            .width(Length::Fill)
            .height(Length::Fixed(MENU_ITEM_HEIGHT))
            .padding([2, 10])
            .style(move |t: &Theme, s: button::Status| menu_item_style(t, colors, s));

        // 設定を読めなかったときは 1 行目に出す (クリック不可)
        let mut items = Column::new()
            .spacing(MENU_SPACING)
            .width(Length::Fill)
            .height(Length::Fill);
        if self.config_error {
            items = items.push(
                container(
                    text(config::parse_error_message())
                        .size(MENU_FONT_SIZE)
                        .style(move |t: &Theme| text_style(t, colors, false)),
                )
                .width(Length::Fill)
                .padding([2, 10]),
            );
        }

        container(items.push(copy).push(quit))
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(MENU_PADDING)
            .style(menu_style)
            .into()
    }

    // マスター音量 1 行: [スライダー | % | Mute]。プリセットは既定デバイスの行に出す
    fn master_row(&self) -> Element<'_, Message> {
        let colors = self.colors;
        let muted = self.master.muted;
        let volume = self.master.volume;
        let bar = mouse_area(
            slider(0.0..=100.0, volume, |v| {
                Message::VolumeChanged(Target::Master, v)
            })
            .step(1.0_f32)
            .width(Length::Fill)
            .style(slider_style(muted, colors)),
        )
        .on_scroll(|d| Message::Scroll(Target::Master, notches(d)));

        container(
            row![
                bar,
                container(
                    text(format!("{:>3.0}%", volume))
                        .size(DEVICE_LIST_FONT_SIZE)
                        .style(move |t: &Theme| text_style(t, colors, muted))
                )
                .width(Length::Fixed(48.0))
                .align_x(Alignment::End),
                button(image(ICONS.speaker(muted)).width(20).height(20))
                    .on_press(Message::MuteToggled(Target::Master))
                    .padding(4)
                    .style(mute_button_style(muted)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .padding(APP_ROW_PADDING)
        .height(Length::Fixed(MASTER_ROW_HEIGHT))
        .align_y(Alignment::Center)
        .into()
    }

    // システム音 1 行 (2 行構成: アイコン + 名前 + プリセット / バー | % | Mute)
    fn system_row(&self) -> Element<'_, Message> {
        let colors = self.colors;
        let muted = self.system.is_some_and(|l| l.muted);
        let volume = self.system.map_or(0.0, |l| l.volume);

        let head = row![
            image(ICONS.speaker.clone())
                .width(16)
                .height(16)
                .opacity(if muted { 0.35_f32 } else { 1.0_f32 }),
            text(self.config.system_sounds.as_str())
                .size(DEVICE_LIST_FONT_SIZE)
                .width(Length::Fill)
                .style(move |t: &Theme| text_style(t, colors, muted)),
            preset_row(Target::System, &self.system_presets, muted, colors),
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .width(Length::Fill);

        let bar = mouse_area(
            slider(0.0..=100.0, volume, |v| {
                Message::VolumeChanged(Target::System, v)
            })
            .step(1.0_f32)
            .width(Length::Fill)
            .style(slider_style(muted, colors)),
        )
        .on_scroll(|d| Message::Scroll(Target::System, notches(d)));

        let controls = row![
            bar,
            container(
                text(format!("{:>3.0}%", volume))
                    .size(DEVICE_LIST_FONT_SIZE)
                    .style(move |t: &Theme| text_style(t, colors, muted))
            )
            .width(Length::Fixed(48.0))
            .align_x(Alignment::End),
            button(image(ICONS.speaker(muted)).width(20).height(20))
                .on_press(Message::MuteToggled(Target::System))
                .padding(4)
                .style(mute_button_style(muted)),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        row_container(head.into(), controls.into())
    }

    // スライダーの値を UI 側の状態へ反映する (書き込みは enqueue_volume で直列化する)
    fn set_volume(&mut self, target: Target, value: f32) -> Task<Message> {
        let value = value.clamp(0.0, 100.0);
        if let Some(level) = self.level_mut(&target) {
            level.volume = value;
        }
        self.enqueue_volume(target, value)
    }

    fn enqueue_volume(&mut self, target: Target, value: f32) -> Task<Message> {
        if self.volume_in_flight {
            // 書き込み中は対象ごとに最新の値だけ残す
            match self.pending_volume.iter_mut().find(|(t, _)| *t == target) {
                Some(slot) => slot.1 = value,
                None => self.pending_volume.push((target, value)),
            }
            Task::none()
        } else {
            self.volume_in_flight = true;
            self.write_next(target, value)
        }
    }

    fn write_next(&self, target: Target, value: f32) -> Task<Message> {
        let device_id = self.device_id.clone();
        let t = target.clone();
        Task::perform(write_volume(device_id, target, value), move |r| {
            Message::Written(t, r)
        })
    }

    fn level(&self, target: &Target) -> Option<&Level> {
        match target {
            Target::Master => Some(&self.master),
            Target::System => self.system.as_ref(),
            Target::App(id) => self
                .apps
                .iter()
                .find(|a| &a.instance_id == id)
                .map(|a| &a.level),
        }
    }

    fn level_mut(&mut self, target: &Target) -> Option<&mut Level> {
        match target {
            Target::Master => Some(&mut self.master),
            Target::System => self.system.as_mut(),
            Target::App(id) => self
                .apps
                .iter_mut()
                .find(|a| &a.instance_id == id)
                .map(|a| &mut a.level),
        }
    }

    // 一覧取得の唯一の入口。present なら取得後に表示する。
    // present=false では state に反映しないので、表示しない用途でもアイコンが蓄積しない。
    fn reload(&self, present: bool) -> Task<Message> {
        Task::perform(fetch_snapshot(), move |r| Message::Snapshot(r, present))
    }

    // 書き込み失敗: 見えているなら隠して取り直す。見えていなければ次回表示時の取得に任せる
    fn reload_after_error(&mut self) -> Task<Message> {
        let Some(id) = self.window_id else {
            return Task::none();
        };
        if !self.visible {
            return Task::none();
        }
        self.visible = false;
        Task::batch([hide(id), self.reload(true)])
    }

    // データ取得が終わった後、取得済みの内容で高さを確定してから表示する
    fn present(&mut self) -> Task<Message> {
        let Some(id) = self.window_id else {
            return Task::none();
        };
        self.visible = true;
        Task::batch([
            // タスクバーアイコン経由で最小化されていても戻す
            window::minimize(id, false),
            self.fit_window(),
            window::set_mode(id, window::Mode::Windowed),
            window::gain_focus(id),
        ])
    }

    // フォーカス喪失 / 閉じるボタン: 閉じずに隠す
    fn hide_window(&mut self, id: window::Id) -> Task<Message> {
        self.visible = false;
        hide(id)
    }

    // メニューウィンドウの高さ。エラー行があるときだけ背が高い
    fn menu_height(&self) -> f32 {
        if self.config_error {
            MENU_HEIGHT + MENU_ERROR_HEIGHT + MENU_SPACING
        } else {
            MENU_HEIGHT
        }
    }

    // トレイの右クリック: カーソル位置にポップアップメニューを出す。
    // 2 回目以降はウィンドウを作り直さず、位置を変えて再表示する
    fn open_menu(&mut self, x: f64, y: f64) -> Task<Message> {
        let position = menu_position(x, y, self.menu_height());
        self.menu_open = true;
        // ここで取り直さない: 隠れたメイン窓の view が走って image のキャッシュが溜まる
        match self.menu {
            Some(id) => Task::batch([
                window::move_to(id, position),
                window::set_mode(id, window::Mode::Windowed),
                window::gain_focus(id),
            ]),
            None => {
                // ポップアップメニューのウィンドウ (枠なし・透明・最前面・タスクバー非表示)
                let settings = window::Settings {
                    size: iced::Size::new(MENU_WIDTH, self.menu_height()),
                    position: window::Position::Specific(position),
                    resizable: false,
                    decorations: false,
                    // 枠なしポップアップは Windows 11 の DWM でも丸められないので四角のまま出す
                    level: window::Level::AlwaysOnTop,
                    // フォーカス喪失で自分で閉じる
                    exit_on_close_request: false,
                    platform_specific: window::settings::PlatformSpecific {
                        skip_taskbar: true,
                        ..Default::default()
                    },
                    ..window::Settings::default()
                };
                let (id, open) = window::open(settings);
                self.menu = Some(id);
                open.map(move |_| Message::MenuOpened(id))
            }
        }
    }

    // ポップアップメニューを隠す (破棄しない。次回は move_to で再利用する)
    fn close_menu(&mut self) -> Task<Message> {
        let Some(id) = self.menu else {
            return Task::none();
        };
        if !self.menu_open {
            return Task::none();
        }
        self.menu_open = false;
        window::set_mode(id, window::Mode::Hidden)
    }

    // 取得した snapshot を UI 状態へ反映する。アイコンは instance_id が同じ行の Handle を再利用する
    fn apply_snapshot(&mut self, s: devices::Snapshot) {
        self.device_id = s.device_id;
        self.devices = s.devices;
        self.master = Level {
            volume: s.master.volume * 100.0,
            muted: s.master.muted,
        };
        self.system = s.system.map(|l| Level {
            volume: l.volume * 100.0,
            muted: l.muted,
        });
        // clone は Id を保つので、同じ instance_id の Handle はそのまま使える
        let mut icons: std::collections::HashMap<String, Option<image::Handle>> = self
            .apps
            .drain(..)
            .map(|a| (a.instance_id, a.icon))
            .collect();
        self.apps = s
            .apps
            .into_iter()
            .map(|a| {
                // プリセットは設定ファイルの規則 (上から順に最初に一致したもの) で引く
                let presets = presets_of(&self.config, &a.name);
                let icon = match icons.remove(&a.instance_id) {
                    Some(icon) => icon,
                    None => a.icon.map(|p| image::Handle::from_rgba(32, 32, p)),
                };
                AppRow {
                    instance_id: a.instance_id,
                    name: a.name,
                    icon,
                    level: Level {
                        volume: a.level.volume * 100.0,
                        muted: a.level.muted,
                    },
                    presets,
                }
            })
            .collect();
        // マスターのプリセットは既定デバイスの名前で引く
        self.master_presets = self
            .devices
            .iter()
            .find(|d| d.is_default)
            .map(|d| presets_of(&self.config, &d.name))
            .unwrap_or_default();
    }

    // 行数から高さを出し、枠込みの外寸でマウスのあるモニターの作業領域の右下へ置く
    fn fit_window(&self) -> Task<Message> {
        let Some(id) = self.window_id else {
            return Task::none();
        };
        resize_and_place(id, self.config.width, self.content_height())
    }

    fn content_height(&self) -> f32 {
        let app_rows = self.apps.len() + usize::from(self.system.is_some());
        let rows = app_rows + 2 + self.devices.len(); // + 区切り線 + マスター音量
        2.0 * PADDING
            + ROW_SPACING * rows.saturating_sub(1) as f32
            + app_rows as f32 * APP_ROW_HEIGHT
            + SEPARATOR_HEIGHT
            + MASTER_ROW_HEIGHT
            + self.devices.len() as f32 * DEVICE_ROW_HEIGHT
    }

    fn subscription(&self) -> Subscription<Message> {
        let subscriptions = vec![
            window::events().filter_map(|(id, event)| match event {
                window::Event::Unfocused => Some(Message::Unfocused(id)),
                window::Event::CloseRequested => Some(Message::CloseRequested(id)),
                _ => None,
            }),
            // トレイ / 2 個目の起動からの要求
            Subscription::run(tray::receiver).map(Message::Tray),
            // Esc でメニューを閉じる。開閉のたびに購読を作り直さないよう常時購読する
            keyboard::listen().filter_map(|event| match event {
                keyboard::Event::KeyPressed {
                    key: keyboard::Key::Named(keyboard::key::Named::Escape),
                    ..
                } => Some(Message::MenuEscape),
                _ => None,
            }),
        ];
        Subscription::batch(subscriptions)
    }
}

// 設定のテーマ名から iced のテーマへ
fn theme_of(choice: config::Choice) -> Theme {
    match choice {
        config::Choice::Dark => Theme::Dark,
        config::Choice::Light => Theme::Light,
    }
}

fn main() -> iced::Result {
    // 常駐中の 2 個目なら、表示要求を送って終了する（GUI もトレイも作らない）
    let Some(_instance) = tray::acquire_instance() else {
        tray::request_show();
    };

    // 設定はここで 1 回だけ読む（トレイのツールチップにも失敗を出すため）
    let (config, config_error) = config::Config::load();

    let Some(tray_thread) = tray::spawn(config_error) else {
        // トレイが無いと表示も終了もできないため、何もせず終了する
        std::process::exit(1);
    };

    let result = iced::daemon(
        move || App::new(config.clone(), config_error),
        App::update,
        App::view,
    )
    .title(window_title)
    .theme(App::theme)
    .subscription(App::subscription)
    .run();

    tray::shutdown(tray_thread);
    result
}

// ウィンドウのタイトル。ポップアップメニューは枠なし・タスクバー非表示なので実質メインだけ
fn window_title(_app: &App, _window: window::Id) -> String {
    String::from("volemon")
}

// ICO = ヘッダ 6 バイト + エントリ 16 バイト x n + 画像本体。各エントリの先頭が幅 (256 は 0)。tray.rs と共用
pub(crate) fn ico_png(ico: &[u8], size: u8) -> Option<&[u8]> {
    let count = u16::from_le_bytes(ico.get(4..6)?.try_into().ok()?) as usize;
    for i in 0..count {
        let e = ico.get(6 + i * 16..6 + i * 16 + 16)?;
        if e[0] != size {
            continue;
        }
        let len = u32::from_le_bytes(e[8..12].try_into().unwrap()) as usize;
        let off = u32::from_le_bytes(e[12..16].try_into().unwrap()) as usize;
        return ico.get(off..off + len);
    }
    None
}

// ブロッキングな COM 処理はワーカーで実行する (devices.rs は呼ぶたびに COM を初期化する)
async fn fetch_snapshot() -> Result<devices::Snapshot, String> {
    devices::snapshot()
}

async fn fetch_set_default(id: String) -> Result<devices::Snapshot, String> {
    devices::set_default(&id)
}

async fn write_volume(
    device_id: String,
    target: Target,
    percent: f32,
) -> Result<Option<bool>, String> {
    let value = percent / 100.0;
    match target {
        Target::Master => devices::set_master_volume(&device_id, value).map(|_| None),
        Target::System => devices::set_session_volume(&device_id, None, value).map(|_| None),
        Target::App(id) => devices::set_session_volume(&device_id, Some(&id), value).map(|_| None),
    }
}

async fn write_mute(
    device_id: String,
    target: Target,
    muted: bool,
) -> Result<Option<bool>, String> {
    let muted = match target {
        Target::Master => devices::set_master_mute(&device_id, muted)?,
        Target::System => devices::set_session_mute(&device_id, None, muted)?,
        Target::App(id) => devices::set_session_mute(&device_id, Some(&id), muted)?,
    };
    Ok(Some(muted))
}

// アプリ 1 行 (2 行構成: アイコン + 名前 + プリセット / バー | % | Mute)。アイコンが取れなければ汎用を使う
fn app_row(app: &AppRow, colors: Colors) -> Element<'_, Message> {
    let muted = app.level.muted;
    let icon = app.icon.clone().unwrap_or_else(|| ICONS.app.clone());

    let head = row![
        image(icon)
            .width(16)
            .height(16)
            .filter_method(image::FilterMethod::Nearest)
            .opacity(if muted { 0.35_f32 } else { 1.0_f32 }),
        text(app.name.as_str())
            .size(DEVICE_LIST_FONT_SIZE)
            .width(Length::Fill)
            .style(move |t: &Theme| text_style(t, colors, muted)),
        preset_row(
            Target::App(app.instance_id.clone()),
            &app.presets,
            muted,
            colors,
        ),
    ]
    .spacing(6)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let id = app.instance_id.clone();
    let scroll_id = app.instance_id.clone();
    let bar = mouse_area(
        slider(0.0..=100.0, app.level.volume, move |v| {
            Message::VolumeChanged(Target::App(id.clone()), v)
        })
        .step(1.0_f32)
        .width(Length::Fill)
        .style(slider_style(muted, colors)),
    )
    .on_scroll(move |d| Message::Scroll(Target::App(scroll_id.clone()), notches(d)));

    let controls = row![
        bar,
        container(
            text(format!("{:>3.0}%", app.level.volume))
                .size(DEVICE_LIST_FONT_SIZE)
                .style(move |t: &Theme| text_style(t, colors, muted))
        )
        .width(Length::Fixed(48.0))
        .align_x(Alignment::End),
        button(image(ICONS.speaker(muted)).width(20).height(20))
            .on_press(Message::MuteToggled(Target::App(app.instance_id.clone())))
            .padding(4)
            .style(mute_button_style(muted)),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    row_container(head.into(), controls.into())
}

// 設定の規則に一致したプリセット (%)。一致しなければプリセット無し
fn presets_of(config: &config::Config, name: &str) -> Vec<f32> {
    config.presets(name).unwrap_or_default().to_vec()
}

// 雛型 1 行分。名前は JSON 文字列に入るので \ と " をエスケープする
fn name_line(name: &str, presets: &[f32]) -> String {
    let list: Vec<String> = presets.iter().map(|p| format!("{p:.0}")).collect();
    let escaped = name.replace('\\', "\\\\").replace('"', "\\\"");
    format!(
        "  {{ \"name\": \"{}\", \"presets\": [{}] }}",
        escaped,
        list.join(", ")
    )
}

// プリセットボタン。押すとその音量になる (名前行 / 既定デバイス行の右端に置く)
fn preset_row<'a>(
    target: Target,
    presets: &[f32],
    muted: bool,
    colors: Colors,
) -> Row<'a, Message> {
    let mut row = Row::new().spacing(2).align_y(Alignment::Center);
    for percent in presets {
        let target = target.clone();
        let percent = *percent;
        row = row.push(
            button(
                text(format!("{percent:.0}%"))
                    .size(PRESET_FONT_SIZE)
                    .style(move |t: &Theme| text_style(t, colors, muted)),
            )
            .on_press(Message::VolumeChanged(target, percent))
            .padding([2, 3])
            .style(move |t: &Theme, s: button::Status| menu_item_style(t, colors, s)),
        );
    }
    row
}

// 2 行構成の行を同じ高さ・余白でまとめる (アプリ行 / システム音行で共用)
fn row_container<'a>(
    head: Element<'a, Message>,
    controls: Element<'a, Message>,
) -> Element<'a, Message> {
    container(Column::with_children(vec![head, controls]).spacing(4))
        .padding(APP_ROW_PADDING)
        .width(Length::Fill)
        .height(Length::Fixed(APP_ROW_HEIGHT))
        .align_y(Alignment::Center)
        .into()
}

// ウィンドウは閉じずに隠す（温存）。次回の表示要求で即座に出せる
fn hide(id: window::Id) -> Task<Message> {
    window::set_mode(id, window::Mode::Hidden)
}

// iced のウィンドウから HWND を取り出す。取れなければ None
fn hwnd_of(window: &dyn window::Window) -> Option<HWND> {
    use iced::window::raw_window_handle::RawWindowHandle;
    let handle = window.window_handle().ok()?;
    let RawWindowHandle::Win32(h) = handle.as_raw() else {
        return None;
    };
    Some(HWND(h.hwnd.get() as *mut c_void))
}

// ホイール量をノッチ数へ変換する
fn notches(delta: ScrollDelta) -> f32 {
    match delta {
        ScrollDelta::Lines { y, .. } => y,
        ScrollDelta::Pixels { y, .. } => y / 50.0, // ponytail: 50px=1ノッチの概算
    }
}

// content_height (論理px) と設定の幅に枠込みで合わせ、マウスのあるモニターの作業領域 (rcWork) の右下へ置く
fn resize_and_place(id: window::Id, width: f32, content_height: f32) -> Task<Message> {
    window::run(id, move |w| {
        let Some(hwnd) = hwnd_of(w) else {
            return;
        };
        unsafe {
            let mut outer = RECT::default();
            let mut client = RECT::default();
            if GetWindowRect(hwnd, &mut outer).is_err() || GetClientRect(hwnd, &mut client).is_err()
            {
                return;
            }
            // 枠 (タイトルバー + 枠線) の太さはサイズに依存しない
            let frame_w = (outer.right - outer.left) - (client.right - client.left);
            let frame_h = (outer.bottom - outer.top) - (client.bottom - client.top);

            // 論理px -> 物理px。DPI が取れなければ 100% とみなす
            let dpi = GetDpiForWindow(hwnd);
            let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
            let outer_w = (width * scale).round() as i32 + frame_w;
            let outer_h = (content_height * scale).round() as i32 + frame_h;

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let monitor = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if !GetMonitorInfoW(monitor, &mut info).as_bool() {
                return;
            }
            let _ = SetWindowPos(
                hwnd,
                None,
                info.rcWork.right - outer_w,
                info.rcWork.bottom - outer_h,
                outer_w,
                outer_h,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    })
    .discard()
}
// トレイの右クリック位置 (物理px) から、メニューの左上 (論理px) を決める。
// カーソルの少し左上に出し、マウスのあるモニターの作業領域からはみ出さないようにする
fn menu_position(x: f64, y: f64, height: f32) -> Point {
    unsafe {
        let pt = POINT {
            x: x as i32,
            y: y as i32,
        };
        let monitor = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);

        // 座標は物理px、iced のウィンドウ位置は論理px なのでモニターの倍率で割る
        let mut dpi_x = 96;
        let mut dpi_y = 96;
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
        let scale = if dpi_x == 0 { 1.0 } else { dpi_x as f32 / 96.0 };

        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let (left_limit, top_limit, right_limit, bottom_limit) =
            if GetMonitorInfoW(monitor, &mut info).as_bool() {
                (
                    info.rcWork.left as f32,
                    info.rcWork.top as f32,
                    info.rcWork.right as f32,
                    info.rcWork.bottom as f32,
                )
            } else {
                (0.0, 0.0, f32::MAX, f32::MAX)
            };

        // 物理px のまま計算してから論理px に直す
        let left = (x as f32 - 8.0 * scale).clamp(
            left_limit,
            (right_limit - MENU_WIDTH * scale).max(left_limit),
        );
        let top = (y as f32 - height * scale - 8.0 * scale)
            .clamp(top_limit, (bottom_limit - height * scale).max(top_limit));
        Point::new(left / scale, top / scale)
    }
}

// メニュー項目 / プリセットボタン (背景なし + ホバー / 押下で薄く重ねる)
fn menu_item_style(theme: &Theme, colors: Colors, status: button::Status) -> button::Style {
    let base = button::Style {
        background: None,
        text_color: theme.palette().text,
        border: Border {
            radius: Radius::from(4.0),
            ..Border::default()
        },
        ..button::Style::default()
    };

    match status {
        button::Status::Hovered => button::Style {
            background: Some(colors.hover.into()),
            ..base
        },
        button::Status::Pressed => button::Style {
            background: Some(colors.pressed.into()),
            ..base
        },
        _ => base,
    }
}

// メニュー本体 (枠のみ。角丸は付けない)
fn menu_style(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(theme.extended_palette().background.base.color.into()),
        border: Border {
            color: theme.extended_palette().background.strong.color,
            width: 1.0,
            radius: Radius::from(0.0),
        },
        ..container::Style::default()
    }
}

// 既定デバイスは accent (primary)、それ以外は通常のボタン (secondary)
fn device_button_style(is_default: bool) -> fn(&Theme, button::Status) -> button::Style {
    if is_default {
        button::primary
    } else {
        button::secondary
    }
}

// Mute Off はスライダーと同じアクセント青、Mute On は通常ボタン
fn mute_button_style(muted: bool) -> fn(&Theme, button::Status) -> button::Style {
    if muted {
        button::secondary
    } else {
        button::primary
    }
}

fn text_style(theme: &Theme, colors: Colors, muted: bool) -> text::Style {
    text::Style {
        color: Some(if muted {
            colors.muted_fg
        } else {
            theme.palette().text
        }),
    }
}

// Mute 中はスライダーを無効化せず、色だけ灰色にする
fn slider_style(muted: bool, colors: Colors) -> impl Fn(&Theme, slider::Status) -> slider::Style {
    move |theme, status| {
        let palette = theme.extended_palette();
        let (accent, track) = if muted {
            (colors.muted_fg, colors.muted_track)
        } else {
            let accent = match status {
                slider::Status::Active => theme.palette().primary,
                slider::Status::Hovered => palette.primary.strong.color,
                slider::Status::Dragged => palette.primary.weak.color,
            };
            (accent, palette.background.strong.color)
        };

        slider::Style {
            rail: slider::Rail {
                backgrounds: (accent.into(), track.into()),
                width: 4.0,
                border: Border {
                    radius: Radius::from(2.0),
                    width: 0.0,
                    color: Color::TRANSPARENT,
                },
            },
            handle: slider::Handle {
                shape: slider::HandleShape::Circle { radius: 7.0 },
                background: accent.into(),
                border_width: 0.0,
                border_color: Color::TRANSPARENT,
            },
        }
    }
}

//=========================================================================== #[cfg(test)]
#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, volume: f32, muted: bool) -> AppRow {
        AppRow {
            instance_id: id.to_string(),
            name: id.to_string(),
            icon: None,
            level: Level { volume, muted },
            presets: vec![25.0, 50.0],
        }
    }

    // 操作した行だけが変わり、他は変わらないこと
    #[test]
    fn volume_updates_only_target() {
        let mut app = App {
            apps: vec![row("a", 10.0, false), row("b", 50.0, false)],
            ..App::default()
        };
        let _ = app.set_volume(Target::App("a".into()), 30.0);
        assert_eq!(app.level(&Target::App("a".into())).unwrap().volume, 30.0);
        assert_eq!(app.level(&Target::App("b".into())).unwrap().volume, 50.0);

        let _ = app.set_volume(Target::App("a".into()), 150.0);
        assert_eq!(app.level(&Target::App("a".into())).unwrap().volume, 100.0);
        let _ = app.set_volume(Target::Master, -5.0);
        assert_eq!(app.master.volume, 0.0);
    }

    #[test]
    fn wheel_is_one_percent_per_notch() {
        assert_eq!(notches(ScrollDelta::Lines { x: 0.0, y: 2.0 }), 2.0);
        assert_eq!(notches(ScrollDelta::Pixels { x: 0.0, y: 100.0 }), 2.0);

        let mut app = App {
            apps: vec![row("b", 50.0, false)],
            ..App::default()
        };
        let _ = app.update(Message::Scroll(Target::App("b".into()), 3.0));
        assert_eq!(app.level(&Target::App("b".into())).unwrap().volume, 53.0);
    }

    // プリセットはマスター音量だけをその値にし、アプリ行には影響しないこと
    #[test]
    fn preset_sets_master_only() {
        for percent in [25.0, 50.0] {
            let mut app = App {
                apps: vec![row("b", 50.0, false)],
                ..App::default()
            };
            let _ = app.update(Message::VolumeChanged(Target::Master, percent));
            assert_eq!(app.master.volume, percent);
            assert_eq!(app.level(&Target::App("b".into())).unwrap().volume, 50.0);
        }
    }

    // コピーする雛型 1 行分 (4 スペース + 名前とプリセット + エスケープ)
    #[test]
    fn name_line_is_a_json_object() {
        assert_eq!(
            name_line("Thunderbird", &[25.0, 50.0]),
            "  { \"name\": \"Thunderbird\", \"presets\": [25, 50] }"
        );
        assert_eq!(
            name_line("a\"b\\c", &[]),
            "  { \"name\": \"a\\\"b\\\\c\", \"presets\": [] }"
        );
    }

    // コピー内容は GUI の順 (アプリ -> システム音 -> デバイス) で、最後の行だけカンマが無いこと
    #[test]
    fn display_names_follows_gui_order() {
        let app = App {
            apps: vec![row("a", 50.0, false)],
            system: Some(Level::default()),
            devices: vec![
                devices::Endpoint {
                    name: "Dev1".into(),
                    is_default: true,
                    id: "1".into(),
                },
                devices::Endpoint {
                    name: "Dev2".into(),
                    is_default: false,
                    id: "2".into(),
                },
            ],
            ..App::default()
        };
        assert_eq!(
            app.display_names(),
            concat!(
                "  { \"name\": \"a\", \"presets\": [25, 50] },\r\n",
                "  { \"name\": \"システム音\", \"presets\": [] },\r\n",
                "  { \"name\": \"Dev1\", \"presets\": [] },\r\n",
                "  { \"name\": \"Dev2\", \"presets\": [] }"
            )
        );
    }

    // 行が増えるとウィンドウの高さが増えること
    #[test]
    fn height_grows_with_rows() {
        let mut app = App::default();
        let base = app.content_height();
        app.apps = vec![row("a", 50.0, false), row("b", 50.0, false)];
        assert!(app.content_height() > base);
        app.system = Some(Level::default());
        assert!(app.content_height() > base);
    }

    // 前景を失っていなければ隠さない (表示直後に届く古い Unfocused)
    #[test]
    fn unfocus_with_foreground_is_ignored() {
        let mut app = App {
            visible: true,
            ..App::default()
        };
        let _ = app.update(Message::UnfocusedChecked(
            window::Id::unique(),
            Some(false),
            true,
        ));
        assert!(app.visible);
    }

    // 前景を失っていれば隠す
    #[test]
    fn unfocus_without_foreground_hides() {
        let mut app = App {
            visible: true,
            ..App::default()
        };
        let _ = app.update(Message::UnfocusedChecked(
            window::Id::unique(),
            Some(false),
            false,
        ));
        assert!(!app.visible);
    }

    // 最小化によるフォーカス喪失は隠さず、一覧の取り直しに回すこと
    #[test]
    fn minimized_unfocus_is_treated_as_click() {
        let mut app = App {
            visible: true,
            ..App::default()
        };
        let _ = app.update(Message::UnfocusedChecked(
            window::Id::unique(),
            Some(true),
            false,
        ));
        assert!(app.visible);
    }

    // 同じ instance_id のアイコン Handle を再利用し、新規行だけ作ること
    #[test]
    fn apply_snapshot_reuses_icons() {
        let mut app = App::default();
        let snapshot = |id: &str| devices::Snapshot {
            device_id: "dev".into(),
            devices: Vec::new(),
            master: devices::Level::default(),
            system: None,
            apps: vec![devices::AppVolume {
                instance_id: id.into(),
                name: id.into(),
                icon: Some(vec![0u8; 32 * 32 * 4]),
                level: devices::Level::default(),
            }],
        };
        app.apply_snapshot(snapshot("a"));
        let first = app.apps[0].icon.clone().unwrap();
        app.apply_snapshot(snapshot("a"));
        assert_eq!(first, app.apps[0].icon.clone().unwrap());

        app.apply_snapshot(snapshot("b"));
        assert!(app.apps[0].icon.is_some());
    }

    // .ico から 32x32 の PNG を取り出して iced のアイコンにできること
    #[test]
    fn window_icon_comes_from_exe_ico() {
        let ico = include_bytes!("../ui/icons/volemon.ico");
        assert_eq!(&ico_png(ico, 32).unwrap()[..4], b"\x89PNG");
        assert!(ico_png(ico, 24).is_none());
        let img = ::image::load_from_memory(ico_png(ico, 32).unwrap())
            .unwrap()
            .into_rgba8();
        let (w, h) = img.dimensions();
        assert!(window::icon::from_rgba(img.into_raw(), w, h).is_ok());
    }
}
