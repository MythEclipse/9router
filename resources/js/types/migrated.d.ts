declare const __APP_VERSION__: string;
declare const __GIT_SHA__: string;

declare module '@/i18n/RuntimeI18nProvider' {
    import type { ReactNode } from 'react';
    export function RuntimeI18nProvider(props: { children: ReactNode }): ReactNode;
}

declare module '@/shared/components' {
    import type { ReactNode } from 'react';
    export function DashboardLayout(props: { children: ReactNode }): ReactNode;
}

declare module '@/shared/components/ThemeProvider' {
    import type { ReactNode } from 'react';
    export function ThemeProvider(props: { children: ReactNode }): ReactNode;
}

declare module '@/shared/components/Icon' {
    import type { ComponentType } from 'react';
    const Icon: ComponentType<{ name: string; size?: number; className?: string }>;
    export default Icon;
}

declare module '@/features/login/LoginView' {
    import type { ComponentType } from 'react';
    const LoginView: ComponentType;
    export default LoginView;
}

declare module '@/features/dashboard/endpoint/EndpointPageClient' {
    import type { ComponentType } from 'react';
    const EndpointPageClient: ComponentType<{ machineId?: string }>;
    export default EndpointPageClient;
}

declare module '@/features/dashboard/cli-tools/CLIToolsPageClient' {
    import type { ComponentType } from 'react';
    const CLIToolsPageClient: ComponentType<{ machineId?: string }>;
    export default CLIToolsPageClient;
}

declare module '@/features/dashboard/cli-tools/[toolId]/ToolDetailClient' {
    import type { ComponentType } from 'react';
    const ToolDetailClient: ComponentType<{ toolId: string; machineId?: string }>;
    export default ToolDetailClient;
}

declare module '@/features/dashboard/*/page' {
    import type { ComponentType } from 'react';
    const Page: ComponentType;
    export default Page;
}

declare module '@/features/dashboard/*/*/page' {
    import type { ComponentType } from 'react';
    const Page: ComponentType;
    export default Page;
}

declare module '@/features/dashboard/*/*/*/page' {
    import type { ComponentType } from 'react';
    const Page: ComponentType;
    export default Page;
}
