use aviutl2::tracing_subscriber::fmt::FormatFields as _;

use crate::{
    core::model::{CannotMergeSubject, MEDIA_CATEGORY_SEPARATOR, MediaCategory, Notice},
    pipeline::Summary,
};

pub const FAILURE_MESSAGE: &str = "処理に失敗しました。";
pub const UNDO_FAILURE_MESSAGE: &str = "処理に失敗しました。Ctrl+Zで操作を元に戻してください。";

/// 文字列を翻訳して `{}` へ値を埋める
pub fn translate_format(message: &str, values: &[String]) -> String {
    let mut translated = aviutl2::config::translate(message);
    for value in values {
        translated = translated.replacen("{}", value, 1);
    }
    translated
}

/// エフェクト名を[Effect]セクションで翻訳する
pub fn translate_effect_name(name: &str) -> String {
    aviutl2::config::get_language_text("Effect", name)
}

/// メディア種別を翻訳して表示用に結合する
fn translate_media_label(categories: &[MediaCategory]) -> String {
    categories
        .iter()
        .map(|category| aviutl2::config::translate(category.raw_label()))
        .collect::<Vec<_>>()
        .join(MEDIA_CATEGORY_SEPARATOR)
}

/// ログを翻訳する
pub fn render_notice(notice: &Notice) -> String {
    match notice {
        Notice::CannotMerge {
            destination,
            subject,
        } => translate_format(
            notice.template(),
            &[
                translate_effect_name(destination),
                match subject {
                    CannotMergeSubject::Effect(name) => translate_effect_name(name),
                    CannotMergeSubject::Media(categories) => translate_media_label(categories),
                },
            ],
        ),
        _ => aviutl2::config::translate(notice.template()),
    }
}

/// ログを1行分作る（同種の件数はまとめる）
fn render_aggregated(notice: &Notice, count: usize, suffix_template: &str) -> String {
    let mut text = render_notice(notice);
    if count >= 2 {
        text += &translate_format(suffix_template, &[count.to_string()]);
    }
    text
}

/// 実行時のログを出力する
pub fn log_summary(summary: &Summary) {
    for (notice, count) in summary.skip_notices.entries() {
        tracing::info!(
            "{}",
            render_aggregated(notice, *count, "（同種のスキップ {}件）")
        );
    }
    for (notice, count) in summary.warning_notices.entries() {
        tracing::warn!(
            "{}",
            render_aggregated(notice, *count, "（同種の警告 {}件）")
        );
    }
    let total = summary.processed;
    // 複数オブジェクト処理でスキップか失敗がある場合だけ出す
    if total > 1 && (summary.skipped > 0 || summary.failed > 0) {
        let message = translate_format(
            "フィルタ分離の結果: 成功 {} 件、スキップ {} 件、失敗 {} 件。",
            &[
                summary.succeeded.to_string(),
                summary.skipped.to_string(),
                summary.failed.to_string(),
            ],
        );
        if summary.failed > 0 {
            tracing::error!("{message}");
        } else {
            tracing::info!("{message}");
        }
    }
    if summary.undo_notice {
        // 途中まで状態が変わったときの失敗メッセージ
        tracing::error!("{}", aviutl2::config::translate(UNDO_FAILURE_MESSAGE));
    } else if total == 1 && summary.succeeded == 0 && summary.failed > 0 {
        // サマリが出ないときの失敗メッセージ
        tracing::error!("{}", aviutl2::config::translate(FAILURE_MESSAGE));
    }
}

pub struct MessageOnlyFormatter;

impl<C, N> aviutl2::tracing_subscriber::fmt::FormatEvent<C, N> for MessageOnlyFormatter
where
    C: aviutl2::tracing::Subscriber + for<'a> aviutl2::tracing_subscriber::registry::LookupSpan<'a>,
    N: for<'a> aviutl2::tracing_subscriber::fmt::FormatFields<'a> + 'static,
{
    /// イベントのメッセージだけを書き込む
    fn format_event(
        &self,
        ctx: &aviutl2::tracing_subscriber::fmt::FmtContext<'_, C, N>,
        mut writer: aviutl2::tracing_subscriber::fmt::format::Writer<'_>,
        event: &aviutl2::tracing::Event<'_>,
    ) -> std::fmt::Result {
        let mut writer = aviutl2::tracing_subscriber::fmt::format::Writer::new(&mut writer);
        ctx.format_fields(writer.by_ref(), event)?;
        writer.write_str("\n")?;
        Ok(())
    }
}

pub fn warning_beep() {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBeep(kind: u32) -> i32;
    }

    let _ = unsafe { MessageBeep(0x0000_0030) };
}
