use std::collections::HashMap;

use aviutl2::generic::{EditSection, ObjectHandle};

use crate::core::{
    model::{EffectEntry, ObjectSnapshot},
    placement::{self, FrameRange},
};

/// 編集セクションとエフェクト一覧キャッシュを保持する
pub struct Editor<'a> {
    edit: &'a EditSection,
    effects: &'a HashMap<String, aviutl2::generic::EffectType>,
    effect_items: &'a HashMap<String, HashMap<String, aviutl2::generic::EffectItemType>>,
}

impl<'a> Editor<'a> {
    /// 編集セクションとエフェクト情報から編集用コンテキストを作る
    pub fn new(
        edit: &'a EditSection,
        effects: &'a HashMap<String, aviutl2::generic::EffectType>,
        effect_items: &'a HashMap<String, HashMap<String, aviutl2::generic::EffectItemType>>,
    ) -> Self {
        Self {
            edit,
            effects,
            effect_items,
        }
    }

    /// 編集セクションを返す
    pub fn edit(&self) -> &EditSection {
        self.edit
    }

    /// オブジェクト情報とエフェクトハンドルを取得する
    fn inspect_with_effects_impl(
        &self,
        object: ObjectHandle,
    ) -> anyhow::Result<(ObjectSnapshot, Vec<aviutl2::generic::EffectHandle>)> {
        let alias_text = self.edit.get_object_alias(object)?;
        let effects = self.edit.get_effects(object)?;
        let mut entries = Vec::with_capacity(effects.len());
        for effect in &effects {
            let name = self.edit.get_effect_name(*effect)?;
            let (effect_type, flags) = self.edit.get_effect_type_flag(*effect)?;
            entries.push(EffectEntry {
                name,
                effect_type,
                flags,
            });
        }

        let frame = self.edit.get_object_layer_frame(object)?;
        let snapshot = ObjectSnapshot {
            layer: frame.layer,
            start: frame.start,
            end: frame.end,
            alias: alias_text,
            effects: entries,
            section_count: self.edit.get_object_section_num(object)?,
        };
        Ok((snapshot, effects))
    }

    /// エフェクトが利用可能か調べる
    pub fn effect_available(&self, name: &str) -> bool {
        self.effects.contains_key(name)
    }

    /// エフェクト項目が利用可能か調べる
    pub fn effect_item_available(&self, effect: &str, item: &str) -> bool {
        self.effect_items
            .get(effect)
            .is_some_and(|items| items.contains_key(item))
    }

    /// オブジェクトのスナップショットを取得する
    pub fn inspect(&self, object: ObjectHandle) -> anyhow::Result<ObjectSnapshot> {
        Ok(self.inspect_with_effects_impl(object)?.0)
    }

    /// オブジェクトのスナップショットとエフェクトハンドルを取得する
    pub fn inspect_with_effects(
        &self,
        object: ObjectHandle,
    ) -> anyhow::Result<(ObjectSnapshot, Vec<aviutl2::generic::EffectHandle>)> {
        self.inspect_with_effects_impl(object)
    }

    /// 指定範囲で最初に空いているレイヤーを探す
    pub fn find_free_layer(&self, start_layer: usize, range: FrameRange) -> usize {
        let mut occupied = Vec::new();
        for layer in 0..=self.edit.info.layer_max {
            for (frame, _) in self.edit.layer(layer).objects() {
                occupied.push((
                    layer,
                    FrameRange {
                        start: frame.start,
                        end: frame.end,
                    },
                ));
            }
        }
        placement::first_free_layer(start_layer, range, occupied)
    }

    /// 指定範囲がレイヤー上で空いているか調べる
    pub fn is_layer_free(
        &self,
        layer: usize,
        range: FrameRange,
        ignore: Option<ObjectHandle>,
    ) -> bool {
        for (frame, object) in self.edit.layer(layer).objects() {
            if Some(object) == ignore {
                continue;
            }
            if placement::overlaps(
                range,
                FrameRange {
                    start: frame.start,
                    end: frame.end,
                },
            ) {
                return false;
            }
        }
        true
    }

    /// 作成したオブジェクトのエフェクト名を検証する
    pub fn validate_created(
        &self,
        object: ObjectHandle,
        expected_names: &[String],
    ) -> anyhow::Result<()> {
        let effects = self.edit.get_effects(object)?;
        let names = effects
            .iter()
            .map(|effect| self.edit.get_effect_name(*effect))
            .collect::<Result<Vec<_>, _>>()?;
        anyhow::ensure!(
            names == expected_names,
            "作成したエフェクト一覧が一致しません"
        );
        Ok(())
    }

    /// エフェクト項目に移動方法が設定されているか調べる
    pub fn get_effect_item_animated(
        &self,
        effect: aviutl2::generic::EffectHandle,
        item: &str,
    ) -> anyhow::Result<bool> {
        Ok(self
            .edit
            .get_effect_track_info(effect, item)?
            .mode
            .is_some())
    }
}
