import { Head } from '@inertiajs/react';
import { type ReactNode, useEffect, useState } from 'react';
// @ts-expect-error legacy module resolved via Vite alias
import { RuntimeI18nProvider } from '@/i18n/RuntimeI18nProvider';
// @ts-expect-error legacy module resolved via Vite alias
import { DashboardLayout } from '@/shared/components';
// @ts-expect-error legacy module resolved via Vite alias
import { ThemeProvider } from '@/shared/components/ThemeProvider';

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

    if (!checked) {
        return (
            <div className="flex min-h-screen items-center justify-center bg-bg text-sm text-text-muted">Loading…</div>
        );
    }

    return (
        <>
            <Head title={`${title} · 9Router`} />
            <ThemeProvider>
                <RuntimeI18nProvider>
                    <DashboardLayout>{children}</DashboardLayout>
                </RuntimeI18nProvider>
            </ThemeProvider>
        </>
    );
}
