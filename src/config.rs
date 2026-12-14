// 起動時に 1 回だけ読む設定 (exe の隣 -> %LOCALAPPDATA%\volemon の順に探す)。書き込みはしない。

use std::path::{Path, PathBuf};

use serde::Deserialize;

const FILE_NAME: &str = "volemon.json";
const DEFAULT_WIDTH: f32 = 440.0;
// システム音行の既定の表示名
const DEFAULT_SYSTEM_SOUNDS: &str = "システム音";
const MIN_WIDTH: f32 = 320.0;
const MAX_WIDTH: f32 = 2000.0;
// 1 行に並べられるプリセットの上限 (これを超えると行幅が破綻する)
const MAX_PRESETS: usize = 4;

/// テーマ。設定ファイルでは "dark" / "light"
#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Choice {
    #[default]
    Dark,
    Light,
}

// 設定ファイルの生の形。読んだ後に検証して Config にする
#[derive(Debug, Deserialize)]
struct Raw {
    #[serde(default)]
    theme: Choice,
    #[serde(default = "default_width")]
    width: f32,
    // システム音行の表示名 (空なら既定値)
    #[serde(default = "default_system_sounds")]
    system_sounds: String,
    // 上から順に評価する表示名の規則 (最初に一致したものを使う)
    #[serde(default)]
    apps: Vec<Rule>,
}

// 表示名のパターン (* = 任意の文字列) とプリセット (0..=100 の整数 %)。空配列ならボタンを出さない
#[derive(Debug, Deserialize)]
struct Rule {
    name: String,
    presets: Vec<i64>,
}

/// 検証済みの設定。プリセットは % (0.0..=100.0) に直して持つ
#[derive(Debug, Clone)]
pub struct Config {
    pub theme: Choice,
    pub width: f32,
    // システム音行の表示名
    pub system_sounds: String,
    // 上から順に評価する (パターンは比較用に小文字化した char 列で持つ)
    rules: Vec<(Vec<char>, Vec<f32>)>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: Choice::default(),
            width: DEFAULT_WIDTH,
            system_sounds: default_system_sounds(),
            // 既定は全行プリセット無し ("*" に空のプリセット)
            rules: vec![(lower_chars("*"), Vec::new())],
        }
    }
}

impl Config {
    /// exe の隣 -> %LOCALAPPDATA%\volemon の順に探す。無ければ既定値。
    /// 戻り値の bool は設定を読めなかった (パース失敗 / 開けない) とき true
    pub fn load() -> (Self, bool) {
        for path in candidate_paths() {
            let text = match std::fs::read_to_string(&path) {
                Ok(text) => text,
                // ファイルが無いのは正常 (設定なしで動かす)
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                // 開けないファイルはパース失敗と同じ扱い
                Err(e) => {
                    eprintln!("config {}: {e}", path.display());
                    return (Self::default(), true);
                }
            };
            return match serde_json::from_str::<Raw>(&text) {
                Ok(raw) => (Self::new(raw), false),
                Err(e) => {
                    // 壊れた設定で起動を止めない (既定値で動かし、原因だけ残す)
                    eprintln!("config {}: {e}", path.display());
                    (Self::default(), true)
                }
            };
        }
        (Self::default(), false)
    }

    fn new(raw: Raw) -> Self {
        let mut rules = Vec::with_capacity(raw.apps.len());
        for rule in raw.apps {
            let list: Vec<f32> = rule
                .presets
                .iter()
                .take(MAX_PRESETS)
                .map(|v| (*v).clamp(0, 100) as f32)
                .collect();
            rules.push((lower_chars(&rule.name), list));
        }
        Self {
            theme: raw.theme,
            width: raw.width.clamp(MIN_WIDTH, MAX_WIDTH),
            system_sounds: if raw.system_sounds.trim().is_empty() {
                default_system_sounds()
            } else {
                raw.system_sounds
            },
            rules,
        }
    }

    /// 表示名に最初に一致した規則のプリセット (%)。一致しなければ None (プリセット無し)
    pub fn presets(&self, name: &str) -> Option<&[f32]> {
        let name = lower_chars(name);
        self.rules
            .iter()
            .find(|(pattern, _)| glob_match(pattern, &name))
            .map(|(_, presets)| presets.as_slice())
    }
}

fn default_width() -> f32 {
    DEFAULT_WIDTH
}

fn default_system_sounds() -> String {
    DEFAULT_SYSTEM_SOUNDS.to_string()
}

// 設定を読めなかったときにメニュー / ツールチップへ出す文言
pub fn parse_error_message() -> String {
    format!("Parse error: {FILE_NAME}")
}

// exe の隣が読めなければ %LOCALAPPDATA%\volemon を見る
fn candidate_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
    {
        paths.push(dir.join(FILE_NAME));
    }
    if let Some(base) = std::env::var_os("LOCALAPPDATA") {
        paths.push(PathBuf::from(base).join("volemon").join(FILE_NAME));
    }
    paths
}

