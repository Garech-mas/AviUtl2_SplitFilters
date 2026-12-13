use super::model::{ObjectSnapshot, SelEffectRange};

#[derive(Clone)]
pub struct AliasSection {
    pub effect_name: String,
    body: String,
}

impl AliasSection {
    /// [Object.N] のヘッダーを付けたエイリアスを返す
    pub fn with_index(&self, index: usize) -> String {
        format!("[Object.{index}]{}", self.body)
    }
}

pub struct ParsedAlias {
    pub header: String,
    pub sections: Vec<AliasSection>,
}

/// エイリアステキストをヘッダーと中身部分に分解する
pub fn parse(alias: &str) -> anyhow::Result<ParsedAlias> {
    let mut header = String::new();
    let mut sections = Vec::new();
    let mut current: Option<(String, Option<String>)> = None;

    for line in alias.split_inclusive('\n') {
        if line.starts_with("[Object.") {
            let end = line
                .find(']')
                .ok_or_else(|| anyhow::anyhow!("不正なObject見出しです"))?;
            if let Some((body, effect_name)) = current.take() {
                sections.push(AliasSection {
                    effect_name: effect_name
                        .ok_or_else(|| anyhow::anyhow!("エイリアスにeffect.nameがありません"))?,
                    body,
                });
            }
            current = Some((line[end + 1..].to_string(), None));
        } else if let Some((body, effect_name)) = &mut current {
            body.push_str(line);
            if effect_name.is_none() {
                *effect_name = line
                    .strip_prefix("effect.name=")
                    .map(|name| name.trim_end_matches(['\r', '\n']).to_string());
            }
        } else {
            header.push_str(line);
        }
    }

    if let Some((body, effect_name)) = current {
        sections.push(AliasSection {
            effect_name: effect_name
                .ok_or_else(|| anyhow::anyhow!("エイリアスにeffect.nameがありません"))?,
            body,
        });
    }
    Ok(ParsedAlias { header, sections })
}

/// スナップショットから選択範囲分のエイリアスセクションを切り出す
pub fn plan_split(
    snapshot: &ObjectSnapshot,
    selection: &SelEffectRange,
) -> anyhow::Result<Vec<AliasSection>> {
    let parsed = parse(&snapshot.alias)?;
    plan_split_parsed(selection, &parsed)
}

/// 解析済みエイリアスから選択範囲分のエイリアスセクションを切り出す
pub fn plan_split_parsed(
    selection: &SelEffectRange,
    parsed: &ParsedAlias,
) -> anyhow::Result<Vec<AliasSection>> {
    selection
        .0
        .iter()
        .map(|&index| {
            let section = parsed
                .sections
                .get(index)
                .ok_or_else(|| anyhow::anyhow!("エイリアスのセクションが不足しています"))?;
            Ok(AliasSection {
                effect_name: section.effect_name.clone(),
                body: section.body.clone(),
            })
        })
        .collect()
}

/// エイリアスを組み立てる（ヘッダー + 直前に差し込むエイリアス + 組立て対象の添字）
pub fn compose(header: &str, prefix_aliases: &[&str], sections: &[AliasSection]) -> String {
    let mut alias = header.to_string();
    for (index, section) in prefix_aliases.iter().enumerate() {
        alias.push_str(&format!("[Object.{index}]\r\n{section}"));
    }
    let start = prefix_aliases.len();
    for (index, section) in sections.iter().enumerate() {
        alias.push_str(&section.with_index(start + index));
    }
    alias
}
