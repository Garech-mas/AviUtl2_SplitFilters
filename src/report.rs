use crate::pipeline::Summary;

pub fn translate_format(message: &str, values: &[String]) -> String {
    let mut translated = aviutl2::config::translate(message);
    for value in values {
        translated = translated.replacen("{}", value, 1);
    }
    translated
}

pub fn log_summary(summary: &Summary) {
    let message = translate_format(
        "フィルタ分離の結果: 成功 {} 件、スキップ {} 件、失敗 {} 件",
        &[
            summary.succeeded.to_string(),
            summary.skipped.to_string(),
            summary.failed.to_string(),
        ],
    );
    tracing::info!("{message}");
    if summary.warnings > 0 {
        let warning = translate_format("警告 {} 件", &[summary.warnings.to_string()]);
        tracing::warn!("{warning}");
    }
    if let Some(reason) = &summary.critical {
        tracing::error!("{}", aviutl2::config::translate(reason));
    }
}

#[cfg(windows)]
pub fn warning_beep() {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBeep(kind: u32) -> i32;
    }

    if unsafe { MessageBeep(0x0000_0030) } == 0 {
        tracing::warn!(
            "{}",
            aviutl2::config::translate("警告音を再生できませんでした")
        );
    }
}

#[cfg(not(windows))]
pub fn warning_beep() {
    tracing::warn!(
        "{}",
        aviutl2::config::translate("このプラットフォームでは警告音を再生できません")
    );
}
