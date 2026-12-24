import { createContext, useContext, useEffect, useMemo, useState } from 'react';

export const ParamsContext = createContext<Record<string, string>>({});

const NAV_EVENT = '9router:nav';

// Next.js patches history.pushState / replaceState so usePathname() and
// useSearchParams() react to direct history mutations (e.g. UsagePage tabs).
if (typeof window !== 'undefined') {
    const win = window as Window & { __9routerHistoryPatched?: boolean };
    if (!win.__9routerHistoryPatched) {
        win.__9routerHistoryPatched = true;
        const origPush = window.history.pushState.bind(window.history);
        const origReplace = window.history.replaceState.bind(window.history);
        window.history.pushState = function pushState(data, unused, url) {
            origPush(data, unused, url);
            queueMicrotask(() => window.dispatchEvent(new Event(NAV_EVENT)));
        };
        window.history.replaceState = function replaceState(data, unused, url) {
            origReplace(data, unused, url);
            queueMicrotask(() => window.dispatchEvent(new Event(NAV_EVENT)));
        };
    }
}

export function navigate(url: string, replace = false): void {
    if (typeof window === 'undefined') return;
    if (replace) {
        window.history.replaceState({}, '', url);
    } else {
        window.history.pushState({}, '', url);
    }
}

function subscribeUrl(cb: () => void): () => void {
    window.addEventListener('popstate', cb);
    window.addEventListener(NAV_EVENT, cb);
    return () => {
        window.removeEventListener('popstate', cb);
        window.removeEventListener(NAV_EVENT, cb);
    };
}

export function usePathname(): string {
    const [pathname, setPathname] = useState(() => (typeof window !== 'undefined' ? window.location.pathname : '/'));
    useEffect(() => subscribeUrl(() => setPathname(window.location.pathname)), []);
    return pathname;
}

export function useSearchParams(): URLSearchParams {
    const [search, setSearch] = useState(() => (typeof window !== 'undefined' ? window.location.search : ''));
    useEffect(() => subscribeUrl(() => setSearch(window.location.search)), []);
    return useMemo(() => new URLSearchParams(search), [search]);
}

export function useRouter() {
    return useMemo(
        () => ({
            push: (url: string) => navigate(url, false),
            replace: (url: string) => navigate(url, true),
            back: () => window.history.back(),
            forward: () => window.history.forward(),
            refresh: () => window.dispatchEvent(new Event(NAV_EVENT)),
            prefetch: async () => {},
        }),
        [],
    );
}

export function useParams<T extends Record<string, string> = Record<string, string>>(): T {
    return useContext(ParamsContext) as T;
}

export function notFound(): never {
    navigate('/dashboard', true);
    throw new Error('NEXT_NOT_FOUND');
}

export function redirect(url: string): never {
    navigate(url, true);
    throw new Error('NEXT_REDIRECT');
}