// 比較用の文字列。前後の空白を落とし、小文字化した char 列にする
fn lower_chars(s: &str) -> Vec<char> {
    s.trim().to_lowercase().chars().collect()
}

// char 列どうしの照合。* は任意の文字列 (0 文字以上) に一致する
fn glob_match(pattern: &[char], name: &[char]) -> bool {
    let (mut p, mut n) = (0, 0);
    // 最後に見た * の位置と、そこで伸ばし直す名前側の位置
    let mut star: Option<usize> = None;
    let mut retry = 0;
    while n < name.len() {
        match pattern.get(p) {
            Some('*') => {
                star = Some(p);
                p += 1;
                retry = n;
            }
            Some(&c) if c == name[n] => {
                p += 1;
                n += 1;
            }
            // 不一致: 最後の * に戻って 1 文字ぶん伸ばす
            _ => match star {
                Some(s) => {
                    p = s + 1;
                    retry += 1;
                    n = retry;
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|c| *c == '*')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(json: &str) -> Config {
        Config::new(serde_json::from_str::<Raw>(json).expect("valid json"))
    }

    #[test]
    fn empty_file_gives_defaults() {
        let c = parse("{}");
        assert_eq!(c.width, DEFAULT_WIDTH);
        assert!(matches!(c.theme, Choice::Dark));
        assert_eq!(c.system_sounds, DEFAULT_SYSTEM_SOUNDS);
        assert!(c.presets("").is_none());
    }

    // 設定が無いときの既定は、全行ボタン無し ("*" に空のプリセット 1 件)
    #[test]
    fn default_is_catch_all_without_presets() {
        let c = Config::default();
        assert_eq!(c.presets("何でも").unwrap(), [] as [f32; 0]);
        assert_eq!(c.presets("").unwrap(), [] as [f32; 0]);
    }

    // system_sounds はそのまま表示名になる (空なら既定値に戻す)
    #[test]
    fn system_sounds_is_configurable() {
        let c = parse(r#"{"system_sounds":"System sounds"}"#);
        assert_eq!(c.system_sounds, "System sounds");

        let c = parse(r#"{"system_sounds":"  "}"#);
        assert_eq!(c.system_sounds, DEFAULT_SYSTEM_SOUNDS);
    }

    #[test]
    fn value_is_percent_and_clamped() {
        let c = parse(r#"{"apps":[{"name":"Thunderbird","presets":[25,150,-1]}]}"#);
        assert_eq!(c.presets("Thunderbird").unwrap(), [25.0, 100.0, 0.0]);
    }

    #[test]
    fn name_match_ignores_case_and_spaces() {
        let c = parse(r#"{"apps":[{"name":"  thunderbird ","presets":[50]}]}"#);
        assert_eq!(c.presets("Thunderbird").unwrap(), [50.0]);
        assert!(c.presets("Firefox").is_none());
    }

    // 上から順に評価し、* が前方 / 後方 / 部分 / 全部に一致すること
    #[test]
    fn rules_match_in_order_with_wildcard() {
        let c = parse(
            r#"{"apps":[
                {"name":"Thunder*","presets":[10]},
                {"name":"*bird","presets":[20]},
                {"name":"*under*","presets":[30]},
                {"name":"ほげ*","presets":[40]},
                {"name":"*","presets":[50]}
            ]}"#,
        );
        assert_eq!(c.presets("Thunderbird").unwrap(), [10.0]);
        assert_eq!(c.presets("Firebird").unwrap(), [20.0]);
        assert_eq!(c.presets("Thunder").unwrap(), [10.0]);
        assert_eq!(c.presets("ほげツール").unwrap(), [40.0]);
        assert_eq!(c.presets("ほげ").unwrap(), [40.0]);
        assert_eq!(c.presets("Firefox").unwrap(), [50.0]);
    }

    // 空配列はボタン無しで確定し、後ろの規則には落ちない
    #[test]
    fn empty_presets_stop_the_search() {
        let c = parse(r#"{"apps":[{"name":"Chrome","presets":[]},{"name":"*","presets":[50]}]}"#);
        assert_eq!(c.presets("Chrome").unwrap(), [] as [f32; 0]);
        assert_eq!(c.presets("Edge").unwrap(), [50.0]);
    }

    #[test]
    fn width_is_clamped_and_presets_capped() {
        let c = parse(r#"{"width":10,"apps":[{"name":"a*","presets":[10,20,30,40,50,60]}]}"#);
        assert_eq!(c.width, MIN_WIDTH);
        assert_eq!(c.presets("abc").unwrap(), [10.0, 20.0, 30.0, 40.0]);

        let c = parse(r#"{"width":99999}"#);
        assert_eq!(c.width, MAX_WIDTH);
    }
}
