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
                <aside className="w-56 shrink-0 border-r border-zinc-200 bg-white p-4 dark:border-zinc-800 dark:bg-zinc-900">
                    <div className="mb-6 text-lg font-semibold">9router</div>
                    <nav className="flex max-h-[70vh] flex-col gap-1 overflow-y-auto pr-1">
                        {nav.map((item) => (
                            <Link
                                key={item.href}
                                href={item.href}
                                className="rounded px-3 py-2 text-sm hover:bg-zinc-100 dark:hover:bg-zinc-800"
                            >
                                {item.label}
                            </Link>
                        ))}
                    </nav>
                    <button
                        onClick={logout}
                        className="mt-8 w-full rounded px-3 py-2 text-left text-sm text-red-600 hover:bg-red-50 dark:hover:bg-red-950"
                    >
                        Logout
                    </button>
                </aside>
                <main className="min-w-0 flex-1 p-8">
                    <h1 className="mb-6 text-2xl font-semibold">{title}</h1>
                    {children}
                </main>
            </div>
        </>
    );
}

export function reloadPage() {
    router.reload();
}
