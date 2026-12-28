// Lazy, XSS-free KaTeX Svelte action that renders LaTeX formulas directly into DOM nodes.
// Owns one-time dynamic loading of KaTeX + its stylesheet, synchronous post-load caching, and exports mountMath.

/**
 * @typedef {typeof import('katex').default} Katex
 * @typedef {{ tex: string; display: boolean }} MathParams
 */

const KATEX_OPTIONS = /** @type {const} */ ({
  trust: false,
  throwOnError: false,
  strict: 'ignore',
  errorColor: '#9a9a9a',
  maxExpand: 1000,
  maxSize: 10
});

/** @type {Katex | null} */
let katexLib = null;
/** @type {Promise<Katex> | null} */
let loadPromise = null;

/** Load KaTeX and its stripped stylesheet once, caching the module synchronously for subsequent renders.
 * Clears the pending promise on failure so later formulas can retry.
 * @returns {Promise<Katex>} */
function loadKatex() {
  if (katexLib) return Promise.resolve(katexLib);
  if (!loadPromise) {
    loadPromise = Promise.all([import('katex'), import('katex/dist/katex.min.css')])
      .then(([mod]) => {
        katexLib = mod.default ?? /** @type {unknown} */ (mod);
        return /** @type {Katex} */ (katexLib);
      })
      .catch(err => {
        loadPromise = null;
        throw err;
      });
  }
  return loadPromise;
}

/** Render one LaTeX expression directly into `node` without using innerHTML, falling back to plain text on error.
 * @param {HTMLElement} node
 * @param {MathParams} params
 * @param {Katex} lib */
function renderMath(node, params, lib) {
  try {
    lib.render(params.tex, node, { ...KATEX_OPTIONS, displayMode: params.display });
  } catch {
    node.textContent = params.tex;
  }
}

/** Svelte action that renders inline or display LaTeX math with unmount and rapid-update guards.
 * Runs synchronously once KaTeX is cached so streaming replies stay free of flicker.
 * @param {HTMLElement} node
 * @param {MathParams} params */
export function mountMath(node, params) {
  let current = params;
  let active = true;
  let seq = 0;

  /** Render immediately when cached, or show plain source until the lazy KaTeX chunk resolves. */
  function sync() {
    const version = ++seq;
    if (katexLib) {
      renderMath(node, current, katexLib);
      return;
    }
    node.textContent = current.tex;
    void loadKatex().then(
      lib => {
        if (!active || seq !== version) return;
        renderMath(node, current, lib);
      },
      () => {
        if (!active || seq !== version) return;
        node.textContent = current.tex;
      }
    );
  }

  sync();

  return {
    /** Re-render only when the formula text or display mode actually changes.
     * @param {MathParams} next */
    update(next) {
      if (next.tex === current.tex && next.display === current.display) return;
      current = next;
      sync();
    },
    /** Prevent stale async loads from mutating an unmounted DOM node. */
    destroy() {
      active = false;
      seq++;
    }
  };
}
