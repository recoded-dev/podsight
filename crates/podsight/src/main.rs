use gpui_kit::{AppContext, QuitMode, TaskExt, WindowOptions, component::TitleBar, px, size};
use podsight::Workspaces;
use podsight_core::{Backend, Contexts};

fn main() -> Result<(), podsight_core::Error> {
    let wanted = std::env::var("RUST_LOG").ok();
    tracing_subscriber::fmt()
        .with_env_filter(podsight::log_filter(wanted.as_deref()))
        .init();

    let backend = Backend::new()?.with_shell_path();
    let contexts = Contexts::load();

    gpui_kit::application()
        // On macOS, apps keep running without a window by default, but
        // PodSight has no way to open a new one.
        .with_quit_mode(QuitMode::LastWindowClosed)
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            podsight::init(cx);
            podsight::load_settings(podsight::settings_file(), cx);
            let options = WindowOptions {
                window_min_size: Some(size(px(880.), px(480.))),
                ..TitleBar::window_options()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| Workspaces::new(backend, contexts, window, cx))
            })
            .detach_and_log_err(cx);
        });
    Ok(())
}
