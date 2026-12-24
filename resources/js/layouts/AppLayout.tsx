import { Head, Link, router } from '@inertiajs/react';
import { type ReactNode, useEffect, useState } from 'react';

const nav = [
    { href: '/', label: 'Dashboard' },
    { href: '/providers', label: 'Providers' },
    { href: '/provider-nodes', label: 'Provider Nodes' },
    { href: '/proxy-pools', label: 'Proxy Pools' },
    { href: '/combos', label: 'Combos' },
    { href: '/models', label: 'Models' },
    { href: '/pricing', label: 'Pricing' },
    { href: '/keys', label: 'API Keys' },
    { href: '/usage', label: 'Usage' },
    { href: '/analytics', label: 'Analytics' },
    { href: '/logs', label: 'Logs' },
    { href: '/errors', label: 'Errors' },
    { href: '/endpoints', label: 'Endpoints' },
    { href: '/security', label: 'Security' },
    { href: '/access-events', label: 'Access Events' },
    { href: '/notifications', label: 'Notifications' },
    { href: '/tags', label: 'Tags' },
    { href: '/cli-tools', label: 'CLI Tools' },
    { href: '/translator', label: 'Translator' },
    { href: '/media-providers', label: 'Media Providers' },
    { href: '/plugins', label: 'Plugins' },
    { href: '/mcp', label: 'MCP' },
    { href: '/memory', label: 'Memory' },
    { href: '/oauth', label: 'OAuth' },
    { href: '/cloud', label: 'Cloud' },
    { href: '/tunnel', label: 'Tunnel' },
    { href: '/headroom', label: 'Headroom' },
    { href: '/pxpipe', label: 'Pxpipe' },
    { href: '/tray', label: 'Tray' },
    { href: '/mitm', label: 'MITM' },
    { href: '/skills', label: 'Skills' },
    { href: '/dashboard-jobs', label: 'Dashboard Jobs' },
    { href: '/queue', label: 'Queue' },
    { href: '/backup', label: 'Backup' },
    { href: '/diagnostics', label: 'Diagnostics' },
    { href: '/settings', label: 'Settings' },
    { href: '/settings/history', label: 'Settings History' },
];

export default function AppLayout({ title, children }: { title: string; children: ReactNode }) {
    const [checked, setChecked] = useState(false);
    const [dark, setDark] = useState(false);
    const [changelogOpen, setChangelogOpen] = useState(false);
    const [changelogText, setChangelogText] = useState<string | null>(null);
    const currentPath = typeof window !== 'undefined' ? window.location.pathname : '/';

    useEffect(() => {
        const stored = localStorage.getItem('9router-theme');
        const prefersDark =
            stored === 'dark' ||
            (stored === null && window.matchMedia?.('(prefers-color-scheme: dark)').matches);
        setDark(prefersDark);
        document.documentElement.classList.toggle('dark', prefersDark);
    }, []);

    function toggleTheme() {
        const next = !dark;
        setDark(next);
        document.documentElement.classList.toggle('dark', next);
        localStorage.setItem('9router-theme', next ? 'dark' : 'light');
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
        return <div className="p-8 text-sm text-zinc-500">Loading…</div>;
    }

    return (
        <>
            <Head title={`${title} · 9router`} />
            <div className="flex min-h-screen bg-zinc-50 text-zinc-900 dark:bg-zinc-950 dark:text-zinc-100">
                <aside className="flex w-56 shrink-0 flex-col border-r border-zinc-200 bg-white p-4 dark:border-zinc-800 dark:bg-zinc-900">
                    <div className="mb-6 flex items-center justify-between">
                        <span className="text-lg font-semibold">9router</span>
                        <button
                            type="button"
                            onClick={toggleTheme}
                            title={dark ? 'Switch to light mode' : 'Switch to dark mode'}
                            className="rounded border border-zinc-200 px-2 py-1 text-xs text-zinc-600 hover:bg-zinc-100 dark:border-zinc-700 dark:text-zinc-300 dark:hover:bg-zinc-800"
                        >
                            {dark ? 'Light' : 'Dark'}
                        </button>
                    </div>
                    <nav className="flex max-h-[70vh] flex-1 flex-col gap-1 overflow-y-auto pr-1">
                        {nav.map((item) => {
                            const active = currentPath === item.href;
                            return (
                                <Link
                                    key={item.href}
                                    href={item.href}
                                    className={`rounded px-3 py-2 text-sm ${
                                        active
                                            ? 'bg-zinc-900 font-medium text-white dark:bg-zinc-100 dark:text-zinc-900'
                                            : 'hover:bg-zinc-100 dark:hover:bg-zinc-800'
                                    }`}
                                >
                                    {item.label}
                                </Link>
                            );
                        })}
                    </nav>
                    <div className="mt-4 flex flex-col gap-1 border-t border-zinc-200 pt-3 dark:border-zinc-800">
                        <button
                            type="button"
                            onClick={openChangelog}
                            className="w-full rounded px-3 py-2 text-left text-sm text-zinc-600 hover:bg-zinc-100 dark:text-zinc-300 dark:hover:bg-zinc-800"
                        >
                            Changelog
                        </button>
                        <button
                            type="button"
                            onClick={logout}
                            className="w-full rounded px-3 py-2 text-left text-sm text-red-600 hover:bg-red-50 dark:hover:bg-red-950"
                        >
                            Logout
                        </button>
                    </div>
                </aside>
                <main className="min-w-0 flex-1 p-8">
                    <h1 className="mb-6 text-2xl font-semibold">{title}</h1>
                    {children}
                </main>
            </div>
            {changelogOpen && (
                <div
                    className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4"
                    onClick={() => setChangelogOpen(false)}
                >
                    <div
                        className="flex max-h-[80vh] w-full max-w-3xl flex-col rounded-lg border border-zinc-200 bg-white shadow-xl dark:border-zinc-800 dark:bg-zinc-900"
                        onClick={(e) => e.stopPropagation()}
                    >
                        <div className="flex items-center justify-between border-b border-zinc-200 px-5 py-3 dark:border-zinc-800">
                            <h2 className="text-base font-semibold">Changelog</h2>
                            <button
                                type="button"
                                onClick={() => setChangelogOpen(false)}
                                className="rounded px-2 py-1 text-sm text-zinc-500 hover:bg-zinc-100 dark:hover:bg-zinc-800"
                            >
                                Close
                            </button>
                        </div>
                        <pre className="overflow-auto whitespace-pre-wrap p-5 font-mono text-xs leading-relaxed text-zinc-700 dark:text-zinc-300">
                            {changelogText ?? 'Loading…'}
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
