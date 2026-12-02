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
    let parsed = alias::parse(&snapshot.alias)?;
    split_alias_parsed(destination, snapshot, selected, &parsed)
}

/// 解析済みエイリアスを受け取る版（再解析の回避用）。
pub fn split_alias_parsed(
    destination: Destination,
    snapshot: &ObjectSnapshot,
    selected: &[alias::AliasSection],
    parsed: &alias::ParsedAlias,
) -> anyhow::Result<String> {
    ensure!(!selected.is_empty(), "分離できるフィルタ効果がありません。");
    // 組み立ては alias::compose に一本化する（以前は同じ処理をここに再実装していた）。
    let prefix: &[&str] = match destination {
        Destination::FilterEffect => return Ok(alias::compose(&parsed.header, &[], selected)),
        Destination::GroupControl => &[
            "effect.name=グループ制御\r\nX=0.00\r\nY=0.00\r\nZ=0.00\r\nGroup=1\r\nX軸回転=0.00\r\nY軸回転=0.00\r\nZ軸回転=0.00\r\n拡大率=100.000\r\n対象レイヤー数=1\r\n",
        ],
        Destination::ImageComposite => {
            ensure!(
                snapshot.supports_video(),
                "{}",
                image_composite_incompatible_message(snapshot)
            );
            &[
                "effect.name=画像合成(オブジェクト)\r\n対象レイヤー数=1\r\n",
                "effect.name=標準描画\r\nX=0.00\r\nY=0.00\r\nZ=0.00\r\nGroup=1\r\n中心X=0.00\r\n中心Y=0.00\r\n中心Z=0.00\r\nX軸回転=0.00\r\nY軸回転=0.00\r\nZ軸回転=0.00\r\n拡大率=100.000\r\n縦横比=0.000\r\n透明度=0.00\r\n合成モード=通常\r\n",
            ]
        }
    };

    Ok(alias::compose(&parsed.header, prefix, selected))
}

pub fn group_control_audio_alias(
    snapshot: &ObjectSnapshot,
    selected: &[alias::AliasSection],
    target_layer_count: usize,
) -> anyhow::Result<String> {
    let parsed = alias::parse(&snapshot.alias)?;
    group_control_audio_alias_parsed(selected, target_layer_count, &parsed)
}

/// 解析済みエイリアスを受け取る版（再解析の回避用）。
pub fn group_control_audio_alias_parsed(
    selected: &[alias::AliasSection],
    target_layer_count: usize,
    parsed: &alias::ParsedAlias,
) -> anyhow::Result<String> {
    ensure!(!selected.is_empty(), "分離できるフィルタ効果がありません。");
    let prefix = format!(
        "effect.name=グループ制御(音声)\r\n音量=100.00\r\n左右=0.00\r\n対象レイヤー数={target_layer_count}\r\n"
    );
    Ok(alias::compose(&parsed.header, &[prefix.as_str()], selected))
}

/// 出力先の表示名（翻訳済み）。
pub fn destination_label(destination: Destination) -> String {
    match destination {
        Destination::FilterEffect => aviutl2::config::translate("フィルタ効果"),
        // グループ制御はエフェクト名なので [Effect] セクションから取得する。
        Destination::GroupControl => aviutl2::config::get_language_text("Effect", "グループ制御"),
        Destination::ImageComposite => aviutl2::config::translate("画像合成"),
    }
}

/// エフェクトフラグからメディア種別の表示名を作る（映像/音声/カメラ、複数は "/" 区切り）。
/// EFFECT_FLAG_FILTER はメディア種別ではないため含めない。
pub fn media_category_label(flags: &aviutl2::generic::EffectFlag) -> String {
    let mut parts = Vec::new();
    if flags.video {
        parts.push(aviutl2::config::translate("映像"));
    }
    if flags.audio {
        parts.push(aviutl2::config::translate("音声"));
    }
    if flags.camera {
        parts.push(aviutl2::config::translate("カメラ"));
    }
    parts.join("/")
}

/// 「{出力先}に{種別}フィルタは結合できません」の形で非対応を伝える。
/// 種別はフィルタ名ではなくエフェクトフラグから決める。
fn incompatible_message(destination: Destination, effect: &EffectEntry) -> String {
    aviutl2::config::translate("{}に{}フィルタは結合できません。")
        .replacen("{}", &destination_label(destination), 1)
        .replacen("{}", &media_category_label(&effect.flags), 1)
}

/// 画像合成が映像を含まないオブジェクトに使えない場合のメッセージ。
/// 種別はオブジェクト側の対応メディア（音声/カメラ）から決める。
fn image_composite_incompatible_message(snapshot: &ObjectSnapshot) -> String {
    let mut parts = Vec::new();
    if snapshot.supports_audio() {
        parts.push(aviutl2::config::translate("音声"));
    }
    if snapshot.supports_camera() {
        parts.push(aviutl2::config::translate("カメラ"));
    }
    aviutl2::config::translate("{}に{}フィルタは結合できません。")
        .replacen("{}", &aviutl2::config::translate("画像合成"), 1)
        .replacen("{}", &parts.join("/"), 1)
}

