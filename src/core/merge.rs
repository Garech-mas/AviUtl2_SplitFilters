use anyhow::ensure;

use super::{alias, model::ObjectSnapshot};

pub fn supports_target_media(
    target: &ObjectSnapshot,
    effect: &super::model::EffectEntry,
) -> bool {
    // 対象オブジェクトのメディア対応は1つ目・2つ目のエフェクトから判定する。
    if effect.flags.camera {
        target.supports_camera()
    } else {
        (target.supports_video() && effect.flags.video)
            || (target.supports_audio() && effect.flags.audio)
    }
}

pub fn find_target_index<'a>(
    source: &ObjectSnapshot,
    candidates: impl IntoIterator<Item = (usize, &'a ObjectSnapshot)>,
    excluded_indices: &[usize],
) -> Option<usize> {
    candidates
        .into_iter()
        .filter(|(index, candidate)| {
            !excluded_indices.contains(index)
                && candidate.layer < source.layer
                && candidate.start <= source.end
                && source.start <= candidate.end
        })
        .min_by_key(|(index, candidate)| (source.layer - candidate.layer, candidate.start, *index))
        .map(|(index, _)| index)
}

pub fn find_compatible_target_index<'a>(
    source: &ObjectSnapshot,
    candidates: impl IntoIterator<Item = (usize, &'a ObjectSnapshot)>,
    excluded_indices: &[usize],
    effects: &[&super::model::EffectEntry],
) -> Option<usize> {
    // 除外・レイヤー・重なり判定は find_target_index 側に一本化する。
    // 以前はここでも同じ条件で事前フィルタし、find_target_index が
    // 再度同じ判定を行う二重構造になっていた（条件がずれる危険がある）。
    find_target_index(
        source,
        candidates.into_iter().filter(|(_, candidate)| {
            effects
                .iter()
                .all(|effect| supports_target_media(candidate, effect))
        }),
        excluded_indices,
    )
}

pub fn append_selected(
    target: &ObjectSnapshot,
    sources: &[(&ObjectSnapshot, &[usize])],
) -> anyhow::Result<(String, Vec<String>)> {
    let target_alias = alias::parse(&target.alias)?;
    let mut sections = target_alias.sections;
    let mut moved_names = Vec::new();
    for (source, selection) in sources {
        let split = alias::plan_split(source, &super::model::Selection(selection.to_vec()))?;
        moved_names.extend(split.selected_names);
        sections.extend(split.selected_sections);
    }
    ensure!(
        !moved_names.is_empty(),
        "結合対象のフィルタ効果がありません"
    );

    let mut rebuilt = target_alias.header;
    for (index, section) in sections.iter().enumerate() {
        rebuilt.push_str(&section.with_index(index));
    }
    let names = sections
        .iter()
        .map(|section| section.effect_name.clone())
        .collect();
    Ok((rebuilt, names))
}

pub fn can_delete_source(snapshot: &ObjectSnapshot, selection: &[usize]) -> anyhow::Result<bool> {
    let parsed = alias::parse(&snapshot.alias)?;
    let movable_start = super::fixed_part::additional_effect_start_index(
        &snapshot.effects,
        super::model::Purpose::Merge,
    );
    ensure!(
        movable_start <= parsed.sections.len(),
        "オブジェクト構造が不正です"
    );
    let expected_len = parsed.sections.len() - movable_start;
    Ok(selection.len() == expected_len
        && selection
            .iter()
            .enumerate()
            .all(|(offset, &index)| index == movable_start + offset))
}

