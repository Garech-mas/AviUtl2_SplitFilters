use std::collections::{BTreeMap, HashSet};

use anyhow::{Context, ensure};

#[derive(Debug, Clone, PartialEq)]
pub struct ItemValue {
    pub raw: String,
    pub numeric: Option<f64>,
    pub animated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BasicGroup {
    pub effect_name: String,
    pub values: Vec<(String, String)>,
    pub resets: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BasicPlan {
    pub groups: Vec<BasicGroup>,
    pub skipped: Vec<String>,
}

fn value<'a>(items: &'a BTreeMap<String, ItemValue>, name: &str) -> Option<&'a ItemValue> {
    items.get(name)
}

fn default_or_missing(item: Option<&ItemValue>, default: f64) -> bool {
    item.is_none_or(|item| !item.animated && item.numeric == Some(default))
}

fn raw_or_default(item: Option<&ItemValue>, default: &str) -> String {
    item.map_or_else(|| default.to_string(), |item| item.raw.clone())
}

/// 縦横比を X / Y 方向の拡大率へ変換する。
/// 正の縦横比は X を、負の縦横比は Y を縮める。アニメーション中は変換できないため 100% のまま。
fn aspect_axis(aspect: Option<&ItemValue>, movable: bool, positive: bool) -> String {
    if movable {
        return "100.000".to_string();
    }
    aspect
        .and_then(|item| item.numeric)
        .filter(|value| if positive { *value > 0.0 } else { *value < 0.0 })
        .map_or_else(
            || "100.000".to_string(),
            |value| format!("{:.3}", 100.0 - value.abs()),
        )
}

fn mapped_group(
    items: &BTreeMap<String, ItemValue>,
    effect_name: &str,
    mappings: &[(&str, &str, f64, &str)],
    selected_items: Option<&HashSet<String>>,
) -> Option<BasicGroup> {
    let active = mappings.iter().any(|(source, _, default, _)| {
        selected_items.is_none_or(|selected| selected.contains(*source))
            && !default_or_missing(value(items, source), *default)
    });
    if !active {
        return None;
    }

    let mut values = Vec::new();
    let mut resets = Vec::new();
    for (source, target, default, reset) in mappings {
        if selected_items.is_some_and(|selected| !selected.contains(*source)) {
            continue;
        }
        let item = value(items, source);
        if let Some(item) = item {
            values.push(((*target).to_string(), item.raw.clone()));
            if !default_or_missing(Some(item), *default) {
                resets.push(((*source).to_string(), (*reset).to_string()));
            }
        }
    }
    Some(BasicGroup {
        effect_name: effect_name.to_string(),
        values,
        resets,
    })
}

pub fn plan(items: &BTreeMap<String, ItemValue>, has_basic_s: bool) -> anyhow::Result<BasicPlan> {
    plan_selected(items, has_basic_s, None)
}

pub fn plan_selected(
    items: &BTreeMap<String, ItemValue>,
    has_basic_s: bool,
    selected_items: Option<&HashSet<String>>,
) -> anyhow::Result<BasicPlan> {
    let mut groups = Vec::new();
    let mut skipped = Vec::new();
    for (effect_name, mappings) in [
        (
            "座標",
            &[
                ("X", "X", 0.0, "0.00"),
                ("Y", "Y", 0.0, "0.00"),
                ("Z", "Z", 0.0, "0.00"),
            ][..],
        ),
        (
            "回転中心@Basic_S",
            &[
                ("中心X", "X", 0.0, "0.00"),
                ("中心Y", "Y", 0.0, "0.00"),
                ("中心Z", "Z", 0.0, "0.00"),
            ][..],
        ),
        (
            "回転",
            &[
                ("X軸回転", "X", 0.0, "0.00"),
                ("Y軸回転", "Y", 0.0, "0.00"),
                ("Z軸回転", "Z", 0.0, "0.00"),
            ][..],
        ),
    ] {
        if effect_name == "回転中心@Basic_S" && !has_basic_s {
            if ["中心X", "中心Y", "中心Z"].iter().any(|item| {
                selected_items.is_none_or(|selected| selected.contains(*item))
                    && !default_or_missing(value(items, item), 0.0)
            }) {
                skipped.push("回転中心@Basic_Sが未導入のため中心XYZを分離できません".into());
            }
            continue;
        }
        if let Some(group) = mapped_group(items, effect_name, mappings, selected_items) {
            groups.push(group);
        }
    }

    let scale_selected = selected_items.is_none_or(|selected| selected.contains("拡大率"));
    let aspect_selected = selected_items.is_none_or(|selected| selected.contains("縦横比"));
    let scale = scale_selected.then(|| value(items, "拡大率")).flatten();
    let aspect = aspect_selected.then(|| value(items, "縦横比")).flatten();
    let scale_default = default_or_missing(scale, 100.0);
    let aspect_movable = aspect.is_some_and(|item| item.animated);
    let aspect_default = default_or_missing(aspect, 0.0);
    if aspect_selected && !aspect_default && aspect_movable {
        // 移動方法つきの縦横比は変換して移せない。理由を残さないと
        // 「分離する基本効果がありません」という誤解を招くメッセージになる。
        skipped.push("縦横比に移動方法が設定されているため分離できません".into());
    }
    if (scale_selected && !scale_default) || (aspect_selected && !aspect_default && !aspect_movable)
    {
        // values に「縦横比」という項目は入らない（入るのは拡大率/X/Y/Z）ため、
        // 以前ここにあった aspect_movable 時の retain は常に無意味な処理だった。
        let values = vec![
            ("拡大率".into(), raw_or_default(scale, "100.000")),
            ("X".into(), aspect_axis(aspect, aspect_movable, true)),
            ("Y".into(), aspect_axis(aspect, aspect_movable, false)),
            ("Z".into(), "100.000".into()),
        ];
        let mut resets = Vec::new();
        if scale_selected && !scale_default {
            resets.push(("拡大率".into(), "100.000".into()));
        }
        if aspect_selected && !aspect_default && !aspect_movable {
            resets.push(("縦横比".into(), "0.000".into()));
        }
        groups.push(BasicGroup {
            effect_name: "拡大率".into(),
            values,
            resets,
        });
    }

    // 透明度は拡大率より後に並べる（生成順 = 挿入順。実機テスト B-5 の要望）。
    if let Some(group) = mapped_group(
        items,
        "透明度",
        &[("透明度", "透明度", 0.0, "0.00")],
        selected_items,
    ) {
        groups.push(group);
    }

    ensure!(
        groups.iter().all(|group| !group.values.is_empty()),
        "基本効果の値を計画できません"
    );
    Ok(BasicPlan { groups, skipped })
}

