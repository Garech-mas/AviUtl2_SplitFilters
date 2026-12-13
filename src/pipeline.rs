use std::collections::HashSet;

use anyhow::Context as _;
use thiserror::Error;

use aviutl2::generic::{EffectHandle, ObjectHandle};

use crate::{
    core::{
        alias,
        basic::{self, BASIC_TRACKBAR_ITEMS, ItemValue},
        destination::{self, Destination, Placement},
        fixed_part, merge,
        model::{
            Anchor, CannotMergeSubject, Notice, NoticeLog, ObjectSnapshot, Purpose, SelEffectRange,
        },
        placement::FrameRange,
        scope::{self, Scope},
    },
    editor::Editor,
};

#[derive(Clone)]
pub struct Request {
    pub scope: Scope,
    pub anchor: Option<Anchor>,
    pub destination: Destination,
}

#[derive(Default)]
pub struct Summary {
    pub succeeded: usize,
    pub skipped: usize,
    pub failed: usize,
    pub skip_notices: NoticeLog,
    pub warning_notices: NoticeLog,
    pub processed: usize,
    pub undo_notice: bool,
}

#[derive(Debug, Error)]
enum ProcessError {
    #[error("処理をスキップしました")]
    Skipped(Option<Notice>),
    #[error("処理に失敗しました")]
    Failed,
    #[error("処理に失敗しました")]
    Critical,
}

impl ProcessError {
    /// 状態変更前のエラーをスキップ結果へ変換する（Notice が含まれれば理由にする）
    fn skipped(error: impl Into<anyhow::Error>) -> Self {
        let error = error.into();
        Self::Skipped(error.downcast_ref::<Notice>().cloned())
    }

    /// 理由が確定しているスキップ結果を作る
    fn skip_reason(reason: Notice) -> Self {
        Self::Skipped(Some(reason))
    }

    /// 状態は変わっていないが失敗として数えるエラーを変換する
    fn failed(error: impl Into<anyhow::Error>) -> Self {
        let error = error.into();
        tracing::debug!("失敗: {error:#}");
        Self::Failed
    }

    /// 状態変更後のエラーを重大失敗（Undo 案内つき）へ変換する
    fn critical_after_change_error(error: impl Into<anyhow::Error>) -> Self {
        let error = error.into();
        tracing::debug!("状態変更後の失敗: {error:#}");
        Self::Critical
    }

    /// 内側の処理結果を、変更済みのため重大失敗へ格上げする
    fn critical_after_change(error: ProcessError) -> Self {
        tracing::debug!("状態変更後の失敗: {error:?}");
        Self::Critical
    }
}

/// エラーを分類してサマリーへ記録する
fn record_error(summary: &mut Summary, error: ProcessError) {
    match error {
        ProcessError::Skipped(reason) => {
            summary.skipped += 1;
            if let Some(reason) = reason {
                summary.skip_notices.push(reason);
            }
        }
        ProcessError::Failed => {
            summary.failed += 1;
        }
        ProcessError::Critical => {
            summary.failed += 1;
            summary.undo_notice = true;
        }
    }
}

/// 指定オブジェクト群を分離する
pub fn execute(editor: &Editor<'_>, objects: &[ObjectHandle], request: &Request) -> Summary {
    let mut summary = Summary {
        processed: objects.len(),
        ..Summary::default()
    };
    for &object in objects {
        match process_one(editor, object, request) {
            Ok(()) => summary.succeeded += 1,
            Err(error) => record_error(&mut summary, error),
        }
    }
    crate::report::log_summary(&summary);
    summary
}

/// 1つのオブジェクトの分離方法を決定して実行する
fn process_one(
    editor: &Editor<'_>,
    object: ObjectHandle,
    request: &Request,
) -> Result<(), ProcessError> {
    let (snapshot, effect_handles) = editor
        .inspect_with_effects(object)
        .map_err(ProcessError::skipped)?;
    let selection = scope::resolve(
        &snapshot,
        &request.scope,
        request.anchor.as_ref(),
        Purpose::Separate,
    )
    .map_err(ProcessError::skipped)?;
    if request.destination == Destination::ImageComposite {
        // 画像合成では映像対応フィルタだけを分離し、音声フィルタは元オブジェクトに残す
        let video_selection = video_filter_selection(&snapshot, &selection);
        if video_selection.0.is_empty() {
            return Err(ProcessError::skip_reason(Notice::NoSeparableFilters));
        }
        return process_one_with_selection(
            editor,
            object,
            request,
            video_selection,
            snapshot,
            effect_handles,
        );
    }

    if let Some((video_selection, audio_selection)) =
        partition_media_selection(&snapshot, &selection)
    {
        if request.destination == Destination::GroupControl {
            return process_dual_media_group_controls(
                editor,
                object,
                request,
                snapshot,
                effect_handles,
                video_selection,
                audio_selection,
            );
        }

        let audio_indices = remap_indices_after_removal(&audio_selection.0, &video_selection.0);
        process_one_with_selection(
            editor,
            object,
            request,
            video_selection,
            snapshot,
            effect_handles,
        )?;
        let (snapshot, effect_handles) = editor
            .inspect_with_effects(object)
            .context("映像側の分離後に再解析できません")
            .map_err(ProcessError::critical_after_change_error)?;
        return process_one_with_selection(
            editor,
            object,
            request,
            SelEffectRange(audio_indices),
            snapshot,
            effect_handles,
        )
        .map_err(ProcessError::critical_after_change);
    }

    process_one_with_selection(editor, object, request, selection, snapshot, effect_handles)
}

