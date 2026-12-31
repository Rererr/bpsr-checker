//! バトルイマジン(装備枠 SlotPositionId 7/8)のスキルID→表示名。
//! ID集合・名称は ImagineSkillNames.json を埋め込む静的テーブル。
//! 日本語(names_ja)を優先し、無ければ英語(names_en)にフォールバックする。
//! 中国語のみ判明のもの・完全に未登録のIDは表示しない（誤表示を避ける安全側デフォルト）。
//!
//! 開発者モード（`BPSR_DEV=1`）向けに、テーブルをその場で書き換える API
//! （[`dev_rename_entry`] / [`dev_save_to_working_tree`]）も提供する。テーブルは
//! `RwLock` で保持し、`imagine_name` の挙動（ja優先→en→None）はリネーム前後で不変。

use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, RwLock};

/// dev編集・書き戻しで発生しうるエラー。
#[derive(Debug, thiserror::Error)]
pub enum ImagineDbError {
    #[error(
        "working tree not available (distributed build has no ImagineSkillNames.json to write back)"
    )]
    WorkingTreeUnavailable,
    #[error("failed to write imagine DB: {0}")]
    Io(#[from] std::io::Error),
    #[error("failed to serialize imagine DB: {0}")]
    Serialize(#[from] serde_json::Error),
}

#[derive(serde::Deserialize)]
struct Names {
    #[serde(rename = "_comment")]
    comment: String,
    names_ja: HashMap<String, String>,
    names_en: HashMap<String, String>,
}

/// 書き戻し用の出力形式。フィールド順が JSON のキー順になる（`_comment`→ja→en）。
/// `BTreeMap<i32, _>` で id 昇順の安定出力にする。
#[derive(Serialize)]
struct NamesOut<'a> {
    #[serde(rename = "_comment")]
    comment: &'a str,
    names_ja: BTreeMap<i32, &'a String>,
    names_en: BTreeMap<i32, &'a String>,
}

fn parse_id_map(map: HashMap<String, String>) -> HashMap<i32, String> {
    map.into_iter()
        .filter_map(|(k, v)| k.parse::<i32>().ok().map(|id| (id, v)))
        .collect()
}

struct ImagineTable {
    ja: HashMap<i32, String>,
    en: HashMap<i32, String>,
    /// 埋め込みJSONの `_comment`。dev編集では変更せず書き戻し時に温存する。
    comment: String,
}

fn seed_table() -> ImagineTable {
    let data = include_str!("../../data/json/ImagineSkillNames.json");
    let parsed: Names = serde_json::from_str(data).expect("invalid ImagineSkillNames.json");
    ImagineTable {
        ja: parse_id_map(parsed.names_ja),
        en: parse_id_map(parsed.names_en),
        comment: parsed.comment,
    }
}

static NAMES: LazyLock<RwLock<ImagineTable>> = LazyLock::new(|| RwLock::new(seed_table()));

/// `id` の解決名（ja優先→en→None）。テーブル参照の共通ロジック。
fn resolve_id(table: &ImagineTable, id: i32) -> Option<String> {
    table.ja.get(&id).or_else(|| table.en.get(&id)).cloned()
}

/// `skill_id` に対応するバトルイマジン表示名（未登録なら None）。日本語優先、無ければ英語。
pub fn imagine_name(skill_id: i32) -> Option<String> {
    let table = NAMES.read().unwrap_or_else(|e| e.into_inner());
    resolve_id(&table, skill_id)
}

#[derive(serde::Deserialize)]
struct RoleSkillIds {
    role_skill_to_canonical: HashMap<String, i32>,
}