pub fn parse_numeric_value(raw: &str) -> anyhow::Result<f64> {
    raw.trim()
        .parse::<f64>()
        .with_context(|| format!("数値として解釈できません: {raw}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(raw: &str, numeric: f64, animated: bool) -> ItemValue {
        ItemValue {
            raw: raw.into(),
            numeric: Some(numeric),
            animated,
        }
    }

    #[test]
    fn only_non_default_groups_are_planned_and_resets_are_group_scoped() {
        let values = BTreeMap::from([
            ("X".into(), item("12.00", 12.0, false)),
            ("Y".into(), item("0.00", 0.0, false)),
            ("Z".into(), item("0.00", 0.0, false)),
            ("透明度".into(), item("5.00", 5.0, false)),
        ]);
        let plan = plan(&values, true).unwrap();
        assert_eq!(
            plan.groups
                .iter()
                .map(|group| group.effect_name.as_str())
                .collect::<Vec<_>>(),
            ["座標", "透明度"]
        );
        assert_eq!(plan.groups[0].resets, [("X".into(), "0.00".into())]);
    }

    #[test]
    fn animated_aspect_is_left_in_place_while_scale_can_move() {
        let values = BTreeMap::from([
            ("拡大率".into(), item("125.000", 125.0, false)),
            ("縦横比".into(), item("0.0", 0.0, true)),
        ]);
        let plan = plan(&values, true).unwrap();
        let zoom = plan
            .groups
            .iter()
            .find(|group| group.effect_name == "拡大率")
            .unwrap();
        assert!(zoom.resets.iter().all(|(item, _)| item != "縦横比"));
        assert!(
            zoom.values
                .iter()
                .any(|(item, value)| item == "拡大率" && value == "125.000")
        );
    }

    #[test]
    fn missing_basic_s_skips_only_center_values() {
        let values = BTreeMap::from([("中心X".into(), item("10.00", 10.0, false))]);
        let plan = plan(&values, false).unwrap();
        assert!(plan.groups.is_empty());
        assert_eq!(plan.skipped.len(), 1);
    }

    #[test]
    fn selected_trackbar_plans_only_the_selected_item() {
        let values = BTreeMap::from([
            ("X".into(), item("12.00", 12.0, false)),
            ("Y".into(), item("8.00", 8.0, false)),
            ("透明度".into(), item("5.00", 5.0, false)),
        ]);
        let selected = HashSet::from(["X".to_string()]);
        let plan = plan_selected(&values, true, Some(&selected)).unwrap();
        assert_eq!(plan.groups.len(), 1);
        assert_eq!(plan.groups[0].effect_name, "座標");
        assert_eq!(plan.groups[0].values, [("X".into(), "12.00".into())]);
        assert_eq!(plan.groups[0].resets, [("X".into(), "0.00".into())]);
    }

    #[test]
    fn scale_group_is_planned_before_opacity() {
        let values = BTreeMap::from([
            ("X".into(), item("12.00", 12.0, false)),
            ("拡大率".into(), item("125.000", 125.0, false)),
            ("透明度".into(), item("5.00", 5.0, false)),
        ]);
        let plan = plan(&values, true).unwrap();
        assert_eq!(
            plan.groups
                .iter()
                .map(|group| group.effect_name.as_str())
                .collect::<Vec<_>>(),
            ["座標", "拡大率", "透明度"]
        );
    }

    #[test]
    fn animated_aspect_reports_why_it_cannot_be_separated() {
        let values = BTreeMap::from([("縦横比".into(), item("-20.000", -20.0, true))]);
        let plan = plan(&values, true).unwrap();
        assert!(plan.groups.is_empty());
        assert_eq!(
            plan.skipped,
            ["縦横比に移動方法が設定されているため分離できません"]
        );
    }

    #[test]
    fn selected_aspect_does_not_read_or_reset_scale() {
        let values = BTreeMap::from([
            ("拡大率".into(), item("125.000", 125.0, false)),
            ("縦横比".into(), item("-20.000", -20.0, false)),
        ]);
        let selected = HashSet::from(["縦横比".to_string()]);
        let plan = plan_selected(&values, true, Some(&selected)).unwrap();
        let zoom = &plan.groups[0];
        assert_eq!(zoom.effect_name, "拡大率");
        assert_eq!(zoom.resets, [("縦横比".into(), "0.000".into())]);
        assert!(
            zoom.values
                .iter()
                .any(|(name, value)| name == "拡大率" && value == "100.000")
        );
        assert!(
            zoom.values
                .iter()
                .any(|(name, value)| name == "Y" && value == "80.000")
        );
        assert!(!zoom.resets.iter().any(|(name, _)| name == "拡大率"));
    }
}
