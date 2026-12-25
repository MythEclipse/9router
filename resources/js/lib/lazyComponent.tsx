import { type ComponentType, lazy, Suspense } from 'react';

export interface LazyComponentOptions {
    loading?: ComponentType;
    ssr?: boolean;
}

export default function lazyComponent<P extends object = Record<string, unknown>>(
    loader: () => Promise<{ default: ComponentType<P> } | ComponentType<P>>,
    options?: LazyComponentOptions,
): ComponentType<P> {
    const Lazy = lazy(async () => {
        const mod = await loader();
        return 'default' in mod ? mod : { default: mod };
    });
    const Fallback = options?.loading;
    return function LazyComponentWrapper(props: P) {
        return (
            <Suspense fallback={Fallback ? <Fallback /> : null}>
                <Lazy {...props} />
            </Suspense>
        );
    };
}
