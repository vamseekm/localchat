// Compile routes and client assets with SvelteKit while stripping legacy KaTeX font fallbacks.
import { sveltekit } from '@sveltejs/kit/vite';
import { defineConfig, type Plugin } from 'vite';

const LEGACY_KATEX_FONT_RE = /,url\(fonts\/KaTeX_[^)]+\.(?:woff|ttf)\) format\("[^"]+"\)/g;

/** Strip legacy .woff and .ttf font URLs from KaTeX CSS so only .woff2 files embed in web/build/. */
function stripLegacyKatexFonts(): Plugin {
  return {
    name: 'strip-legacy-katex-fonts',
    enforce: 'pre',
    transform(code, id) {
      if (!/katex(?:\.min)?\.css(?:$|\?)/.test(id)) return null;
      const stripped = code.replace(LEGACY_KATEX_FONT_RE, '');
      return stripped === code ? null : { code: stripped, map: null };
    }
  };
}

export default defineConfig({ plugins: [stripLegacyKatexFonts(), sveltekit()] });
