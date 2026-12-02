use crate::core::{
    model::ObjectSnapshot,
    placement::FrameRange,
};

pub trait EditorPort {
    type Object: Copy + Eq;
    type Effect: Copy;

    fn inspect(&self, object: Self::Object) -> anyhow::Result<ObjectSnapshot>;
    fn inspect_with_effects(
        &self,
        object: Self::Object,
    ) -> anyhow::Result<(ObjectSnapshot, Vec<Self::Effect>)> {
        Ok((self.inspect(object)?, self.effect_handles(object)?))
    }
    /// 既定実装は inspect() 経由で全情報を取得するため割高。
    /// 位置だけを安く取得できる実装側は必ずオーバーライドすること
    /// （AviUtl2Port はオーバーライド済み）。
    fn object_position(&self, object: Self::Object) -> anyhow::Result<(usize, usize)> {
        let snapshot = self.inspect(object)?;
        Ok((snapshot.layer, snapshot.start))
    }
    /// オブジェクト名（カスタム名）。標準名のオブジェクトでは None。
    /// ログ表示用にオブジェクト名が必要な場合だけ使う想定で、
    /// 既定では未対応（None）とする。
    fn object_name(&self, _object: Self::Object) -> anyhow::Result<Option<String>> {
        Ok(None)
    }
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
    fn set_object_name_default(&self, object: Self::Object) -> anyhow::Result<()>;
    fn move_object(&self, object: Self::Object, layer: usize, start: usize) -> anyhow::Result<()>;
    fn delete_effect(&self, object: Self::Object, effect: Self::Effect) -> anyhow::Result<()>;
    fn focus(&self, object: Self::Object) -> anyhow::Result<()>;
}

pub fn assert_effect_order(
    actual_names: &[String],
    expected_names: &[String],
) -> anyhow::Result<()> {
    // Vec の等価比較は長さの不一致も検出するので、項目数の事前チェックは冗長だった。
    anyhow::ensure!(
        actual_names == expected_names,
        ""
    );
    Ok(())
}