/// 音声・映像グループ制御の配置候補を列挙する
fn dual_group_control_layer_candidates(layer: usize) -> Vec<(usize, usize, usize)> {
    (0..=2)
        .filter_map(|source_offset| {
            let source_layer = layer.checked_add(source_offset)?;
            let video_layer = source_layer.checked_sub(1)?;
            let audio_layer = source_layer.checked_sub(2)?;
            Some((audio_layer, video_layer, source_layer))
        })
        .collect()
}

/// 選択範囲から映像対応フィルタを取り出す
fn video_filter_selection(
    snapshot: &ObjectSnapshot,
    selection: &SelEffectRange,
) -> SelEffectRange {
    SelEffectRange(
        selection
            .0
            .iter()
            .copied()
            .filter(|&index| snapshot.effects[index].flags.video)
            .collect(),
    )
}

/// 先行削除後のエフェクト番号へ変換する
fn remap_indices_after_removal(indices: &[usize], removed: &[usize]) -> Vec<usize> {
    indices
        .iter()
        .map(|&index| {
            index
                - removed
                    .iter()
                    .filter(|&&removed_index| removed_index < index)
                    .count()
        })
        .collect()
}

/// 音声と映像を別々のグループ制御へ分離する
fn process_dual_media_group_controls(
    editor: &Editor<'_>,
    object: ObjectHandle,
    request: &Request,
    snapshot: ObjectSnapshot,
    effect_handles: Vec<EffectHandle>,
    video_selection: SelEffectRange,
    audio_selection: SelEffectRange,
) -> Result<(), ProcessError> {
    let range = FrameRange {
        start: snapshot.start,
        end: snapshot.end,
    };
    // 音声・映像グループ制御を連続した2レイヤーに置き、元オブジェクトをその直下に置ける候補を探す
    let mut placement = None;
    for (audio_layer, video_layer, source_layer) in
        dual_group_control_layer_candidates(snapshot.layer)
    {
        let audio_free = editor.is_layer_free(audio_layer, range, Some(object));
        if !audio_free {
            continue;
        }
        let video_free = editor.is_layer_free(video_layer, range, Some(object));
        if !video_free {
            continue;
        }
        let source_free = source_layer == snapshot.layer
            || editor.is_layer_free(source_layer, range, Some(object));
        if !source_free {
            continue;
        }
        placement = Some((audio_layer, video_layer, source_layer));
        break;
    }

    let (audio_layer, video_layer, source_layer) =
        placement.ok_or_else(|| ProcessError::skip_reason(Notice::NoFreeLayer))?;
    if source_layer != snapshot.layer {
        move_object_to_layer(editor, object, &snapshot, source_layer)?;
    }

    let video_indices_after_audio =
        remap_indices_after_removal(&video_selection.0, &audio_selection.0);

    // 音声グループ制御を先に作成し、その下に通常のグループ制御を作成する
    let original_snapshot = snapshot.clone();
    let mut current_snapshot = snapshot;
    current_snapshot.layer = source_layer;
    let restore_snapshot = current_snapshot.clone();
    if let Err(error) = process_one_with_selection_at(
        editor,
        object,
        request,
        SelEffectRange(audio_selection.0.clone()),
        current_snapshot,
        effect_handles,
        SeparateOptions::at_layer(audio_layer, 2),
    ) {
        match error {
            error @ (ProcessError::Skipped(_) | ProcessError::Failed) => {
                if source_layer != original_snapshot.layer
                    && move_object_to_layer(
                        editor,
                        object,
                        &restore_snapshot,
                        original_snapshot.layer,
                    )
                    .is_err()
                {
                    // 元オブジェクトの位置を復元できず、途中まで状態が変わった
                    return Err(ProcessError::Critical);
                }
                return Err(error);
            }
            ProcessError::Critical => return Err(ProcessError::Critical),
        }
    }

    // 音声側は分離済みのため、再解析の失敗は重大失敗として扱う
    let (current_snapshot, current_handles) = editor
        .inspect_with_effects(object)
        .context("音声側の分離後に再解析できません")
        .map_err(ProcessError::critical_after_change_error)?;
    process_one_with_selection_at(
        editor,
        object,
        request,
        SelEffectRange(video_indices_after_audio),
        current_snapshot,
        current_handles,
        SeparateOptions::at_layer(video_layer, 1),
    )
    .map_err(ProcessError::critical_after_change)
}

