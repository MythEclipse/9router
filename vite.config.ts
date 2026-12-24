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

export default defineConfig(({ isSsrBuild }) => ({
    lint: {
        ignorePatterns: ['public/**', 'bootstrap/ssr/**', 'storage/**', 'target/**', 'resources/js/legacy/**'],
        options: { denyWarnings: true, typeAware: true, typeCheck: true },
    },
    fmt: {
        printWidth: 120,
        tabWidth: 4,
        singleQuote: true,
        ignorePatterns: ['**/*.md', 'resources/views/**', '.github/**', 'resources/js/legacy/**'],
    },
    resolve: {
        alias: {
            'next/link': path.resolve(__dirname, 'resources/js/shims/next-link.tsx'),
            'next/navigation': path.resolve(__dirname, 'resources/js/shims/next-navigation.ts'),
            'next/image': path.resolve(__dirname, 'resources/js/shims/next-image.tsx'),
            'next/dynamic': path.resolve(__dirname, 'resources/js/shims/next-dynamic.tsx'),
            '@9router/pricing': path.resolve(__dirname, 'resources/js/legacy/packages/pricing/src/index.ts'),
            '@9router/db': path.resolve(__dirname, 'resources/js/legacy/packages/db/src'),
            'open-sse': path.resolve(__dirname, 'resources/js/legacy/open-sse'),
            'node:os': path.resolve(__dirname, 'resources/js/shims/node-os.ts'),
            'node:path': path.resolve(__dirname, 'resources/js/shims/node-path.ts'),
            'node:fs': path.resolve(__dirname, 'resources/js/shims/node-fs.ts'),
            'node:crypto': path.resolve(__dirname, 'resources/js/shims/node-crypto.ts'),
            '@': path.resolve(__dirname, 'resources/js/legacy'),
        },
    },
    define: {
        'process.env.NEXT_PUBLIC_CLOUD_URL': JSON.stringify(''),
        'process.env.NEXT_PUBLIC_GIT_SHA': JSON.stringify(''),
        'process.env.NEXT_PUBLIC_APP_VERSION': JSON.stringify(pkg.version ?? '37.3.0'),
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
