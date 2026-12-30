#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

//! Prism application entry point.

use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::component::TitleBar;
use gpui_kit::{
    AppContext as _, Bounds, TaskExt as _, WindowBounds, WindowOptions, point, px, size,
};
use prism_ai::OpenAiAssistant;
use prism_core::{
    AiAssistant, Environment, InMemoryProfileStore, JsonProfileStore, KeyringSecretStore,
    ProfileService, ProfileStore, ProviderRegistry, SecretStore,
};
use prism_terminal::{PtyBackend, SystemExternalLauncher, TerminalBackend};
use prism_ui::icons::PrismIcons;
use prism_ui::panels::k8s_terminal_panel::TerminalServices;
use prism_ui::runtime::TokioRuntime;
use prism_ui::session::{LoadOutcome, SessionStore, SharedSessionStore, resolve_window_bounds};
use prism_ui::state::{AiModelDiscovery, AiModelListOutcome, AiModelOption, AppServices};
use prism_ui::workspace_view::WorkspaceView;
use tracing_subscriber::EnvFilter;

mod demo;
mod icon_assets;
#[cfg(windows)]
mod win_icon;

fn init_tracing(stderr_only: bool) {
    let filter = EnvFilter::from_default_env()
        .add_directive(
            "tokio_postgres=info"
                .parse()
                .expect("valid tracing directive"),
        )
        .add_directive(
            "tokio_postgres::simple_query=info"
                .parse()
                .expect("valid tracing directive"),
        );
    if stderr_only {
        tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_writer(std::io::stderr)
            .init();
    } else {
        tracing_subscriber::fmt().with_env_filter(filter).init();
    }
}

fn register_providers(demo: bool) -> ProviderRegistry {
    let providers = ProviderRegistry::new();
    providers.register(Arc::new(prism_provider_postgres::PostgresProviderFactory));
    providers.register(Arc::new(prism_provider_mssql::MssqlProviderFactory));
    providers.register(Arc::new(prism_provider_kubernetes::KubeProviderFactory));
    providers.register(Arc::new(prism_provider_redis::RedisProviderFactory));
    providers.register(Arc::new(prism_provider_rabbitmq::RabbitMqProviderFactory));
    providers.register(Arc::new(prism_provider_minio::MinioProviderFactory));
    providers.register(Arc::new(prism_provider_jenkins::JenkinsProviderFactory));
    providers.register(Arc::new(prism_provider_mongodb::MongoDbFactory));
    providers.register(Arc::new(prism_provider_sqlite::SqliteProviderFactory));
    providers.register(Arc::new(prism_provider_mysql::MySqlProviderFactory));
    if demo {
        // Registered last so the in-process factories replace the real ones for the demo run.
        providers.register(Arc::new(demo::DemoPostgresFactory::default()));
        providers.register(Arc::new(demo::DemoKubeFactory));
        providers.register(Arc::new(demo::DemoRedisFactory));
        providers.register(Arc::new(demo::DemoRabbitMqFactory));
        providers.register(Arc::new(demo::DemoMinioFactory));
        providers.register(Arc::new(demo::DemoJenkinsFactory));
        providers.register(Arc::new(demo::DemoMongoDbFactory));
    }
    providers
}

fn run_mcp_stdio_mode(args: &[String]) {
    let mut session_file: Option<PathBuf> = None;
    let mut env = Environment::Dev;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--session-file" => {
                if let Some(path) = iter.next() {
                    session_file = Some(PathBuf::from(path));
                }
            }
            "--env" => {
                if let Some(raw) = iter.next() {
                    env = match raw.trim().to_ascii_lowercase().as_str() {
                        "prod" | "production" => Environment::Prod,
                        "test" | "staging" | "qa" => Environment::Test,
                        _ => Environment::Dev,
                    };
                }
            }
            _ => {}
        }
    }

    let runtime = match TokioRuntime::new() {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("prism --mcp-stdio could not start Tokio runtime: {err}");
            std::process::exit(1);
        }
    };
    let providers = Arc::new(register_providers(false));
    let secrets: Arc<dyn SecretStore> = Arc::new(KeyringSecretStore::default());
    let result = runtime.handle().block_on(prism_ai::mcp::run_stdio(
        session_file.as_deref(),
        env,
        providers,
        secrets,
    ));
    runtime.shutdown();
    if let Err(err) = result {
        eprintln!("prism --mcp-stdio error: {err}");
        std::process::exit(1);
    }
}

/// Asset source that serves Prism's extra icons on top of the component bundle.
struct CompositeAssets;

