import { resolve } from 'node:path';
import { defineConfig } from 'vite';

const host = process.env.TAURI_DEV_HOST;

export default defineConfig({
    server: {
        port: 5175,
        strictPort: true,
        host: host || false,
        hmr: host
            ? { protocol: 'ws', host, port: 5175 }
            : undefined,
    },
    envPrefix: ['VITE_', 'TAURI_ENV_*'],
    build: {
        outDir: 'dist',
        emptyOutDir: true,
        // Dockview loads popout.html into each popout window, so it must ship
        // in the bundle next to index.html.
        rollupOptions: {
            input: {
                main: resolve(__dirname, 'index.html'),
                popout: resolve(__dirname, 'popout.html'),
            },
        },
    },
});
