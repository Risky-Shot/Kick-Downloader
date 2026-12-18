import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import tailwindcss from '@tailwindcss/vite';

export default defineConfig({
  plugins: [react(), tailwindcss()],
  clearScreen: false,
  server: {
    host: '127.0.0.1',
    port: 1420,
    strictPort: true,
    // Rust build output under src-tauri/target can be locked on Windows and
    // must not be watched by Vite.
    watch: { ignored: ['**/src-tauri/**'] },
  },
  build: { target: 'es2022' },
});