impl gpui_kit::AssetSource for CompositeAssets {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<Cow<'static, [u8]>>> {
        if let Some(bytes) = icon_assets::load(path) {
            return Ok(Some(bytes));
        }
        if let Some(bytes) = PrismIcons.load(path)? {
            return Ok(Some(bytes));
        }
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> gpui_kit::Result<Vec<gpui_kit::SharedString>> {
        let mut paths = gpui_kit::assets::Assets.list(path)?;
        paths.extend(PrismIcons.list(path)?);
        paths.extend(
            icon_assets::PATHS
                .iter()
                .copied()
                .filter(|name| name.starts_with(path))
                .map(Into::into),
        );
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--mcp-stdio") {
        init_tracing(true);
        run_mcp_stdio_mode(&args);
        return;
    }

    init_tracing(false);

    let demo = args.iter().any(|arg| arg == "--demo")
        || std::env::var("PRISM_DEMO").ok().as_deref() == Some("1");

    let runtime = match TokioRuntime::new() {
        Ok(runtime) => runtime,
        Err(err) => {
            tracing::error!(error = %err, "could not start the I/O runtime");
            eprintln!("Prism could not start its I/O runtime: {err}");
            return;
        }
    };

    let (store, startup_warning): (Arc<dyn ProfileStore>, Option<String>) = if demo {
        let store = InMemoryProfileStore::new();
        for profile in demo::profiles() {
            if let Err(err) = store.upsert(profile) {
                tracing::warn!(error = %err, "could not seed a demo connection");
            }
        }
        (Arc::new(store), None)
    } else {
        match JsonProfileStore::open_default() {
            Ok(store) => (Arc::new(store), None),
            Err(err) => {
                let warning = format!(
                    "The profile store could not be opened ({err}). Connections are kept in \
                     memory and will not survive a restart."
                );
                tracing::warn!(error = %err, "falling back to an in-memory profile store");
                (Arc::new(InMemoryProfileStore::default()), Some(warning))
            }
        }
    };

    let secrets: Arc<dyn SecretStore> = Arc::new(KeyringSecretStore::default());
    let profiles = Arc::new(ProfileService::new(store, secrets.clone()));
    let providers = register_providers(demo);
    let ai: Arc<dyn AiAssistant> = if demo {
        Arc::new(demo::DemoAiAssistant::new())
    } else {
        Arc::new(OpenAiAssistant::open_default(secrets.clone()))
    };
    let model_discovery = if demo {
        AiModelDiscovery::new(Arc::new(|provider, _, _, _| {
            Box::pin(async move {
                if provider.is_cli() {
                    Ok(AiModelListOutcome::CliManaged)
                } else {
                    Ok(AiModelListOutcome::Models(vec![AiModelOption {
                        id: provider.default_model().to_string(),
                        display_name: Some(format!("{} (demo)", provider.default_model())),
                    }]))
                }
            })
        }))
    } else {
        let discovery_secrets = secrets.clone();
        AiModelDiscovery::new(Arc::new(
            move |provider, endpoint_url, inline_key, cancel| {
                let secrets = discovery_secrets.clone();
                Box::pin(async move {
                    let outcome = prism_ai::model_list::fetch_models(
                        provider,
                        &endpoint_url,
                        inline_key.as_deref(),
                        secrets,
                        cancel,
                    )
                    .await?;
                    Ok(match outcome {
                        prism_ai::model_list::ModelListOutcome::Models(models) => {
                            AiModelListOutcome::Models(
                                models
                                    .into_iter()
                                    .map(|model| AiModelOption {
                                        id: model.id,
                                        display_name: model.display_name,
                                    })
                                    .collect(),
                            )
                        }
                        prism_ai::model_list::ModelListOutcome::UnsupportedEndpoint => {
                            AiModelListOutcome::UnsupportedEndpoint
                        }
                        prism_ai::model_list::ModelListOutcome::CliManaged => {
                            AiModelListOutcome::CliManaged
                        }
                    })
                })
            },
        ))
    };
    let services = AppServices {
        profiles,
        secrets,
        providers: Arc::new(providers),
        ai,
        startup_warning,
    };

