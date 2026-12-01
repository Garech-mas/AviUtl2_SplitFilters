use anyhow::{Context, ensure};

use super::{
    fixed_part::additional_effect_start_index,
    model::{Anchor, ObjectSnapshot, Purpose, Selection},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    All,
    First,
    Only,
    AtAndAbove,
    AtAndBelow,
}

pub fn resolve(
    snapshot: &ObjectSnapshot,
    scope: &Scope,
    anchor: Option<&Anchor>,
    purpose: Purpose,
) -> anyhow::Result<Selection> {
    let first_movable = additional_effect_start_index(&snapshot.effects, purpose);
    ensure!(
        first_movable < snapshot.effects.len(),
        "分離できるフィルタ効果がありません"
    );

    let anchor_position = match scope {
        Scope::All | Scope::First => None,
        _ => {
            let anchor = anchor.context("フィルタの指定がありません")?;
            let mut same_name_index = 0;
            Some(
                snapshot
                    .effects
                    .iter()
                    .position(|effect| {
                        if effect.name != anchor.effect_name {
                            return false;
                        }
                        let matches = same_name_index == anchor.same_name_index;
                        same_name_index += 1;
                        matches
                    })
                    .context("指定されたフィルタが見つかりません")?,
            )
        }
    };

    // スコープは「可動範囲 [first_movable, len) との共通部分」という
    // 半開区間 [lo, hi) で表せる。以前は全インデックスを走査して
    // インデックスごとにスコープ判定を繰り返していた。
    let len = snapshot.effects.len();
    let (lo, hi) = match scope {
        Scope::All => (first_movable, len),
        Scope::First => (first_movable, first_movable + 1),
        Scope::Only => {
            let anchor = anchor_position.unwrap_or(len);
            (anchor.max(first_movable), (anchor + 1).min(len))
        }
        Scope::AtAndAbove => (first_movable, (anchor_position.unwrap_or(0) + 1).min(len)),
        Scope::AtAndBelow => (anchor_position.unwrap_or(0).max(first_movable), len),
    };
    let indices = (lo..hi).collect::<Vec<_>>();
    // 基底フィルタの許容判定は「可動範囲では空」になるケース（基底のみ指定など）でも
    // 必要なので、空チェックは許容判定の後に行う。
    let indices = include_base_filter_if_remains(snapshot, scope, anchor_position, purpose, indices);
    ensure!(!indices.is_empty(), "分離対象のフィルタ効果がありません");
    Ok(Selection(indices))
}

