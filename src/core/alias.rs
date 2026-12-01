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
    plan_split_parsed(snapshot, selection, parse(&snapshot.alias)?)
}

/// 解析済みエイリアスを受け取る版。同一エイリアスを複数回使う呼び出し側
/// （pipeline の分離処理など）が再解析を避けるために使う。
pub fn plan_split_parsed(
    snapshot: &ObjectSnapshot,
    selection: &Selection,
    parsed: ParsedAlias,
) -> anyhow::Result<SplitAliases> {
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
        selected_sections: extracted_sections
            .into_iter()
            .map(|section| AliasSection {
                effect_name: section.effect_name.clone(),
                body: ungroup_body(&section.body),
            })
            .collect(),
    })
}

/// 分離先のフィルタはトラックバーのグループ化を解除する（Group=0）。
/// 元オブジェクトでのグループ番号は、分離先では元のグループ相手がいないため
/// 意味を持たない（実機テスト C-1-6 の要望）。
fn ungroup_body(body: &str) -> String {
    let mut result = String::with_capacity(body.len());
    for line in body.split_inclusive('\n') {
        let content = line.trim_end_matches(['\r', '\n']);
        if content.split_once('=').is_some_and(|(key, _)| key == "Group") {
            result.push_str("Group=0");
            result.push_str(&line[content.len()..]);
        } else {
            result.push_str(line);
        }
    }
    result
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
        if extracted {
            alias.push_str(&ungroup_body(&section.body));
        } else {
            alias.push_str(&section.body);
        }
        output_index += 1;
    }
    alias
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::model::EffectEntry;

    #[test]
    fn extracted_sections_have_trackbar_group_cleared() {
        let alias = "[Object]\r\n[Object.0]\r\neffect.name=A\r\nGroup=2\r\nvalue=1\r\n[Object.1]\r\neffect.name=B\r\nGroup=3\r\nitem=1\r\n";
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
                    effect_type: aviutl2::generic::EffectType::Filter,
                    enabled: true,
                    locked: false,
                    flags: aviutl2::generic::EffectFlag::from_bits(7),
                })
                .collect(),
            section_count: 1,
        };
        let split = plan_split(&snapshot, &Selection(vec![1])).unwrap();
        // 分離先は Group=0 に解除される
        assert!(split.extracted.contains("Group=0"));
        assert!(!split.extracted.contains("Group=3"));
        assert_eq!(
            split.selected_sections[0].with_index(0),
            "[Object.0]\r\neffect.name=B\r\nGroup=0\r\nitem=1\r\n"
        );
        // 元に残る側はグループ番号を保持する
        assert!(split.retained.contains("Group=2"));
    }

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
                    effect_type: aviutl2::generic::EffectType::Filter,
                    enabled: true,
                    locked: false,
                    flags: aviutl2::generic::EffectFlag::from_bits((true as i32) | ((true as i32) << 1) | ((true as i32) << 2) | ((false as i32) << 3)),
                })
                .collect(),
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
