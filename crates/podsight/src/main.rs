use gpui_kit::{AppContext, TaskExt, TitlebarOptions, WindowOptions};
use podsight::ClusterPicker;
use podsight_core::{Backend, Contexts};
use tracing_subscriber::EnvFilter;

fn main() -> Result<(), podsight_core::Error> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn")),
        )
        .init();

    let backend = Backend::new()?.with_shell_path();
    let contexts = Contexts::load();

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let options = WindowOptions {
                titlebar: Some(TitlebarOptions {
                    title: Some("PodSight".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |_, cx| {
                cx.new(|_| ClusterPicker::new(backend, contexts))
            })
            .detach_and_log_err(cx);
        });
    Ok(())
}
