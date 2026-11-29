use anyhow::{Context, ensure};

use super::model::{ObjectSnapshot, Selection};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AliasSection {
    pub effect_name: String,
    body: String,
}

impl AliasSection {
    pub fn with_index(&self, index: usize) -> String {
        format!("[Object.{index}]{}", self.body)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedAlias {
    pub header: String,
    pub sections: Vec<AliasSection>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitAliases {
    pub retained: String,
    pub extracted: String,
    pub selected_names: Vec<String>,
    pub selected_sections: Vec<AliasSection>,
}

pub fn parse(alias: &str) -> anyhow::Result<ParsedAlias> {
    let mut starts = Vec::new();
    for (index, _) in alias.match_indices("[Object.") {
        if index != 0 && alias.as_bytes().get(index - 1) != Some(&b'\n') {
            continue;
        }
        let end = alias[index..]
            .find(']')
            .map(|offset| index + offset)
            .context("エイリアスのObject見出しが不正です")?;
        let object_index = alias[index + "[Object.".len()..end]
            .parse::<usize>()
            .context("エイリアスのObject番号が不正です")?;
        starts.push((index, end + 1, object_index));
    }
    ensure!(
        !starts.is_empty(),
        "オブジェクトのエイリアスを解析できません"
    );

    let mut sections = Vec::with_capacity(starts.len());
    for (position, &(start, header_end, index)) in starts.iter().enumerate() {
        ensure!(
            index == position,
            "エイリアスのObject番号が連続していません"
        );
        let end = starts
            .get(position + 1)
            .map(|(start, _, _)| *start)
            .unwrap_or(alias.len());
        let raw = &alias[start..end];
        let body = &raw[header_end - start..];
        let effect_name = raw
            .lines()
            .find_map(|line| line.strip_prefix("effect.name="))
            .context("エイリアスにeffect.nameがありません")?
            .to_string();
        sections.push(AliasSection {
            effect_name,
            body: body.to_string(),
        });
    }

    let header = alias[..starts[0].0].to_string();
    ensure!(
        header
            .lines()
            .any(|line| line.trim_end_matches('\r') == "[Object]"),
        "エイリアスにObjectヘッダーがありません"
    );
    Ok(ParsedAlias { header, sections })
}

pub fn plan_split(
    snapshot: &ObjectSnapshot,
    selection: &Selection,
) -> anyhow::Result<SplitAliases> {
    let parsed = parse(&snapshot.alias)?;
    ensure!(
        parsed.sections.len() == snapshot.effects.len(),
        "エフェクト一覧とエイリアスの項目数が一致しません"
    );
    for (index, (effect, section)) in snapshot.effects.iter().zip(&parsed.sections).enumerate() {
        ensure!(
            effect.index == index && effect.name == section.effect_name,
            "エフェクト一覧とエイリアスの順序が一致しません"
        );
    }

    let mut selected = vec![false; parsed.sections.len()];
    for &index in &selection.0 {
        let selected_slot = selected
            .get_mut(index)
            .context("抽出対象のエフェクト位置が不正です")?;
        ensure!(!*selected_slot, "抽出対象のエフェクトが重複しています");
        *selected_slot = true;
    }

    let extracted_sections = parsed
        .sections
        .iter()
        .zip(&selected)
        .filter_map(|(section, selected)| selected.then_some(section))
        .collect::<Vec<_>>();
    ensure!(
        !extracted_sections.is_empty(),
        "分離対象のフィルタ効果がありません"
    );

    Ok(SplitAliases {
        retained: rebuild(&parsed.header, &parsed.sections, &selected, false),
        extracted: rebuild(&parsed.header, &parsed.sections, &selected, true),
        selected_names: extracted_sections
            .iter()
            .map(|section| section.effect_name.clone())
            .collect(),
        selected_sections: extracted_sections.into_iter().cloned().collect(),
    })
}

pub fn compose(header: &str, prefix_sections: &[&str], sections: &[AliasSection]) -> String {
    let mut alias = header.to_string();
    for (index, section) in prefix_sections.iter().enumerate() {
        alias.push_str(&format!("[Object.{index}]\r\n{section}"));
    }
    let start = prefix_sections.len();
    for (index, section) in sections.iter().enumerate() {
        alias.push_str(&section.with_index(start + index));
    }
    alias
}

fn rebuild(header: &str, sections: &[AliasSection], selected: &[bool], extracted: bool) -> String {
    let mut alias = header.to_string();
    let mut output_index = 0;
    for (section, is_selected) in sections.iter().zip(selected) {
        if *is_selected != extracted {
            continue;
        }
        alias.push_str(&format!("[Object.{output_index}]"));
        alias.push_str(&section.body);
        output_index += 1;
    }
    alias
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::model::{EffectEntry, EffectKind};

    #[test]
    fn split_reindexes_sections_without_reformatting_their_contents() {
        let alias = "[Object]\r\n[Object.0]\r\neffect.name=A\r\nunknown.key=  x  \r\n[Object.1]\r\neffect.name=B\nitem=1\n";
        let snapshot = ObjectSnapshot {
            layer: 0,
            start: 0,
            end: 10,
            alias: alias.into(),
            effects: ["A", "B"]
                .into_iter()
                .enumerate()
                .map(|(index, name)| EffectEntry {
                    index,
                    name: name.into(),
                    kind: EffectKind::Filter,
                    enabled: true,
                    locked: false,
                    supports_video: true,
                    supports_audio: true,
                    supports_filter: true,
                    supports_camera: false,
                })
                .collect(),
            name: None,
            layer_locked: false,
            flags: Default::default(),
            video: true,
            audio: false,
            section_count: 1,
        };
        let split = plan_split(&snapshot, &Selection(vec![1])).unwrap();
        assert_eq!(split.selected_names, ["B"]);
        assert_eq!(
            split.retained,
            "[Object]\r\n[Object.0]\r\neffect.name=A\r\nunknown.key=  x  \r\n"
        );
        assert_eq!(
            split.extracted,
            "[Object]\r\n[Object.0]\r\neffect.name=B\nitem=1\n"
        );
    }
}
