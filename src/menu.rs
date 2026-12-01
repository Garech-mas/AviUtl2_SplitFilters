use std::collections::{HashMap, HashSet};

use anyhow::Context as _;

use aviutl2::generic::{EffectFlag, EffectItemType, EffectType, HostAppHandle, ObjectHandle};

use crate::{
    EDIT_HANDLE,
    adapter::aviutl2::AviUtl2Port,
    core::{destination::Destination, model::Anchor, scope::Scope},
    pipeline::{self, Request},
};

const MAIN_MENUS: [(&str, Destination, Scope); 3] = [
    (
        "フィルタ分離\\フィルタ分離",
        Destination::FilterEffect,
        Scope::All,
    ),
    (
        "フィルタ分離\\フィルタ分離（グループ制御）",
        Destination::GroupControl,
        Scope::All,
    ),
    (
        "フィルタ分離\\フィルタ分離（画像合成）",
        Destination::ImageComposite,
        Scope::All,
    ),
];

pub fn register_menus(registry: &mut HostAppHandle) {
    for (name, destination, scope) in MAIN_MENUS {
        let request = Request {
            scope,
            anchor: None,
            destination,
        };
        let object_request = request.clone();
        registry.register_object_menu(&menu_path(name), move || {
            log_execution(execute_request(None, object_request.clone()));
        });
        registry.register_edit_menu(&menu_path(name), move || {
            log_execution(execute_request(None, request.clone()));
        });
    }

    for (name, action) in [
        ("フィルタ分離\\基本効果分離", MenuAction::Basic),
        (
            "フィルタ分離\\上のオブジェクトへフィルタ結合",
            MenuAction::Merge(Scope::All),
        ),
        (
            "フィルタ分離\\上のオブジェクトへ先頭フィルタを結合",
            MenuAction::Merge(Scope::First),
        ),
    ] {
        let object_action = action.clone();
        registry.register_object_menu(&menu_path(name), move || {
            log_execution(execute_action(None, object_action.clone()));
        });
        registry.register_edit_menu(&menu_path(name), move || {
            log_execution(execute_action(None, action.clone()));
        });
    }

    for (destination, destination_name) in [
        (Destination::FilterEffect, "フィルタ分離"),
        (Destination::GroupControl, "フィルタ分離（グループ制御）"),
        (Destination::ImageComposite, "フィルタ分離（画像合成）"),
    ] {
        for (scope, scope_name) in [
            (Scope::Only, "このフィルタのみ分離"),
            (Scope::AtAndAbove, "このフィルタ以上を分離"),
            (Scope::AtAndBelow, "このフィルタ以下を分離"),
        ] {
            let name = format!("{destination_name}\\{scope_name}");
            registry.register_object_item_and_effect_menu(
                &menu_path(&name),
                move |object, effect, index, _item| {
                    log_execution(execute_request(
                        Some(object),
                        Request {
                            scope: scope.clone(),
                            anchor: Some(Anchor {
                                effect_name: effect.to_string(),
                                same_name_index: index,
                            }),
                            destination,
                        },
                    ));
                },
            );
        }
    }

    for (name, scope) in [
        ("フィルタ結合\\このフィルタのみ結合", Scope::Only),
        ("フィルタ結合\\このフィルタ以上を結合", Scope::AtAndAbove),
        ("フィルタ結合\\このフィルタ以下を結合", Scope::AtAndBelow),
    ] {
        registry.register_object_item_and_effect_menu(
            &menu_path(name),
            move |object, effect, index, _item| {
                log_execution(execute_action(
                    Some(object),
                    MenuAction::MergeWithAnchor {
                        scope: scope.clone(),
                        anchor: Anchor {
                            effect_name: effect.to_string(),
                            same_name_index: index,
                        },
                    },
                ));
            },
        );
    }

    registry.register_object_item_and_effect_menu(
        &menu_path("フィルタ分離\\基本効果分離"),
        |object, _effect, _index, _item| {
            log_execution(execute_action(Some(object), MenuAction::Basic));
        },
    );

    registry.register_object_item_menu(
        &menu_path("フィルタ分離\\このトラックバーのみ基本効果分離"),
        |object, effect, index, item| {
            log_execution(execute_action(
                Some(object),
                MenuAction::BasicItem {
                    effect_name: effect.to_string(),
                    same_name_index: index,
                    item: item.to_string(),
                },
            ));
        },
    );
}

