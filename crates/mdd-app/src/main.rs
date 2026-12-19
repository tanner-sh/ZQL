use gpui_kit::{component::label::Label, *};

struct BootstrapView;

impl Render for BootstrapView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(Label::new("MyDataDev GPUI Workspace"))
    }
}

fn main() {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let _ = (
        std::any::type_name::<mdd_core::enums::DbType>(),
        std::any::type_name::<mdd_store::mdd_core::enums::DbType>(),
        std::any::type_name::<mdd_dialects::mdd_core::enums::DbType>(),
        std::any::type_name::<mdd_engine::mdd_core::enums::DbType>(),
        std::any::type_name::<mdd_ops::mdd_core::enums::DbType>(),
        std::any::type_name::<mdd_server::mdd_core::enums::DbType>(),
        std::any::type_name::<mdd_ui_shell::mdd_core::enums::DbType>(),
        std::any::type_name::<mdd_ui_sql::mdd_core::enums::DbType>(),
        std::any::type_name::<mdd_ui_table::mdd_core::enums::DbType>(),
        std::any::type_name::<mdd_ui_mgmt::mdd_core::enums::DbType>(),
    );

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx: &mut App| {
            gpui_kit::init(cx);
            let bounds = Bounds::centered(None, size(px(1200.0), px(800.0)), cx);
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                cx,
                |_window, cx| cx.new(|_| BootstrapView),
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}
