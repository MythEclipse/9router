import { Head } from '@inertiajs/react';
import { type ReactNode, useEffect } from 'react';
import { RuntimeI18nProvider } from '@/i18n/RuntimeI18nProvider';
import { verifySessionOrRedirect } from '@/lib/authRedirect';
import { DashboardLayout } from '@/shared/components';
import { ThemeProvider } from '@/shared/components/ThemeProvider';

export default function DashboardShellLayout({ children }: { children: ReactNode }) {
    useEffect(() => {
        void verifySessionOrRedirect();

        const handlePageShow = (event: PageTransitionEvent) => {
            if (event.persisted) {
                void verifySessionOrRedirect();
            }
        };

        window.addEventListener('pageshow', handlePageShow);
        return () => {
            window.removeEventListener('pageshow', handlePageShow);
        };
    }, []);

    return (
        <>
            <Head title="9Router - AI Infrastructure Management" />
            <ThemeProvider>
                <RuntimeI18nProvider>
                    <DashboardLayout>{children}</DashboardLayout>
                </RuntimeI18nProvider>
            </ThemeProvider>
        </>
    );
}
