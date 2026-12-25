use halogen::custom::CustomPage;
use halogen::i18n::Label;
use halogen::{Icon, Width};
use laravel::auth::{Access, Authenticated};
use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::admin::Section;
use crate::models::User;
use crate::policies::AdminPolicy;

pub fn read_machine_id() -> String {
    let data_dir = std::env::var("DATA_DIR").unwrap_or_else(|_| "storage/app".to_string());
    let path = std::path::Path::new(&data_dir).join("machine-id");
    std::fs::read_to_string(&path)
        .map(|s| s.trim().to_string())
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "local".to_string())
}

fn render_custom_route(component: &'static str, title: &'static str, params: Value) -> Page {
    inertia::render(
        component,
        props! {
            title => title,
            maxContentWidth => Some(Width::SevenExtraLarge),
            headerActions => Vec::<Value>::new(),
            actionStates => json!({}),
            iconNodes => json!({}),
            props => json!({ "params": params.clone(), "machineId": read_machine_id() }),
            params => params,
        },
    )
    .without_ssr()
}

macro_rules! router_custom_page {
    (
        $name:ident,
        component = $component:literal,
        title = $title:literal,
        slug = $slug:literal,
        label = $label:literal,
        icon = $icon:expr,
        sort = $sort:expr
        $(, group = $group:expr)?
        $(, hidden = $hidden:expr)?
    ) => {
        pub struct $name;

        impl halogen::PanelPage for $name {
            type User = User;

            const SLUG: &'static str = $slug;
            const NAVIGATION_ICON: Option<Icon> = Some($icon);
            const NAVIGATION_SORT: Option<i32> = Some($sort);
            const SHOULD_REGISTER_NAVIGATION: bool = true $(&& !$hidden)?;

            fn title() -> Label {
                Label::from($title)
            }

            fn navigation_label() -> Label {
                Label::from($label)
            }

            fn navigation_group() -> Option<Label> {
                None $(.or(Some($group.into())))?
            }
        }

        impl CustomPage for $name {
            type Props = Value;
            type Query = ();

            const COMPONENT: &'static str = $component;
            const MAX_CONTENT_WIDTH: Option<Width> = Some(Width::SevenExtraLarge);

            async fn authorize(user: &User) -> laravel::Result<Access> {
                Ok(if AdminPolicy::view_panel(user) {
                    Access::allow()
                } else {
                    Access::deny("Forbidden")
                })
            }

            async fn props(_user: &User, _query: ()) -> laravel::Result<Value> {
                Ok(json!({ "machineId": read_machine_id() }))
            }
        }
    };
}

// Primary navigation (ungrouped, exact 9Router sidebar order)
router_custom_page!(
    EndpointPage,
    component = "EndpointPage",
    title = "Endpoint & Key",
    slug = "endpoint",
    label = "Endpoint & Key",
    icon = Icon::KeyRound,
    sort = 1
);
router_custom_page!(
    ProvidersPage,
    component = "ProvidersPage",
    title = "Providers",
    slug = "providers",
    label = "Providers",
    icon = Icon::Server,
    sort = 2
);
router_custom_page!(
    CombosPage,
    component = "CombosPage",
    title = "Combo & Vision Adapter",
    slug = "combos",
    label = "Combo & Vision Adapter",
    icon = Icon::Layers,
    sort = 3
);
router_custom_page!(
    UsagePage,
    component = "UsagePage",
    title = "Usage",
    slug = "usage",
    label = "Usage",
    icon = Icon::ChartColumn,
    sort = 4
);
router_custom_page!(
    QuotaPage,
    component = "QuotaPage",
    title = "Quota Tracker",
    slug = "quota",
    label = "Quota Tracker",
    icon = Icon::Gauge,
    sort = 5
);
router_custom_page!(
    TokenSaverPage,
    component = "TokenSaverPage",
    title = "Token Saver",
    slug = "token-saver",
    label = "Token Saver",
    icon = Icon::Sparkles,
    sort = 6
);
router_custom_page!(
    CliToolsPage,
    component = "CliToolsPage",
    title = "CLI Tools",
    slug = "cli-tools",
    label = "CLI Tools",
    icon = Icon::Terminal,
    sort = 7
);
router_custom_page!(
    AuditPage,
    component = "AuditPage",
    title = "Audit Log",
    slug = "audit",
    label = "Audit Log",
    icon = Icon::Clock,
    sort = 8
);

// Hidden secondary pages (linked from other pages)
router_custom_page!(
    ApiKeyUsagePage,
    component = "ApiKeyUsagePage",
    title = "API Key Usage",
    slug = "api-key-usage",
    label = "API Key Usage",
    icon = Icon::ChartColumn,
    sort = 90,
    hidden = true
);
router_custom_page!(
    PxpipePage,
    component = "PxpipePage",
    title = "Pxpipe",
    slug = "pxpipe",
    label = "Pxpipe",
    icon = Icon::Activity,
    sort = 91,
    hidden = true
);
router_custom_page!(
    ExperimentsPage,
    component = "ExperimentsPage",
    title = "Experiment Features",
    slug = "experiments",
    label = "Experiment Features",
    icon = Icon::Sparkles,
    sort = 6,
    group = Section::System
);
router_custom_page!(
    BasicChatPage,
    component = "BasicChatPage",
    title = "Basic Chat",
    slug = "basic-chat",
    label = "Basic Chat",
    icon = Icon::MessageSquare,
    sort = 93,
    hidden = true
);