/// フィルタ効果オブジェクト（全エフェクトが Filter）では通常、先頭の基底フィルタを
/// 固定部として残す。ただしアンカー指定の分離で、分離後も追加フィルタが残る場合は
/// 基底フィルタ自体の分離も許容する（実機テスト A-2 の要望）。
/// 全て分離してしまう指定（All / First、および残らなくなるアンカー指定）では従来どおり残す。
fn include_base_filter_if_remains(
    snapshot: &ObjectSnapshot,
    scope: &Scope,
    anchor_position: Option<usize>,
    purpose: Purpose,
    indices: Vec<usize>,
) -> Vec<usize> {
    if purpose != Purpose::Separate || matches!(scope, Scope::All | Scope::First) {
        return indices;
    }
    if snapshot.effects.is_empty()
        || !snapshot
            .effects
            .iter()
            .all(|effect| effect.effect_type == aviutl2::generic::EffectType::Filter)
    {
        return indices;
    }
    let Some(anchor) = anchor_position else {
        return indices;
    };
    let len = snapshot.effects.len();
    let candidate: Vec<usize> = match scope {
        Scope::Only => vec![anchor],
        Scope::AtAndAbove => (0..=anchor).collect(),
        Scope::AtAndBelow => (anchor..len).collect(),
        Scope::All | Scope::First => return indices,
    };
    // 分離後に少なくとも1つのフィルタが残る場合だけ基底込みの候補を採用する。
    if candidate.len() < len {
        candidate
    } else {
        indices
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::model::EffectEntry;
    use aviutl2::generic::EffectType;

    fn snapshot() -> ObjectSnapshot {
        ObjectSnapshot {
            layer: 0,
            start: 0,
            end: 100,
            alias: String::new(),
            effects: [
                ("動画ファイル", EffectType::Input),
                ("標準描画", EffectType::Output),
                ("A", EffectType::Filter),
                ("B", EffectType::Filter),
                ("A", EffectType::Filter),
            ]
            .into_iter()
            .enumerate()
            .map(|(index, (name, kind))| EffectEntry {
                index,
                name: name.to_string(),
                effect_type: kind,
                enabled: true,
                locked: false,
                flags: aviutl2::generic::EffectFlag::from_bits((true as i32) | ((true as i32) << 1) | ((true as i32) << 2) | ((false as i32) << 3)),
            })
            .collect(),
            section_count: 1,
        }
    }

    #[test]
    fn scopes_are_applied_after_fixed_effects_are_excluded() {
        let snapshot = snapshot();
        let purpose = Purpose::Separate;
        assert_eq!(
            resolve(&snapshot, &Scope::All, None, purpose).unwrap(),
            Selection(vec![2, 3, 4])
        );
        assert_eq!(
            resolve(&snapshot, &Scope::First, None, purpose).unwrap(),
            Selection(vec![2])
        );
        assert_eq!(
            resolve(
                &snapshot,
                &Scope::Only,
                Some(&Anchor {
                    effect_name: "A".into(),
                    same_name_index: 1
                }),
                purpose
            )
            .unwrap(),
            Selection(vec![4])
        );
    }

    #[test]
    fn above_and_below_include_the_anchor_and_preserve_order() {
        let snapshot = snapshot();
        let anchor = Anchor {
            effect_name: "B".into(),
            same_name_index: 0,
        };
        assert_eq!(
            resolve(
                &snapshot,
                &Scope::AtAndAbove,
                Some(&anchor),
                Purpose::Separate
            )
            .unwrap(),
            Selection(vec![2, 3])
        );
        assert_eq!(
            resolve(
                &snapshot,
                &Scope::AtAndBelow,
                Some(&anchor),
                Purpose::Separate
            )
            .unwrap(),
            Selection(vec![3, 4])
        );
    }

    #[test]
    fn fixed_effect_anchor_does_not_prevent_below_scope() {
        let snapshot = snapshot();
        let anchor = Anchor {
            effect_name: "標準描画".into(),
            same_name_index: 0,
        };
        assert!(
            resolve(
                &snapshot,
                &Scope::AtAndAbove,
                Some(&anchor),
                Purpose::Separate
            )
            .is_err()
        );
        assert_eq!(
            resolve(
                &snapshot,
                &Scope::AtAndBelow,
                Some(&anchor),
                Purpose::Separate
            )
            .unwrap(),
            Selection(vec![2, 3, 4])
        );
    }

    #[test]
    fn merge_includes_the_base_filter_of_a_filter_effect_object() {
        let mut snapshot = snapshot();
        snapshot.effects = ["Base", "Extra"]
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
            .collect();
        snapshot.alias = "[Object]\r\n[Object.0]\r\neffect.name=Base\r\n[Object.1]\r\neffect.name=Extra\r\n".into();
        assert_eq!(
            resolve(&snapshot, &Scope::All, None, Purpose::Merge).unwrap(),
            Selection(vec![0, 1])
        );
        assert_eq!(
            resolve(&snapshot, &Scope::All, None, Purpose::Separate).unwrap(),
            Selection(vec![1])
        );
    }

    #[test]
    fn base_filter_can_be_separated_when_other_filters_remain() {
        let mut snapshot = snapshot();
        snapshot.effects = ["Base", "ExtraA", "ExtraB"]
            .into_iter()
            .enumerate()
            .map(|(index, name)| EffectEntry {
                index,
                name: name.into(),
                effect_type: EffectType::Filter,
                enabled: true,
                locked: false,
                flags: aviutl2::generic::EffectFlag::from_bits(7),
            })
            .collect();
        let anchor = |name: &str, same: usize| Anchor {
            effect_name: name.into(),
            same_name_index: same,
        };
        // 基底のみ: 残りが残るので許容
        assert_eq!(
            resolve(&snapshot, &Scope::Only, Some(&anchor("Base", 0)), Purpose::Separate).unwrap(),
            Selection(vec![0])
        );
        // 基底以上 (ExtraA まで): ExtraB が残るので基底込み
        assert_eq!(
            resolve(&snapshot, &Scope::AtAndAbove, Some(&anchor("ExtraA", 0)), Purpose::Separate).unwrap(),
            Selection(vec![0, 1])
        );
        // 基底以上 (全部): 何も残らないので基底は残す
        assert_eq!(
            resolve(&snapshot, &Scope::AtAndAbove, Some(&anchor("ExtraB", 0)), Purpose::Separate).unwrap(),
            Selection(vec![1, 2])
        );
        // 基底以下 (全部): 何も残らないので基底は残す
        assert_eq!(
            resolve(&snapshot, &Scope::AtAndBelow, Some(&anchor("Base", 0)), Purpose::Separate).unwrap(),
            Selection(vec![1, 2])
        );
        // All は従来どおり基底を残す
        assert_eq!(
            resolve(&snapshot, &Scope::All, None, Purpose::Separate).unwrap(),
            Selection(vec![1, 2])
        );
    }

    #[test]
    fn merge_uses_the_same_fixed_part_boundary() {
        let snapshot = snapshot();
        assert_eq!(
            resolve(&snapshot, &Scope::All, None, Purpose::Merge).unwrap(),
            Selection(vec![2, 3, 4])
        );
    }
}
