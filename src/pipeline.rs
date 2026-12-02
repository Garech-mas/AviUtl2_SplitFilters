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
    /// 処理したオブジェクト数（サマリ表示の条件判定に使う）。
    pub processed: usize,
    /// Critical（処理を中断した失敗）が発生したか。
    pub critical: bool,
    /// 途中まで状態が変わった Critical か（汎用の Undo 告知を出す対象）。
    pub undo_notice: bool,
}

#[derive(Debug, Error)]
enum ProcessError {
    #[error("{0}")]
    Skipped(String),
    #[error("処理に失敗しました")]
    Failed,
    /// 途中まで状態が変わった失敗なら true（汎用の Undo 告知の対象）。
    /// 個別の理由文はログに出さないため、理由文字列は保持しない。
    #[error("処理に失敗しました")]
    Critical(bool),
}

impl ProcessError {
    /// anyhow のエラーをそのまま理由文字列にする変換はここに一本化する。
    /// 以前は同じ map_err クロージャが pipeline.rs 内に16回以上重複していた。
    fn skipped(error: anyhow::Error) -> Self {
        Self::Skipped(crate::report::translate_error(&error))
    }

    fn critical(_error: anyhow::Error) -> Self {
        Self::Critical(false)
    }
}

/// Skipped / Failed / Critical の集計を共通化する。
/// ログ出力は理由ごとに要否が決まっているため、ここでは次のものだけを出す:
/// - Skipped: 出力対象の理由（report::loggable_skip_reason）だけを、ラッパー文を付けず理由そのまま WARN で出す
/// - Failed: 個別には出さない（件数はサマリ側。単一オブジェクトの失敗は log_summary が「処理に失敗しました」で告知する）
/// - Critical: 途中まで状態が変わった場合のみ、log_summary が汎用の Undo 告知を出す
///
/// 戻り値が true のときは Critical なので呼び出し側はループを中断する。
fn record_error(summary: &mut Summary, error: ProcessError) -> bool {
    match error {
        ProcessError::Skipped(reason) => {
            summary.skipped += 1;
            if crate::report::loggable_skip_reason(&reason) {
                tracing::warn!("{reason}");
            }
            false
        }
        ProcessError::Failed => {
            summary.failed += 1;
            false
        }
        ProcessError::Critical(undo_notice) => {
            summary.failed += 1;
            summary.critical = true;
            summary.undo_notice |= undo_notice;
            true
        }
    }
}

/// execute_merge の「失敗を加算して critical を記録し、サマリを出して終了」を共通化する。
/// 以前は同じ5行のブロックが execute_merge 内に8回重複していた。
fn abort_merge(mut summary: Summary, failed: usize, undo_notice: bool) -> Summary {
    summary.failed += failed;
    summary.critical = true;
    summary.undo_notice |= undo_notice;
    crate::report::log_summary(&summary);
    summary
}