    gpui_kit::application()
        .with_assets(CompositeAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let sweep_handle = runtime.handle();
            cx.set_global(runtime);
            drop(sweep_handle.spawn_blocking(|| {
                match prism_terminal::session_dir::sweep_stale_sessions() {
                    Ok(removed) if removed > 0 => {
                        tracing::info!(removed, "swept stale terminal session directories");
                    }
                    Ok(_) => {}
                    Err(error) => {
                        tracing::warn!(
                            error = %error,
                            "could not sweep stale terminal session directories"
                        );
                    }
                }
            }));
            drop(sweep_handle);
            cx.set_global(model_discovery);
            cx.set_global(services);
            let terminal_backend: Arc<dyn TerminalBackend> = if demo {
                Arc::new(demo::DemoTerminalBackend::new())
            } else {
                Arc::new(PtyBackend::new())
            };
            cx.set_global(TerminalServices {
                backend: terminal_backend,
                launcher: Arc::new(SystemExternalLauncher::new()),
            });
            let min_window_size = size(px(900.), px(600.));
            let mut window_bounds = WindowBounds::Windowed(Bounds::new(
                point(px(80.), px(80.)),
                size(px(1180.), px(780.)),
            ));
            if !demo && let Some(path) = SessionStore::default_path() {
                let store = Arc::new(SessionStore::new(path));
                if let LoadOutcome::Loaded(session) = store.load()
                    && let Some(saved_window) = session.window
                {
                    let mut displays = Vec::new();
                    let primary_id = cx.primary_display().map(|display| {
                        let id = display.id();
                        displays.push(display.visible_bounds());
                        id
                    });
                    for display in cx.displays() {
                        if primary_id != Some(display.id()) {
                            displays.push(display.visible_bounds());
                        }
                    }
                    window_bounds = resolve_window_bounds(saved_window, &displays, min_window_size);
                }
                cx.set_global(SharedSessionStore(store));
            }
            prism_ui::init(cx);

            let mut options = WindowOptions {
                window_bounds: Some(window_bounds),
                window_min_size: Some(min_window_size),
                ..TitleBar::window_options()
            };
            if let Some(titlebar) = options.titlebar.as_mut() {
                titlebar.title = Some("Prism".into());
            }

            let window = cx.open_window(options, move |window, cx| {
                window.set_window_title("Prism");
                let workspace = cx.new(|cx| WorkspaceView::new(window, cx));
                if demo {
                    let demo_view = std::env::var("PRISM_DEMO_VIEW")
                        .unwrap_or_default()
                        .trim()
                        .to_ascii_lowercase();
                    workspace.update(cx, |workspace, cx| match demo_view.as_str() {
                        "logs" => {
                            workspace.open_demo_connection("score", demo::DEMO_QUERY, window, cx);
                            workspace.open_demo_logs_with_focus(
                                "prod-cluster",
                                "payments",
                                "api-7d9f8c-x2k9p",
                                true,
                                window,
                                cx,
                            );
                        }
                        "redis" => workspace.open_demo_panel("cache-prod", window, cx),
                        "rabbitmq" => workspace.open_demo_panel("mq-dev", window, cx),
                        "minio" => workspace.open_demo_panel("storage-dev", window, cx),
                        "jenkins" => workspace.open_demo_panel("ci-dev", window, cx),
                        "terminal" => {
                            workspace.open_demo_terminal(
                                "prod-cluster",
                                Some("payments"),
                                window,
                                cx,
                            );
                        }
                        "mongodb" => workspace.open_demo_mongo_collection(
                            "catalog-dev",
                            "shop",
                            "orders",
                            window,
                            cx,
                        ),
                        _ => {
                            workspace.open_demo_connection("score", demo::DEMO_QUERY, window, cx);
                            workspace.open_demo_logs_with_focus(
                                "prod-cluster",
                                "payments",
                                "api-7d9f8c-x2k9p",
                                false,
                                window,
                                cx,
                            );
                        }
                    });
                }
                // Shut every embedded terminal session down cleanly before the I/O runtime goes.
                let workspace_for_quit = workspace.downgrade();
                cx.on_app_quit(move |cx| {
                    let _ = workspace_for_quit.update(cx, |workspace, cx| {
                        workspace.shutdown_terminals(cx);
                    });
                    async {}
                })
                .detach();
                cx.new(|cx| gpui_kit::component::Root::new(workspace, window, cx))
            });

            // The native window exists now, so hand Windows the embedded mark for both the
            // caption and the taskbar. This stays a runtime call: a build script or an `.rc`
            // manifest would collide with GPUI's own embedded Windows manifest.
            #[cfg(windows)]
            win_icon::apply_to_current_thread_windows();

            // Registered after the workspace so the workspace's quit observer runs first and
            // every live connection is disconnected while the I/O runtime still exists.
            cx.on_app_quit(|cx| {
                if cx.has_global::<TokioRuntime>() {
                    cx.remove_global::<TokioRuntime>().shutdown();
                }
                async {}
            })
            .detach();

            window.detach_and_log_err(cx);
        });
}
