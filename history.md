# v1.0.0

- ファイル整理とリリース準備

# v0.1.4

- devices.rs の取得 API を `snapshot()` 1 回に集約
  - `enumerate` / `default_level` / `sessions` と `*_inner` の二重ラッパーを廃止 (公開 10 関数 + 内部 18 関数 -> 公開 6 関数 + 内部 9 関数)
  - `set_default` は切替後の `snapshot` を返す
- 書き込み前に対象デバイス ID を照合するよう変更
  - GUI が表示していた既定デバイスと実際の既定デバイスが違えば書き込まずにエラーとし、一覧を取り直す
- main.rs の状態更新を `snapshot` 単位に整理 (`apply_snapshot` / `fetch_snapshot` / `reload` / `reload_after_error`)
- 1 か所からしか呼ばれていない内部関数を統合 (9 個削除。挙動の変更なし)
- `#![allow(non_snake_case)]` の適用範囲を、COM インターフェース専用モジュール (`policy_config`) に限定
- 項目順を const/static -> 型/impl -> 関数に統一し、clippy の `arbitrary_source_item_ordering` を有効化 (`clippy.toml` を追加)
- use の統合と std 先頭への統一、`cargo fmt` を適用
- clippy 警告 `chunks_exact_to_as_chunks` を修正

# v0.1.3

- 設定ファイル `volemon.json` を追加 (exe の隣 -> `%LOCALAPPDATA%\volemon` の順に探す)
  - `theme`: `dark` / `light`
  - `width`: ウィンドウ幅 (320〜2000 に丸める)
  - `system_sounds`: システム音行の表示名
  - `apps`: 表示名のパターン (`*` ワイルドカード、大小文字無視) とプリセット (0〜100%、最大 4 個)
  - 読めない / 壊れている場合は既定値で起動し、右クリックメニューとトレイのツールチップに `Parse error: volemon.json` を表示
- プリセットボタンを追加 (アプリ行 / システム音行 / 既定デバイス行)
- 右クリックメニューを 3 行構成に変更
  - `Copy display names`: GUI の表示名を雛型用の `  { "name": "...", "presets": [...] },` 形式でクリップボードへコピー (CRLF、最後の行だけカンマ無し、`\` と `"` はエスケープ)
  - `Parse error: volemon.json` (設定を読めなかったときのみ)
  - 高さを項目数から計算し、角丸を廃止して四角に変更 (枠なしポップアップは DWM でも丸められないため)
- テーマの Dark / Light 切り替えに対応
  - テーマに無い色 (Mute の灰、ホバー / 押下の重ね色) を起動時に 1 回だけ決めて保持
- 右クリック時にデバイス / セッションを取り直す処理を削除
  - 隠れたメイン窓で image の Handle が増え、レンダラのキャッシュが trim されず蓄積するため
- ウィンドウタイトルを `volemon` に変更
- 依存に `serde` / `serde_json` を追加
- ソースと設定ファイルの改行コードを CRLF に統一

# v0.1.2

- トレイ右クリックで iced の別ウィンドウによるポップアップメニュー (Quit) を表示
  - Esc / フォーカス喪失 / 項目クリックで閉じ、次回は位置だけ変えて再利用
  - 右クリック位置 (物理px) とマウスのあるモニタの作業領域から表示位置を計算 (DPI 追従、画面外に出さない)
- iced::application から iced::daemon へ変更しマルチウィンドウ対応 (メニューウィンドウ用)
- iced [#2659](https://github.com/iced-rs/iced/issues/2659) によるメモリーリーク発覚修正。
- 固定アイコンの image::Handle を LazyLock で 1 回だけ生成して使い回す (メモリリーク修正)
- クレート名を volume-mixer から volemon に変更
- about.toml / about.hbs / spec.md / ui_base/icons (SVG と生成スクリプト) を削除
- 開発用ツール tools/ を追加 (mem.ps1 / memrep.ps1 / urls.ps1 / testdata)
- 依存クレートを更新

# v0.1.1

- トレイのネイティブメニュー (Quit 項目) を廃止し、左クリックで表示 / 右クリックで終了に変更
  - ネイティブメニューは Windows の IME / UIA 一式を読み込み約 10MB 増えるため
  - クリックは押した瞬間ではなく離した瞬間で判定
- 起動時からウィンドウを表示するように変更。`/tray`(または `--tray`, `-tray`, 大小無視) 指定時のみトレイ常駐だけで起動
- 起動時はウィンドウ ID を確定させてからデータ取得を始めるよう順序を修正
- spec.md を更新

# v0.1.0

- 既定デバイス / マスター音量 / システム音 / アプリ別の音量と Mute を 1 ウィンドウで操作
- 音量はスライダー + ホイール (1 ノッチ 1%)
- Mute 中はアイコン・文字・スライダーを灰色で表示
- アプリごとのアイコン表示 (取得結果はプロセス内でキャッシュ)
- トレイ常駐。2 個目の起動は既存ウィンドウの表示要求として扱い、単一インスタンスを維持
- 行数からウィンドウ高さを算出し、マウスのあるモニタの作業領域右下へ配置
