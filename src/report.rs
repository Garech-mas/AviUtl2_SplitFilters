use aviutl2::tracing_subscriber::fmt::FormatFields as _;

use crate::pipeline::Summary;

/// テンプレートを翻訳してから `{}` へ値を順に埋める。
/// 値を埋めた後の文を `translate` に渡しても翻訳キーと一致しないため、
/// 翻訳は必ずこの形（テンプレート＋値）で行う。
pub fn translate_format(message: &str, values: &[String]) -> String {
    let mut translated = aviutl2::config::translate(message);
    for value in values {
        translated = translated.replacen("{}", value, 1);
    }
    translated
}

/// エフェクト名（フィルタ名・オブジェクト名）の翻訳。
/// エフェクト名はプラグイン自身のセクションではなく、言語ファイルの
/// `[Effect]` セクションで定義されるため、そちらから取得する。
/// オブジェクトの標準名は先頭エフェクト名と同一であり、同じく `[Effect]` で引ける。
/// カスタム名など `[Effect]` に無い名前はそのまま返る。
pub fn translate_effect_name(name: &str) -> String {
    aviutl2::config::get_language_text("Effect", name)
}

/// anyhow エラーをログ表示用に翻訳する。
/// チェインを要素ごとに翻訳する（要素が固定文なら翻訳キーと一致する）。
/// SDK 由来の英語メッセージなど翻訳キーが無い要素は原文のまま残る。
pub fn translate_error(error: &anyhow::Error) -> String {
    error
        .chain()
        .map(|cause| aviutl2::config::translate(&cause.to_string()))
        .collect::<Vec<_>>()
        .join(": ")
}

/// ログに出すスキップ理由かどうか。
/// 出すのは、ユーザーが見て判断できる理由だけに限る（対象なし／空きレイヤーなし／
/// 非対応フィルタ／基本効果の一部が分離できない理由）。
/// 内部不整合や SDK エラーの出し分けは出さない。
/// 理由は生成時点で翻訳済みのため、日本語キーとその翻訳結果の両方と照合する。
pub fn loggable_skip_reason(reason: &str) -> bool {
    const LOGGABLE: &[&str] = &[
        "分離できるフィルタ効果がありません。",
        "分離できる基本効果がありません。",
        "空きレイヤーがありません。",
        "Basic_Sが未導入のため中心XYZを分離できません。",
        "縦横比に移動方法が設定されているため分離できません。",
    ];
    LOGGABLE
        .iter()
        .any(|key| reason == *key || reason == aviutl2::config::translate(key))
        || reason.contains("フィルタは結合できません")
        || reason.contains(&aviutl2::config::translate("フィルタは結合できません"))
}

pub fn log_summary(summary: &Summary) {
    let total = if summary.processed > 0 {
        summary.processed
    } else {
        summary.succeeded + summary.skipped + summary.failed
    };
    // 件数サマリは複数オブジェクトを処理したときだけ出す。
    // 失敗が1件でもあれば ERROR、なければ従来どおり INFO で出す。
    if total > 1 {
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
        if summary.warnings > 0 {
            let warning = translate_format("警告 {} 件。", &[summary.warnings.to_string()]);
            tracing::warn!("{warning}");
        }
    }
    if summary.undo_notice {
        // 途中まで状態が変わった失敗。理由の出し分けはせず、Undo を促す汎用文を1回だけ出す。
        tracing::error!(
            "{}",
            aviutl2::config::translate("処理に失敗しました。Ctrl+Zで操作を元に戻してください。")
        );
    } else if total == 1 && summary.succeeded == 0 && summary.failed > 0 {
        // 単一オブジェクトの失敗はサマリが出ないため、ここで告知する。
        tracing::error!("{}", aviutl2::config::translate("処理に失敗しました。"));
    }
}

/// ログのターゲット（モジュールパス）prefix を付けず、メッセージだけを出すフォーマッタ。
/// SDK 標準の AviUtl2Formatter は "[モジュール名] メッセージ" の形で出すため、
/// その prefix を外したものに差し替える。
pub struct MessageOnlyFormatter;

impl<C, N> aviutl2::tracing_subscriber::fmt::FormatEvent<C, N> for MessageOnlyFormatter
where
    C: aviutl2::tracing::Subscriber
        + for<'a> aviutl2::tracing_subscriber::registry::LookupSpan<'a>,
    N: for<'a> aviutl2::tracing_subscriber::fmt::FormatFields<'a> + 'static,
{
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

#[cfg(windows)]
pub fn warning_beep() {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBeep(kind: u32) -> i32;
    }

    // 警告音を鳴らせなくてもログには出さない（補助機能の失敗は通知しない）。
    let _ = unsafe { MessageBeep(0x0000_0030) };
}

#[cfg(not(windows))]
pub fn warning_beep() {}