/// S3で追加された装備枠「ロールスキル」に登録できるバトルイマジン簡易版の発動スキルID→
/// 対応する装備イマジン(canonical)側スキルIDの対応表。dev編集の対象外（配布データのみ）
/// のため `NAMES` と異なり `RwLock` は使わない（プロセス生存中不変）。
static ROLE_SKILL_TO_CANONICAL: LazyLock<HashMap<i32, i32>> = LazyLock::new(|| {
    let data = include_str!("../../data/json/RoleSkillImagineIds.json");
    let parsed: RoleSkillIds =
        serde_json::from_str(data).expect("invalid RoleSkillImagineIds.json");
    parsed
        .role_skill_to_canonical
        .into_iter()
        .filter_map(|(k, canonical)| k.parse::<i32>().ok().map(|id| (id, canonical)))
        .collect()
});

/// `skill_id` がロールスキル(簡易版バトルイマジン)の発動スキルIDなら、対応する装備イマジンの
/// 表示名を解決する（未登録なら None）。名前文字列自体は持たず、対応する canonical id を
/// [`imagine_name`] へ委譲するため、devモードでの canonical リネームが自動的に反映される。
pub fn role_skill_imagine_name(skill_id: i32) -> Option<String> {
    let canonical_id = *ROLE_SKILL_TO_CANONICAL.get(&skill_id)?;
    imagine_name(canonical_id)
}

/// 「他のバトルイマジンの召喚体」を呼んで戦わせる奥義（親）と、その召喚体が報告しうる
/// 子イマジンの canonical id。親自身は召喚報告IDを持たず（休眠イマジン）、召喚体は子イマジン側の
/// 召喚スキル（例: 嵐の大斧ゴブリン=1008641 → 嵐のゴブリンウォーリアー）を `AttrSkillId` として
/// 報告する。中間 entity は無くプレイヤー直下に湧くため、SummonerId/TopSummonerId では子イマジン
/// 装備者の召喚と区別できない。JP/EN/CN の SkillTable 全走査（2026-08-24）で該当は 3946 のみ。
/// 参照実装 resonance-logs-cn も護衛 4 種の monsterId（剑盾/弩箭/风哥布林王/风巨斧）を 3946 へ束ねている。
const NESTED_SUMMON_PARENTS: &[(i32, &[i32])] = &[
    // キングゴブリン（奥義！ゴブリングランドマーチ）。子は SkillTable 3946 の Desc 記載順:
    // 「精鋭・ゴブリン衛士」か「精鋭・ゴブリン弓兵」を必ず1体 → 3914 / 3915、
    // 一定確率で「精鋭・ゴブリンウォーリアー」（EN: Jungle Goblin Warrior、CN: 丛林哥布林战士）→ 3927、
    // 一定確率で「精鋭・嵐の大斧ゴブリン」（召喚報告 1008641 → 嵐のゴブリンウォーリアー）→ 3940
    // か「ボス・風のキングゴブリン」（EN: Storm Goblin King）→ 3926。
    (3946, &[3914, 3915, 3927, 3940, 3926]),
];

/// 確定済みの `parent_name` の召喚体が `child_name` として報告されうるなら true。
/// 照合は canonical id を解決名へ落として行う（テーブル側の id→名前解決は dev リネームに
/// 追従する。既存の確定スロット名は検知時点のスナップショットなので、リネーム後は次の
/// 再確定まで一致せず no-op になる＝rule1 と同じ性質）。
pub fn is_nested_summon_child(parent_name: &str, child_name: &str) -> bool {
    if parent_name == child_name {
        return false;
    }
    let table = NAMES.read().unwrap_or_else(|e| e.into_inner());
    NESTED_SUMMON_PARENTS.iter().any(|(parent, children)| {
        resolve_id(&table, *parent).is_some_and(|n| n == parent_name)
            && children
                .iter()
                .any(|c| resolve_id(&table, *c).is_some_and(|n| n == child_name))
    })
}

