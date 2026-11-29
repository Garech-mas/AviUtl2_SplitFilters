use std::collections::HashSet;

use thiserror::Error;

use crate::{
    adapter::port::EditorPort,
    core::{
        alias,
        destination::{self, Destination, Placement},
        model::{Anchor, ObjectSnapshot, Purpose},
        placement::FrameRange,
        scope::{self, Scope},
    },
};

#[derive(Debug, Clone)]
pub struct Request {
    pub scope: Scope,
    pub anchor: Option<Anchor>,
    pub destination: Destination,
}

#[derive(Debug, Default)]
pub struct Summary {
    pub succeeded: usize,
    pub skipped: usize,
    pub failed: usize,
    pub warnings: usize,
    pub critical: Option<String>,
}

#[derive(Debug, Error)]
enum ProcessError {
    #[error("{0}")]
    Skipped(String),
    #[error("{0}")]
    Failed(String),
    #[error("{0}")]
    Critical(String),
}

pub fn execute<P: EditorPort>(port: &P, objects: &[P::Object], request: &Request) -> Summary {
    let mut summary = Summary::default();
    for &object in objects {
        match process_one(port, object, request) {
            Ok(()) => summary.succeeded += 1,
            Err(ProcessError::Skipped(reason)) => {
                summary.skipped += 1;
                tracing::warn!(
                    "{}",
                    crate::report::translate_format(
                        "フィルタ分離をスキップしました: {}",
                        &[aviutl2::config::translate(&reason)],
                    )
                );
            }
            Err(ProcessError::Failed(reason)) => {
                summary.failed += 1;
                tracing::error!(
                    "{}",
                    crate::report::translate_format(
                        "フィルタ分離に失敗しました: {}",
                        &[aviutl2::config::translate(&reason)],
                    )
                );
            }
            Err(ProcessError::Critical(reason)) => {
                summary.failed += 1;
                summary.critical = Some(reason);
                break;
            }
        }
    }
    crate::report::log_summary(&summary);
    summary
}

fn process_one<P: EditorPort>(
    port: &P,
    object: P::Object,
    request: &Request,
) -> Result<(), ProcessError> {
    let snapshot = port
        .inspect(object)
        .map_err(|error| ProcessError::Skipped(format!("{error:#}")))?;
    let selection = scope::resolve(
        &snapshot,
        &request.scope,
        request.anchor.as_ref(),
        Purpose::Separate,
    )
    .map_err(|error| ProcessError::Skipped(format!("{error:#}")))?;
    if request.destination != Destination::ImageComposite
        && let Some((video_selection, audio_selection)) =
            partition_media_selection(&snapshot, &selection)
    {
        let audio_indices = audio_selection
            .0
            .iter()
            .map(|&index| {
                index
                    - video_selection
                        .0
                        .iter()
                        .filter(|&&video_index| video_index < index)
                        .count()
            })
            .collect();
        process_one_with_selection(port, object, request, video_selection)?;
        return process_one_with_selection(
            port,
            object,
            request,
            crate::core::model::Selection(audio_indices),
        )
        .map_err(|error| {
            ProcessError::Critical(format!(
                "映像フィルタを分離しましたが、音声フィルタの分離に失敗しました。Undoで今回の操作を戻してください。原因: {error}"
            ))
        });
    }

    process_one_with_selection(port, object, request, selection)
}

fn partition_media_selection(
    snapshot: &ObjectSnapshot,
    selection: &crate::core::model::Selection,
) -> Option<(crate::core::model::Selection, crate::core::model::Selection)> {
    let mut video = Vec::new();
    let mut audio = Vec::new();
    for &index in &selection.0 {
        let effect = snapshot.effects.get(index)?;
        match (effect.supports_video, effect.supports_audio) {
            (true, false) => video.push(index),
            (false, true) => audio.push(index),
            _ => return None,
        }
    }
    (!video.is_empty() && !audio.is_empty()).then_some((
        crate::core::model::Selection(video),
        crate::core::model::Selection(audio),
    ))
}

