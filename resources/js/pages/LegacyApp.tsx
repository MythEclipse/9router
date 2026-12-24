import { Head } from '@inertiajs/react';
import { type ComponentType, lazy, Suspense, useEffect } from 'react';
// @ts-expect-error legacy module resolved via Vite alias
import { RuntimeI18nProvider } from '@/i18n/RuntimeI18nProvider';
// @ts-expect-error legacy module resolved via Vite alias
import { DashboardLayout } from '@/shared/components';
// @ts-expect-error legacy module resolved via Vite alias
import { ThemeProvider } from '@/shared/components/ThemeProvider';
import { navigate, ParamsContext, usePathname } from '../shims/next-navigation';

// @ts-expect-error legacy JS/TSX module resolved via Vite alias
const LoginPage = lazy(() => import('@/app/login/page.tsx'));
// @ts-expect-error legacy module
const EndpointPage = lazy(() => import('@/app/(dashboard)/dashboard/endpoint/EndpointPageClient.tsx'));
// @ts-expect-error legacy module
const ProvidersPage = lazy(() => import('@/app/(dashboard)/dashboard/providers/page.tsx'));
// @ts-expect-error legacy module
const ProvidersNewPage = lazy(() => import('@/app/(dashboard)/dashboard/providers/new/page.tsx'));
// @ts-expect-error legacy module
const ProviderDetailPage = lazy(() => import('@/app/(dashboard)/dashboard/providers/[id]/page.tsx'));
// @ts-expect-error legacy module
const CombosPage = lazy(() => import('@/app/(dashboard)/dashboard/combos/page.tsx'));
// @ts-expect-error legacy module
const UsagePage = lazy(() => import('@/app/(dashboard)/dashboard/usage/page.tsx'));
// @ts-expect-error legacy module
const ApiKeyUsagePage = lazy(() => import('@/app/(dashboard)/dashboard/api-key-usage/page.tsx'));
// @ts-expect-error legacy module
const QuotaPage = lazy(() => import('@/app/(dashboard)/dashboard/quota/page.tsx'));
// @ts-expect-error legacy module
const TokenSaverPage = lazy(() => import('@/app/(dashboard)/dashboard/token-saver/page.tsx'));
// @ts-expect-error legacy module
const CliToolsPage = lazy(() => import('@/app/(dashboard)/dashboard/cli-tools/CLIToolsPageClient.tsx'));
// @ts-expect-error legacy module
const CliToolDetailPage = lazy(() => import('@/app/(dashboard)/dashboard/cli-tools/[toolId]/ToolDetailClient.tsx'));
// @ts-expect-error legacy module
const AuditPage = lazy(() => import('@/app/(dashboard)/dashboard/audit/page.tsx'));
// @ts-expect-error legacy module
const ArenaPage = lazy(() => import('@/app/(dashboard)/dashboard/arena/page.tsx'));
// @ts-expect-error legacy module
const ModelEditorPage = lazy(() => import('@/app/(dashboard)/dashboard/model-editor/page.tsx'));
// @ts-expect-error legacy module
const PluginsPage = lazy(() => import('@/app/(dashboard)/dashboard/plugins/page.tsx'));
// @ts-expect-error legacy module
const MemoryPage = lazy(() => import('@/app/(dashboard)/dashboard/memory/page.tsx'));
// @ts-expect-error legacy module
const ConsoleLogPage = lazy(() => import('@/app/(dashboard)/dashboard/console-log/page.tsx'));
// @ts-expect-error legacy module
const ErrorLogPage = lazy(() => import('@/app/(dashboard)/dashboard/error-log/page.tsx'));
// @ts-expect-error legacy module
const LogsPage = lazy(() => import('@/app/(dashboard)/dashboard/logs/page.tsx'));
// @ts-expect-error legacy module
const TranslatorPage = lazy(() => import('@/app/(dashboard)/dashboard/translator/page.tsx'));
// @ts-expect-error legacy module
const ProxyPoolsPage = lazy(() => import('@/app/(dashboard)/dashboard/proxy-pools/page.tsx'));
// @ts-expect-error legacy module
const MediaWebPage = lazy(() => import('@/app/(dashboard)/dashboard/media-providers/web/page.tsx'));
// @ts-expect-error legacy module
const MediaComboPage = lazy(() => import('@/app/(dashboard)/dashboard/media-providers/combo/[id]/page.tsx'));
// @ts-expect-error legacy module
const MediaKindPage = lazy(() => import('@/app/(dashboard)/dashboard/media-providers/[kind]/page.tsx'));
// @ts-expect-error legacy module
const MediaDetailPage = lazy(() => import('@/app/(dashboard)/dashboard/media-providers/[kind]/[id]/page.tsx'));
// @ts-expect-error legacy module
const MitmPage = lazy(() => import('@/app/(dashboard)/dashboard/mitm/page.tsx'));
// @ts-expect-error legacy module
const ProfilePage = lazy(() => import('@/app/(dashboard)/dashboard/profile/page.tsx'));
// @ts-expect-error legacy module
const PxpipePage = lazy(() => import('@/app/(dashboard)/dashboard/pxpipe/page.tsx'));
// @ts-expect-error legacy module
const SkillsPage = lazy(() => import('@/app/(dashboard)/dashboard/skills/page.tsx'));
// @ts-expect-error legacy module
const ExperimentsPage = lazy(() => import('@/app/(dashboard)/dashboard/experiments/page.tsx'));
// @ts-expect-error legacy module
const BasicChatPage = lazy(() => import('@/app/(dashboard)/dashboard/basic-chat/page.tsx'));

