use super::{
    alias,
    model::{
        CannotMergeSubject, EffectEntry, MediaCategory, Notice, ObjectSnapshot, SelEffectRange,
    },
};

/// どのオブジェクトに分離するか
#[derive(Clone, Copy, PartialEq)]
pub enum Destination {
    FilterEffect,
    GroupControl,
    ImageComposite,
}

/// 分離先オブジェクトをどこに配置するか
#[derive(Clone, Copy, PartialEq)]
pub enum Placement {
    NearestBelow,   // 下方向の空きレイヤーに置く
    DirectlyAbove,  // 直上のレイヤーに置く
}

/// 分離先に応じた配置方法を返す
pub fn placement(destination: Destination) -> Placement {
    match destination {
        Destination::FilterEffect => Placement::NearestBelow,
        Destination::GroupControl | Destination::ImageComposite => Placement::DirectlyAbove,
    }
}

/// 分離先に応じたエイリアスを作る
pub fn split_alias_parsed(
    destination: Destination,
    snapshot: &ObjectSnapshot,
    selected: &[alias::AliasSection],
    parsed: &alias::ParsedAlias,
) -> anyhow::Result<String> {
    let prefix: &[&str] = match destination {
        Destination::FilterEffect => {
            if super::fixed_part::is_filter_object(&snapshot.effects) {
                // 分離先もフィルタオブジェクトにするため、基底セクションを先頭に付ける
                let mut sections = alias::plan_split_parsed(&SelEffectRange(vec![0]), parsed)?;
                sections.extend_from_slice(selected);
                return Ok(alias::compose(&parsed.header, &[], &sections));
            }
            return Ok(alias::compose(&parsed.header, &[], selected));
        }
        Destination::GroupControl => &[GROUP_CONTROL_ALIAS],
        Destination::ImageComposite => {
            if !snapshot.supports_video() {
                return Err(image_composite_incompatible_message(snapshot).into());
            }
            &[IMAGE_COMPOSITE_ALIAS, STANDARD_DRAWING_ALIAS]
        }
    };

    Ok(alias::compose(&parsed.header, prefix, selected))
}

const GROUP_CONTROL_ALIAS: &str = "effect.name=グループ制御\r\nX=0.00\r\nY=0.00\r\nZ=0.00\r\nGroup=1\r\nX軸回転=0.00\r\nY軸回転=0.00\r\nZ軸回転=0.00\r\n拡大率=100.000\r\n対象レイヤー数=1\r\n";
const GROUP_CONTROL_AUDIO_ALIAS_TBD: &str =
    "effect.name=グループ制御(音声)\r\n音量=100.00\r\n左右=0.00\r\n対象レイヤー数=";
const IMAGE_COMPOSITE_ALIAS: &str = "effect.name=画像合成(オブジェクト)\r\n対象レイヤー数=1\r\n";
const STANDARD_DRAWING_ALIAS: &str = "effect.name=標準描画\r\nX=0.00\r\nY=0.00\r\nZ=0.00\r\nGroup=1\r\n中心X=0.00\r\n中心Y=0.00\r\n中心Z=0.00\r\nX軸回転=0.00\r\nY軸回転=0.00\r\nZ軸回転=0.00\r\n拡大率=100.000\r\n縦横比=0.000\r\n透明度=0.00\r\n合成モード=通常\r\n";

/// グループ制御(音声)のエイリアスを作る
pub fn group_control_audio_alias_parsed(
    selected: &[alias::AliasSection],
    target_layer_count: usize,
    parsed: &alias::ParsedAlias,
) -> anyhow::Result<String> {
    let prefix = format!("{GROUP_CONTROL_AUDIO_ALIAS_TBD}{target_layer_count}\r\n");
    Ok(alias::compose(&parsed.header, &[prefix.as_str()], selected))
}

/// 分離先の表示名を返す
fn destination_label(destination: Destination) -> &'static str {
    match destination {
        Destination::FilterEffect => "フィルタ効果",
        Destination::GroupControl => "グループ制御",
        Destination::ImageComposite => "画像合成",
    }
}

/// 結合非対応を伝える通知を作る
fn incompatible_message(destination: Destination, effect: &EffectEntry) -> Notice {
    Notice::CannotMerge {
        destination: destination_label(destination).to_string(),
        subject: CannotMergeSubject::Effect(effect.name.clone()),
    }
}

/// 画像合成の、結合非対応を伝える通知を作る
fn image_composite_incompatible_message(snapshot: &ObjectSnapshot) -> Notice {
    let mut parts = Vec::new();
    if snapshot.supports_audio() {
        parts.push(MediaCategory::Audio);
    }
    if snapshot.supports_camera() {
        parts.push(MediaCategory::Camera);
    }
    Notice::CannotMerge {
        destination: destination_label(Destination::ImageComposite).to_string(),
        subject: CannotMergeSubject::Media(parts),
    }
}

/// 選択フィルタを分離先へ配置できるか検証する
pub fn validate_media_support(
    destination: Destination,
    selected: &[EffectEntry],
    snapshot: &ObjectSnapshot,
) -> anyhow::Result<()> {
    let supports_destination = |effect: &EffectEntry| match destination {
        Destination::FilterEffect => {
            (snapshot.supports_video() && effect.flags.video)
                || (snapshot.supports_audio() && effect.flags.audio)
                || (snapshot.supports_camera() && effect.flags.camera)
        }
        Destination::GroupControl => {
            (snapshot.supports_video() && effect.flags.video)
                || (snapshot.supports_audio() && effect.flags.audio)
        }
        Destination::ImageComposite => snapshot.supports_video() && effect.flags.video,
    };
    for effect in selected {
        if !supports_destination(effect) {
            return Err(incompatible_message(destination, effect).into());
        }
    }
    Ok(())
}