pub fn selected_indices(
    snapshot: &ObjectSnapshot,
    scope: &super::scope::Scope,
    anchor: Option<&super::model::Anchor>,
) -> anyhow::Result<Vec<usize>> {
    let selection = super::scope::resolve(snapshot, scope, anchor, super::model::Purpose::Merge)?;
    ensure!(
        !selection.0.is_empty(),
        "結合対象のフィルタ効果がありません"
    );
    Ok(selection.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::model::{EffectEntry, ObjectSnapshot};
    use aviutl2::generic::{EffectFlag, EffectType};

    fn effect(name: &str, kind: EffectType, video: bool, audio: bool, camera: bool) -> EffectEntry {
        let bits = (video as i32)
            | ((audio as i32) << 1)
            | (1 << 2)
            | ((camera as i32) << 3);
        let flags = EffectFlag::from_bits(bits);
        EffectEntry {
            index: 0,
            name: name.into(),
            effect_type: kind,
            flags,
            enabled: true,
            locked: false,
        }
    }

    fn snapshot(layer: usize, effects: Vec<EffectEntry>) -> ObjectSnapshot {
        ObjectSnapshot {
            layer,
            start: 0,
            end: 10,
            alias: String::new(),
            effects,
            section_count: 1,
        }
    }

    fn alias(names: &[&str]) -> String {
        let mut text = "[Object]\r\n".to_string();
        for (index, name) in names.iter().enumerate() {
            text.push_str(&format!("[Object.{index}]\r\neffect.name={name}\r\n"));
        }
        text
    }

    fn named_effects(names: &[(&str, EffectType)]) -> Vec<EffectEntry> {
        names
            .iter()
            .enumerate()
            .map(|(index, (name, effect_type))| {
                EffectEntry {
                    index,
                    name: (*name).into(),
                    effect_type: *effect_type,
                    flags: EffectFlag::from_bits(7),
                    enabled: true,
                    locked: false,
                }
            })
            .collect()
    }

    #[test]
    fn second_output_flags_override_first_effect_flags() {
        let target = snapshot(0, vec![
            effect("Input", EffectType::Input, true, true, true),
            effect("Output", EffectType::Output, false, true, false),
        ]);
        assert!(!target.supports_video());
        assert!(target.supports_audio());
        assert!(!target.supports_camera());
        assert!(!supports_target_media(&target, &effect("Video", EffectType::Filter, true, false, false)));
        assert!(supports_target_media(&target, &effect("Audio", EffectType::Filter, false, true, false)));
    }

    #[test]
    fn second_non_output_uses_first_effect_flags() {
        let target = snapshot(0, vec![
            effect("Input", EffectType::Input, true, false, true),
            effect("Filter", EffectType::Filter, false, true, false),
        ]);
        assert!(target.supports_video());
        assert!(!target.supports_audio());
        assert!(target.supports_camera());
        assert!(supports_target_media(&target, &effect("Camera", EffectType::Filter, false, false, true)));
    }

    #[test]
    fn missing_second_effect_uses_first_effect_flags() {
        let target = snapshot(0, vec![effect("AudioInput", EffectType::Input, false, true, false)]);
        assert!(!target.supports_video());
        assert!(target.supports_audio());
        assert!(supports_target_media(&target, &effect("AudioFilter", EffectType::Filter, false, true, false)));
    }

    #[test]
    fn control_only_object_is_not_a_media_target() {
        let target = snapshot(0, vec![effect("Control", EffectType::Control, false, false, false)]);
        assert!(!supports_target_media(&target, &effect("Video", EffectType::Filter, true, false, false)));
    }

    #[test]
    fn nearest_compatible_target_is_selected() {
        let source = snapshot(4, vec![]);
        let near = snapshot(3, vec![effect("AudioInput", EffectType::Input, false, true, false)]);
        let far = snapshot(1, vec![effect("VideoInput", EffectType::Input, true, false, false)]);
        let selected = find_compatible_target_index(
            &source,
            [(0, &near), (1, &far)],
            &[],
            &[&effect("VideoFilter", EffectType::Filter, true, false, false)],
        );
        assert_eq!(selected, Some(1));
    }
    #[test]
    fn target_is_earliest_overlapping_object_above_and_excludes_selected_objects() {
        let mut source = snapshot(4, vec![]);
        source.start = 20;
        source.end = 40;
        let mut selected = snapshot(3, vec![]);
        selected.start = 25;
        selected.end = 30;
        let mut earlier = snapshot(0, vec![]);
        earlier.start = 10;
        earlier.end = 25;
        let mut non_overlapping = snapshot(1, vec![]);
        non_overlapping.start = 41;
        non_overlapping.end = 60;
        let candidates = [(0, selected), (1, earlier), (2, non_overlapping)];
        let target = find_target_index(
            &source,
            candidates.iter().map(|(index, item)| (*index, item)),
            &[0],
        );
        assert_eq!(target, Some(1));
    }

    #[test]
    fn append_selected_keeps_target_then_sources_in_input_order() {
        let mut target = snapshot(0, named_effects(&[("Target", EffectType::Filter)]));
        target.alias = alias(&["Target"]);
        let mut first = snapshot(1, named_effects(&[("SourceA", EffectType::Filter)]));
        first.alias = alias(&["SourceA"]);
        let mut second = snapshot(2, named_effects(&[("SourceB", EffectType::Filter)]));
        second.alias = alias(&["SourceB"]);

        let (combined, names) = append_selected(&target, &[(&first, &[0]), (&second, &[0])]).unwrap();
        assert_eq!(names, ["Target", "SourceA", "SourceB"]);
        assert!(combined.contains("[Object.1]\r\neffect.name=SourceA\r\n"));
        assert!(combined.contains("[Object.2]\r\neffect.name=SourceB\r\n"));
    }

    #[test]
    fn source_objects_are_deleted_when_all_additional_effects_are_selected() {
        let names = ["フィルタオブジェクト", "出力", "FilterA", "FilterB"];
        let mut filter_object = snapshot(1, named_effects(&[
            ("フィルタオブジェクト", EffectType::Input),
            ("出力", EffectType::Output),
            ("FilterA", EffectType::Filter),
            ("FilterB", EffectType::Filter),
        ]));
        filter_object.alias = alias(&names);
        assert!(can_delete_source(&filter_object, &[2, 3]).unwrap());
        assert!(!can_delete_source(&filter_object, &[2]).unwrap());

        let mut normal_object = filter_object.clone();
        normal_object.effects[0].name = "動画ファイル".into();
        normal_object.alias = alias(&["動画ファイル", "出力", "FilterA", "FilterB"]);
        assert!(can_delete_source(&normal_object, &[2, 3]).unwrap());
    }

    #[test]
    fn filter_effect_object_is_deleted_only_when_its_base_and_all_other_filters_are_merged() {
        let mut filter_object = snapshot(1, named_effects(&[
            ("Base", EffectType::Filter),
            ("ExtraA", EffectType::Filter),
            ("ExtraB", EffectType::Filter),
        ]));
        filter_object.alias = alias(&["Base", "ExtraA", "ExtraB"]);
        assert!(!can_delete_source(&filter_object, &[1, 2]).unwrap());
        assert!(can_delete_source(&filter_object, &[0, 1, 2]).unwrap());
    }

}
