use crate::core::{
    model::{ObjectFlags, ObjectSnapshot},
    placement::FrameRange,
};

pub trait EditorPort {
    type Object: Copy + Eq;
    type Effect: Copy;

    fn inspect(&self, object: Self::Object) -> anyhow::Result<ObjectSnapshot>;
    fn effect_available(&self, name: &str) -> bool;
    fn effect_item_available(&self, effect: &str, item: &str) -> bool;
    fn all_objects(&self) -> anyhow::Result<Vec<Self::Object>>;
    fn effect_handles(&self, object: Self::Object) -> anyhow::Result<Vec<Self::Effect>>;
    fn find_free_layer(
        &self,
        start_layer: usize,
        range: FrameRange,
    ) -> anyhow::Result<Option<usize>>;
    fn is_layer_free(
        &self,
        layer: usize,
        range: FrameRange,
        ignore: Option<Self::Object>,
    ) -> anyhow::Result<bool>;
    fn get_layer_lock(&self, layer: usize) -> anyhow::Result<bool>;
    fn create_from_alias(
        &self,
        alias: &str,
        layer: usize,
        start: usize,
        length: usize,
    ) -> anyhow::Result<Self::Object>;
    fn validate_created(
        &self,
        object: Self::Object,
        expected_names: &[String],
    ) -> anyhow::Result<()>;
    fn set_effect_state(
        &self,
        effect: Self::Effect,
        enabled: bool,
        locked: bool,
    ) -> anyhow::Result<()>;
    fn get_effect_item_value(&self, effect: Self::Effect, item: &str) -> anyhow::Result<String>;
    fn get_effect_item_animated(&self, effect: Self::Effect, item: &str) -> anyhow::Result<bool>;
    fn create_effect(&self, object: Self::Object, name: &str) -> anyhow::Result<Self::Effect>;
    fn set_effect_item_value(
        &self,
        effect: Self::Effect,
        item: &str,
        value: &str,
    ) -> anyhow::Result<()>;
    fn move_effect(
        &self,
        object: Self::Object,
        effect: Self::Effect,
        index: usize,
    ) -> anyhow::Result<()>;
    fn delete_object(&self, object: Self::Object) -> anyhow::Result<()>;
    fn move_object(&self, object: Self::Object, layer: usize, start: usize) -> anyhow::Result<()>;
    fn set_object_metadata(
        &self,
        object: Self::Object,
        name: Option<&str>,
        flags: ObjectFlags,
    ) -> anyhow::Result<()>;
    fn set_layer_lock(&self, layer: usize, locked: bool) -> anyhow::Result<()>;
    fn set_object_name(&self, object: Self::Object, name: Option<&str>) -> anyhow::Result<()>;
    fn delete_effect(&self, object: Self::Object, effect: Self::Effect) -> anyhow::Result<()>;
    fn focus(&self, object: Self::Object) -> anyhow::Result<()>;
}

pub fn assert_effect_order(
    actual_names: &[String],
    expected_names: &[String],
) -> anyhow::Result<()> {
    anyhow::ensure!(
        actual_names.len() == expected_names.len(),
        "エフェクト一覧とエイリアスの項目数が一致しません"
    );
    anyhow::ensure!(
        actual_names == expected_names,
        "エフェクト一覧とエイリアスの順序が一致しません"
    );
    Ok(())
}