// System group (exact original 9Router sidebar order)
router_custom_page!(
    ProxyPoolsPage,
    component = "ProxyPoolsPage",
    title = "Proxy Pools",
    slug = "proxy-pools",
    label = "Proxy Pools",
    icon = Icon::Network,
    sort = 1,
    group = Section::System
);
router_custom_page!(
    ConsoleLogPage,
    component = "ConsoleLogPage",
    title = "Console Log",
    slug = "console-log",
    label = "Console Log",
    icon = Icon::Terminal,
    sort = 2,
    group = Section::System
);
router_custom_page!(
    ErrorLogPage,
    component = "ErrorLogPage",
    title = "Error Log",
    slug = "error-log",
    label = "Error Log",
    icon = Icon::Triangle,
    sort = 3,
    group = Section::System
);
router_custom_page!(
    TranslatorPage,
    component = "TranslatorPage",
    title = "Translator",
    slug = "translator",
    label = "Translator",
    icon = Icon::ArrowLeftRight,
    sort = 4,
    group = Section::System
);
router_custom_page!(
    SettingsPage,
    component = "SettingsPage",
    title = "9Router Settings",
    slug = "settings",
    label = "9Router Settings",
    icon = Icon::Settings,
    sort = 5,
    group = Section::System
);
router_custom_page!(
    LogsPage,
    component = "LogsPage",
    title = "Logs",
    slug = "logs",
    label = "Logs",
    icon = Icon::FileText,
    sort = 94,
    hidden = true
);
router_custom_page!(
    MitmPage,
    component = "MitmPage",
    title = "MITM Proxy",
    slug = "mitm",
    label = "MITM Proxy",
    icon = Icon::ShieldCheck,
    sort = 95,
    hidden = true
);

pub const ALL_ASSET_PAGES: &[&str] = &[
    "EndpointPage",
    "ProvidersPage",
    "ProvidersNewPage",
    "ProviderDetailPage",
    "CombosPage",
    "UsagePage",
    "ApiKeyUsagePage",
    "QuotaPage",
    "TokenSaverPage",
    "CliToolsPage",
    "CliToolDetailPage",
    "AuditPage",
    "ConsoleLogPage",
    "ErrorLogPage",
    "LogsPage",
    "TranslatorPage",
    "ProxyPoolsPage",
    "MitmPage",
    "SettingsPage",
    "PxpipePage",
    "ExperimentsPage",
    "BasicChatPage",
    "MediaWebPage",
    "MediaKindPage",
    "MediaDetailPage",
    "MediaComboPage",
];

// Parameterized & Media sub-routes mounted inside Panel::authenticated_routes.
pub async fn providers_new(Authenticated(user): Authenticated<User>) -> laravel::Result<Page> {
    if !AdminPolicy::view_panel(&user) {
        return Err(laravel::abort(403));
    }
    Ok(render_custom_route("ProvidersNewPage", "Add Provider", json!({})))
}

pub async fn provider_detail(
    Authenticated(user): Authenticated<User>,
    Params(id): Params<String>,
) -> laravel::Result<Page> {
    if !AdminPolicy::view_panel(&user) {
        return Err(laravel::abort(403));
    }
    Ok(render_custom_route(
        "ProviderDetailPage",
        "Provider Details",
        json!({ "id": id }),
    ))
}

pub async fn cli_tool_detail(
    Authenticated(user): Authenticated<User>,
    Params(tool_id): Params<String>,
) -> laravel::Result<Page> {
    if !AdminPolicy::view_panel(&user) {
        return Err(laravel::abort(403));
    }
    Ok(render_custom_route(
        "CliToolDetailPage",
        "CLI Tool",
        json!({ "toolId": tool_id }),
    ))
}

pub async fn media_web(Authenticated(user): Authenticated<User>) -> laravel::Result<Page> {
    if !AdminPolicy::view_panel(&user) {
        return Err(laravel::abort(403));
    }
    Ok(render_custom_route(
        "MediaWebPage",
        "Web Fetch & Search",
        json!({ "kind": "web" }),
    ))
}

pub async fn media_combo(
    Authenticated(user): Authenticated<User>,
    Params(id): Params<String>,
) -> laravel::Result<Page> {
    if !AdminPolicy::view_panel(&user) {
        return Err(laravel::abort(403));
    }
    Ok(render_custom_route(
        "MediaComboPage",
        "Media Combo",
        json!({ "id": id }),
    ))
}

pub async fn media_kind(
    Authenticated(user): Authenticated<User>,
    Params(kind): Params<String>,
) -> laravel::Result<Page> {
    if !AdminPolicy::view_panel(&user) {
        return Err(laravel::abort(403));
    }
    let title = match kind.as_str() {
        "embedding" => "Embedding",
        "image" => "Image",
        "video" => "Video",
        "tts" => "TTS",
        "stt" => "STT",
        "systemone" => "SystemOne",
        _ => "Media Providers",
    };
    Ok(render_custom_route("MediaKindPage", title, json!({ "kind": kind })))
}

pub async fn media_detail(
    Authenticated(user): Authenticated<User>,
    Params((kind, id)): Params<(String, String)>,
) -> laravel::Result<Page> {
    if !AdminPolicy::view_panel(&user) {
        return Err(laravel::abort(403));
    }
    Ok(render_custom_route(
        "MediaDetailPage",
        "Media Provider Details",
        json!({ "kind": kind, "id": id }),
    ))
}