interface Match {
    Component: ComponentType<Record<string, unknown>>;
    params: Record<string, string>;
    props?: Record<string, unknown>;
}

function resolveDashboardRoute(pathname: string, machineId: string): Match {
    const clean = pathname.replace(/\/+$/, '') || '/';
    if (clean === '/' || clean === '/dashboard' || clean.startsWith('/dashboard/endpoint')) {
        return { Component: EndpointPage, params: {}, props: { machineId } };
    }
    if (clean === '/dashboard/providers/new') {
        return { Component: ProvidersNewPage, params: {} };
    }
    const providerMatch = clean.match(/^\/dashboard\/providers\/([^/]+)$/);
    if (providerMatch) {
        return { Component: ProviderDetailPage, params: { id: decodeURIComponent(providerMatch[1]) } };
    }
    if (clean === '/dashboard/providers') return { Component: ProvidersPage, params: {} };
    if (clean === '/dashboard/combos') return { Component: CombosPage, params: {} };
    if (clean === '/dashboard/usage') return { Component: UsagePage, params: {} };
    if (clean === '/dashboard/api-key-usage') return { Component: ApiKeyUsagePage, params: {} };
    if (clean === '/dashboard/quota') return { Component: QuotaPage, params: {} };
    if (clean === '/dashboard/token-saver') return { Component: TokenSaverPage, params: {} };
    const cliMatch = clean.match(/^\/dashboard\/cli-tools\/([^/]+)$/);
    if (cliMatch) {
        const toolId = decodeURIComponent(cliMatch[1]);
        return { Component: CliToolDetailPage, params: { toolId }, props: { toolId, machineId } };
    }
    if (clean === '/dashboard/cli-tools') {
        return { Component: CliToolsPage, params: {}, props: { machineId } };
    }
    if (clean === '/dashboard/audit') return { Component: AuditPage, params: {} };
    if (clean === '/dashboard/arena') return { Component: ArenaPage, params: {} };
    if (clean === '/dashboard/model-editor') return { Component: ModelEditorPage, params: {} };
    if (clean === '/dashboard/plugins') return { Component: PluginsPage, params: {} };
    if (clean === '/dashboard/memory') return { Component: MemoryPage, params: {} };
    if (clean === '/dashboard/console-log') return { Component: ConsoleLogPage, params: {} };
    if (clean === '/dashboard/error-log') return { Component: ErrorLogPage, params: {} };
    if (clean === '/dashboard/logs') return { Component: LogsPage, params: {} };
    if (clean === '/dashboard/translator') return { Component: TranslatorPage, params: {} };
    if (clean === '/dashboard/proxy-pools') return { Component: ProxyPoolsPage, params: {} };
    if (clean === '/dashboard/media-providers/web') return { Component: MediaWebPage, params: {} };
    const mediaComboMatch = clean.match(/^\/dashboard\/media-providers\/combo\/([^/]+)$/);
    if (mediaComboMatch) {
        return { Component: MediaComboPage, params: { id: decodeURIComponent(mediaComboMatch[1]) } };
    }
    const mediaDetailMatch = clean.match(/^\/dashboard\/media-providers\/([^/]+)\/([^/]+)$/);
    if (mediaDetailMatch) {
        return {
            Component: MediaDetailPage,
            params: {
                kind: decodeURIComponent(mediaDetailMatch[1]),
                id: decodeURIComponent(mediaDetailMatch[2]),
            },
        };
    }
    const mediaKindMatch = clean.match(/^\/dashboard\/media-providers\/([^/]+)$/);
    if (mediaKindMatch) {
        return { Component: MediaKindPage, params: { kind: decodeURIComponent(mediaKindMatch[1]) } };
    }
    if (clean === '/dashboard/mitm') return { Component: MitmPage, params: {} };
    if (clean === '/dashboard/profile') return { Component: ProfilePage, params: {} };
    if (clean === '/dashboard/pxpipe') return { Component: PxpipePage, params: {} };
    if (clean === '/dashboard/skills') return { Component: SkillsPage, params: {} };
    if (clean === '/dashboard/experiments') return { Component: ExperimentsPage, params: {} };
    if (clean === '/dashboard/basic-chat') return { Component: BasicChatPage, params: {} };
    return { Component: EndpointPage, params: {}, props: { machineId } };
}

function PageLoader() {
    return <div className="flex min-h-[240px] items-center justify-center text-sm text-text-muted">Loading…</div>;
}

export default function LegacyApp({ machineId = 'local' }: { machineId?: string }) {
    const pathname = usePathname();
    const isLogin = pathname === '/login' || pathname.startsWith('/login/');

    useEffect(() => {
        if (pathname === '/') {
            navigate('/dashboard', true);
        }
    }, [pathname]);

    const match = resolveDashboardRoute(pathname, machineId);
    const { Component, params, props = {} } = match;

    return (
        <>
            <Head title="9Router - AI Infrastructure Management" />
            <ThemeProvider>
                <RuntimeI18nProvider>
                    <ParamsContext.Provider value={params}>
                        {isLogin ? (
                            <Suspense fallback={<PageLoader />}>
                                <LoginPage />
                            </Suspense>
                        ) : (
                            <DashboardLayout>
                                <Suspense fallback={<PageLoader />}>
                                    <Component {...props} />
                                </Suspense>
                            </DashboardLayout>
                        )}
                    </ParamsContext.Provider>
                </RuntimeI18nProvider>
            </ThemeProvider>
        </>
    );
}
