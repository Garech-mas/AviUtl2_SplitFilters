use std::collections::{BTreeMap, HashSet};

pub struct ItemValue {
    pub raw: String,
    pub numeric: Option<f64>,
    pub animated: bool,
}

pub struct BasicGroup {
    pub effect_name: String,
    pub values: Vec<(String, String)>,
    pub resets: Vec<(String, String)>,
    pub group_item: Option<(String, String)>,   // 移管先グループキー、移管後グループキー
}

pub struct BasicPlan {
    pub groups: Vec<BasicGroup>,
    pub skipped: Vec<super::model::Notice>,
}

/// 基本効果分離の移送元トラックバー項目（下のマッピング表と対応させる）
pub const BASIC_TRACKBAR_ITEMS: &[&str] = &[
    "X",
    "Y",
    "Z",
    "中心X",
    "中心Y",
    "中心Z",
    "X軸回転",
    "Y軸回転",
    "Z軸回転",
    "拡大率",
    "縦横比",
    "透明度",
];

fn value<'a>(items: &'a BTreeMap<String, ItemValue>, name: &str) -> Option<&'a ItemValue> {
    items.get(name)
}

fn default_or_missing(item: Option<&ItemValue>, default: f64) -> bool {
    item.is_none_or(|item| !item.animated && item.numeric == Some(default))
}

/// 項目の値を返し、未設定なら既定値を使う
fn raw_or_default(item: Option<&ItemValue>, default: &str) -> String {
    item.map_or_else(|| default.to_string(), |item| item.raw.clone())
}

/// 縦横比から X / Y 方向の拡大率を求める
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

/// 基本効果フィルタをひとつ作る
fn mapped_group(
    items: &BTreeMap<String, ItemValue>,
    effect_name: &str,
    mappings: &[(&str, &str, f64, &str)],
    selected_items: Option<&HashSet<String>>,
    group_link: Option<(&str, &str)>,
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
    // グループ項目を移管する
    let group_item = group_link.and_then(|(source, target)| {
        value(items, source).map(|item| (target.to_string(), item.raw.clone()))
    });
    Some(BasicGroup {
        effect_name: effect_name.to_string(),
        values,
        resets,
        group_item,
    })
}

/// 選択項目から基本効果分離を行う
pub fn plan_selected(
    items: &BTreeMap<String, ItemValue>,
    has_basic_s: bool,
    selected_items: Option<&HashSet<String>>,
) -> anyhow::Result<BasicPlan> {
    let mut groups = Vec::new();
    let mut skipped = Vec::new();
    for (effect_name, mappings, group_link) in [
        (
            "座標",
            &[
                ("X", "X", 0.0, "0.00"),
                ("Y", "Y", 0.0, "0.00"),
                ("Z", "Z", 0.0, "0.00"),
            ][..],
            Some(("Group", "Group")),
        ),
        (
            "回転中心@Basic_S",
            &[
                ("中心X", "X", 0.0, "0.00"),
                ("中心Y", "Y", 0.0, "0.00"),
                ("中心Z", "Z", 0.0, "0.00"),
            ][..],
            Some(("Group3", "pos")),
        ),
        (
            "回転",
            &[
                ("X軸回転", "X", 0.0, "0.00"),
                ("Y軸回転", "Y", 0.0, "0.00"),
                ("Z軸回転", "Z", 0.0, "0.00"),
            ][..],
            None,
        ),
    ] {
        if effect_name == "回転中心@Basic_S" && !has_basic_s {
            if ["中心X", "中心Y", "中心Z"].iter().any(|item| {
                selected_items.is_none_or(|selected| selected.contains(*item))
                    && !default_or_missing(value(items, item), 0.0)
            }) {
                // Basic_S未導入の場合はスキップ
                skipped.push(super::model::Notice::BasicSNotInstalled);
            }
            continue;
        }
        if let Some(group) = mapped_group(items, effect_name, mappings, selected_items, group_link)
        {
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
        // 移動方法つきの縦横比はスキップ
        skipped.push(super::model::Notice::AspectRatioAnimated);
    }
    if (scale_selected && !scale_default) || (aspect_selected && !aspect_default && !aspect_movable)
    {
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
            group_item: None,
        });
    }

    if let Some(group) = mapped_group(
        items,
        "透明度",
        &[("透明度", "透明度", 0.0, "0.00")],
        selected_items,
        None,
    ) {
        groups.push(group);
    }

    Ok(BasicPlan { groups, skipped })
}
