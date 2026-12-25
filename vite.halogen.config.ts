import path from 'node:path';
import react from '@vitejs/plugin-react';
import { defineConfig } from 'vite';

const shimPath = path.resolve(import.meta.dirname, 'resources/js/halogen/useSyncExternalStoreShim.ts');
const compilerRuntimeShimPath = path.resolve(import.meta.dirname, 'resources/js/halogen/reactCompilerRuntimeShim.ts');

export default defineConfig({
    plugins: [react()],
    define: {
        'process.env.NODE_ENV': JSON.stringify('production'),
    },
    resolve: {
        alias: {
            '@': path.resolve(import.meta.dirname, 'resources/js'),
            'use-sync-external-store/shim/with-selector.js': shimPath,
            'use-sync-external-store/shim/with-selector': shimPath,
            'use-sync-external-store/shim/index.js': shimPath,
            'use-sync-external-store/shim': shimPath,
            'react-compiler-runtime': compilerRuntimeShimPath,
        },
    },
    publicDir: false,
    build: {
        outDir: 'public/build/halogen-extensions',
        emptyOutDir: true,
        manifest: 'manifest.json',
        lib: {
            entry: 'resources/js/halogen-extensions.ts',
            formats: ['es'],
            fileName: () => 'extensions.js',
            cssFileName: 'extensions',
        },
        rolldownOptions: {
            external: [
                '@halogenhq/core',
                '@halogenhq/core/registry',
                '@inertiajs/core',
                '@tiptap/core',
                'react',
                'react/jsx-runtime',
                'react-dom',
                '@inertiajs/react',
                '@halogenhq/react',
                /^@ui-sdk\//,
            ],
        },
    },
});
