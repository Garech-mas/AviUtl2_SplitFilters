#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectKind {
    Filter,
    Input,
    SceneChange,
    Control,
    Output,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectEntry {
    pub index: usize,
    pub name: String,
    pub kind: EffectKind,
    pub enabled: bool,
    pub locked: bool,
    pub supports_video: bool,
    pub supports_audio: bool,
    pub supports_filter: bool,
    pub supports_camera: bool,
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
    pub name: Option<String>,
    pub layer_locked: bool,
    pub flags: ObjectFlags,
    pub video: bool,
    pub audio: bool,
    pub section_count: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ObjectFlags {
    pub group: bool,
    pub camera: bool,
    pub clipping: bool,
    pub clipping_upper: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection(pub Vec<usize>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Separate,
    Merge,
}
