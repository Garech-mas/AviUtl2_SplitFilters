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

    let indices = (first_movable..snapshot.effects.len())
        .filter(|&index| match scope {
            Scope::All => true,
            Scope::First => index == first_movable,
            Scope::Only => Some(index) == anchor_position,
            Scope::AtAndAbove => anchor_position.is_some_and(|anchor| index <= anchor),
            Scope::AtAndBelow => anchor_position.is_some_and(|anchor| index >= anchor),
        })
        .collect::<Vec<_>>();
    ensure!(!indices.is_empty(), "分離対象のフィルタ効果がありません");
    Ok(Selection(indices))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::model::{EffectEntry, EffectKind};

    fn snapshot() -> ObjectSnapshot {
        ObjectSnapshot {
            layer: 0,
            start: 0,
            end: 100,
            alias: String::new(),
            effects: [
                ("動画ファイル", EffectKind::Input),
                ("標準描画", EffectKind::Output),
                ("A", EffectKind::Filter),
                ("B", EffectKind::Filter),
                ("A", EffectKind::Filter),
            ]
            .into_iter()
            .enumerate()
            .map(|(index, (name, kind))| EffectEntry {
                index,
                name: name.to_string(),
                kind,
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
    fn merge_uses_the_same_fixed_part_boundary() {
        let snapshot = snapshot();
        assert_eq!(
            resolve(&snapshot, &Scope::All, None, Purpose::Merge).unwrap(),
            Selection(vec![2, 3, 4])
        );
    }
}
