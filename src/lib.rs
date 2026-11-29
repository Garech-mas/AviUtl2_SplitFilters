use aviutl2::generic::{GenericPlugin, GenericPluginTable, HostAppHandle};

mod adapter;
pub mod core;
mod menu;
mod pipeline;
mod report;

pub(crate) static EDIT_HANDLE: aviutl2::generic::GlobalEditHandle =
    aviutl2::generic::GlobalEditHandle::new();

#[aviutl2::plugin(GenericPlugin)]
pub(crate) struct SplitFilters {}

impl GenericPlugin for SplitFilters {
    fn new(_info: aviutl2::AviUtl2Info) -> aviutl2::AnyResult<Self> {
        aviutl2::tracing_subscriber::fmt()
            .with_max_level(if cfg!(debug_assertions) {
                aviutl2::tracing::Level::DEBUG
            } else {
                aviutl2::tracing::Level::INFO
            })
            .event_format(aviutl2::logger::AviUtl2Formatter)
            .with_writer(aviutl2::logger::AviUtl2LogWriter)
            .init();

        Ok(Self {})
    }

    fn plugin_info(&self) -> GenericPluginTable {
        GenericPluginTable {
            name: aviutl2::config::translate("フィルタ分離"),
            information: report::translate_format(
                "フィルタ分離 v{} by Garech",
                &[env!("CARGO_PKG_VERSION").to_string()],
            ),
        }
    }

    fn register(&mut self, registry: &mut HostAppHandle) {
        menu::register_menus(registry);
        EDIT_HANDLE.init(registry.create_edit_handle());
    }
}

aviutl2::register_generic_plugin!(SplitFilters);
