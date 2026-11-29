use anyhow::ensure;

use super::{
    alias,
    model::{EffectEntry, ObjectSnapshot},
    placement::FrameRange,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Destination {
    FilterEffect,
    GroupControl,
    ImageComposite,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    NearestBelow,
    DirectlyAbove,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DestinationSpec {
    pub destination: Destination,
    pub placement: Placement,
}

pub const FILTER_EFFECT: DestinationSpec = DestinationSpec {
    destination: Destination::FilterEffect,
    placement: Placement::NearestBelow,
};
pub const GROUP_CONTROL: DestinationSpec = DestinationSpec {
    destination: Destination::GroupControl,
    placement: Placement::DirectlyAbove,
};
pub const IMAGE_COMPOSITE: DestinationSpec = DestinationSpec {
    destination: Destination::ImageComposite,
    placement: Placement::DirectlyAbove,
};

pub fn spec(destination: Destination) -> DestinationSpec {
    match destination {
        Destination::FilterEffect => FILTER_EFFECT,
        Destination::GroupControl => GROUP_CONTROL,
        Destination::ImageComposite => IMAGE_COMPOSITE,
    }
}

pub fn split_alias(
    destination: Destination,
    snapshot: &ObjectSnapshot,
    selected: &[alias::AliasSection],
) -> anyhow::Result<String> {
    ensure!(!selected.is_empty(), "分離対象のフィルタ効果がありません");
    let parsed = alias::parse(&snapshot.alias)?;
    let prefix: &[&str] = match destination {
        Destination::FilterEffect => {
            let mut output = parsed.header;
            for (index, section) in selected.iter().enumerate() {
                output.push_str(&section.with_index(index));
            }
            return Ok(output);
        }
        Destination::GroupControl => &[
            "effect.name=グループ制御\r\nX=0.00\r\nY=0.00\r\nZ=0.00\r\nGroup=1\r\nX軸回転=0.00\r\nY軸回転=0.00\r\nZ軸回転=0.00\r\n拡大率=100.000\r\n対象レイヤー数=1\r\n",
        ],
        Destination::ImageComposite => {
            ensure!(
                snapshot.video,
                "画像合成は映像を含まないオブジェクトに使用できません"
            );
            &[
                "effect.name=画像合成(オブジェクト)\r\n対象レイヤー数=1\r\n",
                "effect.name=標準描画\r\nX=0.00\r\nY=0.00\r\nZ=0.00\r\nGroup=1\r\n中心X=0.00\r\n中心Y=0.00\r\n中心Z=0.00\r\nX軸回転=0.00\r\nY軸回転=0.00\r\nZ軸回転=0.00\r\n拡大率=100.000\r\n縦横比=0.000\r\n透明度=0.00\r\n合成モード=通常\r\n",
            ]
        }
    };

    let mut output = parsed.header;
    for (index, section) in prefix.iter().enumerate() {
        output.push_str(&format!("[Object.{index}]\r\n{section}"));
    }
    for (index, section) in selected.iter().enumerate() {
        output.push_str(&section.with_index(prefix.len() + index));
    }
    Ok(output)
}

pub fn group_control_audio_alias(
    snapshot: &ObjectSnapshot,
    selected: &[alias::AliasSection],
) -> anyhow::Result<String> {
    ensure!(!selected.is_empty(), "分離対象のフィルタ効果がありません");
    let parsed = alias::parse(&snapshot.alias)?;
    let mut output = parsed.header;
    output.push_str(
        "[Object.0]\r\neffect.name=グループ制御(音声)\r\n音量=100.00\r\n左右=0.00\r\n対象レイヤー数=1\r\n",
    );
    for (index, section) in selected.iter().enumerate() {
        output.push_str(&section.with_index(index + 1));
    }
    Ok(output)
}

pub fn validate_media_support(
    destination: Destination,
    selected: &[EffectEntry],
    snapshot: &ObjectSnapshot,
) -> anyhow::Result<()> {
    ensure!(!selected.is_empty(), "分離対象のフィルタ効果がありません");
    let supports_destination = |effect: &EffectEntry| match destination {
        Destination::FilterEffect => effect.supports_filter || effect.supports_camera,
        Destination::GroupControl => {
            (snapshot.video && effect.supports_video)
                || (snapshot.audio && effect.supports_audio)
                || (!snapshot.video
                    && !snapshot.audio
                    && (effect.supports_video || effect.supports_audio))
        }
        Destination::ImageComposite => snapshot.video && effect.supports_video,
    };
    for effect in selected {
        if !supports_destination(effect) {
            anyhow::bail!(
                "{}",
                aviutl2::config::translate("出力先に対応しないフィルタです: {}")
                    .replacen("{}", &effect.name, 1)
            );
        }
    }
    Ok(())
}

pub fn valid_frame_range(snapshot: &ObjectSnapshot) -> anyhow::Result<FrameRange> {
    ensure!(
        snapshot.start <= snapshot.end,
        "オブジェクトのフレーム範囲が不正です"
    );
    Ok(FrameRange {
        start: snapshot.start,
        end: snapshot.end,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::model::ObjectFlags;

    fn snapshot(video: bool, audio: bool) -> ObjectSnapshot {
        ObjectSnapshot {
            layer: 1,
            start: 5,
            end: 15,
            alias: "[Object]\r\n[Object.0]\r\neffect.name=Filter\r\ncustom=kept\r\n".into(),
            effects: Vec::new(),
            name: None,
            layer_locked: false,
            flags: ObjectFlags::default(),
            video,
            audio,
            section_count: 1,
        }
    }

    fn selected(snapshot: &ObjectSnapshot) -> Vec<alias::AliasSection> {
        alias::parse(&snapshot.alias).unwrap().sections
    }

    fn effect(
        supports_video: bool,
        supports_audio: bool,
        supports_filter: bool,
        supports_camera: bool,
    ) -> EffectEntry {
        EffectEntry {
            index: 0,
            name: "Filter".into(),
            kind: crate::core::model::EffectKind::Filter,
            enabled: true,
            locked: false,
            supports_video,
            supports_audio,
            supports_filter,
            supports_camera,
        }
    }

    #[test]
    fn destination_aliases_keep_selected_sections_after_fixed_prefixes() {
        let snapshot = snapshot(true, false);
        let selected = selected(&snapshot);
        let group = split_alias(Destination::GroupControl, &snapshot, &selected).unwrap();
        assert!(group.contains("[Object.0]\r\neffect.name=グループ制御\r\n"));
        assert!(group.contains("[Object.1]\r\neffect.name=Filter\r\ncustom=kept\r\n"));

        let composite = split_alias(Destination::ImageComposite, &snapshot, &selected).unwrap();
        assert!(composite.contains("[Object.0]\r\neffect.name=画像合成(オブジェクト)\r\n"));
        assert!(composite.contains("[Object.1]\r\neffect.name=標準描画\r\n"));
        assert!(composite.contains("[Object.2]\r\neffect.name=Filter\r\ncustom=kept\r\n"));
    }

    #[test]
    fn audio_group_control_fallback_is_adjacent_to_selected_filters() {
        let snapshot = snapshot(false, true);
        let audio_alias = group_control_audio_alias(&snapshot, &selected(&snapshot)).unwrap();
        assert!(audio_alias.contains("[Object.0]\r\neffect.name=グループ制御(音声)\r\n"));
        assert!(audio_alias.contains("[Object.1]\r\neffect.name=Filter\r\ncustom=kept\r\n"));
    }

    #[test]
    fn image_composite_rejects_audio_only_objects() {
        let snapshot = snapshot(false, true);
        assert!(split_alias(Destination::ImageComposite, &snapshot, &selected(&snapshot)).is_err());
    }

    #[test]
    fn group_control_accepts_a_supported_media_type_on_video_and_audio_objects() {
        let snapshot = snapshot(true, true);
        assert!(
            validate_media_support(
                Destination::GroupControl,
                &[effect(true, false, false, false)],
                &snapshot
            )
            .is_ok()
        );
        assert!(
            validate_media_support(
                Destination::GroupControl,
                &[effect(false, true, false, false)],
                &snapshot
            )
            .is_ok()
        );
        assert!(
            validate_media_support(
                Destination::GroupControl,
                &[effect(false, false, false, false)],
                &snapshot
            )
            .is_err()
        );
    }

    #[test]
    fn camera_effects_can_be_separated_to_filter_effect_objects() {
        let snapshot = snapshot(true, false);
        assert!(
            validate_media_support(
                Destination::FilterEffect,
                &[effect(false, false, false, true)],
                &snapshot
            )
            .is_ok()
        );
    }
}
