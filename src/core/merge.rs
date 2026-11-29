use anyhow::ensure;

use super::{alias, model::ObjectSnapshot};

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
        .min_by_key(|(index, candidate)| (candidate.start, source.layer - candidate.layer, *index))
        .map(|(index, _)| index)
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
        let parsed = alias::parse(&split.extracted)?;
        moved_names.extend(split.selected_names);
        sections.extend(parsed.sections);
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
    let all_movable = (movable_start..parsed.sections.len()).collect::<Vec<_>>();
    if selection != all_movable {
        return Ok(false);
    }
    Ok(true)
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
    use crate::core::model::{EffectEntry, EffectKind, ObjectFlags, ObjectSnapshot};

    fn snapshot(layer: usize, start: usize, end: usize) -> ObjectSnapshot {
        ObjectSnapshot {
            layer,
            start,
            end,
            alias: String::new(),
            effects: Vec::new(),
            name: None,
            layer_locked: false,
            flags: ObjectFlags::default(),
            video: true,
            audio: false,
            section_count: 1,
        }
    }

    fn alias(names: &[&str]) -> String {
        let mut alias = "[Object]\r\n".to_string();
        for (index, name) in names.iter().enumerate() {
            alias.push_str(&format!("[Object.{index}]\r\neffect.name={name}\r\n"));
        }
        alias
    }

    fn effects(names: &[(&str, EffectKind)]) -> Vec<EffectEntry> {
        names
            .iter()
            .enumerate()
            .map(|(index, (name, kind))| EffectEntry {
                index,
                name: (*name).into(),
                kind: *kind,
                enabled: true,
                locked: false,
                supports_video: true,
                supports_audio: true,
                supports_filter: true,
                supports_camera: false,
            })
            .collect()
    }

    #[test]
    fn target_is_earliest_overlapping_object_above_and_excludes_selected_objects() {
        let source = snapshot(4, 20, 40);
        let candidates = [
            (0, snapshot(3, 25, 30)),
            (1, snapshot(0, 10, 25)),
            (2, snapshot(1, 41, 60)),
        ];
        let target = find_target_index(
            &source,
            candidates
                .iter()
                .enumerate()
                .map(|(index, (_, snapshot))| (index, snapshot)),
            &[0],
        );
        assert_eq!(target, Some(1));
    }

    #[test]
    fn append_selected_keeps_target_then_sources_in_input_order() {
        let mut target = snapshot(0, 0, 10);
        target.alias = alias(&["Target"]);
        target.effects = effects(&[("Target", EffectKind::Filter)]);
        let mut first = snapshot(1, 0, 10);
        first.alias = alias(&["SourceA"]);
        first.effects = effects(&[("SourceA", EffectKind::Filter)]);
        let mut second = snapshot(2, 0, 10);
        second.alias = alias(&["SourceB"]);
        second.effects = effects(&[("SourceB", EffectKind::Filter)]);

        let (combined, names) =
            append_selected(&target, &[(&first, &[0]), (&second, &[0])]).unwrap();
        assert_eq!(names, ["Target", "SourceA", "SourceB"]);
        assert!(combined.contains("[Object.1]\r\neffect.name=SourceA\r\n"));
        assert!(combined.contains("[Object.2]\r\neffect.name=SourceB\r\n"));
    }

    #[test]
    fn source_objects_are_deleted_when_all_additional_effects_are_selected() {
        let names = ["フィルタオブジェクト", "出力", "FilterA", "FilterB"];
        let mut filter_object = snapshot(1, 0, 10);
        filter_object.alias = alias(&names);
        filter_object.effects = effects(&[
            ("フィルタオブジェクト", EffectKind::Input),
            ("出力", EffectKind::Output),
            ("FilterA", EffectKind::Filter),
            ("FilterB", EffectKind::Filter),
        ]);
        assert!(can_delete_source(&filter_object, &[2, 3]).unwrap());
        assert!(!can_delete_source(&filter_object, &[2]).unwrap());

        let mut normal_object = filter_object.clone();
        normal_object.effects[0].name = "動画ファイル".into();
        normal_object.alias = alias(&["動画ファイル", "出力", "FilterA", "FilterB"]);
        assert!(can_delete_source(&normal_object, &[2, 3]).unwrap());
    }
}
