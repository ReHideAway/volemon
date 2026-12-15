# volemon

Windows 向けのタスクトレイ常駐型音量ミキサーです。

## 主な機能

- 低メモリー（5M~6M）
- 既定再生デバイスの切り替え、マスター音量、システム音、アプリ別の音量およびミュートを 1 ウィンドウで操作
- スライダー操作、マウスホイール（1 ノッチ 1%）、プリセットボタンによる音量変更
- 音量設定のウィンドウはフォーカスが外れると自動で閉じます。
- ダーク / ライトテーマ対応

## 使い方

- `volemon.exe`: ウィンドウを表示して起動します。
- `volemon.exe /tray`（`--tray` / `-tray` も可、大小文字無視）: トレイ常駐のみで起動します。
- トレイアイコン左クリック: ウィンドウを表示します。
- トレイアイコン右クリック: メニューを表示します（`Esc` またはフォーカス喪失で閉じます）。
  - `Copy display names`: 現在の表示名から設定雛形用の行をクリップボードへコピーします。
  - `Quit`: アプリを終了します。

## 設定ファイル (`volemon.json`)

起動時に 1 回だけ読み込みます（設定ファイルへの書き込みは行いません）。次の順で探索します。

1. `volemon.exe` と同じフォルダ内の `volemon.json`
2. `%LOCALAPPDATA%\volemon\volemon.json`

設定例:

```json
{
  "theme": "dark",
  "width": 440,
  "system_sounds": "システム音",
  "apps": [
    { "name": "Thunderbird", "presets": [25, 50] },
    { "name": "*", "presets": [50] }
  ]
}
```

- `theme`: `"dark"` または `"light"`（既定: `"dark"`）
- `width`: ウィンドウ幅。320 から 2000 の範囲に丸められます（既定: `440`）
- `system_sounds`: システム音行の表示名（既定: `"システム音"`）
- `apps`: アプリ別のプリセット定義。`name` は `*` ワイルドカード対応（大小文字無視）で、上から最初に一致した規則を適用します。`presets` は 0 から 100 の整数を最大 10 個まで指定できます。

読み込みまたはパースに失敗した場合は既定値で起動し、右クリックメニューとトレイのツールチップに `Parse error: volemon.json` を表示します。

## ビルド

要件:

- Windows
- Rust (Cargo)
- MSVC ビルドツールおよび Windows SDK

コマンド:

```powershell
cargo build --release
cargo test
```

リリースバイナリは `target\release\volemon.exe` に出力されます。

## 関連ファイル

- 変更履歴: `history.md`
- サードパーティライセンス: `THIRD_PARTY_LICENSES.txt`
