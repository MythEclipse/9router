const PUBLIC_AUTH_PATHS = new Set(['/login', '/dashboard/login', '/callback']);

let redirecting = false;

interface AuthStatusResponse {
    authenticated?: boolean;
    requireLogin?: boolean;
}

interface AuthFetchWindow extends Window {
    __9routerAuthFetchPatched?: boolean;
}

export function isAuthPublicPath(pathname: string): boolean {
    return PUBLIC_AUTH_PATHS.has(pathname);
}

export function redirectToLogin(target = '/dashboard/login'): void {
    if (typeof window === 'undefined' || redirecting || isAuthPublicPath(window.location.pathname)) {
        return;
    }

    redirecting = true;
    const safeTarget = target.startsWith('/') && !target.startsWith('//') ? target : '/dashboard/login';
    window.location.replace(safeTarget);
}

export async function verifySessionOrRedirect(): Promise<boolean> {
    if (typeof window === 'undefined' || isAuthPublicPath(window.location.pathname)) {
        return true;
    }

    try {
        const response = await fetch('/api/auth/status', { cache: 'no-store' });
        if (!response.ok) {
            return true;
        }
        const status = (await response.json()) as AuthStatusResponse;
        if (status.authenticated === false && status.requireLogin !== false) {
            redirectToLogin('/dashboard/login');
            return false;
        }
    } catch {
        return true;
    }

    return true;
}

export function installFetchAuthInterceptor(): void {
    if (typeof window === 'undefined') {
        return;
    }

    const authWindow = window as AuthFetchWindow;
    if (authWindow.__9routerAuthFetchPatched) {
        return;
    }
    authWindow.__9routerAuthFetchPatched = true;

    const nativeFetch = window.fetch.bind(window);
    window.fetch = async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
        const response = await nativeFetch(input, init);
        if (response.status === 401) {
            const redirectTarget = response.headers.get('x-auth-redirect');
            if (redirectTarget) {
                redirectToLogin(redirectTarget);
            }
        }
        return response;
    };
}
