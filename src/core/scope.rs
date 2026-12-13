use super::{
    fixed_part::{additional_effect_start_index, is_filter_effect_object, is_filter_object},
    model::{Anchor, Notice, ObjectSnapshot, Purpose, SelEffectRange},
};

/// 分離範囲(メニュー上の単位)
#[derive(Clone)]
pub enum Scope {
    All,
    First,
    Only,
    AtAndAbove,
    AtAndBelow,
}

/// スコープとアンカーから対象エフェクトを解決する
pub fn resolve(
    snapshot: &ObjectSnapshot,
    scope: &Scope,
    anchor: Option<&Anchor>,
    purpose: Purpose,
) -> anyhow::Result<SelEffectRange> {
    // 追加フィルタ効果がなければエラー
    let first_movable = additional_effect_start_index(&snapshot.effects);
    if first_movable >= snapshot.effects.len() {
        return Err(Notice::NoSeparableFilters.into());
    }

    let anchor_position = match scope {
        Scope::All | Scope::First => None,
        _ => {
            let anchor = anchor.ok_or_else(|| anyhow::anyhow!("フィルタの指定がありません"))?;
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
                    .ok_or_else(|| anyhow::anyhow!("指定されたフィルタが見つかりません"))?,
            )
        }
    };

    // 処理対象のスコープを解決する
    let len = snapshot.effects.len();
    let (lo, hi) = match (scope, anchor_position) {
        (Scope::All, _) => (first_movable, len),
        (Scope::First, _) => (first_movable, first_movable + 1),
        (Scope::Only, Some(anchor)) => (anchor.max(first_movable), (anchor + 1).min(len)),
        (Scope::AtAndAbove, Some(anchor)) => (first_movable, (anchor + 1).min(len)),
        (Scope::AtAndBelow, Some(anchor)) => (anchor.max(first_movable), len),
        _ => unreachable!("アンカー必須のスコープでは解決済み"),
    };
    let mut indices = (lo..hi).collect::<Vec<_>>();
    if indices.is_empty() {
        return Err(Notice::NoSeparableFilters.into());
    }
    // フィルタオブジェクトでは、先頭のフィルタ効果は必ず残す
    if purpose == Purpose::Separate
        && is_filter_object(&snapshot.effects)
        && indices.len() + 1 == len
    {
        indices.retain(|&index| index != 1);
        if indices.is_empty() {
            return Err(Notice::NoSeparableFilters.into());
        }
    }
    // フィルタ効果オブジェクトを分離する際は、必ず先頭フィルタを残す
    if purpose == Purpose::Separate
        && !is_filter_object(&snapshot.effects)
        && is_filter_effect_object(&snapshot.effects)
        && indices.len() == len
    {
        indices.retain(|&index| index != 0);
        if indices.is_empty() {
            return Err(Notice::NoSeparableFilters.into());
        }
    }
    Ok(SelEffectRange(indices))
}
