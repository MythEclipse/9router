import { Head, Link, router } from '@inertiajs/react';
import { type ReactNode, useEffect, useState } from 'react';
import Icon from '../components/Icon';

type NavItem = { href: string; label: string; icon: string };
type NavGroup = { label?: string; items: NavItem[] };

const NAV_GROUPS: NavGroup[] = [
    {
        items: [
            { href: '/', label: 'Dashboard', icon: 'space_dashboard' },
            { href: '/endpoints', label: 'Endpoint & Key', icon: 'api' },
            { href: '/providers', label: 'Providers', icon: 'dns' },
            { href: '/combos', label: 'Combo & Vision', icon: 'layers' },
            { href: '/keys', label: 'API Keys', icon: 'key' },
            { href: '/usage', label: 'Usage', icon: 'bar_chart' },
            { href: '/analytics', label: 'Analytics', icon: 'insights' },
            { href: '/cli-tools', label: 'CLI Tools', icon: 'terminal' },
        ],
    },
    {
        label: 'Workshop',
        items: [
            { href: '/models', label: 'Models', icon: 'auto_awesome' },
            { href: '/pricing', label: 'Pricing', icon: 'sell' },
            { href: '/media-providers', label: 'Media Providers', icon: 'perm_media' },
            { href: '/plugins', label: 'Custom Plugins', icon: 'widgets' },
            { href: '/mcp', label: 'MCP', icon: 'hub' },
            { href: '/memory', label: 'Memory', icon: 'psychology' },
            { href: '/skills', label: 'Skills', icon: 'bolt' },
            { href: '/oauth', label: 'OAuth', icon: 'passkey' },
        ],
    },
    {
        label: 'Observability',
        items: [
            { href: '/logs', label: 'Request Logs', icon: 'monitor' },
            { href: '/errors', label: 'Error Log', icon: 'bug_report' },
            { href: '/translator', label: 'Translator', icon: 'translate' },
            { href: '/security', label: 'Security', icon: 'shield' },
            { href: '/access-events', label: 'Access Events', icon: 'history' },
            { href: '/notifications', label: 'Notifications', icon: 'notifications' },
            { href: '/diagnostics', label: 'Diagnostics', icon: 'stethoscope' },
        ],
    },
    {
        label: 'System',
        items: [
            { href: '/provider-nodes', label: 'Provider Nodes', icon: 'account_tree' },
            { href: '/proxy-pools', label: 'Proxy Pools', icon: 'lan' },
            { href: '/cloud', label: 'Cloud', icon: 'cloud' },
            { href: '/tunnel', label: 'Tunnel', icon: 'public' },
            { href: '/mitm', label: 'MITM Proxy', icon: 'security' },
            { href: '/headroom', label: 'Headroom', icon: 'compress' },
            { href: '/pxpipe', label: 'Pxpipe', icon: 'image' },
            { href: '/tray', label: 'Tray', icon: 'desktop_windows' },
            { href: '/dashboard-jobs', label: 'Dashboard Jobs', icon: 'schedule' },
            { href: '/queue', label: 'Queue', icon: 'queue' },
            { href: '/tags', label: 'Tags', icon: 'label' },
            { href: '/backup', label: 'Backup', icon: 'backup' },
            { href: '/settings', label: 'Settings', icon: 'settings' },
            { href: '/settings/history', label: 'Settings History', icon: 'manage_history' },
        ],
    },
];

const LOCALE_LABELS: Record<'en' | 'id', Record<string, string>> = {
    en: {
        Changelog: 'Changelog',
        Logout: 'Logout',
        Close: 'Close',
        Dark: 'Dark',
        Light: 'Light',
        Loading: 'Loading…',
    },
    id: {
        Changelog: 'Catatan Rilis',
        Logout: 'Keluar',
        Close: 'Tutup',
        Dark: 'Gelap',
        Light: 'Terang',
        Loading: 'Memuat…',
    },
};