fn process_one_with_selection<P: EditorPort>(
    port: &P,
    object: P::Object,
    request: &Request,
    selection: crate::core::model::Selection,
) -> Result<(), ProcessError> {
    let snapshot = port
        .inspect(object)
        .map_err(|error| ProcessError::Skipped(format!("{error:#}")))?;
    let split = alias::plan_split(&snapshot, &selection)
        .map_err(|error| ProcessError::Skipped(format!("{error:#}")))?;
    let selected_entries = selection
        .0
        .iter()
        .map(|&index| {
            snapshot
                .effects
                .get(index)
                .cloned()
                .ok_or_else(|| ProcessError::Skipped("エフェクト位置が不正です".into()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if !selection_is_suffix(&selection.0, snapshot.effects.len()) {
        tracing::info!(
            "{}",
            aviutl2::config::translate("選択フィルタの分離により適用順が変わる可能性があります")
        );
    }
    destination::validate_media_support(request.destination, &selected_entries, &snapshot)
        .map_err(|error| ProcessError::Skipped(format!("{error:#}")))?;
    let target_alias =
        destination::split_alias(request.destination, &snapshot, &split.selected_sections)
            .map_err(|error| ProcessError::Skipped(format!("{error:#}")))?;
    let (fixed_names, fixed_count): (Vec<String>, usize) = match request.destination {
        Destination::FilterEffect => (Vec::new(), 0),
        Destination::GroupControl => (vec!["グループ制御".into()], 1),
        Destination::ImageComposite => {
            (vec!["画像合成(オブジェクト)".into(), "標準描画".into()], 2)
        }
    };
    let mut created_names = fixed_names;
    created_names.extend(split.selected_names.iter().cloned());
    let audio_group_alias = if request.destination == Destination::GroupControl {
        Some(
            destination::group_control_audio_alias(&snapshot, &split.selected_sections)
                .map_err(|error| ProcessError::Skipped(format!("{error:#}")))?,
        )
    } else {
        None
    };
    let range = destination::valid_frame_range(&snapshot)
        .map_err(|error| ProcessError::Skipped(format!("{error:#}")))?;
    let length = snapshot
        .end
        .checked_sub(snapshot.start)
        .and_then(|length| length.checked_add(1))
        .ok_or_else(|| ProcessError::Skipped("オブジェクトのフレーム範囲が不正です".into()))?;
    let effect_handles = port
        .effect_handles(object)
        .map_err(|error| ProcessError::Skipped(format!("{error:#}")))?;
    let selected_effects = selection
        .0
        .iter()
        .map(|&index| {
            effect_handles
                .get(index)
                .copied()
                .ok_or_else(|| ProcessError::Skipped("エフェクト位置が不正です".into()))
        })
        .collect::<Result<Vec<_>, _>>()?;

    let destination_spec = destination::spec(request.destination);
    let (target_layer, move_source_down) = match destination_spec.placement {
        Placement::NearestBelow => {
            let start_layer = snapshot
                .layer
                .checked_add(1)
                .ok_or_else(|| ProcessError::Skipped("レイヤー番号が上限です".into()))?;
            let target = port
                .find_free_layer(start_layer, range)
                .map_err(|error| ProcessError::Skipped(format!("{error:#}")))?
                .ok_or_else(|| {
                    ProcessError::Skipped("分離先として使用できるレイヤーがありません".into())
                })?;
            (target, false)
        }
        Placement::DirectlyAbove => {
            let above = snapshot.layer.checked_sub(1);
            if let Some(above) = above
                && port
                    .is_layer_free(above, range, Some(object))
                    .map_err(|error| ProcessError::Skipped(format!("{error:#}")))?
            {
                (above, false)
            } else {
                let below = snapshot
                    .layer
                    .checked_add(1)
                    .ok_or_else(|| ProcessError::Skipped("レイヤー番号が上限です".into()))?;
                if port
                    .is_layer_free(below, range, Some(object))
                    .map_err(|error| ProcessError::Skipped(format!("{error:#}")))?
                {
                    (snapshot.layer, true)
                } else {
                    return Err(ProcessError::Skipped(
                        "直上と直下の両方に空きがありません".into(),
                    ));
                }
            }
        }
    };

    let mut unlocked_layers = Vec::new();
    let layers_to_unlock = if move_source_down {
        vec![snapshot.layer, snapshot.layer + 1]
    } else {
        vec![target_layer]
    };
    for layer in layers_to_unlock {
        let locked = match port.get_layer_lock(layer) {
            Ok(locked) => locked,
            Err(error) => {
                return Err(recover_layer_unlock_failure(
                    port,
                    &unlocked_layers,
                    format!("レイヤーロックを確認できません: {error:#}"),
                ));
            }
        };
        if locked {
            if let Err(error) = port.set_layer_lock(layer, false) {
                return Err(recover_layer_unlock_failure(
                    port,
                    &unlocked_layers,
                    format!("レイヤーロックを解除できません: {error:#}"),
                ));
            }
            unlocked_layers.push((layer, true));
        }
    }

    if move_source_down
        && let Err(error) = port.move_object(object, snapshot.layer + 1, snapshot.start)
    {
        return Err(recover_layer_unlock_failure(
            port,
            &unlocked_layers,
            format!("元オブジェクトを移動できません: {error:#}"),
        ));
    }

    let created = match port.create_from_alias(&target_alias, target_layer, snapshot.start, length)
    {
        Ok(created) => created,
        Err(first_error) => {
            if let Some(audio_alias) = &audio_group_alias {
                match port.create_from_alias(audio_alias, target_layer, snapshot.start, length) {
                    Ok(created) => {
                        created_names[0] = "グループ制御(音声)".into();
                        tracing::info!(
                            "{}",
                            aviutl2::config::translate("グループ制御(音声)で分離先を作成しました")
                        );
                        created
                    }
                    Err(audio_error) => {
                        return Err(recover_destination_creation_failure(
                            port,
                            object,
                            snapshot.layer,
                            snapshot.start,
                            move_source_down,
                            &unlocked_layers,
                            format!(
                                "通常のグループ制御と音声グループ制御の作成に失敗しました: {first_error:#}; {audio_error:#}"
                            ),
                        ));
                    }
                }
            } else {
                return Err(recover_destination_creation_failure(
                    port,
                    object,
                    snapshot.layer,
                    snapshot.start,
                    move_source_down,
                    &unlocked_layers,
                    format!("{first_error:#}"),
                ));
            }
        }
    };
    if let Err(error) = port.validate_created(created, &created_names) {
        let restore_error = restore_locks(port, &unlocked_layers).err();
        return Err(ProcessError::Critical(match restore_error {
            Some(restore_error) => format!(
                "分離先の検証とレイヤーロック復元に失敗しました。元のフィルタは残しています。Undoしてください。検証: {error:#}; ロック復元: {restore_error:#}"
            ),
            None => format!(
                "分離先の作成後に検証できません。元のフィルタは残しています。Undoで今回の操作を戻してください。原因: {error:#}"
            ),
        }));
    }
    if let Err(error) = port.set_object_name(created, None) {
        let restore_error = restore_locks(port, &unlocked_layers).err();
        return Err(ProcessError::Critical(format!(
            "分離先の名前を初期化できません。Undoで今回の操作を戻してください。原因: {error:#}{}",
            restore_error.map_or_else(String::new, |error| format!("; ロック復元: {error:#}"))
        )));
    }
    let created_effects = match port.effect_handles(created) {
        Ok(effects) => effects,
        Err(error) => {
            let restore_error = restore_locks(port, &unlocked_layers).err();
            return Err(ProcessError::Critical(format!(
                "分離先のエフェクトを取得できません。Undoしてください: {error:#}{}",
                restore_error.map_or_else(String::new, |error| format!("; ロック復元: {error:#}"))
            )));
        }
    };
    if created_effects.len() != created_names.len() {
        let restore_error = restore_locks(port, &unlocked_layers).err();
        return Err(ProcessError::Critical(format!(
            "分離先のエフェクト数が一致しません。Undoで今回の操作を戻してください{}",
            restore_error.map_or_else(String::new, |error| format!("; ロック復元: {error:#}"))
        )));
    }
    for (effect, entry) in created_effects[fixed_count..].iter().zip(&selected_entries) {
        if let Err(error) = port.set_effect_state(*effect, entry.enabled, entry.locked) {
            let restore_error = restore_locks(port, &unlocked_layers).err();
            return Err(ProcessError::Critical(format!(
                "分離先の有効・ロック状態を復元できません。Undoで今回の操作を戻してください。原因: {error:#}{}",
                restore_error.map_or_else(String::new, |error| format!("; ロック復元: {error:#}"))
            )));
        }
    }

    let source_layer = if move_source_down {
        snapshot.layer + 1
    } else {
        snapshot.layer
    };
    if !unlocked_layers
        .iter()
        .any(|(layer, _)| *layer == source_layer)
    {
        let source_layer_locked = match port.get_layer_lock(source_layer) {
            Ok(locked) => locked,
            Err(error) => {
                let restore_error = restore_locks(port, &unlocked_layers).err();
                return Err(ProcessError::Critical(format!(
                    "元オブジェクトのレイヤーロックを確認できません。Undoしてください: {error:#}{}",
                    restore_error
                        .map_or_else(String::new, |error| format!("; ロック復元: {error:#}"))
                )));
            }
        };
        if source_layer_locked {
            if let Err(error) = port.set_layer_lock(source_layer, false) {
                let restore_error = restore_locks(port, &unlocked_layers).err();
                return Err(ProcessError::Critical(format!(
                    "元オブジェクトのレイヤーロックを解除できません。Undoしてください: {error:#}{}",
                    restore_error
                        .map_or_else(String::new, |error| format!("; ロック復元: {error:#}"))
                )));
            }
            unlocked_layers.push((source_layer, true));
        }
    }

    for effect in selected_effects.into_iter().rev() {
        if let Err(error) = port.set_effect_state(effect, false, false) {
            let restore_error = restore_locks(port, &unlocked_layers).err();
            return Err(ProcessError::Critical(format!(
                "元オブジェクトのロックを解除できません。Undoで今回の操作を戻してください。原因: {error:#}{}",
                restore_error.map_or_else(String::new, |error| format!("; ロック復元: {error:#}"))
            )));
        }
        if let Err(error) = port.delete_effect(object, effect) {
            let restore_error = restore_locks(port, &unlocked_layers).err();
            return Err(ProcessError::Critical(format!(
                "分離先を作成しましたが、元オブジェクトのフィルタ削除に失敗しました。Undoで今回の操作を戻してください。原因: {error:#}{}",
                restore_error.map_or_else(String::new, |error| format!("; ロック復元: {error:#}"))
            )));
        }
    }
    restore_locks(port, &unlocked_layers)
        .map_err(|error| ProcessError::Critical(format!("{error:#}")))?;
    port.focus(created).map_err(|error| {
        ProcessError::Critical(format!(
            "分離後のフォーカス設定に失敗しました。Undoで今回の操作を戻してください。原因: {error:#}"
        ))
    })?;

    tracing::info!(
        "{}",
        crate::report::translate_format(
            "{} 個のフィルタをレイヤー {} に分離しました",
            &[
                selection.0.len().to_string(),
                (target_layer + 1).to_string(),
            ],
        )
    );
    Ok(())
}

fn restore_locks<P: EditorPort>(port: &P, layers: &[(usize, bool)]) -> anyhow::Result<()> {
    for &(layer, was_locked) in layers.iter().rev() {
        port.set_layer_lock(layer, was_locked)?;
    }
    Ok(())
}

fn recover_layer_unlock_failure<P: EditorPort>(
    port: &P,
    unlocked_layers: &[(usize, bool)],
    reason: String,
) -> ProcessError {
    match restore_locks(port, unlocked_layers) {
        Ok(()) => ProcessError::Failed(reason),
        Err(error) => ProcessError::Critical(format!(
            "{reason}; レイヤーロックを復元できません。Undoしてください: {error:#}"
        )),
    }
}

fn selection_is_suffix(selection: &[usize], effect_count: usize) -> bool {
    selection.last() == effect_count.checked_sub(1).as_ref()
        && selection
            .windows(2)
            .all(|pair| pair[1] == pair[0].saturating_add(1))
}

fn recover_destination_creation_failure<P: EditorPort>(
    port: &P,
    object: P::Object,
    original_layer: usize,
    original_start: usize,
    move_source_down: bool,
    unlocked_layers: &[(usize, bool)],
    creation_error: String,
) -> ProcessError {
    if move_source_down && let Err(error) = port.move_object(object, original_layer, original_start)
    {
        return ProcessError::Critical(format!(
            "出力先作成失敗後に元オブジェクトを戻せません。Undoしてください。作成エラー: {creation_error}; 復元エラー: {error:#}"
        ));
    }
    if let Err(error) = restore_locks(port, unlocked_layers) {
        return ProcessError::Critical(format!(
            "出力先作成失敗後にレイヤーロックを復元できません。Undoしてください。作成エラー: {creation_error}; 復元エラー: {error:#}"
        ));
    }
    ProcessError::Failed(creation_error)
}

pub fn execute_basic<P: EditorPort>(port: &P, objects: &[P::Object]) -> Summary {
    execute_basic_selected(port, objects, None)
}

pub fn execute_basic_selected<P: EditorPort>(
    port: &P,
    objects: &[P::Object],
    selected_items: Option<&HashSet<String>>,
) -> Summary {
    let mut summary = Summary::default();
    for &object in objects {
        match process_basic(port, object, selected_items) {
            Ok((warnings, group_failures, changed)) => {
                if changed {
                    summary.succeeded += 1;
                }
                summary.warnings += warnings;
                summary.failed += group_failures;
            }
            Err(ProcessError::Skipped(reason)) => {
                summary.skipped += 1;
                tracing::warn!(
                    "{}",
                    crate::report::translate_format(
                        "基本効果分離をスキップしました: {}",
                        &[aviutl2::config::translate(&reason)],
                    )
                );
            }
            Err(ProcessError::Failed(reason)) => {
                summary.failed += 1;
                tracing::error!(
                    "{}",
                    crate::report::translate_format(
                        "基本効果分離に失敗しました: {}",
                        &[aviutl2::config::translate(&reason)],
                    )
                );
            }
            Err(ProcessError::Critical(reason)) => {
                summary.failed += 1;
                summary.critical = Some(reason);
                break;
            }
        }
    }
    crate::report::log_summary(&summary);
    summary
}

fn process_basic<P: EditorPort>(
    port: &P,
    object: P::Object,
    selected_items: Option<&HashSet<String>>,
) -> Result<(usize, usize, bool), ProcessError> {
    let snapshot = port
        .inspect(object)
        .map_err(|error| ProcessError::Skipped(format!("{error:#}")))?;
    let output_index = snapshot
        .effects
        .iter()
        .position(|effect| effect.kind == crate::core::model::EffectKind::Output)
        .or_else(|| {
            snapshot
                .effects
                .iter()
                .position(|effect| effect.kind == crate::core::model::EffectKind::Control)
        });
    let Some(output_index) = output_index else {
        return Err(ProcessError::Skipped(
            "基本効果の分離元となる標準描画またはグループ制御がありません".into(),
        ));
    };
    let source_effect_name = snapshot.effects[output_index].name.as_str();
    let effects = port
        .effect_handles(object)
        .map_err(|error| ProcessError::Skipped(format!("{error:#}")))?;
    let output_handle = effects
        .get(output_index)
        .copied()
        .ok_or_else(|| ProcessError::Skipped("出力項目の位置が不正です".into()))?;

    let source_names: &[&str] = &[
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
    let mut values = std::collections::BTreeMap::new();
    for &item in source_names {
        if selected_items.is_some_and(|selected| !selected.contains(item)) {
            continue;
        }
        if !port.effect_item_available(source_effect_name, item) {
            continue;
        }
        let raw = port
            .get_effect_item_value(output_handle, item)
            .map_err(|error| ProcessError::Skipped(format!("{item}: {error:#}")))?;
        let animated = port
            .get_effect_item_animated(output_handle, item)
            .map_err(|error| ProcessError::Skipped(format!("{item}: {error:#}")))?;
        values.insert(
            item.to_string(),
            crate::core::basic::ItemValue {
                numeric: raw.trim().parse::<f64>().ok(),
                raw,
                animated,
            },
        );
    }

    let mut plan = crate::core::basic::plan_selected(
        &values,
        port.effect_available("回転中心@Basic_S"),
        selected_items,
    )
    .map_err(|error| ProcessError::Skipped(format!("{error:#}")))?;
    let mut supported_groups = Vec::new();
    for group in plan.groups {
        if !port.effect_available(&group.effect_name) {
            plan.skipped.push(crate::report::translate_format(
                "{}が未導入のため分離できません",
                &[group.effect_name.clone()],
            ));
            continue;
        }
        if let Some((item, _)) = group
            .values
            .iter()
            .find(|(item, _)| !port.effect_item_available(&group.effect_name, item))
        {
            plan.skipped.push(crate::report::translate_format(
                "{}の設定項目{}がありません",
                &[group.effect_name.clone(), item.clone()],
            ));
            continue;
        }
        supported_groups.push(group);
    }
    plan.groups = supported_groups;
    if plan.groups.is_empty() {
        return Err(ProcessError::Skipped(
            plan.skipped
                .first()
                .cloned()
                .unwrap_or_else(|| "分離する基本効果がありません".into()),
        ));
    }

    let insert_at = crate::core::fixed_part::additional_effect_start_index(
        &snapshot.effects,
        Purpose::Separate,
    );
    if snapshot.layer_locked {
        port.set_layer_lock(snapshot.layer, false)
            .map_err(|error| ProcessError::Failed(format!("{error:#}")))?;
    }
    let mut insert_index = insert_at;
    let mut successful_groups = Vec::new();
    let mut group_failures = 0;
    for group in &plan.groups {
        let created = match port.create_effect(object, &group.effect_name) {
            Ok(created) => created,
            Err(error) => {
                group_failures += 1;
                tracing::error!(
                    "{}",
                    crate::report::translate_format(
                        "基本効果 {} を追加できません: {}",
                        &[group.effect_name.clone(), format!("{error:#}")],
                    )
                );
                continue;
            }
        };
        let mut group_error = None;
        for (item, value) in &group.values {
            if let Err(error) = port.set_effect_item_value(created, item, value) {
                group_error = Some(crate::report::translate_format(
                    "{}の値{}を設定できません: {}",
                    &[
                        group.effect_name.clone(),
                        item.clone(),
                        format!("{error:#}"),
                    ],
                ));
                break;
            }
        }
        if group_error.is_none()
            && let Err(error) = port.move_effect(object, created, insert_index)
        {
            group_error = Some(crate::report::translate_format(
                "{}を挿入位置へ移動できません: {}",
                &[group.effect_name.clone(), format!("{error:#}")],
            ));
        }
        if let Some(error) = group_error {
            group_failures += 1;
            let cleanup = port.delete_effect(object, created);
            let cleanup_message = cleanup.err().map_or_else(String::new, |cleanup| {
                crate::report::translate_format(
                    "; 追加したエフェクトを削除できませんでした: {}",
                    &[format!("{cleanup:#}")],
                )
            });
            tracing::error!(
                "{}",
                crate::report::translate_format(
                    "{}{}",
                    &[aviutl2::config::translate(&error), cleanup_message],
                )
            );
            continue;
        }
        insert_index += 1;
        successful_groups.push(group);
    }

    if successful_groups.is_empty() {
        restore_layer_lock(port, snapshot.layer, snapshot.layer_locked)
            .map_err(|error| ProcessError::Critical(format!("{error:#}")))?;
        return Ok((plan.skipped.len(), group_failures, false));
    }

    let original_effect = &snapshot.effects[output_index];
    if let Err(error) = port.set_effect_state(output_handle, original_effect.enabled, false) {
        let restore = restore_layer_lock(port, snapshot.layer, snapshot.layer_locked);
        return Err(ProcessError::Critical(format!(
            "元の出力項目を編集できません。追加したフィルタは残しています。Undoしてください。原因: {error:#}{}",
            restore
                .err()
                .map_or_else(String::new, |error| format!("; ロック復元: {error:#}"))
        )));
    }
    for group in &successful_groups {
        for (item, reset) in &group.resets {
            if let Err(error) = port.set_effect_item_value(output_handle, item, reset) {
                let state_restore = port
                    .set_effect_state(
                        output_handle,
                        original_effect.enabled,
                        original_effect.locked,
                    )
                    .err();
                let restore = restore_layer_lock(port, snapshot.layer, snapshot.layer_locked);
                return Err(ProcessError::Critical(format!(
                    "基本効果の初期化途中で失敗しました。Undoしてください。原因: {error:#}{}{}",
                    state_restore.map_or_else(String::new, |error| format!(
                        "; エフェクト状態復元: {error:#}"
                    )),
                    restore.err().map_or_else(String::new, |error| format!(
                        "; レイヤーロック復元: {error:#}"
                    ))
                )));
            }
        }
    }
    if let Err(error) = port.set_effect_state(
        output_handle,
        original_effect.enabled,
        original_effect.locked,
    ) {
        let restore = restore_layer_lock(port, snapshot.layer, snapshot.layer_locked);
        return Err(ProcessError::Critical(format!(
            "元の出力項目のロック状態を復元できません。Undoしてください。原因: {error:#}{}",
            restore
                .err()
                .map_or_else(String::new, |error| format!("; ロック復元: {error:#}"))
        )));
    }
    restore_layer_lock(port, snapshot.layer, snapshot.layer_locked)
        .map_err(|error| ProcessError::Critical(format!("{error:#}")))?;
    port.focus(object)
        .map_err(|error| ProcessError::Critical(format!("{error:#}")))?;
    for warning in &plan.skipped {
        tracing::warn!("{}", aviutl2::config::translate(warning));
    }
    tracing::info!(
        "{}",
        crate::report::translate_format(
            "{} 種類の基本効果を分離しました",
            &[successful_groups.len().to_string()],
        )
    );
    Ok((plan.skipped.len(), group_failures, true))
}

fn restore_layer_lock<P: EditorPort>(
    port: &P,
    layer: usize,
    was_locked: bool,
) -> anyhow::Result<()> {
    if was_locked {
        port.set_layer_lock(layer, true)?;
    }
    Ok(())
}

struct MergeSource<O, E> {
    object: O,
    snapshot: ObjectSnapshot,
    indices: Vec<usize>,
    handles: Vec<E>,
}

pub fn execute_merge<P: EditorPort>(
    port: &P,
    selected_objects: &[P::Object],
    request: &Request,
) -> Summary {
    let mut summary = Summary::default();
    let all_objects = match port.all_objects() {
        Ok(objects) => objects,
        Err(error) => {
            summary.failed = 1;
            summary.critical = Some(format!("オブジェクト一覧を取得できません: {error:#}"));
            crate::report::log_summary(&summary);
            return summary;
        }
    };
    let mut inspected = Vec::new();
    for object in all_objects {
        match port.inspect(object) {
            Ok(snapshot) => inspected.push((object, snapshot)),
            Err(error) if selected_objects.contains(&object) => {
                summary.skipped += 1;
                tracing::warn!(
                    "{}",
                    crate::report::translate_format(
                        "結合元を解析できません: {}",
                        &[format!("{error:#}")],
                    )
                );
            }
            Err(error) => tracing::debug!(
                "{}",
                crate::report::translate_format(
                    "結合先候補を解析できません: {}",
                    &[format!("{error:#}")],
                )
            ),
        }
    }

    let excluded = inspected
        .iter()
        .enumerate()
        .filter_map(|(index, (object, _))| selected_objects.contains(object).then_some(index))
        .collect::<Vec<_>>();
    let mut sources = Vec::new();
    let mut groups = std::collections::BTreeMap::<usize, Vec<usize>>::new();

    for &object in selected_objects {
        let Some((_, snapshot)) = inspected.iter().find(|(candidate, _)| *candidate == object)
        else {
            continue;
        };
        let selection = match scope::resolve(
            snapshot,
            &request.scope,
            request.anchor.as_ref(),
            Purpose::Merge,
        ) {
            Ok(selection) => selection,
            Err(error) => {
                summary.skipped += 1;
                tracing::warn!(
                    "{}",
                    crate::report::translate_format(
                        "結合対象を選択できません: {}",
                        &[format!("{error:#}")],
                    )
                );
                continue;
            }
        };
        let target_index = crate::core::merge::find_target_index(
            snapshot,
            inspected
                .iter()
                .enumerate()
                .map(|(index, (_, candidate))| (index, candidate)),
            &excluded,
        );
        let Some(target_index) = target_index else {
            summary.skipped += 1;
            tracing::warn!(
                "{}",
                aviutl2::config::translate("結合先のオブジェクトがありません")
            );
            continue;
        };
        let selected_entries = selection
            .0
            .iter()
            .filter_map(|&index| snapshot.effects.get(index))
            .collect::<Vec<_>>();
        let target_snapshot = &inspected[target_index].1;
        if let Some(effect) = selected_entries.iter().find(|effect| {
            (target_snapshot.video && !effect.supports_video)
                || (target_snapshot.audio && !effect.supports_audio)
        }) {
            summary.failed += 1;
            tracing::error!(
                "{}",
                crate::report::translate_format(
                    "結合先のメディア種別に対応しないフィルタです: {}",
                    &[effect.name.clone()],
                )
            );
            continue;
        }
        let handles = match port.effect_handles(object) {
            Ok(handles) => handles,
            Err(error) => {
                summary.skipped += 1;
                tracing::warn!(
                    "{}",
                    crate::report::translate_format(
                        "結合元のエフェクトハンドルを取得できません: {}",
                        &[format!("{error:#}")],
                    )
                );
                continue;
            }
        };
        let selected_handles = selection
            .0
            .iter()
            .map(|&index| handles.get(index).copied())
            .collect::<Option<Vec<_>>>();
        let Some(selected_handles) = selected_handles else {
            summary.skipped += 1;
            tracing::warn!(
                "{}",
                aviutl2::config::translate("結合対象のエフェクトハンドルが不正です")
            );
            continue;
        };
        if snapshot.section_count != target_snapshot.section_count {
            summary.warnings += 1;
            tracing::warn!(
                "{}",
                crate::report::translate_format(
                    "中間点の区間数が異なる結合: 結合元({}レイヤー、{}フレーム、{}) {} 区間、結合先({}レイヤー、{}フレーム、{}) {} 区間",
                    &[
                        (snapshot.layer + 1).to_string(),
                        snapshot.start.to_string(),
                        snapshot.name.as_deref().unwrap_or("名前なし").to_string(),
                        snapshot.section_count.to_string(),
                        (target_snapshot.layer + 1).to_string(),
                        target_snapshot.start.to_string(),
                        target_snapshot
                            .name
                            .as_deref()
                            .unwrap_or("名前なし")
                            .to_string(),
                        target_snapshot.section_count.to_string(),
                    ],
                )
            );
        }
        let item_index = sources.len();
        sources.push(MergeSource {
            object,
            snapshot: snapshot.clone(),
            indices: selection.0,
            handles: selected_handles,
        });
        groups.entry(target_index).or_default().push(item_index);
    }

    if sources.is_empty() {
        crate::report::log_summary(&summary);
        return summary;
    }

    let mut prepared = Vec::new();
    for (target_index, source_indices) in &groups {
        let (target_object, target_snapshot) = &inspected[*target_index];
        let mut source_refs = Vec::with_capacity(source_indices.len());
        for &source_index in source_indices {
            let source = &sources[source_index];
            source_refs.push((&source.snapshot, source.indices.as_slice()));
        }
        let (alias_text, expected_names) =
            match crate::core::merge::append_selected(target_snapshot, &source_refs) {
                Ok(plan) => plan,
                Err(error) => {
                    summary.skipped += source_indices.len();
                    tracing::warn!(
                        "{}",
                        crate::report::translate_format(
                            "結合計画を作成できません: {}",
                            &[format!("{error:#}")],
                        )
                    );
                    continue;
                }
            };
        let mut states = target_snapshot
            .effects
            .iter()
            .map(|effect| (effect.enabled, effect.locked))
            .collect::<Vec<_>>();
        for &source_index in source_indices {
            let source = &sources[source_index];
            for &index in &source.indices {
                let effect = source
                    .snapshot
                    .effects
                    .get(index)
                    .ok_or_else(|| anyhow::anyhow!("結合対象のエフェクト位置が不正です"));
                match effect {
                    Ok(effect) => states.push((effect.enabled, effect.locked)),
                    Err(error) => {
                        summary.failed += 1;
                        summary.critical = Some(format!("{error:#}"));
                        crate::report::log_summary(&summary);
                        return summary;
                    }
                }
            }
        }
        let range = FrameRange {
            start: target_snapshot.start,
            end: target_snapshot.end,
        };
        let length = target_snapshot
            .end
            .checked_sub(target_snapshot.start)
            .and_then(|length| length.checked_add(1));
        let Some(length) = length else {
            summary.failed += source_indices.len();
            summary.critical = Some("結合先のフレーム範囲が不正です".into());
            crate::report::log_summary(&summary);
            return summary;
        };
        let start_layer = inspected
            .iter()
            .map(|(_, snapshot)| snapshot.layer)
            .max()
            .unwrap_or(target_snapshot.layer)
            .saturating_add(1);
        let temp_layer = match port.find_free_layer(start_layer, range) {
            Ok(Some(layer)) => layer,
            Ok(None) => {
                summary.skipped += source_indices.len();
                tracing::warn!(
                    "{}",
                    aviutl2::config::translate("結合先の仮配置レイヤーがありません")
                );
                continue;
            }
            Err(error) => {
                summary.failed += source_indices.len();
                summary.critical = Some(format!("仮配置先を判定できません: {error:#}"));
                crate::report::log_summary(&summary);
                return summary;
            }
        };
        let temp_was_locked = match port.get_layer_lock(temp_layer) {
            Ok(locked) => locked,
            Err(error) => {
                summary.failed += source_indices.len();
                summary.critical = Some(format!("仮配置レイヤーを確認できません: {error:#}"));
                crate::report::log_summary(&summary);
                return summary;
            }
        };
        if temp_was_locked && let Err(error) = port.set_layer_lock(temp_layer, false) {
            let restore = port.set_layer_lock(temp_layer, true);
            summary.failed += source_indices.len();
            summary.critical = Some(format!(
                "仮配置レイヤーのロックを解除できません: {error:#}{}",
                restore
                    .err()
                    .map_or_else(String::new, |error| format!("; ロック復元: {error:#}"))
            ));
            crate::report::log_summary(&summary);
            return summary;
        }
        let temp_object = match port.create_from_alias(
            &alias_text,
            temp_layer,
            target_snapshot.start,
            length,
        ) {
            Ok(object) => object,
            Err(error) => {
                let restore = restore_layer_lock(port, temp_layer, temp_was_locked);
                summary.failed += source_indices.len();
                summary.critical = Some(format!(
                    "結合後オブジェクトの仮作成に失敗しました。既存の仮オブジェクトが残る場合はUndoしてください: {error:#}{}",
                    restore.err().map_or_else(String::new, |error| format!(
                        "; レイヤーロック復元: {error:#}"
                    ))
                ));
                crate::report::log_summary(&summary);
                return summary;
            }
        };
        let restore_temp_lock = || restore_layer_lock(port, temp_layer, temp_was_locked);
        if let Err(error) = port.validate_created(temp_object, &expected_names) {
            let restore = restore_temp_lock();
            summary.failed += source_indices.len();
            summary.critical = Some(format!(
                "結合後オブジェクトを検証できません。Undoしてください: {error:#}{}",
                restore.err().map_or_else(String::new, |error| format!(
                    "; レイヤーロック復元: {error:#}"
                ))
            ));
            crate::report::log_summary(&summary);
            return summary;
        }
        let new_effects = match port.effect_handles(temp_object) {
            Ok(effects) if effects.len() == states.len() => effects,
            Ok(_) => {
                let restore = restore_temp_lock();
                summary.failed += source_indices.len();
                summary.critical = Some(format!(
                    "結合後のエフェクト数が一致しません。Undoしてください{}",
                    restore.err().map_or_else(String::new, |error| format!(
                        "; レイヤーロック復元: {error:#}"
                    ))
                ));
                crate::report::log_summary(&summary);
                return summary;
            }
            Err(error) => {
                let restore = restore_temp_lock();
                summary.failed += source_indices.len();
                summary.critical = Some(format!(
                    "結合後のエフェクトを取得できません: {error:#}{}",
                    restore.err().map_or_else(String::new, |error| format!(
                        "; レイヤーロック復元: {error:#}"
                    ))
                ));
                crate::report::log_summary(&summary);
                return summary;
            }
        };
        for (effect, (enabled, locked)) in new_effects.iter().zip(states) {
            if let Err(error) = port.set_effect_state(*effect, enabled, locked) {
                let restore = restore_temp_lock();
                summary.failed += source_indices.len();
                summary.critical = Some(format!(
                    "結合後のエフェクト状態を復元できません。Undoしてください: {error:#}{}",
                    restore.err().map_or_else(String::new, |error| format!(
                        "; レイヤーロック復元: {error:#}"
                    ))
                ));
                crate::report::log_summary(&summary);
                return summary;
            }
        }
        if let Err(error) = port.set_object_metadata(
            temp_object,
            target_snapshot.name.as_deref(),
            target_snapshot.flags,
        ) {
            let restore = restore_temp_lock();
            summary.failed += source_indices.len();
            summary.critical = Some(format!(
                "結合先の名前・フラグを復元できません。Undoしてください: {error:#}{}",
                restore.err().map_or_else(String::new, |error| format!(
                    "; レイヤーロック復元: {error:#}"
                ))
            ));
            crate::report::log_summary(&summary);
            return summary;
        }
        if temp_was_locked && let Err(error) = port.set_layer_lock(temp_layer, true) {
            summary.failed += source_indices.len();
            summary.critical = Some(format!("仮配置レイヤーを再ロックできません: {error:#}"));
            crate::report::log_summary(&summary);
            return summary;
        }
        prepared.push((
            *target_object,
            target_snapshot.clone(),
            temp_object,
            source_indices.clone(),
        ));
    }

    let mut applied_source_indices = Vec::new();
    for (target_object, target_snapshot, temp_object, source_indices) in &prepared {
        let layer_was_locked = target_snapshot.layer_locked;
        if layer_was_locked && let Err(error) = port.set_layer_lock(target_snapshot.layer, false) {
            let restore = port.set_layer_lock(target_snapshot.layer, true);
            summary.failed += source_indices.len();
            summary.critical = Some(format!(
                "結合先のレイヤーロックを解除できません: {error:#}{}",
                restore
                    .err()
                    .map_or_else(String::new, |error| format!("; ロック復元: {error:#}"))
            ));
            break;
        }
        let apply_result = port.delete_object(*target_object).and_then(|()| {
            port.move_object(*temp_object, target_snapshot.layer, target_snapshot.start)
        });
        let lock_result = if layer_was_locked {
            port.set_layer_lock(target_snapshot.layer, true)
        } else {
            Ok(())
        };
        let apply_error = apply_result.err();
        let lock_error = lock_result.err();
        if apply_error.is_some() || lock_error.is_some() {
            summary.failed += source_indices.len();
            summary.critical = Some(format!(
                "結合先の置き換え、またはレイヤーロック復元に失敗しました。仮オブジェクトが残っています。Undoしてください{}{}",
                apply_error.map_or_else(String::new, |error| format!("; 置き換え: {error:#}")),
                lock_error.map_or_else(String::new, |error| format!("; ロック復元: {error:#}"))
            ));
            break;
        }
        applied_source_indices.extend(
            source_indices
                .iter()
                .map(|&source_index| (source_index, *temp_object)),
        );
    }

    let mut focus_target = None;
    if summary.critical.is_none() {
        for (source_index, target_object) in applied_source_indices {
            let source = &sources[source_index];
            let layer_locked = source.snapshot.layer_locked;
            if layer_locked && let Err(error) = port.set_layer_lock(source.snapshot.layer, false) {
                let restore = port.set_layer_lock(source.snapshot.layer, true);
                summary.failed += 1;
                summary.critical = Some(format!(
                    "結合元のレイヤーロックを解除できません: {error:#}{}",
                    restore
                        .err()
                        .map_or_else(String::new, |error| format!("; ロック復元: {error:#}"))
                ));
                break;
            }
            let delete_object =
                crate::core::merge::can_delete_source(&source.snapshot, &source.indices);
            let source_will_be_deleted = matches!(&delete_object, Ok(true));
            let apply = match delete_object {
                Ok(true) => port.delete_object(source.object),
                Ok(false) => {
                    let mut result = Ok(());
                    for effect in source.handles.iter().rev() {
                        if let Err(error) = port.set_effect_state(*effect, false, false) {
                            result = Err(error);
                            break;
                        }
                        if let Err(error) = port.delete_effect(source.object, *effect) {
                            result = Err(error);
                            break;
                        }
                    }
                    result
                }
                Err(error) => Err(error),
            };
            let restore = if layer_locked {
                port.set_layer_lock(source.snapshot.layer, true)
            } else {
                Ok(())
            };
            let apply_error = apply.err();
            let restore_error = restore.err();
            if apply_error.is_some() || restore_error.is_some() {
                summary.failed += 1;
                summary.critical = Some(format!(
                    "結合先を更新しましたが、結合元の処理またはレイヤーロック復元に失敗しました。Undoしてください{}{}",
                    apply_error
                        .map_or_else(String::new, |error| format!("; 結合元処理: {error:#}")),
                    restore_error
                        .map_or_else(String::new, |error| format!("; ロック復元: {error:#}"))
                ));
                break;
            }
            if source_will_be_deleted {
                focus_target = Some(target_object);
            }
            summary.succeeded += 1;
        }
    }
    if summary.critical.is_none()
        && let Some(target) = focus_target
        && let Err(error) = port.focus(target)
    {
        summary.failed += 1;
        summary.critical = Some(format!("結合元削除後の結合先選択に失敗しました: {error:#}"));
    }
    crate::report::log_summary(&summary);
    summary
}

pub fn order_objects<P: EditorPort>(port: &P, objects: &mut [P::Object]) -> anyhow::Result<()> {
    let mut ordered = objects
        .iter()
        .copied()
        .map(|object| {
            let snapshot: ObjectSnapshot = port.inspect(object)?;
            Ok(((snapshot.layer, snapshot.start), object))
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    ordered.sort_by_key(|(key, _)| *key);
    for (target, (_, object)) in objects.iter_mut().zip(ordered) {
        *target = object;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::model::{EffectEntry, EffectKind, ObjectFlags};
    use std::cell::RefCell;

    #[test]
    fn mixed_media_selection_partitions_video_before_audio() {
        let snapshot = ObjectSnapshot {
            layer: 0,
            start: 0,
            end: 10,
            alias: String::new(),
            effects: [(true, false), (false, true), (true, false)]
                .into_iter()
                .enumerate()
                .map(|(index, (supports_video, supports_audio))| EffectEntry {
                    index,
                    name: format!("Filter{index}"),
                    kind: EffectKind::Filter,
                    enabled: true,
                    locked: false,
                    supports_video,
                    supports_audio,
                    supports_filter: true,
                    supports_camera: false,
                })
                .collect(),
            name: None,
            layer_locked: false,
            flags: ObjectFlags::default(),
            video: true,
            audio: true,
            section_count: 1,
        };
        let (video, audio) =
            partition_media_selection(&snapshot, &crate::core::model::Selection(vec![0, 1, 2]))
                .unwrap();
        assert_eq!(video.0, [0, 2]);
        assert_eq!(audio.0, [1]);
    }

    #[test]
    fn dual_media_effect_keeps_existing_single_pass_behavior() {
        let snapshot = ObjectSnapshot {
            layer: 0,
            start: 0,
            end: 10,
            alias: String::new(),
            effects: [(true, false), (true, true), (false, true)]
                .into_iter()
                .enumerate()
                .map(|(index, (supports_video, supports_audio))| EffectEntry {
                    index,
                    name: format!("Filter{index}"),
                    kind: EffectKind::Filter,
                    enabled: true,
                    locked: false,
                    supports_video,
                    supports_audio,
                    supports_filter: true,
                    supports_camera: false,
                })
                .collect(),
            name: None,
            layer_locked: false,
            flags: ObjectFlags::default(),
            video: true,
            audio: true,
            section_count: 1,
        };
        assert!(
            partition_media_selection(&snapshot, &crate::core::model::Selection(vec![0, 1, 2]))
                .is_none()
        );
    }

    struct BasicPort {
        writes: RefCell<Vec<(usize, String, String)>>,
        source_name: &'static str,
        fail_coordinate: bool,
    }

    impl EditorPort for BasicPort {
        type Object = usize;
        type Effect = usize;

        fn inspect(&self, _: usize) -> anyhow::Result<ObjectSnapshot> {
            Ok(ObjectSnapshot {
                layer: 0,
                start: 0,
                end: 10,
                alias: String::new(),
                effects: vec![EffectEntry {
                    index: 0,
                    name: self.source_name.into(),
                    kind: if self.source_name == "グループ制御" {
                        EffectKind::Control
                    } else {
                        EffectKind::Output
                    },
                    enabled: true,
                    locked: false,
                    supports_video: true,
                    supports_audio: true,
                    supports_filter: true,
                    supports_camera: false,
                }],
                name: None,
                layer_locked: false,
                flags: ObjectFlags::default(),
                video: true,
                audio: false,
                section_count: 1,
            })
        }

        fn effect_available(&self, name: &str) -> bool {
            matches!(name, "座標" | "回転" | "拡大率" | "透明度")
        }

        fn effect_item_available(&self, effect: &str, item: &str) -> bool {
            if effect == self.source_name {
                return match self.source_name {
                    "標準描画" => matches!(item, "X" | "透明度"),
                    "グループ制御" => matches!(
                        item,
                        "X" | "Y" | "Z" | "X軸回転" | "Y軸回転" | "Z軸回転" | "拡大率"
                    ),
                    _ => false,
                };
            }
            match self.source_name {
                "標準描画" => matches!((effect, item), ("座標", "X") | ("透明度", "透明度")),
                "グループ制御" => matches!(
                    (effect, item),
                    ("座標", "X" | "Y" | "Z")
                        | ("回転", "X" | "Y" | "Z")
                        | ("拡大率", "拡大率" | "X" | "Y" | "Z")
                ),
                _ => false,
            }
        }

        fn all_objects(&self) -> anyhow::Result<Vec<usize>> {
            anyhow::bail!("unused")
        }

        fn effect_handles(&self, _: usize) -> anyhow::Result<Vec<usize>> {
            Ok(vec![0])
        }

        fn find_free_layer(&self, _: usize, _: FrameRange) -> anyhow::Result<Option<usize>> {
            anyhow::bail!("unused")
        }

        fn is_layer_free(&self, _: usize, _: FrameRange, _: Option<usize>) -> anyhow::Result<bool> {
            anyhow::bail!("unused")
        }

        fn get_layer_lock(&self, _: usize) -> anyhow::Result<bool> {
            Ok(false)
        }

        fn create_from_alias(
            &self,
            _: &str,
            _: usize,
            _: usize,
            _: usize,
        ) -> anyhow::Result<usize> {
            anyhow::bail!("unused")
        }

        fn validate_created(&self, _: usize, _: &[String]) -> anyhow::Result<()> {
            anyhow::bail!("unused")
        }

        fn set_effect_state(&self, _: usize, _: bool, _: bool) -> anyhow::Result<()> {
            Ok(())
        }

        fn get_effect_item_value(&self, _: usize, item: &str) -> anyhow::Result<String> {
            Ok(match item {
                "X" => "12.00",
                "Y" | "Z" => "0.00",
                "X軸回転" => "15.00",
                "Y軸回転" | "Z軸回転" => "0.00",
                "拡大率" => "125.000",
                "透明度" => "5.00",
                _ => unreachable!(),
            }
            .into())
        }

        fn get_effect_item_animated(&self, _: usize, _: &str) -> anyhow::Result<bool> {
            Ok(false)
        }

        fn create_effect(&self, _: usize, name: &str) -> anyhow::Result<usize> {
            if self.fail_coordinate && name == "座標" {
                anyhow::bail!("injected coordinate creation failure")
            }
            Ok(1)
        }

        fn set_effect_item_value(
            &self,
            effect: usize,
            item: &str,
            value: &str,
        ) -> anyhow::Result<()> {
            self.writes
                .borrow_mut()
                .push((effect, item.into(), value.into()));
            Ok(())
        }

        fn move_effect(&self, _: usize, _: usize, _: usize) -> anyhow::Result<()> {
            Ok(())
        }

        fn delete_object(&self, _: usize) -> anyhow::Result<()> {
            anyhow::bail!("unused")
        }

        fn move_object(&self, _: usize, _: usize, _: usize) -> anyhow::Result<()> {
            anyhow::bail!("unused")
        }

        fn set_object_metadata(
            &self,
            _: usize,
            _: Option<&str>,
            _: ObjectFlags,
        ) -> anyhow::Result<()> {
            anyhow::bail!("unused")
        }

        fn set_layer_lock(&self, _: usize, _: bool) -> anyhow::Result<()> {
            Ok(())
        }

        fn set_object_name(&self, _: usize, _: Option<&str>) -> anyhow::Result<()> {
            anyhow::bail!("unused")
        }

        fn delete_effect(&self, _: usize, _: usize) -> anyhow::Result<()> {
            anyhow::bail!("unused")
        }

        fn focus(&self, _: usize) -> anyhow::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn basic_group_creation_failure_does_not_block_or_reset_other_groups() {
        let port = BasicPort {
            writes: RefCell::new(Vec::new()),
            source_name: "標準描画",
            fail_coordinate: true,
        };
        let (warnings, failed_groups, changed) = process_basic(&port, 0, None).unwrap();
        assert_eq!(warnings, 0);
        assert_eq!(failed_groups, 1);
        assert!(changed);
        assert!(
            port.writes
                .borrow()
                .contains(&(0, "透明度".into(), "0.00".into()))
        );
        assert!(
            !port
                .writes
                .borrow()
                .iter()
                .any(|(effect, item, _)| *effect == 0 && item == "X")
        );
    }

    #[test]
    fn basic_separation_reads_group_control_xyz_rotation_and_scale() {
        let port = BasicPort {
            writes: RefCell::new(Vec::new()),
            source_name: "グループ制御",
            fail_coordinate: false,
        };
        let (warnings, failed_groups, changed) = process_basic(&port, 0, None).unwrap();
        assert_eq!(warnings, 0);
        assert_eq!(failed_groups, 0);
        assert!(changed);
        let writes = port.writes.borrow();
        assert!(
            writes
                .iter()
                .any(|(_, item, value)| item == "X" && value == "12.00")
        );
        assert!(
            writes
                .iter()
                .any(|(_, item, value)| item == "X" && value == "15.00")
        );
        assert!(
            writes
                .iter()
                .any(|(_, item, value)| item == "拡大率" && value == "125.000")
        );
    }
}