/// オブジェクトを指定レイヤーへ移動する
fn move_object_to_layer(
    editor: &Editor<'_>,
    object: ObjectHandle,
    snapshot: &ObjectSnapshot,
    target_layer: usize,
) -> Result<(), ProcessError> {
    editor.edit().move_object(object, target_layer, snapshot.start)
        .context("オブジェクトを移動できません")
        .map_err(ProcessError::failed)
}

/// 選択フィルタを音声用と映像用に分ける
fn partition_media_selection(
    snapshot: &ObjectSnapshot,
    selection: &SelEffectRange,
) -> Option<(SelEffectRange, SelEffectRange)> {
    let mut video = Vec::new();
    let mut audio = Vec::new();
    for &index in &selection.0 {
        let effect = &snapshot.effects[index];
        match (effect.flags.video, effect.flags.audio) {
            (true, false) => video.push(index),
            (false, true) => audio.push(index),
            _ => return None,
        }
    }
    (!video.is_empty() && !audio.is_empty())
        .then_some((SelEffectRange(video), SelEffectRange(audio)))
}

/// 分離処理で使用する配置指定
#[derive(Clone, Copy)]
struct PlacementOverride {
    layer: usize,
    move_source_down: bool,
}

/// 分離先の配置と音声グループ制御の対象レイヤー数
#[derive(Clone, Copy)]
struct SeparateOptions {
    placement_override: Option<PlacementOverride>,
    audio_group_target_layers: usize,
}

impl SeparateOptions {
    const DEFAULT: Self = Self {
        placement_override: None,
        audio_group_target_layers: 1,
    };

    /// 分離先レイヤーを指定したオプションを作る
    fn at_layer(layer: usize, audio_group_target_layers: usize) -> Self {
        Self {
            placement_override: Some(PlacementOverride {
                layer,
                move_source_down: false,
            }),
            audio_group_target_layers,
        }
    }
}

/// 指定選択範囲を既定の配置方法で分離する
fn process_one_with_selection(
    editor: &Editor<'_>,
    object: ObjectHandle,
    request: &Request,
    selection: SelEffectRange,
    snapshot: ObjectSnapshot,
    effect_handles: Vec<EffectHandle>,
) -> Result<(), ProcessError> {
    process_one_with_selection_at(
        editor,
        object,
        request,
        selection,
        snapshot,
        effect_handles,
        SeparateOptions::DEFAULT,
    )
}

