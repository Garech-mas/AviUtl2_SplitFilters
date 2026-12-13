use std::{
    collections::{HashMap, HashSet},
    sync::OnceLock,
};

use aviutl2::generic::{EffectItemType, EffectType, HostAppHandle, ObjectHandle};

use crate::{
    EDIT_HANDLE,
    editor::Editor,
    core::{
        basic::BASIC_TRACKBAR_ITEMS, destination::Destination, model::Anchor, scope::Scope,
    },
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

/// メニューを登録する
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
            MenuAction::Merge {
                scope: Scope::All,
                anchor: None,
            },
        ),
        (
            "フィルタ分離\\上のオブジェクトへ先頭フィルタを結合",
            MenuAction::Merge {
                scope: Scope::First,
                anchor: None,
            },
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
                    MenuAction::Merge {
                        scope: scope.clone(),
                        anchor: Some(Anchor {
                            effect_name: effect.to_string(),
                            same_name_index: index,
                        }),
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

/// メニュー項目の各階層を翻訳して結合する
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
    Merge {
        scope: Scope,
        anchor: Option<Anchor>,
    },
}

struct EffectCatalog {
    effects: HashMap<String, EffectType>,
    effect_items: HashMap<String, HashMap<String, EffectItemType>>,
}

static EFFECT_CATALOG: OnceLock<EffectCatalog> = OnceLock::new();

/// メニュー処理の失敗をログへ記録する
fn log_execution(result: anyhow::Result<()>) {
    if let Err(error) = result {
        tracing::debug!("メニュー処理に失敗: {error:#}");
        // 想定外エラーの詳細は出さず、失敗したことだけを伝える
        tracing::error!(
            "{}",
            aviutl2::config::translate(crate::report::FAILURE_MESSAGE)
        );
    }
}

/// 指定リクエストで分離処理を実行する
fn execute_request(single_object: Option<ObjectHandle>, request: Request) -> anyhow::Result<()> {
    execute_action(single_object, MenuAction::Separate(request))
}

/// 指定アクションを対象オブジェクトに対して実行する
fn execute_action(single_object: Option<ObjectHandle>, action: MenuAction) -> anyhow::Result<()> {
    let catalog = effect_catalog()?;
    let trackbar_effect_type = match &action {
        MenuAction::BasicItem { effect_name, .. } => catalog.effects.get(effect_name).copied(),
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
            // 対象がない場合は情報ログを出して正常終了する
            tracing::info!(
                "{}",
                aviutl2::config::translate("対象のオブジェクトがありません。")
            );
            return Ok(());
        }

        let editor = Editor::new(edit, &catalog.effects, &catalog.effect_items);
        pipeline::order_objects(&editor, &mut objects)?;
        let summary = match action {
            MenuAction::Separate(request) => pipeline::execute(&editor, &objects, &request),
            MenuAction::Basic => pipeline::execute_basic(&editor, &objects),
            MenuAction::BasicItem {
                effect_name,
                same_name_index,
                item,
            } => {
                let [object] = objects.as_slice() else {
                    anyhow::bail!("トラックバーの選択には1つのオブジェクトが必要です");
                };
                let effect_type = trackbar_effect_type
                    .ok_or_else(|| anyhow::anyhow!("エフェクト種別を取得できません"))?;
                let resolved_items = resolve_trackbar_items(
                    edit,
                    &catalog.effect_items,
                    *object,
                    effect_type,
                    &effect_name,
                    same_name_index,
                    &item,
                )?;
                // 想定外のトラックバーは空の選択としてスキップ経路に委ねる
                let selected_items = resolved_items.unwrap_or_default();
                pipeline::execute_basic_selected(&editor, &objects, Some(&selected_items))
            }
            MenuAction::Merge { scope, anchor } => pipeline::execute_merge(
                &editor,
                &objects,
                &Request {
                    scope,
                    anchor,
                    destination: Destination::FilterEffect,
                },
            ),
        };
        if summary.skipped > 0 || summary.failed > 0 {
            crate::report::warning_beep();
        }
        // サマリは log_summary が出力済みのため正常終了として返す
        Ok(())
    })?
}

/// 選択トラックバーから分離対象の基本効果項目を解決する
fn resolve_trackbar_items(
    edit: &aviutl2::generic::EditSection,
    effect_items: &HashMap<String, HashMap<String, EffectItemType>>,
    object: ObjectHandle,
    effect_type: EffectType,
    effect_name: &str,
    same_name_index: usize,
    item: &str,
) -> anyhow::Result<Option<HashSet<String>>> {
    if !matches!(effect_type, EffectType::Output | EffectType::Control) {
        return Ok(None);
    }
    let Some(definition) = effect_items
        .get(effect_name)
        .and_then(|items| items.get(item))
    else {
        return Ok(None);
    };
    if !matches!(
        definition,
        EffectItemType::Number | EffectItemType::NumberGroup
    ) {
        return Ok(None);
    }

    let track_info = edit.get_object_track_info(object, effect_name, same_name_index, item)?;
    let selected_items: HashSet<String> =
        if let Some(group_name) = track_info.group_name.as_deref() {
            edit.get_object_track_group_names(object, effect_name, same_name_index, group_name)?
                .into_iter()
                .collect()
        } else {
            HashSet::from([item.to_string()])
        };

    if !selected_items
        .iter()
        .all(|selected_item| BASIC_TRACKBAR_ITEMS.contains(&selected_item.as_str()))
    {
        return Ok(None);
    }
    Ok(Some(selected_items))
}

/// エフェクト一覧キャッシュを初期化する
pub fn initialize_effect_catalog() {
    // 取得に成功した場合だけキャッシュし、失敗時は再取得できるようにする
    if EFFECT_CATALOG.get().is_none()
        && let Err(error) = effect_catalog()
    {
        tracing::debug!("エフェクト一覧を取得できません: {error:#}");
    }
}

/// エフェクト一覧を取得し、未設定なら読み込む
fn effect_catalog() -> anyhow::Result<&'static EffectCatalog> {
    if let Some(catalog) = EFFECT_CATALOG.get() {
        return Ok(catalog);
    }
    // 未初期化の場合はその場で取得する
    let catalog = load_effect_catalog()?;
    let _ = EFFECT_CATALOG.set(catalog);
    EFFECT_CATALOG
        .get()
        .ok_or_else(|| anyhow::anyhow!("エフェクト一覧を初期化できませんでした"))
}

/// エフェクトと必要な項目をホストから読み込む
fn load_effect_catalog() -> anyhow::Result<EffectCatalog> {
    let effects = EDIT_HANDLE
        .get_effects()
        .into_iter()
        .map(|effect| (effect.name, effect.effect_type))
        .collect::<HashMap<_, _>>();

    let mut effect_items = HashMap::new();
    for (name, effect_type) in &effects {
        let is_basic_source = matches!(effect_type, EffectType::Output | EffectType::Control);
        let is_basic_target = matches!(
            name.as_str(),
            "座標" | "回転中心@Basic_S" | "回転" | "拡大率" | "透明度"
        );
        if !is_basic_source && !is_basic_target {
            continue;
        }
        let items = EDIT_HANDLE
            .get_effect_items(name)?
            .into_iter()
            .map(|item| (item.name, item.item_type))
            .collect::<HashMap<_, _>>();
        effect_items.insert(name.to_string(), items);
    }
    Ok(EffectCatalog {
        effects,
        effect_items,
    })
}