/// スキルIDを解決名（＝canonical）でグループ化した1件。
/// `main_skill_id` は 3900〜3999 の canonical 範囲内の最小id（無ければ全体の最小id。
/// 例: 3893〜3899 の S4 イマジン）、
/// `clone_skill_ids` はそれ以外を昇順で並べたもの（分身/召喚スキルID）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImagineEntry {
    pub canonical: String,
    /// グループのen名。dev_rename_entryの効果確認・単体テストで参照する。現状UI/main.rsは
    /// 未消費（表示言語追従の名前解決はskill_names側で行うため）。
    pub name_en: Option<String>,
    pub main_skill_id: i32,
    pub clone_skill_ids: Vec<i32>,
}

/// バトルイマジンをグループ化した一覧（canonical 名の昇順）。UIの一覧表示・dev編集の
/// 対象選択に使う。グループ化のキーは「その id の解決名（ja優先→en）」の一致であり、
/// 異なる id が偶然同じ解決名を持つ場合は同一グループへ束ねられる
/// （例: 3931/3980 はどちらも ja="ドゴルマン" のため同一グループになり、
/// main 以外の id 固有の en 名は `name_en` には現れない＝仕様上の既知の制約）。
pub fn imagine_entries() -> Vec<ImagineEntry> {
    let table = NAMES.read().unwrap_or_else(|e| e.into_inner());

    let all_ids: HashSet<i32> = table.ja.keys().chain(table.en.keys()).copied().collect();
    let mut groups: HashMap<String, Vec<i32>> = HashMap::new();
    for id in all_ids {
        let Some(name) = resolve_id(&table, id) else {
            continue;
        };
        groups.entry(name).or_default().push(id);
    }

    let mut entries: Vec<ImagineEntry> = groups
        .into_iter()
        .map(|(canonical, mut ids)| {
            ids.sort_unstable();
            let main_skill_id = ids
                .iter()
                .copied()
                .find(|id| (3900..=3999).contains(id))
                .unwrap_or(ids[0]);
            let clone_skill_ids: Vec<i32> = ids
                .iter()
                .copied()
                .filter(|&id| id != main_skill_id)
                .collect();
            let name_en = table
                .en
                .get(&main_skill_id)
                .cloned()
                .or_else(|| ids.iter().find_map(|id| table.en.get(id).cloned()));
            ImagineEntry {
                canonical,
                name_en,
                main_skill_id,
                clone_skill_ids,
            }
        })
        .collect();
    entries.sort_by(|a, b| a.canonical.cmp(&b.canonical));
    entries
}

/// `canonical` に解決される全 skill_id（ja/en 両マップ）の名前を書き換える（dev編集）。
/// - `new_name_ja` が `Some` かつ非空のときのみ、既にja側にキーを持つ該当idの値を更新する。
/// - `new_name_en` が `Some` のときのみ（空文字も可）、既にen側にキーを持つ該当idの値を更新する。
///
/// どちらの引数も、存在しない id へ新規キーを追加することはしない（既存キーの値のみ書き換える）。
pub fn dev_rename_entry(canonical: &str, new_name_ja: Option<String>, new_name_en: Option<String>) {
    let mut table = NAMES.write().unwrap_or_else(|e| e.into_inner());

    let ids: HashSet<i32> = table
        .ja
        .keys()
        .chain(table.en.keys())
        .copied()
        .filter(|&id| resolve_id(&table, id).as_deref() == Some(canonical))
        .collect();

    if let Some(name_ja) = new_name_ja.filter(|s| !s.is_empty()) {
        for id in &ids {
            if table.ja.contains_key(id) {
                table.ja.insert(*id, name_ja.clone());
            }
        }
    }
    if let Some(name_en) = new_name_en {
        for id in &ids {
            if table.en.contains_key(id) {
                table.en.insert(*id, name_en.clone());
            }
        }
    }
}

/// ワークツリーの `core/data/json/ImagineSkillNames.json` を現在のテーブルで整形保存する。
/// 配布ビルドでは `CARGO_MANIFEST_DIR`（ビルド時に埋め込まれるパス）が実機に存在しないため
/// [`ImagineDbError::WorkingTreeUnavailable`] を返す。
pub fn dev_save_to_working_tree() -> Result<PathBuf, ImagineDbError> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("data/json/ImagineSkillNames.json");
    if !path_is_working_tree_available(&path) {
        return Err(ImagineDbError::WorkingTreeUnavailable);
    }
    let table = NAMES.read().unwrap_or_else(|e| e.into_inner());
    write_table_to_path(&path, &table.comment, &table.ja, &table.en)?;
    Ok(path)
}