/// 指定選択範囲を指定配置で分離する
fn process_one_with_selection_at(
    editor: &Editor<'_>,
    object: ObjectHandle,
    request: &Request,
    selection: SelEffectRange,
    snapshot: ObjectSnapshot,
    effect_handles: Vec<EffectHandle>,
    options: SeparateOptions,
) -> Result<(), ProcessError> {
    let parsed_alias = alias::parse(&snapshot.alias).map_err(|error| {
        tracing::debug!("エイリアス:\n{}", snapshot.alias);
        ProcessError::skipped(error)
    })?;
    let split = alias::plan_split_parsed(&selection, &parsed_alias).map_err(|error| {
        tracing::debug!("エイリアス:\n{}", snapshot.alias);
        ProcessError::skipped(error)
    })?;
    let selected_entries = selection
        .0
        .iter()
        .map(|&index| snapshot.effects[index].clone())
        .collect::<Vec<_>>();
    destination::validate_media_support(request.destination, &selected_entries, &snapshot)
        .map_err(ProcessError::skipped)?;
    let fixed_names: Vec<String> = match request.destination {
        Destination::FilterEffect => {
            if fixed_part::is_filter_object(&snapshot.effects) {
                vec!["フィルタオブジェクト".into()]
            } else {
                Vec::new()
            }
        }
        Destination::GroupControl => vec!["グループ制御".into()],
        Destination::ImageComposite => {
            vec!["画像合成(オブジェクト)".into(), "標準描画".into()]
        }
    };
    let mut created_names = fixed_names;
    created_names.extend(split.iter().map(|section| section.effect_name.clone()));
    // 選択フィルタがすべて音声向けなら、グループ制御(音声)を作成する
    let audio_only = request.destination == Destination::GroupControl
        && !selected_entries.is_empty()
        && selected_entries
            .iter()
            .all(|entry| entry.flags.audio && !entry.flags.video);
    let target_alias = if audio_only {
        created_names[0] = "グループ制御(音声)".into();
        destination::group_control_audio_alias_parsed(
            &split,
            options.audio_group_target_layers,
            &parsed_alias,
        )
        .map_err(ProcessError::skipped)?
    } else {
        destination::split_alias_parsed(request.destination, &snapshot, &split, &parsed_alias)
            .map_err(ProcessError::skipped)?
    };
    let range = FrameRange {
        start: snapshot.start,
        end: snapshot.end,
    };
    let length = snapshot.end - snapshot.start + 1;
    let selected_effects = selection
        .0
        .iter()
        .map(|&index| effect_handles[index])
        .collect::<Vec<_>>();

    let placement = destination::placement(request.destination);
    let (target_layer, move_source_down) = if let Some(placement) = options.placement_override {
        (placement.layer, placement.move_source_down)
    } else {
        match placement {
            Placement::NearestBelow => {
                let start_layer = snapshot
                    .layer
                    .checked_add(1)
                    .ok_or_else(|| ProcessError::skip_reason(Notice::NoFreeLayer))?;
                let target = editor.find_free_layer(start_layer, range);
                (target, false)
            }
            Placement::DirectlyAbove => {
                let above = snapshot.layer.checked_sub(1);
                if let Some(above) = above && editor.is_layer_free(above, range, Some(object)) {
                    (above, false)
                } else {
                    let below = snapshot
                        .layer
                        .checked_add(1)
                        .ok_or_else(|| ProcessError::skip_reason(Notice::NoFreeLayer))?;
                    if editor.is_layer_free(below, range, Some(object)) {
                        (snapshot.layer, true)
                    } else {
                        return Err(ProcessError::skip_reason(Notice::NoFreeLayer));
                    }
                }
            }
        }
    };

    if move_source_down
        && let Err(error) = editor.edit().move_object(object, snapshot.layer + 1, snapshot.start)
    {
        return Err(ProcessError::failed(
            anyhow::Error::from(error).context("元オブジェクトを下へ移動できません"),
        ));
    }

    // 作成直後のオブジェクトが列挙に反映されない場合に次の空きレイヤーで再試行する
    let mut first_result =
        editor.edit().create_object_from_alias(&target_alias, target_layer, snapshot.start, length);
    if first_result.is_err()
        && options.placement_override.is_none()
        && placement == Placement::NearestBelow
    {
        let mut search_from = target_layer;
        for _ in 0..16 {
            let next = editor.find_free_layer(search_from + 1, range);
            search_from = next;
            match editor.edit().create_object_from_alias(&target_alias, next, snapshot.start, length) {
                Ok(created) => {
                    first_result = Ok(created);
                    break;
                }
                Err(error) => {
                    first_result = Err(error);
                }
            }
        }
    }
    let created = match first_result {
        Ok(created) => created,
        Err(error) => {
            tracing::debug!("分離先を作成できません: {error:#}\nエイリアス:\n{target_alias}");
            return Err(recover_destination_creation_failure(
                editor,
                object,
                snapshot.layer,
                snapshot.start,
                move_source_down,
            ));
        }
    };

    editor.validate_created(created, &created_names)
        .context("分離先のエフェクト一覧が一致しません")
        .map_err(ProcessError::critical_after_change_error)?;
    // 元オブジェクトから選択エフェクトを後ろから削除する
    for effect in selected_effects.into_iter().rev() {
        if let Err(error) = editor.edit().delete_effect(object, effect) {
            // 分離先は作成済みで、元オブジェクト側のフィルタが残る
            return Err(ProcessError::critical_after_change_error(
                anyhow::Error::from(error).context("分離元のエフェクトを削除できません"),
            ));
        }
    }
    // 分離先の種類にかかわらず、最後に標準のオブジェクト名へ戻す
    editor.edit().set_object_name(created, None)
        .context("分離先のオブジェクト名を戻せません")
        .map_err(ProcessError::critical_after_change_error)?;

    editor.edit().set_focus_object(Some(created))
        .context("分離先にフォーカスできません")
        .map_err(ProcessError::critical_after_change_error)?;

    Ok(())
}

