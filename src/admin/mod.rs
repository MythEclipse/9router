pub mod custom_pages;
pub mod pages;
pub mod resources;

use halogen::{AssetModule, Colors, Icon, NavigationGroup, NavigationItem, Panel, ThemeMode};
use halogen_react::React;

use crate::models::User;
use crate::policies::AdminPolicy;

#[derive(Clone, Copy, Debug, PartialEq, Eq, halogen::HasLabel)]
pub enum Section {
    #[label("Media Providers")]
    MediaProviders,
    Debug,
    System,
}

pub fn panel() -> Panel<User> {
    Panel::new(AdminPolicy::view_panel)
        .renderer::<React>()
        .path("/dashboard")
        .brand_name("9Router")
        .favicon("/favicon.svg")
        .colors(Colors::new().primary("#E56A4A"))
        .default_theme_mode(ThemeMode::Dark)
        .theme("/build/halogen/theme.css")
        .stylesheet("/build/halogen-extensions/extensions.css")
        .asset_module(
            AssetModule::new(React, "/build/halogen-extensions/extensions.js")
                .pages(custom_pages::ALL_ASSET_PAGES.iter().copied()),
        )
        .home_url("/dashboard/endpoint")
        .navigation_groups([
            NavigationGroup::new(Section::MediaProviders).icon(Icon::Sparkles),
            NavigationGroup::new(Section::Debug).icon(Icon::Terminal),
            NavigationGroup::new(Section::System).icon(Icon::Settings),
        ])
        .profile::<pages::ProfilePage>()
        // Primary 9Router UX (exact sidebar order)
        .custom_page::<custom_pages::EndpointPage>()
        .custom_page::<custom_pages::ProvidersPage>()
        .custom_page::<custom_pages::CombosPage>()
        .custom_page::<custom_pages::UsagePage>()
        .custom_page::<custom_pages::QuotaPage>()
        .custom_page::<custom_pages::TokenSaverPage>()
        .custom_page::<custom_pages::CliToolsPage>()
        .custom_page::<custom_pages::AuditPage>()
        // Hidden secondary pages
        .custom_page::<custom_pages::ApiKeyUsagePage>()
        .custom_page::<custom_pages::PxpipePage>()
        .custom_page::<custom_pages::ExperimentsPage>()
        .custom_page::<custom_pages::BasicChatPage>()
        // Media Providers navigation items
        .navigation_item(
            NavigationItem::new("Web Fetch & Search")
                .url("/dashboard/media-providers/web")
                .group(Section::MediaProviders)
                .icon(Icon::Globe)
                .sort(1),
        )
        .navigation_item(
            NavigationItem::new("Embedding")
                .url("/dashboard/media-providers/embedding")
                .group(Section::MediaProviders)
                .icon(Icon::Layers)
                .sort(2),
        )
        .navigation_item(
            NavigationItem::new("Image")
                .url("/dashboard/media-providers/image")
                .group(Section::MediaProviders)
                .icon(Icon::Image)
                .sort(3),
        )
        .navigation_item(
            NavigationItem::new("Video")
                .url("/dashboard/media-providers/video")
                .group(Section::MediaProviders)
                .icon(Icon::Video)
                .sort(4),
        )
        .navigation_item(
            NavigationItem::new("TTS")
                .url("/dashboard/media-providers/tts")
                .group(Section::MediaProviders)
                .icon(Icon::Volume2)
                .sort(5),
        )
        .navigation_item(
            NavigationItem::new("STT")
                .url("/dashboard/media-providers/stt")
                .group(Section::MediaProviders)
                .icon(Icon::Mic)
                .sort(6),
        )
        .navigation_item(
            NavigationItem::new("SystemOne")
                .url("/dashboard/media-providers/systemone")
                .group(Section::MediaProviders)
                .icon(Icon::Cpu)
                .sort(7),
        )
        // Debug group
        .custom_page::<custom_pages::ConsoleLogPage>()
        .custom_page::<custom_pages::ErrorLogPage>()
        .custom_page::<custom_pages::LogsPage>()
        .custom_page::<custom_pages::TranslatorPage>()
        // System group
        .custom_page::<custom_pages::ProxyPoolsPage>()
        .custom_page::<custom_pages::MitmPage>()
        .custom_page::<custom_pages::SettingsPage>()
        .resource::<resources::UserResource>()
        // Parameterized & Media sub-routes inside Halogen's authenticated shell
        .authenticated_routes(|route| {
            route.get("/providers/new", custom_pages::providers_new);
            route.get("/providers/{id}", custom_pages::provider_detail);
            route.get("/cli-tools/{tool_id}", custom_pages::cli_tool_detail);
            route.get("/media-providers/web", custom_pages::media_web);
            route.get("/media-providers/combo/{id}", custom_pages::media_combo);
            route.get("/media-providers/{kind}/{id}", custom_pages::media_detail);
            route.get("/media-providers/{kind}", custom_pages::media_kind);
        })
}