/// `path` の親ディレクトリが実在するか（＝そこへ書き戻し可能か）。
fn path_is_working_tree_available(path: &Path) -> bool {
    path.parent().is_some_and(|p| p.is_dir())
}

/// テーブルを整形JSON（`_comment` 温存・id昇順）へシリアライズする純関数。
/// ファイルI/Oを伴わないため、パスに依存せず単体テストできる。
fn serialize_table(
    comment: &str,
    ja: &HashMap<i32, String>,
    en: &HashMap<i32, String>,
) -> Result<Vec<u8>, ImagineDbError> {
    let out = NamesOut {
        comment,
        names_ja: ja.iter().map(|(k, v)| (*k, v)).collect(),
        names_en: en.iter().map(|(k, v)| (*k, v)).collect(),
    };
    let mut buf = Vec::new();
    let formatter = serde_json::ser::PrettyFormatter::with_indent(b" ");
    let mut ser = serde_json::Serializer::with_formatter(&mut buf, formatter);
    out.serialize(&mut ser)?;
    Ok(buf)
}

/// `serialize_table` の結果を `path` へ書き出す。`dev_save_to_working_tree` と
/// round-trip テスト（temp path）の両方から使う共通の書き込み経路。
fn write_table_to_path(
    path: &Path,
    comment: &str,
    ja: &HashMap<i32, String>,
    en: &HashMap<i32, String>,
) -> Result<(), ImagineDbError> {
    let bytes = serialize_table(comment, ja, en)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, bytes)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imagine_name_unchanged_for_known_ids() {
        let _guard = crate::engine::imagine_test_support::guard();
        // canonical(ja) と分身/召喚ID、および ja に無く en のみで解決されるIDの両方を確認する。
        assert_eq!(imagine_name(3942), Some("ヴェノミーンの巣".to_string()));
        assert_eq!(imagine_name(1007740), Some("ヴェノミーンの巣".to_string()));
        assert_eq!(imagine_name(1007741), Some("ヴェノミーンの巣".to_string()));
        assert_eq!(imagine_name(3909), Some("Void Foxen".to_string())); // ja未登録・enのみ
        assert_eq!(imagine_name(-1), None); // 完全未登録
    }

    // Issue #26: S4 のイマジンが未収録で一覧から消えていた。装備リスト(attr116)の canonical id と
    // 召喚体が報告する id の両方が同じ名前へ解決されること。
    #[test]
    fn season4_imagines_resolve_from_canonical_and_summon_ids() {
        let _guard = crate::engine::imagine_test_support::guard();
        for (canonical, summon, name) in [
            (3894, 941040, "暴風竜ヴェルドラ"),
            (3898, 1002241, "渓谷の闘技者"),
            (3899, 1123041, "ゴブリンセージ"),
            (3988, 10270141, "トナティウ"),
            (3989, 10280041, "陽炎＆月影"),
            (3990, 10290141, "幻花の残骸"),
            (3991, 10300141, "蝕花の残影"),
            (3992, 1123141, "貝を集めし邪教徒"),
            (3993, 1122741, "渓谷の尖兵"),
            (3994, 1123541, "流浪の旅人"),
            (3995, 1123941, "渓流の異影"),
            (3996, 1122341, "夢現の宿主"),
            (3997, 1122241, "エビキノコパライズ"),
            (3998, 1123841, "ダークリバーフィン"),
            (3999, 1123441, "渓谷の遊猟者"),
        ] {
            assert_eq!(imagine_name(canonical).as_deref(), Some(name));
            assert_eq!(imagine_name(summon).as_deref(), Some(name));
        }
        // 変身型。分身体の id は奥義と内部名が異なり名前へ紐付けられないため、本体だけ確かめる。
        assert_eq!(imagine_name(3896).as_deref(), Some("リムル"));
        // コラボ2種は元テーブルに英語名が無く手で補ったので、英語名も確かめる。
        let entries = imagine_entries();
        for (ja, en) in [("リムル", "Rimuru"), ("暴風竜ヴェルドラ", "Storm Dragon Veldora")] {
            let entry = entries.iter().find(|e| e.canonical == ja).expect("collab imagine group");
            assert_eq!(entry.name_en.as_deref(), Some(en));
        }
    }

    // キングゴブリン(3946)の召喚体が報告する子イマジン名（1008641→嵐のゴブリンウォーリアー等）は
    // 親の子として判定される。親自身・無関係な親・子でない名前は false。
    #[test]
    fn nested_summon_child_matches_only_goblin_king_escorts() {
        let _guard = crate::engine::imagine_test_support::guard();
        let king = imagine_name(3946).expect("3946 must resolve");
        let storm_warrior = imagine_name(1008641).expect("1008641 must resolve");
        assert_eq!(storm_warrior, imagine_name(3940).unwrap());
        assert!(is_nested_summon_child(&king, &storm_warrior));
        assert!(is_nested_summon_child(&king, &imagine_name(3926).unwrap())); // 嵐のキングゴブリン
        assert!(is_nested_summon_child(&king, &imagine_name(3914).unwrap())); // ゴブリン衛士
        assert!(!is_nested_summon_child(&king, &king));
        assert!(!is_nested_summon_child(&king, "ヴェノミーンの巣"));
        assert!(!is_nested_summon_child("ヴェノミーンの巣", &storm_warrior));
        assert!(!is_nested_summon_child(&storm_warrior, &king)); // 逆方向は親でない
    }

    #[test]
    fn role_skill_imagine_name_resolves_via_canonical() {
        let _guard = crate::engine::imagine_test_support::guard();
        // 3021 = サンダーオーガのロールスキル(簡易版)発動ID。canonical(3902)経由で解決される。
        assert_eq!(role_skill_imagine_name(3021), Some("サンダーオーガ".to_string()));
        assert_eq!(role_skill_imagine_name(-1), None); // 完全未登録
    }

    #[test]
    fn imagine_entries_groups_venobzzar_incubator() {
        let _guard = crate::engine::imagine_test_support::guard();
        let entries = imagine_entries();
        let entry = entries
            .iter()
            .find(|e| e.canonical == "ヴェノミーンの巣")
            .expect("ヴェノミーンの巣 group must exist");
        assert_eq!(entry.main_skill_id, 3942);
        assert_eq!(entry.clone_skill_ids, vec![1007740, 1007741]);
        assert_eq!(entry.name_en, Some("Venobzzar Incubator".to_string()));
    }

    #[test]
    fn imagine_entries_groups_duplicate_ja_canonical_by_resolved_name() {
        let _guard = crate::engine::imagine_test_support::guard();
        // 3931/3980 は別スキル（奥义！护佑领域 / 绝技！捶地猛击）だがどちらも ja="ドゴルマン" で
        // 解決されるため同一グループへ束ねられる（既知の仕様上の制約）。
        let entries = imagine_entries();
        let entry = entries
            .iter()
            .find(|e| e.canonical == "ドゴルマン")
            .expect("ドゴルマン group must exist");
        assert_eq!(entry.main_skill_id, 3931); // 3900-3999 内の最小
        assert_eq!(entry.clone_skill_ids, vec![3980]);
        assert_eq!(entry.name_en, Some("Dogorman".to_string())); // main(3931)側のenが採用される
    }

    #[test]
    fn dev_rename_entry_updates_ja_and_en_for_all_group_ids() {
        let _guard = crate::engine::imagine_test_support::guard();
        // 他テストと衝突しない孤立したグループ（ボイス=3950/2900715/2900740）を使う。
        let ids = [3950, 2900715, 2900740];
        for id in ids {
            assert_eq!(imagine_name(id), Some("ボイス".to_string()));
        }

        dev_rename_entry(
            "ボイス",
            Some("ボイス改".to_string()),
            Some("Boyce2".to_string()),
        );
        for id in ids {
            assert_eq!(imagine_name(id), Some("ボイス改".to_string()));
        }
        let entry = imagine_entries()
            .into_iter()
            .find(|e| e.canonical == "ボイス改")
            .expect("renamed group must be found under new canonical");
        assert_eq!(entry.name_en, Some("Boyce2".to_string()));

        // 元に戻す（プロセス内で共有される static のため、他テストへ影響させない）。
        dev_rename_entry(
            "ボイス改",
            Some("ボイス".to_string()),
            Some("Boyce".to_string()),
        );
        for id in ids {
            assert_eq!(imagine_name(id), Some("ボイス".to_string()));
        }
    }

    #[test]
    fn dev_rename_entry_empty_ja_is_noop_but_empty_en_applies() {
        let _guard = crate::engine::imagine_test_support::guard();
        // 孤立した単一ID（ドロシー=3949）。ja=Some("")は無視、en=Some("")は適用される非対称仕様の確認。
        assert_eq!(imagine_name(3949), Some("ドロシー".to_string()));

        dev_rename_entry("ドロシー", Some(String::new()), Some(String::new()));
        // ja側は変更されないため canonical のまま解決される。
        assert_eq!(imagine_name(3949), Some("ドロシー".to_string()));
        let entry = imagine_entries()
            .into_iter()
            .find(|e| e.canonical == "ドロシー")
            .expect("ドロシー group must still exist");
        assert_eq!(entry.name_en, Some(String::new())); // en側は空文字で上書きされている

        // 元に戻す。
        dev_rename_entry("ドロシー", None, Some("Dorothy".to_string()));
        let entry = imagine_entries()
            .into_iter()
            .find(|e| e.canonical == "ドロシー")
            .expect("ドロシー group must still exist");
        assert_eq!(entry.name_en, Some("Dorothy".to_string()));
    }

    #[test]
    fn working_tree_availability_check_reflects_real_directory_presence() {
        assert!(!path_is_working_tree_available(Path::new(
            "Z:/definitely/not/a/real/bpsr-checker/path/ImagineSkillNames.json"
        )));
        let real = Path::new(env!("CARGO_MANIFEST_DIR")).join("data/json/ImagineSkillNames.json");
        assert!(path_is_working_tree_available(&real));
    }

    #[test]
    fn serialize_table_round_trip_preserves_comment_and_orders_ids_ascending() {
        let mut ja = HashMap::new();
        ja.insert(42, "テスト名".to_string());
        ja.insert(7, "小さいID".to_string());
        let mut en = HashMap::new();
        en.insert(42, "Test Name".to_string());

        let dir = std::env::temp_dir().join(format!(
            "bpsr_imagine_roundtrip_{}_{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let path = dir.join("roundtrip.json");

        write_table_to_path(&path, "テストコメント", &ja, &en).expect("write should succeed");

        let data = std::fs::read_to_string(&path).expect("read back");
        let parsed: Names = serde_json::from_str(&data).expect("parse back");
        assert_eq!(parsed.comment, "テストコメント");
        assert_eq!(parsed.names_ja.get("42"), Some(&"テスト名".to_string()));
        assert_eq!(parsed.names_ja.get("7"), Some(&"小さいID".to_string()));
        assert_eq!(parsed.names_en.get("42"), Some(&"Test Name".to_string()));

        // id昇順で安定出力されているか（"7" が "42" より前に出現）。
        let idx7 = data.find("\"7\"").expect("id 7 present");
        let idx42 = data.find("\"42\"").expect("id 42 present");
        assert!(idx7 < idx42);

        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }
}