/// 分離先の作成失敗時に元オブジェクトを復元する
fn recover_destination_creation_failure(
    editor: &Editor<'_>,
    object: ObjectHandle,
    original_layer: usize,
    original_start: usize,
    move_source_down: bool,
) -> ProcessError {
    if move_source_down && let Err(error) = editor.edit().move_object(object, original_layer, original_start)
    {
        return ProcessError::critical_after_change_error(
            anyhow::Error::from(error).context("元オブジェクトの位置を復元できません"),
        );
    }
    ProcessError::Failed
}

/// 指定オブジェクト群の基本効果を分離する
pub fn execute_basic(editor: &Editor<'_>, objects: &[ObjectHandle]) -> Summary {
    execute_basic_selected(editor, objects, None)
}

/// 選択項目を指定して基本効果を分離する
pub fn execute_basic_selected(
    editor: &Editor<'_>,
    objects: &[ObjectHandle],
    selected_items: Option<&HashSet<String>>,
) -> Summary {
    let mut summary = Summary {
        processed: objects.len(),
        ..Summary::default()
    };
    for &object in objects {
        match process_basic(editor, object, selected_items) {
            Ok(outcome) => {
                if outcome.changed {
                    summary.succeeded += 1;
                }
                for notice in outcome.notices {
                    summary.warning_notices.push(notice);
                }
                // 失敗はグループ単位ではなくオブジェクト単位で加算する
                if outcome.any_group_failed {
                    summary.failed += 1;
                }
            }
            Err(error) => record_error(&mut summary, error),
        }
    }
    crate::report::log_summary(&summary);
    summary
}

/// 基本効果分離の結果
struct BasicOutcome {
    notices: Vec<Notice>,
    any_group_failed: bool,
    changed: bool,
}

/// 1つのオブジェクトから基本効果を分離する
fn process_basic(
    editor: &Editor<'_>,
    object: ObjectHandle,
    selected_items: Option<&HashSet<String>>,
) -> Result<BasicOutcome, ProcessError> {
    let (snapshot, effects) = editor
        .inspect_with_effects(object)
        .map_err(ProcessError::skipped)?;
    let output_index = snapshot
        .effects
        .iter()
        .position(|effect| effect.effect_type == aviutl2::generic::EffectType::Output)
        .or_else(|| {
            snapshot
                .effects
                .iter()
                .position(|effect| effect.effect_type == aviutl2::generic::EffectType::Control)
        });
    let Some(output_index) = output_index else {
        return Err(ProcessError::skip_reason(Notice::NoSeparableBasicEffects));
    };
    let source_effect_name = snapshot.effects[output_index].name.as_str();
    let output_handle = effects[output_index];

    let mut values = std::collections::BTreeMap::new();
    for &item in BASIC_TRACKBAR_ITEMS {
        if selected_items.is_some_and(|selected| !selected.contains(item)) {
            continue;
        }
        if !editor.effect_item_available(source_effect_name, item) {
            continue;
        }
        let raw = editor
            .edit()
            .get_effect_item_value(output_handle, item)
            .map_err(ProcessError::skipped)?;
        let animated = editor
            .get_effect_item_animated(output_handle, item)
            .map_err(ProcessError::skipped)?;
        values.insert(
            item.to_string(),
            ItemValue {
                numeric: raw.trim().parse::<f64>().ok(),
                raw,
                animated,
            },
        );
    }
    // グループ値（座標の Group、回転中心の Group3）を選択対象とは別に読み込む
    for item in ["Group", "Group3"] {
        if !editor.effect_item_available(source_effect_name, item) {
            continue;
        }
        let raw = editor
            .edit()
            .get_effect_item_value(output_handle, item)
            .map_err(ProcessError::skipped)?;
        values.insert(
            item.to_string(),
            ItemValue {
                numeric: raw.trim().parse::<f64>().ok(),
                raw,
                animated: false,
            },
        );
    }

    let mut plan = basic::plan_selected(
        &values,
        editor.effect_available("回転中心@Basic_S"),
        selected_items,
    )
    .map_err(ProcessError::skipped)?;
    let mut supported_groups = Vec::new();
    for group in plan.groups {
        if !editor.effect_available(&group.effect_name) {
            continue;
        }
        if group
            .values
            .iter()
            .any(|(item, _)| !editor.effect_item_available(&group.effect_name, item))
        {
            continue;
        }
        supported_groups.push(group);
    }
    plan.groups = supported_groups;
    if plan.groups.is_empty() {
        return Err(ProcessError::skip_reason(
            plan.skipped
                .first()
                .cloned()
                .unwrap_or(Notice::NoSeparableBasicEffects),
        ));
    }

    let insert_at = fixed_part::additional_effect_start_index(&snapshot.effects);
    let mut insert_index = insert_at;
    let mut successful_groups = Vec::new();
    let mut group_failures = 0;
    let mut cleanup_failed = false;
    for group in &plan.groups {
        let created = match editor.edit().create_effect(object, &group.effect_name) {
            Ok(created) => created,
            Err(error) => {
                tracing::debug!(
                    "基本効果を作成できません ({}): {error:#}",
                    group.effect_name
                );
                group_failures += 1;
                continue;
            }
        };
        let mut group_failed = false;
        for (item, value) in &group.values {
            if let Err(error) = editor.edit().set_effect_item_value(created, item, value) {
                tracing::debug!("基本効果の項目を書き込めません ({item}): {error:#}");
                group_failed = true;
                break;
            }
        }
        // グループ値は元エフェクトの値を移管する（座標は Group、回転中心は pos）
        if !group_failed
            && let Some((item, value)) = &group.group_item
            && editor.effect_item_available(&group.effect_name, item)
            && let Err(error) = editor.edit().set_effect_item_value(created, item, value)
        {
            tracing::debug!("基本効果のグループ値を移管できません: {error:#}");
            group_failed = true;
        }
        if !group_failed && let Err(error) = editor.edit().move_effect(object, created, insert_index) {
            tracing::debug!("基本効果を移動できません: {error:#}");
            group_failed = true;
        }
        if group_failed {
            group_failures += 1;
            if let Err(error) = editor.edit().delete_effect(object, created) {
                tracing::debug!("失敗した基本効果を削除できません: {error:#}");
                // 中途半端なエフェクトが残るため、最後に重大失敗として扱う
                cleanup_failed = true;
            }
            continue;
        }
        insert_index += 1;
        successful_groups.push(group);
    }

    if successful_groups.is_empty() {
        if cleanup_failed {
            return Err(ProcessError::Critical);
        }
        return Ok(BasicOutcome {
            notices: plan.skipped.clone(),
            any_group_failed: group_failures > 0,
            changed: false,
        });
    }

    for group in &successful_groups {
        for (item, reset) in &group.resets {
            if let Err(error) = editor.edit().set_effect_item_value(output_handle, item, reset) {
                return Err(ProcessError::critical_after_change_error(
                    anyhow::Error::from(error)
                        .context(format!("基本効果のリセットを書き込めません ({item})")),
                ));
            }
        }
    }
    editor.edit().set_focus_object(Some(object))
        .context("オブジェクトにフォーカスできません")
        .map_err(ProcessError::critical_after_change_error)?;
    if cleanup_failed {
        return Err(ProcessError::Critical);
    }
    Ok(BasicOutcome {
        notices: plan.skipped.clone(),
        any_group_failed: group_failures > 0,
        changed: true,
    })
}

