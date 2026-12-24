import { type ComponentType, lazy, Suspense } from 'react';

export interface DynamicOptions {
    loading?: ComponentType;
    ssr?: boolean;
}

export default function dynamic<P extends object = Record<string, unknown>>(
    loader: () => Promise<{ default: ComponentType<P> } | ComponentType<P>>,
    options?: DynamicOptions,
): ComponentType<P> {
    const Lazy = lazy(async () => {
        const mod = await loader();
        return 'default' in mod ? mod : { default: mod };
    });
    const Fallback = options?.loading;
    return function DynamicComponent(props: P) {
        return (
            <Suspense fallback={Fallback ? <Fallback /> : null}>
                <Lazy {...props} />
            </Suspense>
        );
    };
}
