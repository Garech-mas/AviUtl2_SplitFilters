use std::collections::HashMap;

use aviutl2::generic::{EditSection, EffectFlag, EffectType, ObjectFlagType, ObjectHandle};

use crate::core::{
    alias,
    model::{EffectEntry, EffectKind, ObjectSnapshot},
    placement::{self, FrameRange},
};

use super::port::{EditorPort, assert_effect_order};

pub struct AviUtl2Port<'a> {
    edit: &'a EditSection,
    effects: HashMap<String, PluginEffect>,
    effect_items: HashMap<String, std::collections::HashSet<String>>,
}

#[derive(Clone, Copy)]
struct PluginEffect {
    kind: EffectType,
    flags: EffectFlag,
}

impl<'a> AviUtl2Port<'a> {
    pub fn new(
        edit: &'a EditSection,
        effects: impl IntoIterator<Item = (String, EffectType, EffectFlag)>,
        effect_items: HashMap<String, std::collections::HashSet<String>>,
    ) -> Self {
        Self {
            edit,
            effects: effects
                .into_iter()
                .map(|(name, kind, flags)| (name, PluginEffect { kind, flags }))
                .collect(),
            effect_items,
        }
    }

    fn effect_kind(kind: EffectType) -> EffectKind {
        match kind {
            EffectType::Filter => EffectKind::Filter,
            EffectType::Input => EffectKind::Input,
            EffectType::SceneChange => EffectKind::SceneChange,
            EffectType::Control => EffectKind::Control,
            EffectType::Output => EffectKind::Output,
        }
    }
}

impl EditorPort for AviUtl2Port<'_> {
    type Object = ObjectHandle;
    type Effect = aviutl2::generic::EffectHandle;

    fn effect_available(&self, name: &str) -> bool {
        self.effects.contains_key(name)
    }

    fn effect_item_available(&self, effect: &str, item: &str) -> bool {
        self.effect_items
            .get(effect)
            .is_some_and(|items| items.contains(item))
    }

    fn inspect(&self, object: Self::Object) -> anyhow::Result<ObjectSnapshot> {
        let alias_text = self.edit.get_object_alias(object)?;
        let parsed = alias::parse(&alias_text)?;
        let effects = self.edit.get_effects(object)?;
        anyhow::ensure!(
            parsed.sections.len() == effects.len(),
            "エフェクト一覧とエイリアスの項目数が一致しません"
        );

        let mut entries = Vec::with_capacity(effects.len());
        for (index, (effect, section)) in effects.iter().zip(&parsed.sections).enumerate() {
            let name = self.edit.get_effect_name(*effect)?;
            anyhow::ensure!(
                name == section.effect_name,
                "エフェクト一覧とエイリアスの順序が一致しません"
            );
            let plugin = *self
                .effects
                .get(&name)
                .ok_or_else(|| anyhow::anyhow!("エフェクト種別を判定できません: {name}"))?;
            entries.push(EffectEntry {
                index,
                name,
                kind: Self::effect_kind(plugin.kind),
                enabled: self.edit.get_effect_enable(*effect)?,
                locked: self.edit.get_effect_lock(*effect)?,
                supports_video: plugin.flags.video,
                supports_audio: plugin.flags.audio,
                supports_filter: plugin.flags.as_filter,
                supports_camera: plugin.flags.camera,
            });
        }

        let frame = self.edit.get_object_layer_frame(object)?;
        let media_effect = entries
            .iter()
            .find(|effect| effect.kind == crate::core::model::EffectKind::Output)
            .or_else(|| entries.first());
        let video = media_effect.is_some_and(|effect| effect.supports_video);
        let audio = media_effect.is_some_and(|effect| effect.supports_audio);
        Ok(ObjectSnapshot {
            layer: frame.layer,
            start: frame.start,
            end: frame.end,
            alias: alias_text,
            effects: entries,
            name: self.edit.get_object_name(object)?,
            layer_locked: self.edit.get_layer_lock(frame.layer)?,
            flags: crate::core::model::ObjectFlags {
                group: self
                    .edit
                    .get_object_flag(object, ObjectFlagType::EnableGroup)?,
                camera: self
                    .edit
                    .get_object_flag(object, ObjectFlagType::EnableCamera)?,
                clipping: self
                    .edit
                    .get_object_flag(object, ObjectFlagType::ClippingObject)?,
                clipping_upper: self
                    .edit
                    .get_object_flag(object, ObjectFlagType::ClippingUpperObject)?,
            },
            video,
            audio,
            section_count: self.edit.get_object_section_num(object)?,
        })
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

    fn get_layer_lock(&self, layer: usize) -> anyhow::Result<bool> {
        Ok(self.edit.get_layer_lock(layer)?)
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
            "分離先のエフェクト名・順序が一致しません"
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

    fn move_object(&self, object: Self::Object, layer: usize, start: usize) -> anyhow::Result<()> {
        Ok(self.edit.move_object(object, layer, start)?)
    }

    fn set_object_metadata(
        &self,
        object: Self::Object,
        name: Option<&str>,
        flags: crate::core::model::ObjectFlags,
    ) -> anyhow::Result<()> {
        self.edit.set_object_name(object, name)?;
        for (flag, value) in [
            (ObjectFlagType::EnableGroup, flags.group),
            (ObjectFlagType::EnableCamera, flags.camera),
            (ObjectFlagType::ClippingObject, flags.clipping),
            (ObjectFlagType::ClippingUpperObject, flags.clipping_upper),
        ] {
            self.edit.set_object_flag(object, flag, value)?;
        }
        Ok(())
    }

    fn set_layer_lock(&self, layer: usize, locked: bool) -> anyhow::Result<()> {
        Ok(self.edit.set_layer_lock(layer, locked)?)
    }

    fn set_object_name(&self, object: Self::Object, name: Option<&str>) -> anyhow::Result<()> {
        Ok(self.edit.set_object_name(object, name)?)
    }

    fn focus(&self, object: Self::Object) -> anyhow::Result<()> {
        Ok(self.edit.set_focus_object(Some(object))?)
    }
}