struct MergeSource {
    object: ObjectHandle,
    snapshot: ObjectSnapshot,
    indices: Vec<usize>,
    handles: Vec<EffectHandle>,
    intermediate_points_lost: bool,
}

struct MergeGroup {
    target: ObjectHandle,
    snapshot: ObjectSnapshot,
    sources: Vec<usize>,
}

struct PreparedMerge {
    target: ObjectHandle,
    snapshot: ObjectSnapshot,
    temp_object: ObjectHandle,
    sources: Vec<usize>,
    top_effect: EffectHandle,
    original_enable: bool,
}

/// 指定オブジェクトより上から結合先を探す
fn find_target_above(
    editor: &Editor<'_>,
    source: &ObjectSnapshot,
    excluded_objects: &[ObjectHandle],
) -> Option<(ObjectHandle, ObjectSnapshot)> {
    for layer in (0..source.layer).rev() {
        let mut candidates = Vec::new();
        let objects: Vec<ObjectHandle> = editor
            .edit()
            .layer(layer)
            .objects()
            .map(|(_, object)| object)
            .collect();
        for (index, object) in objects.into_iter().enumerate() {
            if excluded_objects.contains(&object) {
                continue;
            }
            if let Ok(snapshot) = editor.inspect(object) {
                candidates.push((index, object, snapshot));
            }
        }
        let target_index = merge::find_target_index(
            source,
            candidates
                .iter()
                .map(|(index, _, snapshot)| (*index, snapshot)),
        );
        if let Some(target_index) = target_index {
            // find_target_index が返した番号で候補を引き直す
            let Some((_, object, snapshot)) =
                candidates.iter().find(|(index, _, _)| *index == target_index)
            else {
                continue;
            };
            return Some((*object, snapshot.clone()));
        }
    }
    None
}

