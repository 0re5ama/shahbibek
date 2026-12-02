import { svelte } from '@sveltejs/vite-plugin-svelte';
import tailwindcss from '@tailwindcss/vite';
import { defineConfig } from 'vite';

export default defineConfig(({ command }) => ({
  base: command === 'build' ? '/dashboard/' : '/',
  plugins: [svelte(), tailwindcss()],
  server: {
    proxy: {
      '^/(?:api(?:/|$)|(?:you-are-not-bibek|dashboard/?)?(?:[?].*)?$)': {
        target: process.env.VITE_BACKEND ?? 'http://127.0.0.1:8080',
      },
    },
    fs: {
      // Avoid Vite workspace-root fallback serving unrelated repository files.
      deny: ['.env', '.env.*', '*.pem', '*.crt', '**/.git/**'],
      allow: [import.meta.dirname],
    },
  },
}));
