import { Head } from '@inertiajs/react';
import { type ReactNode, useEffect, useState } from 'react';
import { RuntimeI18nProvider } from '@/i18n/RuntimeI18nProvider';
import { verifySessionOrRedirect } from '@/lib/authRedirect';
import { DashboardLayout } from '@/shared/components';
import { ThemeProvider } from '@/shared/components/ThemeProvider';

export default function AppLayout({ title, children }: { title: string; children: ReactNode }) {
    const [checked, setChecked] = useState(false);

    useEffect(() => {
        let active = true;

        void verifySessionOrRedirect().then((allowed) => {
            if (active && allowed) {
                setChecked(true);
            }
        });

        const handlePageShow = (event: PageTransitionEvent) => {
            if (event.persisted) {
                void verifySessionOrRedirect();
            }
        };

        window.addEventListener('pageshow', handlePageShow);
        return () => {
            active = false;
            window.removeEventListener('pageshow', handlePageShow);
        };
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