pub fn validate_media_support(
    destination: Destination,
    selected: &[EffectEntry],
    snapshot: &ObjectSnapshot,
) -> anyhow::Result<()> {
    ensure!(!selected.is_empty(), "分離できるフィルタ効果がありません。");
    let supports_destination = |effect: &EffectEntry| match destination {
        // フィルタ効果オブジェクトには、元オブジェクトが扱えるメディア向けの
        // フィルタも置ける。「縁取り」「振動」のように EFFECT_FLAG_VIDEO のみで
        // as_filter を持たないフィルタを弾いてしまうため、メディア対応でも判定する。
        // カメラ効果は従来どおり無条件で許可する。
        Destination::FilterEffect => {
            effect.flags.as_filter
                || effect.flags.camera
                || (snapshot.supports_video() && effect.flags.video)
                || (snapshot.supports_audio() && effect.flags.audio)
        }
        Destination::GroupControl => {
            (snapshot.supports_video() && effect.flags.video)
                || (snapshot.supports_audio() && effect.flags.audio)
                || (!snapshot.supports_video()
                    && !snapshot.supports_audio()
                    && (effect.flags.video || effect.flags.audio))
        }
        Destination::ImageComposite => snapshot.supports_video() && effect.flags.video,
    };
    for effect in selected {
        if !supports_destination(effect) {
            anyhow::bail!("{}", incompatible_message(destination, effect));
        }
    }
    Ok(())
}

pub fn valid_frame_range(snapshot: &ObjectSnapshot) -> anyhow::Result<FrameRange> {
    ensure!(
        snapshot.start <= snapshot.end,
        ""
    );
    Ok(FrameRange {
        start: snapshot.start,
        end: snapshot.end,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use aviutl2::generic::{EffectFlag, EffectType};
    use crate::core::model::ObjectSnapshot;

    fn make_effect(kind: EffectType, video: bool, audio: bool, filter: bool, camera: bool) -> EffectEntry {
        let bits = (video as i32)
            | ((audio as i32) << 1)
            | ((filter as i32) << 2)
            | ((camera as i32) << 3);
        EffectEntry {
            index: 0,
            name: "Filter".into(),
            effect_type: kind,
            flags: EffectFlag::from_bits(bits),
            enabled: true,
            locked: false,
        }
    }

    fn snapshot(video: bool, audio: bool) -> ObjectSnapshot {
        ObjectSnapshot {
            layer: 1,
            start: 5,
            end: 15,
            alias: "[Object]\r\n[Object.0]\r\neffect.name=Filter\r\ncustom=kept\r\n".into(),
            effects: vec![make_effect(EffectType::Input, video, audio, true, false)],
            section_count: 1,
        }
    }

    fn selected(snapshot: &ObjectSnapshot) -> Vec<alias::AliasSection> {
        alias::parse(&snapshot.alias).unwrap().sections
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
        let audio_alias = group_control_audio_alias(&snapshot, &selected(&snapshot), 1).unwrap();
        assert!(audio_alias.contains("[Object.0]\r\neffect.name=グループ制御(音声)\r\n"));
        assert!(audio_alias.contains("対象レイヤー数=1\r\n"));
        let dual_audio_alias = group_control_audio_alias(&snapshot, &selected(&snapshot), 2).unwrap();
        assert!(dual_audio_alias.contains("対象レイヤー数=2\r\n"));
        assert!(audio_alias.contains("[Object.1]\r\neffect.name=Filter\r\ncustom=kept\r\n"));
    }

    #[test]
    fn image_composite_rejects_audio_only_objects() {
        let snapshot = snapshot(false, true);
        assert!(split_alias(Destination::ImageComposite, &snapshot, &selected(&snapshot)).is_err());
    }

    #[test]
    fn media_validation_uses_native_flags() {
        let snapshot = snapshot(false, true);
        let audio_filter = make_effect(EffectType::Filter, false, true, true, false);
        let video_filter = make_effect(EffectType::Filter, true, false, true, false);
        assert!(validate_media_support(Destination::GroupControl, &[audio_filter], &snapshot).is_ok());
        assert!(validate_media_support(Destination::GroupControl, &[video_filter], &snapshot).is_err());
    }
    #[test]
    fn group_control_accepts_supported_video_and_audio_filters() {
        let snapshot = snapshot(true, true);
        let video_filter = make_effect(EffectType::Filter, true, false, false, false);
        let audio_filter = make_effect(EffectType::Filter, false, true, false, false);
        let unsupported = make_effect(EffectType::Filter, false, false, false, false);
        assert!(validate_media_support(Destination::GroupControl, &[video_filter], &snapshot).is_ok());
        assert!(validate_media_support(Destination::GroupControl, &[audio_filter], &snapshot).is_ok());
        assert!(validate_media_support(Destination::GroupControl, &[unsupported], &snapshot).is_err());
    }

    #[test]
    fn video_only_filters_can_be_separated_to_filter_effect_objects() {
        // 「縁取り」「振動」相当: EFFECT_FLAG_VIDEO のみ (as_filter なし)
        let video_snapshot = snapshot(true, false);
        let edge = make_effect(EffectType::Filter, true, false, false, false);
        assert!(validate_media_support(Destination::FilterEffect, &[edge], &video_snapshot).is_ok());
        // 映像を含まないオブジェクトへの映像フィルタは従来どおり不可
        let audio_snapshot = snapshot(false, true);
        let edge = make_effect(EffectType::Filter, true, false, false, false);
        assert!(validate_media_support(Destination::FilterEffect, &[edge], &audio_snapshot).is_err());
        // 音声のみフィルタも音声オブジェクトからは分離できる
        let audio_filter = make_effect(EffectType::Filter, false, true, false, false);
        assert!(validate_media_support(Destination::FilterEffect, &[audio_filter], &audio_snapshot).is_ok());
    }

    #[test]
    fn camera_effects_can_be_separated_to_filter_effect_objects() {
        let snapshot = snapshot(true, false);
        let camera_filter = make_effect(EffectType::Filter, false, false, false, true);
        assert!(validate_media_support(Destination::FilterEffect, &[camera_filter], &snapshot).is_ok());
    }

}
