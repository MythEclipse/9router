import { Head } from '@inertiajs/react';
import type { ReactNode } from 'react';
import { RuntimeI18nProvider } from '@/i18n/RuntimeI18nProvider';
import { ThemeProvider } from '@/shared/components/ThemeProvider';

export default function AuthShellLayout({ children }: { children: ReactNode }) {
    return (
        <>
            <Head title="9Router - AI Infrastructure Management" />
            <ThemeProvider>
                <RuntimeI18nProvider>{children}</RuntimeI18nProvider>
            </ThemeProvider>
        </>
    );
}
