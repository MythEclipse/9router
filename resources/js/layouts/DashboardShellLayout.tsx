import { Head } from '@inertiajs/react';
import type { ReactNode } from 'react';
import { RuntimeI18nProvider } from '@/i18n/RuntimeI18nProvider';
import { DashboardLayout } from '@/shared/components';
import { ThemeProvider } from '@/shared/components/ThemeProvider';

export default function DashboardShellLayout({ children }: { children: ReactNode }) {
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
