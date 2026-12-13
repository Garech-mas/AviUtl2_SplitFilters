use super::{alias, model::ObjectSnapshot};

/// 対象エフェクトを結合先に追加できるか判定する
pub fn supports_target_effect(target: &ObjectSnapshot, effect: &super::model::EffectEntry) -> bool {
    if super::fixed_part::is_filter_object(&target.effects) {
        return effect.flags.as_filter;
    }
    (target.supports_video() && effect.flags.video)
        || (target.supports_audio() && effect.flags.audio)
        || (target.supports_camera() && effect.flags.camera)
}

/// 条件に合う結合先候補の番号を返す
pub fn find_target_index<'a>(
    source: &ObjectSnapshot,
    candidates: impl IntoIterator<Item = (usize, &'a ObjectSnapshot)>,
) -> Option<usize> {
    candidates
        .into_iter()
        .filter(|(_, candidate)| candidate.start <= source.end && source.start <= candidate.end)
        .min_by_key(|(index, candidate)| (candidate.start, *index))
        .map(|(index, _)| index)
}

/// 選択エフェクトを結合先エイリアスへ追加する
pub fn append_selected(
    target: &ObjectSnapshot,
    sources: &[(&ObjectSnapshot, &[usize])],
) -> anyhow::Result<(String, Vec<String>)> {
    let target_alias = alias::parse(&target.alias)?;
    let mut sections = target_alias.sections;
    for (source, selection) in sources {
        let moved_sections =
            alias::plan_split(source, &super::model::SelEffectRange(selection.to_vec()))?;
        sections.extend(moved_sections);
    }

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

/// 結合後のオブジェクトが削除対象になっているかを調べる
pub fn can_delete_source(snapshot: &ObjectSnapshot, selection: &[usize]) -> anyhow::Result<bool> {
    let parsed = alias::parse(&snapshot.alias)?;
    if super::fixed_part::is_filter_object(&snapshot.effects) {
        return Ok((1..parsed.sections.len()).all(|index| selection.contains(&index)));
    }
    let movable_start = super::fixed_part::additional_effect_start_index(&snapshot.effects);
    let expected_len = parsed.sections.len().saturating_sub(movable_start);
    Ok(selection.len() == expected_len
        && selection
            .iter()
            .enumerate()
            .all(|(offset, &index)| index == movable_start + offset))
}
