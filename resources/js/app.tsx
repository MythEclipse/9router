import '../css/app.css';
import { createInertiaApp, router } from '@inertiajs/react';
import AuthShellLayout from './layouts/AuthShellLayout';
import DashboardShellLayout from './layouts/DashboardShellLayout';

import { installFetchAuthInterceptor } from './lib/authRedirect';

installFetchAuthInterceptor();

void createInertiaApp({
    serverHead: true,
    progress: {
        color: '#E56A4A',
    },
    layout: (name) => {
        if (name === 'Login' || name === 'Callback') return AuthShellLayout;
        if (name.startsWith('Dashboard/')) return DashboardShellLayout;
        return undefined;
    },
});

if (import.meta.env.DEV && typeof document !== 'undefined') {
    document.addEventListener('laravel:restarted', (event) => {
        event.preventDefault();
        router.reload();
    });
}
