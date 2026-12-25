import { router, usePage } from '@inertiajs/react';
import { useEffect, useMemo, useState } from 'react';

const URL_CHANGE_EVENT = '9router:url-change';
let navigatingInTick = false;

function subscribeUrl(callback: () => void): () => void {
    window.addEventListener('popstate', callback);
    window.addEventListener(URL_CHANGE_EVENT, callback);
    return () => {
        window.removeEventListener('popstate', callback);
        window.removeEventListener(URL_CHANGE_EVENT, callback);
    };
}

function getLocationPathname(fallbackUrl: string): string {
    if (typeof window !== 'undefined') return window.location.pathname;
    return fallbackUrl.split('?')[0]?.split('#')[0] || '/';
}

function getLocationSearch(fallbackUrl: string): string {
    if (typeof window !== 'undefined') return window.location.search;
    const queryIdx = fallbackUrl.indexOf('?');
    if (queryIdx === -1) return '';
    const hashIdx = fallbackUrl.indexOf('#', queryIdx);
    return hashIdx === -1 ? fallbackUrl.slice(queryIdx) : fallbackUrl.slice(queryIdx, hashIdx);
}

export function usePathname(): string {
    const pageUrl = usePage().url;
    const [pathname, setPathname] = useState(() => getLocationPathname(pageUrl));

    useEffect(() => {
        setPathname(getLocationPathname(pageUrl));
    }, [pageUrl]);

    useEffect(() => subscribeUrl(() => setPathname(window.location.pathname)), []);

    return pathname;
}

export function useSearchParams(): URLSearchParams {
    const pageUrl = usePage().url;
    const [search, setSearch] = useState(() => getLocationSearch(pageUrl));

    useEffect(() => {
        setSearch(getLocationSearch(pageUrl));
    }, [pageUrl]);

    useEffect(() => subscribeUrl(() => setSearch(window.location.search)), []);

    return useMemo(() => new URLSearchParams(search), [search]);
}

function navigate(url: string, replace: boolean, options?: { scroll?: boolean }): void {
    if (typeof window === 'undefined') return;
    const target = new URL(url, window.location.origin);
    if (target.origin === window.location.origin && target.pathname === window.location.pathname) {
        const nextUrl = `${target.pathname}${target.search}${target.hash}`;
        if (replace) {
            window.history.replaceState(window.history.state, '', nextUrl);
        } else {
            window.history.pushState(window.history.state, '', nextUrl);
        }
        window.dispatchEvent(new Event(URL_CHANGE_EVENT));
        if (options?.scroll !== false) {
            window.scrollTo({ top: 0 });
        }
        return;
    }

    navigatingInTick = true;
    queueMicrotask(() => {
        navigatingInTick = false;
    });
    router.visit(url, {
        replace,
        preserveScroll: options?.scroll === false,
    });
}

export function useRouter() {
    return useMemo(
        () => ({
            push: (url: string, options?: { scroll?: boolean }) => navigate(url, false, options),
            replace: (url: string, options?: { scroll?: boolean }) => navigate(url, true, options),
            back: () => window.history.back(),
            forward: () => window.history.forward(),
            refresh: () => {
                if (navigatingInTick) return;
                router.reload();
            },
            prefetch: async () => {},
        }),
        [],
    );
}

export function useParams<T extends Record<string, string> = Record<string, string>>(): T {
    const pageProps = usePage().props as {
        params?: Record<string, string>;
        props?: { params?: Record<string, string> };
    };
    return (pageProps.params ?? pageProps.props?.params ?? {}) as T;
}

export function notFound(): never {
    router.visit('/dashboard', { replace: true });
    throw new Error('NOT_FOUND');
}

export function redirect(url: string): never {
    router.visit(url, { replace: true });
    throw new Error('REDIRECT');
}
