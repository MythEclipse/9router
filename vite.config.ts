import fs from 'node:fs';
import path from 'node:path';
import inertia from '@inertiajs/vite';
import tailwindcss from '@tailwindcss/vite';
import react from '@vitejs/plugin-react';
import laravel from 'laravel-vite-plugin';
import { defineConfig, lazyPlugins } from 'vite-plus';

const pkg = JSON.parse(fs.readFileSync(path.resolve(__dirname, 'package.json'), 'utf8')) as {
    version?: string;
};

const PORTED_IGNORE_PATTERNS = [
    'resources/js/features/**',
    'resources/js/shared/**',
    'resources/js/store/**',
    'resources/js/i18n/**',
    'resources/js/open-sse/**',
    'resources/js/packages/**',
    'resources/js/mitm/**',
    'resources/js/lib/usage/**',
    'resources/js/lib/tokenDisplay.ts',
];

export default defineConfig(({ isSsrBuild }) => ({
    lint: {
        ignorePatterns: ['public/**', 'bootstrap/ssr/**', 'storage/**', 'target/**', ...PORTED_IGNORE_PATTERNS],
        options: { denyWarnings: true, typeAware: true, typeCheck: true },
    },
    fmt: {
        printWidth: 120,
        tabWidth: 4,
        singleQuote: true,
        ignorePatterns: ['**/*.md', 'resources/views/**', '.github/**', ...PORTED_IGNORE_PATTERNS],
    },
    resolve: {
        alias: {
            '@': path.resolve(__dirname, 'resources/js'),
        },
    },
    define: {
        __APP_VERSION__: JSON.stringify(pkg.version ?? '38.2.0'),
        __GIT_SHA__: JSON.stringify(process.env.VITE_GIT_SHA ?? ''),
    },
    plugins: lazyPlugins(() => [
        laravel({
            input: 'resources/js/app.tsx',
            refresh: ['resources/views/**'],
            detectTls: false,
        }),
        inertia(),
        react(),
        tailwindcss(),
    ]),
    ssr: isSsrBuild ? { noExternal: true } : undefined,
    server: {
        host: 'localhost',
        watch: { ignored: ['**/storage/**', '**/target/**'] },
    },
}));
