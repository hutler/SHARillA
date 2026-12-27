import {defineConfig} from 'vite'
import {svelte} from '@sveltejs/vite-plugin-svelte'

export default defineConfig({
  plugins:[svelte()],
  build:{rolldownOptions:{output:{entryFileNames:'app.js',assetFileNames:asset=>asset.names[0]?.endsWith('.mjs')?'[name].[ext]':'app.[ext]'}}}
})
