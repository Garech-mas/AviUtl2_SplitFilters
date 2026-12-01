use super::model::{EffectEntry, Purpose};
use aviutl2::generic::EffectType;

pub fn additional_effect_start_index(effects: &[EffectEntry], purpose: Purpose) -> usize {
    // 分離では先頭のフィルタを基底として残すが、結合では自身のフィルタも対象に含める。
    if !effects.is_empty() && effects.iter().all(|effect| effect.effect_type == EffectType::Filter) {
        match purpose {
            Purpose::Separate => 1,
            Purpose::Merge => 0,
        }
    } else if effects
        .get(1)
        .is_some_and(|effect| effect.effect_type == EffectType::Output)
    {
        2
    } else if effects
        .first()
        .is_some_and(|effect| effect.effect_type == EffectType::Control)
    {
        1
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn effects(kinds: &[EffectType]) -> Vec<EffectEntry> {
        kinds
            .iter()
            .enumerate()
            .map(|(index, kind)| EffectEntry {
                index,
                name: format!("effect-{index}"),
                effect_type: *kind,
                enabled: true,
                locked: false,
                flags: aviutl2::generic::EffectFlag::from_bits((true as i32) | ((true as i32) << 1) | ((true as i32) << 2) | ((false as i32) << 3)),
            })
            .collect()
    }

    #[test]
    fn output_control_and_filter_object_fixed_parts_are_excluded() {
        assert_eq!(
            additional_effect_start_index(
                &effects(&[EffectType::Input, EffectType::Output, EffectType::Filter]),
                Purpose::Separate
            ),
            2
        );
        assert_eq!(
            additional_effect_start_index(
                &effects(&[EffectType::Control, EffectType::Output, EffectType::Filter]),
                Purpose::Separate
            ),
            2
        );
        assert_eq!(
            additional_effect_start_index(
                &effects(&[EffectType::Control, EffectType::Filter]),
                Purpose::Merge
            ),
            1
        );
        assert_eq!(
            additional_effect_start_index(
                &effects(&[EffectType::Filter, EffectType::Filter]),
                Purpose::Separate
            ),
            1
        );
        assert_eq!(
            additional_effect_start_index(
                &effects(&[EffectType::Filter, EffectType::Filter]),
                Purpose::Merge
            ),
            0
        );
        assert_eq!(
            additional_effect_start_index(&effects(&[EffectType::Filter]), Purpose::Separate),
            1
        );
        assert_eq!(
            additional_effect_start_index(&effects(&[EffectType::Filter]), Purpose::Merge),
            0
        );
    }
}