fn menu_path(path: &str) -> String {
    path.split('\\')
        .map(aviutl2::config::translate)
        .collect::<Vec<_>>()
        .join("\\")
}

#[derive(Clone)]
enum MenuAction {
    Separate(Request),
    Basic,
    BasicItem {
        effect_name: String,
        same_name_index: usize,
        item: String,
    },
    Merge(Scope),
    MergeWithAnchor {
        scope: Scope,
        anchor: Anchor,
    },
}

struct EffectCatalog {
    effects: Vec<(String, EffectType, EffectFlag)>,
    effect_items: HashMap<String, HashSet<String>>,
}

const BASIC_TRACKBAR_ITEMS: &[&str] = &[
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

fn log_execution(result: anyhow::Result<()>) {
    if let Err(error) = result {
        tracing::error!(
            "{}{error:#}",
            aviutl2::config::translate("フィルタ分離の処理に失敗しました: ")
        );
    }
}

fn execute_request(single_object: Option<ObjectHandle>, request: Request) -> anyhow::Result<()> {
    execute_action(single_object, MenuAction::Separate(request))
}

fn execute_action(single_object: Option<ObjectHandle>, action: MenuAction) -> anyhow::Result<()> {
    let needs_basic_catalog = matches!(&action, MenuAction::Basic | MenuAction::BasicItem { .. });
    let EffectCatalog {
        effects,
        effect_items,
    } = effect_catalog(needs_basic_catalog)?;
    let trackbar_effect_type = match &action {
        MenuAction::BasicItem { effect_name, .. } => effects
            .iter()
            .find_map(|(name, effect_type, _)| (name == effect_name).then_some(*effect_type)),
        _ => None,
    };
    EDIT_HANDLE.call_edit_section(|edit| {
        let mut objects = if let Some(object) = single_object {
            vec![object]
        } else {
            let selected = edit.get_selected_objects()?;
            if selected.is_empty() {
                edit.get_focused_object()?.into_iter().collect()
            } else {
                selected
            }
        };
        if objects.is_empty() {
            // 対象がないのは異常ではないので、エラーではなく情報ログで正常終了する。
            tracing::info!(
                "{}",
                aviutl2::config::translate("対象のオブジェクトがありません")
            );
            return Ok(());
        }

        let port = AviUtl2Port::new(
            edit,
            effects.iter().map(|(name, _, _)| name.clone()),
            effect_items,
        );
        pipeline::order_objects(&port, &mut objects)?;
        let summary = match action {
            MenuAction::Separate(request) => pipeline::execute(&port, &objects, &request),
            MenuAction::Basic => pipeline::execute_basic(&port, &objects),
            MenuAction::BasicItem {
                effect_name,
                same_name_index,
                item,
            } => {
                let [object] = objects.as_slice() else {
                    anyhow::bail!(
                        "{}",
                        aviutl2::config::translate("トラックバー単位の処理対象を特定できません")
                    );
                };
                let effect_type = trackbar_effect_type.ok_or_else(|| {
                    anyhow::anyhow!("右クリックしたエフェクト種別を特定できません")
                })?;
                let selected_items = resolve_trackbar_items(
                    edit,
                    *object,
                    effect_type,
                    &effect_name,
                    same_name_index,
                    &item,
                )?;
                pipeline::execute_basic_selected(&port, &objects, Some(&selected_items))
            }
            MenuAction::Merge(scope) => pipeline::execute_merge(
                &port,
                &objects,
                &Request {
                    scope,
                    anchor: None,
                    destination: Destination::FilterEffect,
                },
            ),
            MenuAction::MergeWithAnchor { scope, anchor } => pipeline::execute_merge(
                &port,
                &objects,
                &Request {
                    scope,
                    anchor: Some(anchor),
                    destination: Destination::FilterEffect,
                },
            ),
        };
        if summary.skipped > 0 || summary.failed > 0 {
            crate::report::warning_beep();
        }
        if let Some(reason) = summary.critical {
            anyhow::bail!("{}", aviutl2::config::translate(&reason));
        }
        if summary.failed > 0 {
            anyhow::bail!(
                "{}",
                aviutl2::config::translate("{} 件の操作に失敗しました").replacen(
                    "{}",
                    &summary.failed.to_string(),
                    1
                )
            );
        }
        Ok(())
    })?
}

fn resolve_trackbar_items(
    edit: &aviutl2::generic::EditSection,
    object: ObjectHandle,
    effect_type: EffectType,
    effect_name: &str,
    same_name_index: usize,
    item: &str,
) -> anyhow::Result<HashSet<String>> {
    anyhow::ensure!(
        matches!(effect_type, EffectType::Output | EffectType::Control),
        "標準描画またはグループ制御の基本効果トラックバーから実行してください"
    );
    let item_definitions = EDIT_HANDLE
        .get_effect_items(effect_name)
        .with_context(|| "エイリアスの設定項目を取得できません".to_string())?;
    let definition = item_definitions
        .iter()
        .find(|definition| definition.name == item)
        .ok_or_else(|| anyhow::anyhow!("右クリックした項目がエイリアスにありません: {item}"))?;
    anyhow::ensure!(
        matches!(
            definition.item_type,
            EffectItemType::Number | EffectItemType::NumberGroup
        ),
        "右クリックした項目はトラックバーではありません: {item}"
    );

    let alias_group = EDIT_HANDLE
        .get_effect_item_group_names(effect_name, item)
        .with_context(|| "エイリアスのグループ定義を取得できません".to_string())?;
    let track_info = edit
        .get_object_track_info(object, effect_name, same_name_index, item)
        .with_context(|| "トラックバー情報を取得できません".to_string())?;
    let selected_items = if let Some(alias_names) = alias_group {
        anyhow::ensure!(!alias_names.is_empty(), "エイリアスのグループ定義が空です");
        let Some(group_name) = track_info.group_name.as_deref() else {
            return Ok(HashSet::from([item.to_string()]));
        };
        let names = edit
            .get_object_track_group_names(object, effect_name, same_name_index, group_name)
            .with_context(|| "トラックバーグループを取得できません".to_string())?;
        let alias_set = alias_names.iter().collect::<HashSet<_>>();
        let object_set = names.iter().collect::<HashSet<_>>();
        anyhow::ensure!(
            !names.is_empty()
                && names.len() == track_info.group_num
                && track_info.group_index < names.len()
                && names.iter().any(|name| name == item),
            "トラックバーグループを一意に特定できません"
        );
        anyhow::ensure!(
            alias_set.len() == alias_names.len()
                && object_set.len() == names.len()
                && alias_set == object_set,
            "エイリアスとSDKのトラックバーグループが一致しません"
        );
        names.into_iter().collect::<HashSet<_>>()
    } else {
        anyhow::ensure!(
            track_info.group_num == 1 && track_info.group_name.is_none(),
            "トラックバーの所属グループを特定できません"
        );
        HashSet::from([item.to_string()])
    };

    anyhow::ensure!(
        selected_items
            .iter()
            .all(|selected_item| BASIC_TRACKBAR_ITEMS.contains(&selected_item.as_str())),
        "トラックバーグループに基本効果分離の対象外項目が含まれています"
    );
    Ok(selected_items)
}

fn effect_catalog(include_basic_items: bool) -> anyhow::Result<EffectCatalog> {
    let effects = EDIT_HANDLE
        .get_effects()
        .into_iter()
        .map(|effect| (effect.name, effect.effect_type, effect.flag))
        .collect::<Vec<_>>();

    // エフェクト種別の判定には常に一覧が必要。設定項目の取得だけを必要時に限定する。
    if !include_basic_items {
        return Ok(EffectCatalog {
            effects,
            effect_items: HashMap::new(),
        });
    }

    let mut effect_items = HashMap::new();
    for (name, effect_type, _) in &effects {
        let is_basic_source = matches!(effect_type, EffectType::Output | EffectType::Control);
        let is_basic_target = matches!(
            name.as_str(),
            "座標" | "回転中心@Basic_S" | "回転" | "拡大率" | "透明度"
        );
        if !is_basic_source && !is_basic_target {
            continue;
        }
        let items = EDIT_HANDLE
            .get_effect_items(name)
            .with_context(|| format!("{name}の設定項目を取得できません"))?
            .into_iter()
            .map(|item| item.name)
            .collect();
        effect_items.insert(name.to_string(), items);
    }
    Ok(EffectCatalog {
        effects,
        effect_items,
    })
}
