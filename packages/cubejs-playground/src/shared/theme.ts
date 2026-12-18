export type ThemePreference = 'system' | 'light' | 'dark' | 'developer';
export type Theme = 'light' | 'dark';
// A palette drawn over a theme: `developer` is the dark theme in the cobalt
// colors of Cobalt2 for VS Code (https://github.com/wesbos/cobalt2-vscode)
export type ThemeVariant = 'developer' | null;

const PREFERENCES: ThemePreference[] = ['system', 'light', 'dark', 'developer'];

export const THEME_STORAGE_KEY = 'cube-playground-theme';

export function resolveTheme(pref: ThemePreference, systemDark: boolean): Theme {
  if (pref === 'system') {
    return systemDark ? 'dark' : 'light';
  }

  return pref === 'developer' ? 'dark' : pref;
}

export function variantOf(pref: ThemePreference): ThemeVariant {
  return pref === 'developer' ? 'developer' : null;
}

export function readPreference(storage?: Pick<Storage, 'getItem'>): ThemePreference {
  try {
    const value = (storage ?? window.localStorage).getItem(THEME_STORAGE_KEY);

    return PREFERENCES.includes(value as ThemePreference) ? (value as ThemePreference) : 'system';
  } catch {
    return 'system';
  }
}

export function writePreference(pref: ThemePreference, storage?: Pick<Storage, 'setItem'>): void {
  try {
    (storage ?? window.localStorage).setItem(THEME_STORAGE_KEY, pref);
  } catch {
    // storage may be blocked, the preference just won't persist
  }
}

const SHEETS = ['antd-light', 'antd-dark', 'antd-developer'];

// the antd sheet of a theme: the developer one has its own, in Cobalt2's colors
function sheetOf(theme: Theme, variant: ThemeVariant) {
  return variant === 'developer' ? 'antd-developer' : `antd-${theme}`;
}

export function applyTheme(theme: Theme, doc: Document = document, variant: ThemeVariant = null): void {
  const root = doc.documentElement;
  root.dataset.theme = theme;
  if (variant) {
    root.dataset.variant = variant;
  } else {
    delete root.dataset.variant;
  }

  // the links are absent in tests and in vizard
  const id = sheetOf(theme, variant);
  const next = doc.getElementById(id) as HTMLLinkElement | null;
  const others = SHEETS.filter((other) => other !== id)
    .map((other) => doc.getElementById(other) as HTMLLinkElement | null)
    .filter((link): link is HTMLLinkElement => !!link);

  if (next) {
    next.disabled = false;
  }

  // a sheet not fetched yet (the others never are until the first switch)
  // loads after it is enabled: keep the old ones on until then, so antd is
  // never unstyled; a later switch back makes the pending load a no-op
  const current = () => sheetOf(root.dataset.theme as Theme, (root.dataset.variant ?? null) as ThemeVariant);
  if (!next || next.sheet) {
    others.forEach((link) => {
      link.disabled = true;
    });
  } else {
    next.addEventListener('load', () => {
      if (current() === id) {
        others.forEach((link) => {
          link.disabled = true;
        });
      }
    }, { once: true });
  }

  window.dispatchEvent(new CustomEvent('cube-theme', { detail: theme }));
}
