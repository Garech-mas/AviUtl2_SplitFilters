use super::model::EffectEntry;
use aviutl2::generic::EffectType;

/// フィルタ効果オブジェクトか判定する
pub fn is_filter_effect_object(effects: &[EffectEntry]) -> bool {
    effects
        .first()
        .is_some_and(|effect| effect.effect_type == aviutl2::generic::EffectType::Filter)
}

/// フィルタオブジェクトか判定する
pub fn is_filter_object(effects: &[EffectEntry]) -> bool {
    effects
        .first()
        .is_some_and(|effect| effect.name == "フィルタオブジェクト")
}

/// 用途に応じた追加エフェクトの開始位置を返す
pub fn additional_effect_start_index(effects: &[EffectEntry]) -> usize {
    if effects
        .get(1)
        .is_some_and(|effect| effect.effect_type == EffectType::Output)
    {
        2
    } else if is_filter_object(effects)
        || effects
            .first()
            .is_some_and(|effect| effect.effect_type == EffectType::Control)
    {
        1
    } else {
        0
    }
}
