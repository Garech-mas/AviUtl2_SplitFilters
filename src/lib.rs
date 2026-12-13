use aviutl2::generic::{GenericPlugin, GenericPluginTable, HostAppHandle};

mod core;
mod editor;
mod menu;
mod pipeline;
mod report;

pub(crate) static EDIT_HANDLE: aviutl2::generic::GlobalEditHandle =
    aviutl2::generic::GlobalEditHandle::new();

#[aviutl2::plugin(GenericPlugin)]
pub(crate) struct SplitFilters {}

impl GenericPlugin for SplitFilters {
    /// ロガーを初期化してプラグインを生成する
    fn new(_info: aviutl2::AviUtl2Info) -> aviutl2::AnyResult<Self> {
        aviutl2::tracing_subscriber::fmt()
            .with_max_level(aviutl2::tracing::Level::DEBUG)
            .event_format(report::MessageOnlyFormatter)
            .with_writer(aviutl2::logger::AviUtl2LogWriter)
            .init();

        Ok(Self {})
    }

    /// プラグイン情報を返す
    fn plugin_info(&self) -> GenericPluginTable {
        GenericPluginTable {
            name: aviutl2::config::translate("フィルタ分離"),
            information: report::translate_format(
                "フィルタ分離 v{} by Garech",
                &[env!("CARGO_PKG_VERSION").to_string()],
            ),
        }
    }

    /// メニューを登録して編集ハンドルを初期化する
    fn register(&mut self, registry: &mut HostAppHandle) {
        menu::register_menus(registry);
        EDIT_HANDLE.init(registry.create_edit_handle());
    }

    /// 初回プロジェクト読み込み後にエフェクト一覧を初期化する
    fn on_project_load(&mut self, _project: &mut aviutl2::generic::ProjectFile) {
        menu::initialize_effect_catalog();
    }
}

aviutl2::register_generic_plugin!(SplitFilters);