pub fn execute<P: EditorPort>(port: &P, objects: &[P::Object], request: &Request) -> Summary {
    let mut summary = Summary {
        processed: objects.len(),
        ..Summary::default()
    };
    for &object in objects {
        match process_one(port, object, request) {
            Ok(()) => summary.succeeded += 1,
            Err(error) => {
                if record_error(&mut summary, error) {
                    break;
                }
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
    let (snapshot, effect_handles) = port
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
        // 画像合成では映像対応フィルタだけを分離し、音声フィルタは元オブジェクトに残す。
        let video_selection = video_filter_selection(&snapshot, &selection);
        if video_selection.0.is_empty() {
            return Err(ProcessError::Skipped(
                "分離できるフィルタ効果がありません。".into(),
            ));
        }
        return process_one_with_selection(
            port,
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
                port,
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
            port,
            object,
            request,
            video_selection,
            snapshot,
            effect_handles,
        )?;
        let (snapshot, effect_handles) = port
            .inspect_with_effects(object)
            .map_err(|_| ProcessError::Critical(false))?;
        return process_one_with_selection(
            port,
            object,
            request,
            crate::core::model::Selection(audio_indices),
            snapshot,
            effect_handles,
        )
        .map_err(|_| ProcessError::Critical(true));
    }

    process_one_with_selection(port, object, request, selection, snapshot, effect_handles)
}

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

fn video_filter_selection(
    snapshot: &ObjectSnapshot,
    selection: &crate::core::model::Selection,
) -> crate::core::model::Selection {
    crate::core::model::Selection(
        selection
            .0
            .iter()
            .copied()
            .filter(|&index| {
                snapshot
                    .effects
                    .get(index)
                    .is_some_and(|effect| effect.flags.video)
            })
            .collect(),
    )
}

fn remap_indices_after_removal(indices: &[usize], removed: &[usize]) -> Vec<usize> {
    indices
        .iter()
        .map(|&index| index - removed.iter().filter(|&&removed_index| removed_index < index).count())
        .collect()
}

fn process_dual_media_group_controls<P: EditorPort>(
    port: &P,
    object: P::Object,
    request: &Request,
    snapshot: ObjectSnapshot,
    effect_handles: Vec<P::Effect>,
    video_selection: crate::core::model::Selection,
    audio_selection: crate::core::model::Selection,
) -> Result<(), ProcessError> {
    let range = destination::valid_frame_range(&snapshot)
        .map_err(ProcessError::skipped)?;
    // 音声・映像グループ制御を連続した2レイヤーに置き、元オブジェクトをその直下に配置する。
    // 元の位置から0～2レイヤー下へ押し出す候補を順に確認する。
    let mut placement = None;
    for (audio_layer, video_layer, source_layer) in
        dual_group_control_layer_candidates(snapshot.layer)
    {
        let audio_free = port
            .is_layer_free(audio_layer, range, Some(object))
            .map_err(ProcessError::skipped)?;
        if !audio_free {
            continue;
        }
        let video_free = port
            .is_layer_free(video_layer, range, Some(object))
            .map_err(ProcessError::skipped)?;
        if !video_free {
            continue;
        }
        let source_free = source_layer == snapshot.layer
            || port
                .is_layer_free(source_layer, range, Some(object))
                .map_err(ProcessError::skipped)?;
        if !source_free {
            continue;
        }
        placement = Some((audio_layer, video_layer, source_layer));
        break;
    }

    let (audio_layer, video_layer, source_layer) = placement.ok_or_else(|| {
        ProcessError::Skipped("空きレイヤーがありません。".into())
    })?;
    if source_layer != snapshot.layer {
        move_object_to_layer(port, object, &snapshot, source_layer)?;
    }

    let video_indices_after_audio =
        remap_indices_after_removal(&video_selection.0, &audio_selection.0);

    // 音声グループ制御を先に作成し、その下に通常のグループ制御を作成する。
    let original_snapshot = snapshot.clone();
    let mut current_snapshot = snapshot;
    current_snapshot.layer = source_layer;
    let current_handles = effect_handles;
    let restore_snapshot = current_snapshot.clone();
    if let Err(error) = process_one_with_selection_at(
        port,
        object,
        request,
        crate::core::model::Selection(audio_selection.0.clone()),
        current_snapshot,
        current_handles,
        SeparateOptions::at_layer(audio_layer, 2),
    ) {
        match error {
            error @ (ProcessError::Skipped(_) | ProcessError::Failed) => {
                if source_layer != original_snapshot.layer
                    && move_object_to_layer(
                        port,
                        object,
                        &restore_snapshot,
                        original_snapshot.layer,
                    )
                    .is_err()
                {
                    // 元オブジェクトの位置を復元できなかった（途中まで状態が変わった）。
                    return Err(ProcessError::Critical(true));
                }
                return Err(error);
            }
            ProcessError::Critical(notice) => return Err(ProcessError::Critical(notice)),
        }
    }

    // 音声側の分離は完了している。再解析に失敗した場合はエラーにせず、
    // 映像側の分離を諦めて正常終了する（一旦無視して続行する方針）。
    let Ok((current_snapshot, current_handles)) = port.inspect_with_effects(object) else {
        return Ok(());
    };
    let video_indices = video_indices_after_audio;
    process_one_with_selection_at(
        port,
        object,
        request,
        crate::core::model::Selection(video_indices),
        current_snapshot,
        current_handles,
        SeparateOptions::at_layer(video_layer, 1),
    )
    .map_err(|_| ProcessError::Critical(true))
}

fn move_object_to_layer<P: EditorPort>(
    port: &P,
    object: P::Object,
    snapshot: &ObjectSnapshot,
    target_layer: usize,
) -> Result<(), ProcessError> {
    port.move_object(object, target_layer, snapshot.start)
        .map_err(|_| ProcessError::Failed)
}

fn partition_media_selection(
    snapshot: &ObjectSnapshot,
    selection: &crate::core::model::Selection,
) -> Option<(crate::core::model::Selection, crate::core::model::Selection)> {
    let mut video = Vec::new();
    let mut audio = Vec::new();
    for &index in &selection.0 {
        let effect = snapshot.effects.get(index)?;
        match (effect.flags.video, effect.flags.audio) {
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

/// process_one_with_selection_at の配置指定。
/// 以前は (レイヤー, 元オブジェクトを下へずらすか) の素のタプルで、
/// 各要素の意味が呼び出し側から読み取れなかった。
#[derive(Debug, Clone, Copy)]
struct PlacementOverride {
    layer: usize,
    move_source_down: bool,
}

/// process_one_with_selection_at の追加オプション。
/// 引数が8個に膨らんでいたため、配置指定と音声グループ制御の対象レイヤー数を束ねた。
#[derive(Debug, Clone, Copy)]
struct SeparateOptions {
    placement_override: Option<PlacementOverride>,
    audio_group_target_layers: usize,
}

impl SeparateOptions {
    const DEFAULT: Self = Self {
        placement_override: None,
        audio_group_target_layers: 1,
    };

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

fn process_one_with_selection<P: EditorPort>(
    port: &P,
    object: P::Object,
    request: &Request,
    selection: crate::core::model::Selection,
    snapshot: ObjectSnapshot,
    effect_handles: Vec<P::Effect>,
) -> Result<(), ProcessError> {
    process_one_with_selection_at(
        port,
        object,
        request,
        selection,
        snapshot,
        effect_handles,
        SeparateOptions::DEFAULT,
    )
}

fn process_one_with_selection_at<P: EditorPort>(
    port: &P,
    object: P::Object,
    request: &Request,
    selection: crate::core::model::Selection,
    snapshot: ObjectSnapshot,
    effect_handles: Vec<P::Effect>,
    options: SeparateOptions,
) -> Result<(), ProcessError> {
    // エイリアスの解析はここで1回だけ行い、分割計画・分離先構築・音声用構築で共有する。
    // 以前は plan_split / split_alias / group_control_audio_alias がそれぞれ再解析していた。
    let parsed_alias = alias::parse(&snapshot.alias).map_err(ProcessError::skipped)?;
    let split = alias::plan_split_parsed(&snapshot, &selection, parsed_alias.clone())
        .map_err(ProcessError::skipped)?;
    let selected_entries = selection
        .0
        .iter()
        .map(|&index| {
            snapshot
                .effects
                .get(index)
                .cloned()
                .ok_or_else(|| ProcessError::Skipped("".into()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    destination::validate_media_support(request.destination, &selected_entries, &snapshot)
        .map_err(ProcessError::skipped)?;
    let normal_alias = destination::split_alias_parsed(
        request.destination,
        &snapshot,
        &split.selected_sections,
        &parsed_alias,
    )
    .map_err(ProcessError::skipped)?;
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
            destination::group_control_audio_alias_parsed(
                &split.selected_sections,
                options.audio_group_target_layers,
                &parsed_alias,
            )
            .map_err(ProcessError::skipped)?,
        )
    } else {
        None
    };
    // 選択フィルタがすべて音声向けなら、最初からグループ制御(音声)で作成する。
    // 以前は通常のグループ制御で試しに作って失敗してから作り直していた。
    let audio_first = request.destination == Destination::GroupControl
        && !selected_entries.is_empty()
        && selected_entries
            .iter()
            .all(|entry| entry.flags.audio && !entry.flags.video);
    let fallback_name = if audio_first {
        "グループ制御"
    } else {
        "グループ制御(音声)"
    };
    let (target_alias, fallback_alias) = if audio_first {
        created_names[0] = "グループ制御(音声)".into();
        (
            audio_group_alias.expect("グループ制御では音声用エイリアスを用意している"),
            Some(normal_alias),
        )
    } else {
        (normal_alias, audio_group_alias)
    };
    let range = destination::valid_frame_range(&snapshot)
        .map_err(ProcessError::skipped)?;
    let length = snapshot
        .end
        .checked_sub(snapshot.start)
        .and_then(|length| length.checked_add(1))
        .ok_or_else(|| ProcessError::Skipped("".into()))?;
    let selected_effects = selection
        .0
        .iter()
        .map(|&index| {
            effect_handles
                .get(index)
                .copied()
                .ok_or_else(|| ProcessError::Skipped("".into()))
        })
        .collect::<Result<Vec<_>, _>>()?;

    let destination_spec = destination::spec(request.destination);
    let (target_layer, move_source_down) = if let Some(placement) = options.placement_override {
        (placement.layer, placement.move_source_down)
    } else {
        match destination_spec.placement {
        Placement::NearestBelow => {
            let start_layer = snapshot
                .layer
                .checked_add(1)
                .ok_or_else(|| ProcessError::Skipped("".into()))?;
            let target = port
                .find_free_layer(start_layer, range)
                .map_err(ProcessError::skipped)?
                .ok_or_else(|| {
                    ProcessError::Skipped("空きレイヤーがありません。".into())
                })?;
            (target, false)
        }
        Placement::DirectlyAbove => {
            let above = snapshot.layer.checked_sub(1);
            if let Some(above) = above
                && port
                    .is_layer_free(above, range, Some(object))
                    .map_err(ProcessError::skipped)?
            {
                (above, false)
            } else {
                let below = snapshot
                    .layer
                    .checked_add(1)
                    .ok_or_else(|| ProcessError::Skipped("".into()))?;
                if port
                    .is_layer_free(below, range, Some(object))
                    .map_err(ProcessError::skipped)?
                {
                    (snapshot.layer, true)
                } else {
                    return Err(ProcessError::Skipped(
                        "空きレイヤーがありません。".into(),
                    ));
                }
            }
        }
        }
    };

    if move_source_down
        && port
            .move_object(object, snapshot.layer + 1, snapshot.start)
            .is_err()
    {
        return Err(ProcessError::Failed);
    }

    // 配置を自動決定した場合、作成に失敗したら次の空きレイヤーで再試行する。
    // 一括処理では、同一の編集セクション内で作成した直後のオブジェクトが
    // レイヤー列挙にまだ反映されず、同じレイヤーを掴んで「オブジェクトの重なり」で
    // 失敗することがあるため（実機テスト A-1 の NG 対応）。
    let mut target_layer = target_layer;
    let mut first_result =
        port.create_from_alias(&target_alias, target_layer, snapshot.start, length);
    if first_result.is_err()
        && options.placement_override.is_none()
        && destination_spec.placement == Placement::NearestBelow
    {
        let mut search_from = target_layer;
        for _ in 0..16 {
            let Ok(Some(next)) = port.find_free_layer(search_from + 1, range) else {
                break;
            };
            if next <= search_from {
                break;
            }
            search_from = next;
            match port.create_from_alias(&target_alias, next, snapshot.start, length) {
                Ok(created) => {
                    target_layer = next;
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
        Err(_first_error) => {
            if let Some(fallback_alias) = &fallback_alias {
                match port.create_from_alias(fallback_alias, target_layer, snapshot.start, length) {
                    Ok(created) => {
                        created_names[0] = fallback_name.into();
                        created
                    }
                    Err(_fallback_error) => {
                        return Err(recover_destination_creation_failure(
                            port,
                            object,
                            snapshot.layer,
                            snapshot.start,
                            move_source_down,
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
                ));
            }
        }
    };

    port.validate_created(created, &created_names)
        .map_err(|_| ProcessError::Critical(false))?;
    let created_effects = port
        .effect_handles(created)
        .map_err(|_| ProcessError::Critical(false))?;
    if created_effects.len() != created_names.len() {
        return Err(ProcessError::Critical(false));
    }
    for (effect, entry) in created_effects[fixed_count..].iter().zip(&selected_entries) {
        if port.set_effect_state(*effect, entry.enabled, entry.locked).is_err() {
            return Err(ProcessError::Critical(false));
        }
    }

    // フィルタ効果オブジェクトでは先頭フィルタを固定部分として残し、
    // 選択された追加フィルタだけを後ろから削除する。
    for effect in selected_effects.into_iter().rev() {
        if port.set_effect_state(effect, false, false).is_err() {
            return Err(ProcessError::Critical(false));
        }
        if port.delete_effect(object, effect).is_err() {
            // 分離先は作成済みで、元オブジェクト側のフィルタが残ったままになる。
            return Err(ProcessError::Critical(true));
        }
    }
    // 分離先の種類にかかわらず、最後に標準のオブジェクト名へ戻す。
    port.set_object_name_default(created)
        .map_err(|_| ProcessError::Critical(false))?;

    port.focus(created)
        .map_err(|_| ProcessError::Critical(false))?;

    Ok(())
}

fn recover_destination_creation_failure<P: EditorPort>(
    port: &P,
    object: P::Object,
    original_layer: usize,
    original_start: usize,
    move_source_down: bool,
) -> ProcessError {
    if move_source_down
        && port
            .move_object(object, original_layer, original_start)
            .is_err()
    {
        // 下へずらした元オブジェクトを戻せなかった（途中まで状態が変わった）。
        return ProcessError::Critical(true);
    }
    ProcessError::Failed
}

pub fn execute_basic<P: EditorPort>(port: &P, objects: &[P::Object]) -> Summary {
    execute_basic_selected(port, objects, None)
}

pub fn execute_basic_selected<P: EditorPort>(
    port: &P,
    objects: &[P::Object],
    selected_items: Option<&HashSet<String>>,
) -> Summary {
    let mut summary = Summary {
        processed: objects.len(),
        ..Summary::default()
    };
    for &object in objects {
        match process_basic(port, object, selected_items) {
            Ok((warnings, group_failures, changed)) => {
                if changed {
                    summary.succeeded += 1;
                }
                summary.warnings += warnings;
                summary.failed += group_failures;
            }
            Err(error) => {
                if record_error(&mut summary, error) {
                    break;
                }
            }
        }
    }
    crate::report::log_summary(&summary);
    summary
}

/// 基本効果の計画に残った「分離できなかった理由」のうち、
/// 出力対象のものだけを WARN で出し、表示した件数を返す。
/// 表示件数はサマリの警告件数（CMN-02）と一致させる。
fn count_displayed_warnings(plan: &crate::core::basic::BasicPlan) -> usize {
    let mut count = 0;
    for warning in &plan.skipped {
        if crate::report::loggable_skip_reason(warning) {
            tracing::warn!("{}", aviutl2::config::translate(warning));
            count += 1;
        }
    }
    count
}

fn process_basic<P: EditorPort>(
    port: &P,
    object: P::Object,
    selected_items: Option<&HashSet<String>>,
) -> Result<(usize, usize, bool), ProcessError> {
    let (snapshot, effects) = port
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
        return Err(ProcessError::Skipped(
            "分離できる基本効果がありません。".into(),
        ));
    };
    let source_effect_name = snapshot.effects[output_index].name.as_str();
    let output_handle = effects
        .get(output_index)
        .copied()
        .ok_or_else(|| ProcessError::Skipped("".into()))?;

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
            .map_err(ProcessError::skipped)?;
        let animated = port
            .get_effect_item_animated(output_handle, item)
            .map_err(ProcessError::skipped)?;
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
    .map_err(ProcessError::skipped)?;
    let mut supported_groups = Vec::new();
    for group in plan.groups {
        if !port.effect_available(&group.effect_name) {
            // この理由はログに出さないため、文言は持たない。
            plan.skipped.push(String::new());
            continue;
        }
        if group
            .values
            .iter()
            .any(|(item, _)| !port.effect_item_available(&group.effect_name, item))
        {
            plan.skipped.push(String::new());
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
                .unwrap_or_else(|| "分離できる基本効果がありません。".into()),
        ));
    }

    let insert_at = crate::core::fixed_part::additional_effect_start_index(
        &snapshot.effects,
        Purpose::Separate,
    );
    let mut insert_index = insert_at;
    let mut successful_groups = Vec::new();
    let mut group_failures = 0;
    for group in &plan.groups {
        let created = match port.create_effect(object, &group.effect_name) {
            Ok(created) => created,
            Err(_) => {
                // グループ単位の失敗はログに出さず、件数だけ数えて他のグループを続ける。
                group_failures += 1;
                continue;
            }
        };
        // グループ単位の失敗はログに出さず、追加分を削除して巻き戻し、
        // 件数だけ数えて他のグループの処理を続ける。
        let mut group_failed = false;
        for (item, value) in &group.values {
            if port.set_effect_item_value(created, item, value).is_err() {
                group_failed = true;
                break;
            }
        }
        // 分離先フィルタのトラックバーはグループ化を解除する（Group=0）。
        if !group_failed
            && port.effect_item_available(&group.effect_name, "Group")
            && port.set_effect_item_value(created, "Group", "0").is_err()
        {
            group_failed = true;
        }
        if !group_failed && port.move_effect(object, created, insert_index).is_err() {
            group_failed = true;
        }
        if group_failed {
            group_failures += 1;
            let _ = port.delete_effect(object, created);
            continue;
        }
        insert_index += 1;
        successful_groups.push(group);
    }

    if successful_groups.is_empty() {
        return Ok((count_displayed_warnings(&plan), group_failures, false));
    }

    let original_effect = &snapshot.effects[output_index];
    if port
        .set_effect_state(output_handle, original_effect.enabled, false)
        .is_err()
    {
        return Err(ProcessError::Critical(false));
    }
    for group in &successful_groups {
        for (item, reset) in &group.resets {
            if port.set_effect_item_value(output_handle, item, reset).is_err() {
                let _ = port.set_effect_state(
                    output_handle,
                    original_effect.enabled,
                    original_effect.locked,
                );
                return Err(ProcessError::Critical(false));
            }
        }
    }
    if port
        .set_effect_state(
            output_handle,
            original_effect.enabled,
            original_effect.locked,
        )
        .is_err()
    {
        return Err(ProcessError::Critical(false));
    }
    port.focus(object)
        .map_err(ProcessError::critical)?;
    Ok((count_displayed_warnings(&plan), group_failures, true))
}


struct MergeSource<O, E> {
    object: O,
    snapshot: ObjectSnapshot,
    indices: Vec<usize>,
    handles: Vec<E>,
}

/// ログ表示用のオブジェクト名。カスタム名があればそれを使い、
/// 標準名（カスタム名なし）の場合は先頭エフェクト名で代用する。
/// いずれも言語ファイルの [Effect] セクションで翻訳する。
fn object_display_name<P: EditorPort>(port: &P, object: P::Object, snapshot: &ObjectSnapshot) -> String {
    let name = port
        .object_name(object)
        .ok()
        .flatten()
        .or_else(|| snapshot.effects.first().map(|effect| effect.name.clone()))
        .unwrap_or_default();
    crate::report::translate_effect_name(&name)
}

pub fn execute_merge<P: EditorPort>(
    port: &P,
    selected_objects: &[P::Object],
    request: &Request,
) -> Summary {
    let mut summary = Summary {
        processed: selected_objects.len(),
        ..Summary::default()
    };
    let all_objects = match port.all_objects() {
        Ok(objects) => objects,
        Err(_) => {
            return abort_merge(summary, 1, false);
        }
    };
    let mut inspected = Vec::new();
    for object in all_objects {
        match port.inspect_with_effects(object) {
            Ok((snapshot, handles)) => inspected.push((object, snapshot, handles)),
            // 解析できないオブジェクトはログに出さず、選択対象ならスキップとして数えるだけにする。
            Err(_) if selected_objects.contains(&object) => {
                summary.skipped += 1;
            }
            Err(_) => {}
        }
    }

    let excluded = inspected
        .iter()
        .enumerate()
        .filter_map(|(index, (object, _, _))| {
            selected_objects.contains(object).then_some(index)
        })
        .collect::<Vec<_>>();
    let mut sources = Vec::new();
    let mut groups = std::collections::BTreeMap::<usize, Vec<usize>>::new();

    for &object in selected_objects {
        let Some((_, snapshot, handles)) = inspected
            .iter()
            .find(|(candidate, _, _)| *candidate == object)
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
                // ラッパー文は付けず、出力対象の理由だけをそのまま出す。
                let reason = crate::report::translate_error(&error);
                if crate::report::loggable_skip_reason(&reason) {
                    tracing::warn!("{reason}");
                }
                continue;
            }
        };
        // 以前は filter_map で範囲外インデックスを黙って捨てており、
        // 不完全な選択のままメディア対応判定と結合が進む可能性があった。
        // ハンドル取得側（下の selected_handles）と同じく、欠けたらスキップする。
        let Some(selected_entries) = selection
            .0
            .iter()
            .map(|&index| snapshot.effects.get(index))
            .collect::<Option<Vec<_>>>()
        else {
            summary.skipped += 1;
            continue;
        };
        // 結合先は「直上のオブジェクト」が原則。直上がメディア非対応の場合は
        // さらに上を探さずエラーにする（実機テスト B-4 の要望）。
        let target_index = crate::core::merge::find_target_index(
            snapshot,
            inspected
                .iter()
                .enumerate()
                .map(|(index, (_, candidate, _))| (index, candidate)),
            &excluded,
        );
        let Some(target_index) = target_index else {
            summary.skipped += 1;
            tracing::warn!(
                "{}",
                aviutl2::config::translate("結合できるオブジェクトがありません。")
            );
            continue;
        };
        if let Some(effect) = selected_entries.iter().find(|effect| {
            !crate::core::merge::supports_target_media(&inspected[target_index].1, effect)
        }) {
            // 結合先のメディア対応は処理を行う前の判定なので、失敗ではなくスキップとして数える。
            // 文言は分離側と同型（{出力先}に{種別}フィルタは結合できません）で、
            // 種別はエフェクトフラグから決める。
            summary.skipped += 1;
            tracing::warn!(
                "{}",
                crate::report::translate_format(
                    "{}に{}フィルタは結合できません。",
                    &[
                        object_display_name(
                            port,
                            inspected[target_index].0,
                            &inspected[target_index].1,
                        ),
                        crate::core::destination::media_category_label(&effect.flags),
                    ],
                )
            );
            continue;
        }
        let target_snapshot = &inspected[target_index].1;
        let selected_handles = selection
            .0
            .iter()
            .map(|&index| handles.get(index).copied())
            .collect::<Option<Vec<_>>>();
        let Some(selected_handles) = selected_handles else {
            summary.skipped += 1;
            continue;
        };
        // 警告は中間点の情報が失われる場合（結合元の区間数 > 結合先の区間数）のみ。
        if snapshot.section_count > target_snapshot.section_count {
            summary.warnings += 1;
            tracing::warn!(
                "{}",
                aviutl2::config::translate(
                    "中間点の区間数が減ったため、いくつかの値が失われた可能性があります。"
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
    // 仮オブジェクトの配置レイヤーの下限。同一セクション内では作成直後の
    // 仮オブジェクトがレイヤー列挙に反映されない場合があるため、
    // 前のグループで使ったレイヤーより上からは探さない（重なり失敗の回避）。
    let mut temp_layer_floor = 0usize;
    for (target_index, source_indices) in &groups {
        let (target_object, target_snapshot, _) = &inspected[*target_index];
        let mut source_refs = Vec::with_capacity(source_indices.len());
        for &source_index in source_indices {
            let source = &sources[source_index];
            source_refs.push((&source.snapshot, source.indices.as_slice()));
        }
        let (alias_text, expected_names) =
            match crate::core::merge::append_selected(target_snapshot, &source_refs) {
                Ok(plan) => plan,
                Err(_) => {
                    summary.skipped += source_indices.len();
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
                let effect = source.snapshot.effects.get(index);
                match effect {
                    Some(effect) => states.push((effect.enabled, effect.locked)),
                    None => {
                        return abort_merge(summary, 1, false);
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
            return abort_merge(summary, source_indices.len(), false);
        };
        let start_layer = inspected
            .iter()
            .map(|(_, snapshot, _)| snapshot.layer)
            .max()
            .unwrap_or(target_snapshot.layer)
            .saturating_add(1)
            .max(temp_layer_floor);
        let temp_layer = match port.find_free_layer(start_layer, range) {
            Ok(Some(layer)) => layer,
            Ok(None) => {
                summary.skipped += source_indices.len();
                continue;
            }
            Err(_) => {
                return abort_merge(summary, source_indices.len(), false);
            }
        };
        let temp_object = match port.create_from_alias(
            &alias_text,
            temp_layer,
            target_snapshot.start,
            length,
        ) {
            Ok(object) => object,
            Err(_) => {
                return abort_merge(summary, source_indices.len(), true);
            }
        };
        if port.validate_created(temp_object, &expected_names).is_err() {
            return abort_merge(summary, source_indices.len(), true);
        }
        let new_effects = match port.effect_handles(temp_object) {
            Ok(effects) if effects.len() == states.len() => effects,
            Ok(_) => {
                return abort_merge(summary, source_indices.len(), true);
            }
            Err(_) => {
                return abort_merge(summary, source_indices.len(), true);
            }
        };
        for (effect, (enabled, locked)) in new_effects.iter().zip(states) {
            if port.set_effect_state(*effect, enabled, locked).is_err() {
                return abort_merge(summary, source_indices.len(), true);
            }
        }
        temp_layer_floor = temp_layer.saturating_add(1);
        prepared.push((
            *target_object,
            target_snapshot.clone(),
            temp_object,
            source_indices.clone(),
        ));
    }

    let mut applied_source_indices = Vec::new();
    for (target_object, target_snapshot, temp_object, source_indices) in &prepared {
        if port
            .delete_object(*target_object)
            .and_then(|()| {
                port.move_object(*temp_object, target_snapshot.layer, target_snapshot.start)
            })
            .is_err()
        {
            summary.failed += source_indices.len();
            summary.critical = true;
            summary.undo_notice = true;
            break;
        }
        applied_source_indices.extend(
            source_indices
                .iter()
                .map(|&source_index| (source_index, *temp_object)),
        );
    }

    let mut focus_target = None;
    if !summary.critical {
        for (source_index, target_object) in applied_source_indices {
            let source = &sources[source_index];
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
            if apply.is_err() {
                summary.failed += 1;
                summary.critical = true;
                summary.undo_notice = true;
                break;
            }
            if source_will_be_deleted {
                focus_target = Some(target_object);
            }
            summary.succeeded += 1;
        }
    }
    if !summary.critical
        && let Some(target) = focus_target
        && port.focus(target).is_err()
    {
        summary.failed += 1;
        summary.critical = true;
    }
    crate::report::log_summary(&summary);
    summary
}

pub fn order_objects<P: EditorPort>(port: &P, objects: &mut [P::Object]) -> anyhow::Result<()> {
    let mut ordered = objects
        .iter()
        .copied()
        .map(|object| {
            let position = port.object_position(object)?;
            Ok((position, object))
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
    #[test]
    fn dual_group_control_indices_are_remapped_after_audio_removal() {
        assert_eq!(remap_indices_after_removal(&[0, 2, 4], &[1, 3]), vec![0, 1, 2]);
    }

    #[test]
    fn dual_group_control_indices_are_remapped_after_video_removal() {
        assert_eq!(remap_indices_after_removal(&[1, 3, 5], &[0, 2, 4]), vec![0, 1, 2]);
    }

    #[test]
    fn dual_group_control_candidates_support_middle_layer_layout() {
        assert_eq!(
            dual_group_control_layer_candidates(1),
            vec![(0, 1, 2), (1, 2, 3)]
        );
    }

    #[test]
    fn image_composite_selection_ignores_audio_only_filters() {
        let snapshot = ObjectSnapshot {
            layer: 0,
            start: 0,
            end: 10,
            alias: String::new(),
            effects: [(true, false), (false, true), (true, true)]
                .into_iter()
                .enumerate()
                .map(|(index, (supports_video, supports_audio))| EffectEntry {
                    index,
                    name: format!("Filter{index}"),
                    effect_type: aviutl2::generic::EffectType::Filter,
                    enabled: true,
                    locked: false,
                    flags: aviutl2::generic::EffectFlag::from_bits((supports_video as i32) | ((supports_audio as i32) << 1) | ((true as i32) << 2) | ((false as i32) << 3)),
                })
                .collect(),
            section_count: 1,
        };
        assert_eq!(
            video_filter_selection(&snapshot, &crate::core::model::Selection(vec![0, 1, 2])).0,
            vec![0, 2]
        );
    }

    use super::*;
    use crate::core::model::EffectEntry;
    use std::cell::RefCell;

    #[test]
    fn all_selection_keeps_first_filter_of_filter_effect_object() {
        let snapshot = ObjectSnapshot {
            layer: 0,
            start: 0,
            end: 10,
            alias: String::new(),
            effects: ["基底フィルタ", "ぼかし", "色調補正"]
                .into_iter()
                .enumerate()
                .map(|(index, name)| EffectEntry {
                    index,
                    name: name.into(),
                    effect_type: aviutl2::generic::EffectType::Filter,
                    enabled: true,
                    locked: false,
                    flags: aviutl2::generic::EffectFlag::from_bits((true as i32) | ((false as i32) << 1) | ((true as i32) << 2) | ((false as i32) << 3)),
                })
                .collect(),
            section_count: 1,
        };

        let selection = crate::core::scope::resolve(
            &snapshot,
            &crate::core::scope::Scope::All,
            None,
            crate::core::model::Purpose::Separate,
        )
        .unwrap();
        assert_eq!(selection.0, [1, 2]);
    }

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
                    effect_type: aviutl2::generic::EffectType::Filter,
                    enabled: true,
                    locked: false,
                    flags: aviutl2::generic::EffectFlag::from_bits((supports_video as i32) | ((supports_audio as i32) << 1) | ((true as i32) << 2) | ((false as i32) << 3)),
                })
                .collect(),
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
                    effect_type: aviutl2::generic::EffectType::Filter,
                    enabled: true,
                    locked: false,
                    flags: aviutl2::generic::EffectFlag::from_bits((supports_video as i32) | ((supports_audio as i32) << 1) | ((true as i32) << 2) | ((false as i32) << 3)),
                })
                .collect(),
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
                    effect_type: if self.source_name == "グループ制御" {
                        aviutl2::generic::EffectType::Control
                    } else {
                        aviutl2::generic::EffectType::Output
                    },
                    flags: aviutl2::generic::EffectFlag::from_bits(7),
                    enabled: true,
                    locked: false,
                }],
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

        fn set_object_name_default(&self, _: usize) -> anyhow::Result<()> {
            Ok(())
        }

        fn move_object(&self, _: usize, _: usize, _: usize) -> anyhow::Result<()> {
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
