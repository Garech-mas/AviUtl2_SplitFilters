use super::model::{EffectEntry, EffectKind, Purpose};

pub fn additional_effect_start_index(effects: &[EffectEntry], _purpose: Purpose) -> usize {
    if effects
        .get(1)
        .is_some_and(|effect| effect.kind == EffectKind::Output)
    {
        2
    } else if effects
        .first()
        .is_some_and(|effect| effect.kind == EffectKind::Control)
    {
        1
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn effects(kinds: &[EffectKind]) -> Vec<EffectEntry> {
        kinds
            .iter()
            .enumerate()
            .map(|(index, kind)| EffectEntry {
                index,
                name: format!("effect-{index}"),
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
    fn output_precedes_control_and_filter_objects_have_no_fixed_part() {
        assert_eq!(
            additional_effect_start_index(
                &effects(&[EffectKind::Input, EffectKind::Output, EffectKind::Filter]),
                Purpose::Separate
            ),
            2
        );
        assert_eq!(
            additional_effect_start_index(
                &effects(&[EffectKind::Control, EffectKind::Output, EffectKind::Filter]),
                Purpose::Separate
            ),
            2
        );
        assert_eq!(
            additional_effect_start_index(
                &effects(&[EffectKind::Control, EffectKind::Filter]),
                Purpose::Merge
            ),
            1
        );
        assert_eq!(
            additional_effect_start_index(&effects(&[EffectKind::Filter]), Purpose::Separate),
            0
        );
    }
}