export default function AppLayout({ title, children }: { title: string; children: ReactNode }) {
    const [checked, setChecked] = useState(false);
    const [dark, setDark] = useState(false);
    const [locale, setLocale] = useState<'en' | 'id'>('en');
    const [mobileOpen, setMobileOpen] = useState(false);
    const [changelogOpen, setChangelogOpen] = useState(false);
    const [changelogText, setChangelogText] = useState<string | null>(null);
    const currentPath = typeof window !== 'undefined' ? window.location.pathname : '/';
    const t = LOCALE_LABELS[locale];

    useEffect(() => {
        const stored = localStorage.getItem('9router-theme');
        const prefersDark =
            stored === 'dark' || (stored === null && window.matchMedia?.('(prefers-color-scheme: dark)').matches);
        setDark(prefersDark);
        document.documentElement.classList.toggle('dark', prefersDark);

        const storedLocale = localStorage.getItem('9router-locale');
        if (storedLocale === 'id' || storedLocale === 'en') {
            setLocale(storedLocale);
        }
    }, []);

    function toggleTheme() {
        const next = !dark;
        setDark(next);
        document.documentElement.classList.toggle('dark', next);
        localStorage.setItem('9router-theme', next ? 'dark' : 'light');
    }

    function toggleLocale() {
        const next: 'en' | 'id' = locale === 'en' ? 'id' : 'en';
        setLocale(next);
        localStorage.setItem('9router-locale', next);
    }

    async function openChangelog() {
        setChangelogOpen(true);
        if (changelogText === null) {
            try {
                const res = await fetch('/api/changelog');
                const text = await res.text();
                setChangelogText(text.slice(0, 20000));
            } catch {
                setChangelogText('Failed to load changelog.');
            }
        }
    }

    useEffect(() => {
        fetch('/api/auth/status')
            .then((response) => response.json())
            .then((status) => {
                if (!status.authenticated && status.requireLogin) {
                    window.location.href = '/login';
                    return;
                }
                setChecked(true);
            })
            .catch(() => setChecked(true));
    }, []);

    async function logout() {
        await fetch('/api/auth/logout', { method: 'POST' });
        window.location.href = '/login';
    }

    if (!checked) {
        return (
            <div className="flex min-h-screen items-center justify-center bg-bg text-sm text-text-muted">
                {t.Loading}
            </div>
        );
    }

    const sidebarContent = (
        <div className="flex h-full flex-col">
            <div className="flex h-14 shrink-0 items-center justify-between border-b border-border px-4">
                <Link href="/" className="flex items-center gap-2.5">
                    <span className="flex h-8 w-8 items-center justify-center rounded-[10px] bg-primary text-sm font-bold text-white shadow-[0_2px_12px_-2px_rgba(229,106,74,0.4)]">
                        9R
                    </span>
                    <div className="flex flex-col leading-none">
                        <span className="text-[15px] font-semibold tracking-tight text-text-main">9Router</span>
                        <span className="mt-0.5 text-[10px] font-medium uppercase tracking-wider text-text-subtle">
                            AI Gateway
                        </span>
                    </div>
                </Link>
            </div>

            <nav className="flex-1 space-y-5 overflow-y-auto px-3 py-4">
                {NAV_GROUPS.map((group, idx) => (
                    <div key={group.label ?? idx} className="space-y-0.5">
                        {group.label && (
                            <div className="mb-1.5 px-3 text-[11px] font-semibold uppercase tracking-wider text-text-subtle">
                                {group.label}
                            </div>
                        )}
                        {group.items.map((item) => {
                            const active = currentPath === item.href;
                            return (
                                <Link
                                    key={item.href}
                                    href={item.href}
                                    onClick={() => setMobileOpen(false)}
                                    className={`group relative flex min-w-0 items-center gap-3 rounded-[10px] px-3 py-[7px] transition-all ${
                                        active
                                            ? 'bg-primary/10 font-semibold text-primary'
                                            : 'text-text-muted hover:bg-surface-2 hover:text-text-main'
                                    }`}
                                >
                                    {active && (
                                        <span className="absolute left-0 top-1/2 h-5 w-[3px] -translate-y-1/2 rounded-r-full bg-primary" />
                                    )}
                                    <Icon
                                        name={item.icon}
                                        filled
                                        className={`size-[18px] shrink-0 text-[18px] leading-none ${
                                            active
                                                ? 'text-primary'
                                                : 'text-text-subtle transition-colors group-hover:text-primary'
                                        }`}
                                    />
                                    <span className="min-w-0 truncate text-[13px] font-medium leading-none">
                                        {item.label}
                                    </span>
                                </Link>
                            );
                        })}
                    </div>
                ))}
            </nav>

            <div className="shrink-0 space-y-1 border-t border-border p-3">
                <button
                    type="button"
                    onClick={openChangelog}
                    className="flex w-full items-center gap-3 rounded-[10px] px-3 py-[7px] text-left text-[13px] font-medium text-text-muted transition-colors hover:bg-surface-2 hover:text-text-main"
                >
                    <Icon name="new_releases" className="size-[18px] text-[18px] text-text-subtle" />
                    <span>{t.Changelog}</span>
                </button>
                <button
                    type="button"
                    onClick={logout}
                    className="flex w-full items-center gap-3 rounded-[10px] px-3 py-[7px] text-left text-[13px] font-medium text-danger transition-colors hover:bg-danger/10"
                >
                    <Icon name="logout" className="size-[18px] text-[18px]" />
                    <span>{t.Logout}</span>
                </button>
            </div>
        </div>
    );

    return (
        <>
            <Head title={`${title} · 9Router`} />
            <div className="flex min-h-screen bg-bg text-text-main">
                {/* Desktop sidebar */}
                <aside className="hidden w-60 shrink-0 border-r border-border bg-sidebar backdrop-blur-xl md:block">
                    <div className="sticky top-0 h-screen">{sidebarContent}</div>
                </aside>

                {/* Mobile drawer */}
                {mobileOpen && (
                    <div className="fixed inset-0 z-50 bg-black/40 md:hidden" onClick={() => setMobileOpen(false)}>
                        <aside
                            className="h-full w-64 border-r border-border bg-surface shadow-xl"
                            onClick={(e) => e.stopPropagation()}
                        >
                            {sidebarContent}
                        </aside>
                    </div>
                )}

                <div className="flex min-w-0 flex-1 flex-col">
                    <header className="sticky top-0 z-30 flex h-14 shrink-0 items-center justify-between border-b border-border bg-surface/80 px-4 backdrop-blur-md md:px-8">
                        <div className="flex items-center gap-3">
                            <button
                                type="button"
                                onClick={() => setMobileOpen(true)}
                                className="rounded-[10px] p-1.5 text-text-muted hover:bg-surface-2 md:hidden"
                                aria-label="Open menu"
                            >
                                <Icon name="menu" />
                            </button>
                            <h1 className="truncate text-[16px] font-semibold tracking-tight text-text-main">
                                {title}
                            </h1>
                        </div>
                        <div className="flex items-center gap-2">
                            <button
                                type="button"
                                onClick={toggleLocale}
                                title="Switch language (EN/ID)"
                                className="rounded-[10px] border border-border bg-surface px-2.5 py-1.5 text-[11px] font-semibold uppercase tracking-wide text-text-muted transition-colors hover:bg-surface-2 hover:text-text-main"
                            >
                                {locale}
                            </button>
                            <button
                                type="button"
                                onClick={toggleTheme}
                                title={dark ? t.Light : t.Dark}
                                className="flex items-center gap-1.5 rounded-[10px] border border-border bg-surface px-2.5 py-1.5 text-xs font-medium text-text-muted transition-colors hover:bg-surface-2 hover:text-text-main"
                            >
                                <Icon name={dark ? 'light_mode' : 'dark_mode'} className="size-4 text-[16px]" />
                                <span className="hidden sm:inline">{dark ? t.Light : t.Dark}</span>
                            </button>
                        </div>
                    </header>

                    <main className="mx-auto w-full max-w-7xl flex-1 px-4 py-6 md:px-8 md:py-8">{children}</main>
                </div>
            </div>

            {changelogOpen && (
                <div
                    className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4 backdrop-blur-sm"
                    onClick={() => setChangelogOpen(false)}
                >
                    <div
                        className="flex max-h-[80vh] w-full max-w-3xl flex-col rounded-[14px] border border-border bg-surface shadow-2xl"
                        onClick={(e) => e.stopPropagation()}
                    >
                        <div className="flex items-center justify-between border-b border-border px-5 py-3.5">
                            <div className="flex items-center gap-2">
                                <Icon name="new_releases" className="text-primary" />
                                <h2 className="text-base font-semibold text-text-main">{t.Changelog}</h2>
                            </div>
                            <button
                                type="button"
                                onClick={() => setChangelogOpen(false)}
                                className="rounded-[10px] px-2.5 py-1 text-sm text-text-muted hover:bg-surface-2 hover:text-text-main"
                            >
                                {t.Close}
                            </button>
                        </div>
                        <pre className="overflow-auto whitespace-pre-wrap p-5 font-mono text-xs leading-relaxed text-text-muted">
                            {changelogText ?? t.Loading}
                        </pre>
                    </div>
                </div>
            )}
        </>
    );
}

export function reloadPage() {
    router.reload();
}