/// 通知に使う未翻訳のオブジェクト名を返す
fn object_raw_name(
    editor: &Editor<'_>,
    object: ObjectHandle,
    snapshot: &ObjectSnapshot,
) -> String {
    if let Ok(Some(name)) = editor.edit().get_object_name(object) {
        return name;
    }
    snapshot
        .effects
        .first()
        .map(|effect| effect.name.clone())
        .unwrap_or_default()
}

/// 選択オブジェクト群のエフェクトを上のオブジェクトへ結合する
pub fn execute_merge(
    editor: &Editor<'_>,
    selected_objects: &[ObjectHandle],
    request: &Request,
) -> Summary {
    let mut summary = Summary {
        processed: selected_objects.len(),
        ..Summary::default()
    };
    let mut sources = Vec::new();
    let mut groups: Vec<MergeGroup> = Vec::new();
    // 結合先から除外するのは結合元として受理済みのオブジェクトだけ
    let mut accepted_objects = Vec::new();

    for &object in selected_objects {
        let (snapshot, handles) = match editor.inspect_with_effects(object) {
            Ok(inspected) => inspected,
            Err(error) => {
                record_error(&mut summary, ProcessError::skipped(error));
                continue;
            }
        };
        let selection = match scope::resolve(
            &snapshot,
            &request.scope,
            request.anchor.as_ref(),
            Purpose::Merge,
        ) {
            Ok(selection) => selection,
            Err(error) => {
                record_error(&mut summary, ProcessError::skipped(error));
                continue;
            }
        };
        let selected_entries = selection
            .0
            .iter()
            .map(|&index| &snapshot.effects[index])
            .collect::<Vec<_>>();
        let Some((target_object, target_snapshot)) =
            find_target_above(editor, &snapshot, &accepted_objects)
        else {
            record_error(
                &mut summary,
                ProcessError::skip_reason(Notice::NoMergeTarget),
            );
            continue;
        };
        if let Some(effect) = selected_entries
            .iter()
            .find(|effect| !merge::supports_target_effect(&target_snapshot, effect))
        {
            record_error(
                &mut summary,
                ProcessError::skip_reason(Notice::CannotMerge {
                    destination: object_raw_name(editor, target_object, &target_snapshot),
                    subject: CannotMergeSubject::Effect(effect.name.clone()),
                }),
            );
            continue;
        }
        let intermediate_points_lost = snapshot.section_count > target_snapshot.section_count;
        let selected_handles = selection
            .0
            .iter()
            .map(|&index| handles[index])
            .collect::<Vec<_>>();
        let source_index = sources.len();
        sources.push(MergeSource {
            object,
            snapshot,
            indices: selection.0,
            handles: selected_handles,
            intermediate_points_lost,
        });
        accepted_objects.push(object);
        if let Some(group) = groups
            .iter_mut()
            .find(|group| group.target == target_object)
        {
            group.sources.push(source_index);
        } else {
            groups.push(MergeGroup {
                target: target_object,
                snapshot: target_snapshot,
                sources: vec![source_index],
            });
        }
    }

    if sources.is_empty() {
        crate::report::log_summary(&summary);
        return summary;
    }
    groups.sort_by_key(|group| (group.snapshot.layer, group.snapshot.start));

    // 仮オブジェクトを全オブジェクトの最大レイヤー+1 から配置する
    let max_layer = editor.edit().info.layer_max;

    let mut prepared = Vec::new();
    let mut temp_layer_floor = 0usize;
    for group in &groups {
        let mut source_refs = Vec::with_capacity(group.sources.len());
        for &source_index in &group.sources {
            let source = &sources[source_index];
            source_refs.push((&source.snapshot, source.indices.as_slice()));
        }
        let (alias_text, expected_names) =
            match merge::append_selected(&group.snapshot, &source_refs) {
                Ok(plan) => plan,
                Err(error) => {
                    tracing::debug!("結合用エイリアスを組み立てできません: {error:#}");
                    summary.skipped += group.sources.len();
                    continue;
                }
            };
        let range = FrameRange {
            start: group.snapshot.start,
            end: group.snapshot.end,
        };
        let length = group.snapshot.end - group.snapshot.start + 1;
        let start_layer = max_layer.saturating_add(1).max(temp_layer_floor);
        let temp_layer = editor.find_free_layer(start_layer, range);
        let temp_object =
            match editor.edit().create_object_from_alias(&alias_text, temp_layer, group.snapshot.start, length) {
                Ok(object) => object,
                Err(error) => {
                    tracing::debug!("仮オブジェクトを作成できません: {error:#}\nエイリアス:\n{alias_text}");
                    summary.failed += group.sources.len();
                    summary.undo_notice = true;
                    continue;
                }
            };
        if let Err(error) = editor.validate_created(temp_object, &expected_names) {
            tracing::debug!("仮オブジェクトのエフェクト一覧が一致しません: {error:#}\nエイリアス:\n{alias_text}");
            summary.failed += group.sources.len();
            summary.undo_notice = true;
            continue;
        }
        // 途中停止時の描画崩れを防ぐため先頭エフェクトの状態を控えて一時無効化する
        let (top_effect, original_enable) = match editor
            .edit()
            .get_effects(temp_object)
            .map_err(anyhow::Error::from)
            .and_then(|effects| {
                let first = *effects
                    .first()
                    .ok_or_else(|| anyhow::anyhow!("仮オブジェクトにエフェクトがありません"))?;
                let original_enable = editor.edit().get_effect_enable(first)?;
                editor.edit().set_effect_enable(first, false)?;
                Ok((first, original_enable))
            }) {
            Ok(state) => state,
            Err(error) => {
                tracing::debug!("仮オブジェクトの先頭エフェクトを無効化できません: {error:#}");
                summary.failed += group.sources.len();
                summary.undo_notice = true;
                continue;
            }
        };
        temp_layer_floor = temp_layer.saturating_add(1);
        prepared.push(PreparedMerge {
            target: group.target,
            snapshot: group.snapshot.clone(),
            temp_object,
            sources: group.sources.clone(),
            top_effect,
            original_enable,
        });
    }

    let mut applied_source_indices = Vec::new();
    for item in &prepared {
        let replace = editor
            .edit()
            .delete_object(item.target)
            .and_then(|()| {
                editor
                    .edit()
                    .move_object(item.temp_object, item.snapshot.layer, item.snapshot.start)
            })
            .map_err(|error| ("結合先を置き換えられません", error))
            .and_then(|()| {
                // 置き換えが成功した対象は先頭エフェクトの有効状態を復元する
                editor
                    .edit()
                    .set_effect_enable(item.top_effect, item.original_enable)
                    .map_err(|error| ("仮オブジェクトの先頭エフェクトを復元できません", error))
            });
        if let Err((stage, error)) = replace {
            tracing::debug!("{stage}: {error:#}");
            summary.failed += item.sources.len();
            summary.undo_notice = true;
            continue;
        }
        applied_source_indices.extend(
            item.sources
                .iter()
                .map(|&source_index| (source_index, item.temp_object)),
        );
    }

    let mut focus_target = None;
    for (source_index, target_object) in applied_source_indices {
        let source = &sources[source_index];
        let delete_object = merge::can_delete_source(&source.snapshot, &source.indices);
        let source_will_be_deleted = matches!(&delete_object, Ok(true));
        let apply: anyhow::Result<()> = match delete_object {
            Ok(true) => editor
                .edit()
                .delete_object(source.object)
                .map_err(anyhow::Error::from),
            Ok(false) => {
                let mut result = Ok(());
                for effect in source.handles.iter().rev() {
                    if let Err(error) = editor.edit().delete_effect(source.object, *effect) {
                        result = Err(anyhow::Error::from(error));
                        break;
                    }
                }
                result
            }
            Err(error) => Err(error),
        };
        if let Err(error) = apply {
            tracing::debug!("結合元を整理できません: {error:#}");
            summary.failed += 1;
            summary.undo_notice = true;
            continue;
        }
        if source.intermediate_points_lost {
            summary.warning_notices.push(Notice::IntermediatePointsLost);
        }
        if source_will_be_deleted {
            focus_target = Some(target_object);
        }
        summary.succeeded += 1;
    }
    if let Some(target) = focus_target
        && let Err(error) = editor.edit().set_focus_object(Some(target))
    {
        tracing::debug!("結合先にフォーカスできません: {error:#}");
        summary.failed += 1;
        // 置き換えと結合元の削除が完了しているため状態は変わっている
        summary.undo_notice = true;
    }
    crate::report::log_summary(&summary);
    summary
}

/// オブジェクトをレイヤーと開始フレームの順に並べ替える
pub fn order_objects(editor: &Editor<'_>, objects: &mut [ObjectHandle]) -> anyhow::Result<()> {
    let mut ordered = objects
        .iter()
        .copied()
        .map(|object| {
            let frame = editor.edit().get_object_layer_frame(object)?;
            Ok(((frame.layer, frame.start), object))
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    ordered.sort_by_key(|(key, _)| *key);
    for (target, (_, object)) in objects.iter_mut().zip(ordered) {
        *target = object;
    }
    Ok(())
}
