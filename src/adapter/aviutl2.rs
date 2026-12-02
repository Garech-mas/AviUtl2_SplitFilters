use std::collections::{HashMap, HashSet};

use aviutl2::generic::{EditSection, ObjectHandle};

use crate::core::{
    alias,
    model::{EffectEntry, ObjectSnapshot},
    placement::{self, FrameRange},
};

use super::port::{EditorPort, assert_effect_order};

pub struct AviUtl2Port<'a> {
    edit: &'a EditSection,
    effects: HashSet<String>,
    effect_items: HashMap<String, std::collections::HashSet<String>>,
}

impl<'a> AviUtl2Port<'a> {
    /// `effect_names` は「存在するエフェクト名」の集合だけが必要。
    /// 以前は (名前, 種別, フラグ) の3つ組を受け取って種別とフラグを捨てており、
    /// 呼び出し側にも無駄な受け渡しを強要していた。
    pub fn new(
        edit: &'a EditSection,
        effect_names: impl IntoIterator<Item = String>,
        effect_items: HashMap<String, std::collections::HashSet<String>>,
    ) -> Self {
        Self {
            edit,
            effects: effect_names.into_iter().collect(),
            effect_items,
        }
    }

    fn inspect_with_effects_impl(
        &self,
        object: ObjectHandle,
    ) -> anyhow::Result<(ObjectSnapshot, Vec<aviutl2::generic::EffectHandle>)> {
        let alias_text = self.edit.get_object_alias(object)?;
        let parsed = alias::parse(&alias_text)?;
        let effects = self.edit.get_effects(object)?;
        anyhow::ensure!(
            parsed.sections.len() == effects.len(),
            ""
        );

        let mut entries = Vec::with_capacity(effects.len());
        for (index, (effect, section)) in effects.iter().zip(&parsed.sections).enumerate() {
            let name = self.edit.get_effect_name(*effect)?;
            anyhow::ensure!(
                name == section.effect_name,
                ""
            );
            // このエラーはログに出さない（内部で使うだけ）ため、文言は持たない。
            anyhow::ensure!(
                self.effects.contains(&name),
                ""
            );
            let (effect_type, flags) = self.edit.get_effect_type_flag(*effect)?;
            entries.push(EffectEntry {
                index,
                name,
                effect_type,
                flags,
                enabled: self.edit.get_effect_enable(*effect)?,
                locked: self.edit.get_effect_lock(*effect)?,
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
}

impl EditorPort for AviUtl2Port<'_> {
    type Object = ObjectHandle;
    type Effect = aviutl2::generic::EffectHandle;

    fn object_name(&self, object: Self::Object) -> anyhow::Result<Option<String>> {
        Ok(self.edit.get_object_name(object)?)
    }

    fn effect_available(&self, name: &str) -> bool {
        self.effects.contains(name)
    }

    fn effect_item_available(&self, effect: &str, item: &str) -> bool {
        self.effect_items
            .get(effect)
            .is_some_and(|items| items.contains(item))
    }

    fn inspect(&self, object: Self::Object) -> anyhow::Result<ObjectSnapshot> {
        Ok(self.inspect_with_effects_impl(object)?.0)
    }

    fn inspect_with_effects(
        &self,
        object: Self::Object,
    ) -> anyhow::Result<(ObjectSnapshot, Vec<Self::Effect>)> {
        self.inspect_with_effects_impl(object)
    }

    fn object_position(&self, object: Self::Object) -> anyhow::Result<(usize, usize)> {
        let frame = self.edit.get_object_layer_frame(object)?;
        Ok((frame.layer, frame.start))
    }

    fn effect_handles(&self, object: Self::Object) -> anyhow::Result<Vec<Self::Effect>> {
        Ok(self.edit.get_effects(object)?)
    }

    fn all_objects(&self) -> anyhow::Result<Vec<Self::Object>> {
        let mut objects = Vec::new();
        for layer in 0..self.edit.layers().len() {
            for (_, object) in self.edit.layer(layer).objects() {
                objects.push(object);
            }
        }
        Ok(objects)
    }

    fn find_free_layer(
        &self,
        start_layer: usize,
        range: FrameRange,
    ) -> anyhow::Result<Option<usize>> {
        let mut occupied = Vec::new();
        let layer_count = self.edit.layers().len();
        for layer in 0..=layer_count {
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
        Ok(placement::first_free_layer(start_layer, range, occupied))
    }

    fn is_layer_free(
        &self,
        layer: usize,
        range: FrameRange,
        ignore: Option<Self::Object>,
    ) -> anyhow::Result<bool> {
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
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn create_from_alias(
        &self,
        alias: &str,
        layer: usize,
        start: usize,
        length: usize,
    ) -> anyhow::Result<Self::Object> {
        Ok(self
            .edit
            .create_object_from_alias(alias, layer, start, length)?)
    }

    fn validate_created(
        &self,
        object: Self::Object,
        expected_names: &[String],
    ) -> anyhow::Result<()> {
        let alias_text = self.edit.get_object_alias(object)?;
        let parsed = alias::parse(&alias_text)?;
        let effects = self.edit.get_effects(object)?;
        let names = effects
            .iter()
            .map(|effect| self.edit.get_effect_name(*effect))
            .collect::<Result<Vec<_>, _>>()?;
        let alias_names = parsed
            .sections
            .iter()
            .map(|section| section.effect_name.clone())
            .collect::<Vec<_>>();
        assert_effect_order(&names, &alias_names)?;
        anyhow::ensure!(
            names == expected_names,
            ""
        );
        Ok(())
    }

    fn delete_effect(&self, object: Self::Object, effect: Self::Effect) -> anyhow::Result<()> {
        Ok(self.edit.delete_effect(object, effect)?)
    }

    fn set_effect_state(
        &self,
        effect: Self::Effect,
        enabled: bool,
        locked: bool,
    ) -> anyhow::Result<()> {
        self.edit.set_effect_enable(effect, enabled)?;
        self.edit.set_effect_lock(effect, locked)?;
        Ok(())
    }

    fn get_effect_item_value(&self, effect: Self::Effect, item: &str) -> anyhow::Result<String> {
        Ok(self.edit.get_effect_item_value(effect, item)?)
    }

    fn get_effect_item_animated(&self, effect: Self::Effect, item: &str) -> anyhow::Result<bool> {
        Ok(self
            .edit
            .get_effect_track_info(effect, item)?
            .mode
            .is_some())
    }

    fn create_effect(&self, object: Self::Object, name: &str) -> anyhow::Result<Self::Effect> {
        Ok(self.edit.create_effect(object, name)?)
    }

    fn set_effect_item_value(
        &self,
        effect: Self::Effect,
        item: &str,
        value: &str,
    ) -> anyhow::Result<()> {
        Ok(self.edit.set_effect_item_value(effect, item, value)?)
    }

    fn move_effect(
        &self,
        object: Self::Object,
        effect: Self::Effect,
        index: usize,
    ) -> anyhow::Result<()> {
        self.edit.move_effect(object, effect, index)?;
        Ok(())
    }

    fn delete_object(&self, object: Self::Object) -> anyhow::Result<()> {
        Ok(self.edit.delete_object(object)?)
    }

    fn set_object_name_default(&self, object: Self::Object) -> anyhow::Result<()> {
        Ok(self.edit.set_object_name(object, None)?)
    }

    fn move_object(&self, object: Self::Object, layer: usize, start: usize) -> anyhow::Result<()> {
        Ok(self.edit.move_object(object, layer, start)?)
    }

    fn focus(&self, object: Self::Object) -> anyhow::Result<()> {
        Ok(self.edit.set_focus_object(Some(object))?)
    }
}


// 注: ObjectSnapshot::supports_* のテストは core::merge のテストでカバーされているため、
// ここに重複して置かれていた同内容のテストは削除した。
