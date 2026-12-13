use aviutl2::generic::{EffectFlag, EffectType};

/// エフェクト１個分の情報
#[derive(Clone)]
pub struct EffectEntry {
    pub name: String,
    pub effect_type: EffectType,
    pub flags: EffectFlag,
}

/// 右クリックされたフィルタ情報の情報
#[derive(Clone)]
pub struct Anchor {
    pub effect_name: String,
    pub same_name_index: usize,
}

/// オブジェクト１個分の情報
#[derive(Clone)]
pub struct ObjectSnapshot {
    pub layer: usize,
    pub start: usize,
    pub end: usize,
    pub alias: String,
    pub effects: Vec<EffectEntry>,
    pub section_count: usize,
}

impl ObjectSnapshot {
    /// 出力切替フィルタがあればそのフラグを、それ以外は1つ目のフラグから算出する
    fn supports_flag(&self, supports: fn(&EffectFlag) -> bool) -> bool {
        match self.effects.get(1) {
            Some(second) if second.effect_type == EffectType::Output => supports(&second.flags),
            _ => self
                .effects
                .first()
                .is_some_and(|first| supports(&first.flags)),
        }
    }

    /// オブジェクトが映像に対応するか返す
    pub fn supports_video(&self) -> bool {
        self.supports_flag(|flags| flags.video)
    }

    /// オブジェクトが音声に対応するか返す
    pub fn supports_audio(&self) -> bool {
        self.supports_flag(|flags| flags.audio)
    }

    /// オブジェクトがカメラに対応するか返す
    pub fn supports_camera(&self) -> bool {
        self.supports_flag(|flags| flags.camera)
    }
}

/// 分離・結合対象のフィルタ効果範囲
pub struct SelEffectRange(pub Vec<usize>);

/// 分離か結合か
#[derive(PartialEq)]
pub enum Purpose {
    Separate,
    Merge,
}

/// フィルタ効果の種類が映像か音声かカメラか
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MediaCategory {
    Audio,
    Camera,
}

impl MediaCategory {
    /// 翻訳前のメディア種別名を返す
    pub fn raw_label(self) -> &'static str {
        match self {
            Self::Audio => "音声",
            Self::Camera => "カメラ",
        }
    }
}

pub const MEDIA_CATEGORY_SEPARATOR: &str = "/";

/// 結合できない対象（エフェクト名かメディア種別）
#[derive(Debug, Clone, PartialEq)]
pub enum CannotMergeSubject {
    Effect(String),
    Media(Vec<MediaCategory>),
}

/// 利用者向けログに出す定型の通知
#[derive(Debug, Clone)]
pub enum Notice {
    /// 分離できるフィルタ効果がありません。
    NoSeparableFilters,
    /// 分離できる基本効果がありません。
    NoSeparableBasicEffects,
    /// 空きレイヤーがありません。
    NoFreeLayer,
    /// 結合できるオブジェクトがありません。
    NoMergeTarget,
    /// {destination}に{subject}フィルタは結合できません。
    CannotMerge {
        destination: String,
        subject: CannotMergeSubject,
    },
    /// Basic_Sが未導入のため中心XYZを分離できません。
    BasicSNotInstalled,
    /// 縦横比に移動方法が設定されているため分離できません。
    AspectRatioAnimated,
    /// 中間点の区間数が減ったため、いくつかの値が失われた可能性があります。
    IntermediatePointsLost,
}

impl Notice {
    /// テンプレートと値から通知が同種か判定する
    fn same_group(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Notice::CannotMerge {
                    destination: left_destination,
                    subject: left_subject,
                },
                Notice::CannotMerge {
                    destination: right_destination,
                    subject: right_subject,
                },
            ) => left_destination == right_destination && left_subject == right_subject,
            _ => self.template() == other.template(),
        }
    }

    /// 同種判定に使う未翻訳の文言テンプレートを返す
    pub fn template(&self) -> &'static str {
        match self {
            Notice::NoSeparableFilters => "分離できるフィルタ効果がありません。",
            Notice::NoSeparableBasicEffects => "分離できる基本効果がありません。",
            Notice::NoFreeLayer => "空きレイヤーがありません。",
            Notice::NoMergeTarget => "結合できるオブジェクトがありません。",
            Notice::CannotMerge { .. } => "{}に{}フィルタは結合できません。",
            Notice::BasicSNotInstalled => "Basic_Sが未導入のため中心XYZを分離できません。",
            Notice::AspectRatioAnimated => "縦横比に移動方法が設定されているため分離できません。",
            Notice::IntermediatePointsLost => {
                "中間点の区間数が減ったため、いくつかの値が失われた可能性があります。"
            }
        }
    }

    /// 未翻訳の表示文を返す
    pub fn render_raw(&self) -> String {
        let mut text = self.template().to_string();
        if let Notice::CannotMerge {
            destination,
            subject,
        } = self
        {
            let subject = match subject {
                CannotMergeSubject::Effect(name) => name.clone(),
                CannotMergeSubject::Media(categories) => categories
                    .iter()
                    .map(|category| category.raw_label())
                    .collect::<Vec<_>>()
                    .join(MEDIA_CATEGORY_SEPARATOR),
            };
            for value in [destination.as_str(), subject.as_str()] {
                text = text.replacen("{}", value, 1);
            }
        }
        text
    }
}

impl std::fmt::Display for Notice {
    /// 通知の未翻訳表示をフォーマッターへ書き込む
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.render_raw())
    }
}

impl std::error::Error for Notice {}

/// 通知を同種ごとに集約する記録
#[derive(Default)]
pub struct NoticeLog {
    entries: Vec<(Notice, usize)>,
}

impl NoticeLog {
    /// 通知を記録し、同種があれば件数を増やす
    pub fn push(&mut self, notice: Notice) {
        if let Some((_, count)) = self
            .entries
            .iter_mut()
            .find(|(entry, _)| entry.same_group(&notice))
        {
            *count += 1;
        } else {
            self.entries.push((notice, 1));
        }
    }

    /// 発生順の通知と同種の件数を返す
    pub fn entries(&self) -> &[(Notice, usize)] {
        &self.entries
    }
}
