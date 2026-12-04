#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod analytics;
mod asr;
mod cloud;
mod credential_store;
mod engine;
mod homework;
mod http;
mod icons;
mod link_metadata;
mod menus;
mod note_title;
mod ocr;
mod reminders;
mod store;
mod text_file;
mod theme;
mod theme_preference;
mod trello;
mod ui;
mod updater;
mod workspace;
use gpui::{App, AppContext, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size};
use std::borrow::Cow;
fn main() {
    if let Err(e) = run() {
        eprintln!("CNote: {e:#}");
        std::process::exit(1);
    }
}
fn run() -> anyhow::Result<()> {
    let data = directories::ProjectDirs::from("com", "cyeam", "CNote")
        .ok_or_else(|| anyhow::anyhow!("找不到应用数据目录"))?;
    let directory = std::env::var_os("CNOTE_DATA_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| data.data_dir().to_owned());
    std::fs::create_dir_all(&directory)?;
    // User content is private even on shared machines.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700))?;
    }
    analytics::start(directory.clone());
    let engine = engine::start(directory.join("notes.db"));
    let application = gpui_platform::application();
    let (url_tx, url_rx) = async_channel::unbounded();
    let launch_tx = url_tx.clone();
    for arg in std::env::args_os().skip(1) {
        if arg == "--finder" {
            continue;
        }
        if let Ok(path) = std::path::absolute(arg)
            && let Ok(url) = url::Url::from_file_path(path)
        {
            let _ = launch_tx.try_send(url.to_string());
        }
    }
    // Register before launch so cold-start URLs wait for the window to exist.
    application.on_open_urls(move |urls| {
        for url in urls {
            if workspace::Workspace::from_url(&url).is_some() || text_file::path(&url).is_some() {
                let _ = url_tx.try_send(url);
            }
        }
    });
    if std::env::var_os("CNOTE_SMOKE_TEST").is_none() {
        trello::notifications::start();
    }
    application.run(move |cx: &mut App| {
        if let Err(e) = cx
            .text_system()
            .add_fonts(vec![Cow::Borrowed(include_bytes!(
                "../assets/bootstrap-icons.ttf"
            ))])
        {
            eprintln!("CNote icons: {e}");
        }
        if cfg!(debug_assertions) && std::env::var_os("CNOTE_SMOKE_TEST").is_some() {
            if let Err(e) = icons::verify_native(cx.text_system()) {
                eprintln!("CNOTE_SMOKE_ICONS_FAILED: {e:#}");
                cx.quit();
                return;
            }
            eprintln!("CNOTE_SMOKE_ICONS_OK");
        }
        let bounds = Bounds::centered(None, size(px(1180.), px(800.)), cx);
        let result = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("CNote".into()),
                    appears_transparent: true,
                    traffic_light_position: Some(gpui::point(px(16.), px(20.))),
                }),
                window_min_size: Some(size(px(760.), px(520.))),
                ..Default::default()
            },
            move |window, cx| cx.new(|cx| ui::Notebook::new(window, cx, engine)),
        );
        let window = match result {
            Ok(window) => window,
            Err(e) => {
                eprintln!("CNote window: {e:#}");
                cx.quit();
                return;
            }
        };
        menus::install(cx, window);
        cx.spawn(async move |cx| {
            while let Ok(url) = url_rx.recv().await {
                let page = workspace::Workspace::from_url(&url);
                let document = if let Some(path) = text_file::path(&url) {
                    Some(cx.background_executor().spawn(async move {
                        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                        match text_file::read(&path) {
                            Ok(text) => serde_json::json!({"type":"tool_open_text","name":name,"text":text}),
                            Err(error) => serde_json::json!({"type":"tool_open_text","name":name,"error":format!("{error:#}")}),
                        }
                    }).await)
                } else { None };
                if window
                    .update(cx, |notebook, window, cx| {
                        if let Some(document) = document {
                            notebook.open_text_file(document, window, cx);
                        } else if let Some(page) = page {
                            notebook.switch_workspace(page, window, cx);
                        }
                        window.activate_window();
                        cx.activate(true);
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        updater::start();
        updater::set_blocked(false);
        cx.activate(true);
    });
    analytics::shutdown();
    Ok(())
}
