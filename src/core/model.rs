use aviutl2::generic::{EffectFlag, EffectType};


#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectEntry {
    pub index: usize,
    pub name: String,
    pub effect_type: EffectType,
    pub flags: EffectFlag,
    pub enabled: bool,
    pub locked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Anchor {
    pub effect_name: String,
    pub same_name_index: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectSnapshot {
    pub layer: usize,
    pub start: usize,
    pub end: usize,
    pub alias: String,
    pub effects: Vec<EffectEntry>,
    pub section_count: usize,
}

impl ObjectSnapshot {
    /// 2つ目が Output ならそのフラグを使い、それ以外または存在しない場合は1つ目を使う。
    fn supports_flag(&self, supports: fn(&EffectFlag) -> bool) -> bool {
        match self.effects.get(1) {
            Some(second) if second.effect_type == EffectType::Output => supports(&second.flags),
            _ => self.effects.first().is_some_and(|first| supports(&first.flags)),
        }
    }

    pub fn supports_video(&self) -> bool {
        self.supports_flag(|flags| flags.video)
    }

    pub fn supports_audio(&self) -> bool {
        self.supports_flag(|flags| flags.audio)
    }

    pub fn supports_camera(&self) -> bool {
        self.supports_flag(|flags| flags.camera)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection(pub Vec<usize>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Separate,
    Merge,
}
