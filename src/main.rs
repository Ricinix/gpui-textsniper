//! GPUI TextSniper entry point (macOS only).

fn main() {
    #[cfg(not(target_os = "macos"))]
    {
        eprintln!("GPUI TextSniper is a macOS-only application.");
        std::process::exit(1);
    }

    #[cfg(target_os = "macos")]
    {
        tracing_subscriber::fmt()
            .with_env_filter(
                tracing_subscriber::EnvFilter::try_from_default_env()
                    .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
            )
            .init();

        tracing::info!("starting GPUI TextSniper");
        gpui_platform::application().run(|cx| {
            gpui_textsniper::app::start(cx);
        });
    }
}
