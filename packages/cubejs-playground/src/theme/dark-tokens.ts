// Dark values for every color the antd sheet does not paint: the ui-kit
// tokens, the playground's own body variables (src/variables.ts), the query
// builder member colors and the `--pg-*` roles components use. Light values
// stay where they are; only `--pg-*` and `--playground-muted` get a light
// block here, with the colors the Playground already uses for those roles.

// ui-kit palette (`@cube-dev/ui-kit/es/tokens.js`, `colors`): text colors turn
// light, background colors turn into the SofiaDB design system's dark surfaces (the
// `.petrobras.dark` block of FrontEnd/src/style.css, its blue for its green), danger and warning are lightened just
// enough for AA contrast on the dark background
const UI_KIT_COLORS: Record<string, string> = {
  pink: '255, 125, 160',
  'pink-02': '255, 150, 185',
  // the accent: the SofiaDB blue (#2a72e7) as antd's dark palette lightens it,
  // #7bb1f4, so it reads as text on the dark surfaces
  purple: '123, 177, 244',
  'purple-text': '164, 205, 248', // #a4cdf8
  'purple-01': '123, 177, 244',
  'purple-02': '78, 139, 223', // #4e8bdf
  'purple-03': '40, 101, 201', // #2865c9
  'purple-04': '37, 84, 160', // #2554a0
  text: '212, 214, 216', // #d4d4d4
  dark: '237, 238, 239', // #edeeef, the SofiaDB foreground
  'dark-01': '237, 238, 239',
  'dark-02': '212, 214, 216',
  'dark-03': '178, 180, 182', // #b2b4b6, the SofiaDB muted foreground
  'dark-04': '128, 130, 133',
  'dark-05': '58, 58, 59', // #3a3a3b, the border (white at 15% on the card)
  'grey-light': '32, 32, 33',
  light: '32, 32, 33',
  white: '23, 23, 24', // #171718, the SofiaDB card
  black: '0, 0, 0',
  'danger-text': '253, 76, 76',
  danger: '253, 76, 76', // #fd4c4c, the SofiaDB destructive
  'light-grey': '23, 23, 24',
  success: '81, 192, 122', // #51c07a, the SofiaDB success
  'success-text': '81, 192, 122',
  note: '251, 188, 5',
  warning: '226, 94, 54',
};

// colors only src/variables.ts defines, on body
const PLAYGROUND_COLORS: Record<string, string> = {
  green: '81, 192, 122',
  yellow: '255, 200, 60',
  gray: '23, 23, 24',
};

export function rgba(triple: string, opacity: number | string = 1) {
  return `rgba(${triple}, ${opacity})`;
}

const c = (name: string, opacity?: number) => rgba(UI_KIT_COLORS[name], opacity);

// ui-kit tokens that are colors but not part of the palette
const UI_KIT_DERIVED: Record<string, string> = {
  'border-color': 'rgba(58, 58, 58, 1)',
  'border-opaque-color': 'rgba(58, 58, 58, 1)',
  'shadow-color': c('black', 0.4),
  'draft-color': c('dark', 0.2),
  'minor-color': c('dark', 0.65),
  'success-bg-color': c('success', 0.12),
  'note-bg-color': c('note', 0.12),
  'note-text-color': c('note'),
  'danger-bg-color': c('danger', 0.1),
  'danger-bg-hover-color': c('danger', 0.16),
  'dark-75-color': c('dark', 0.75),
  'primary-color': c('purple'),
  'pink-8-color': c('pink', 0.2),
  'pink-9-color': c('pink', 0.1),
  'disabled-color': c('dark-01', 0.25),
  'disabled-text-color': c('dark-01', 0.25),
  'disabled-bg': c('dark-05', 0.4),
  'disabled-bg-color': c('dark-05', 0.4),
  ...Object.fromEntries(
    [0.9, 0.8, 0.7, 0.6, 0.5, 0.4, 0.3, 0.2, 0.1, 0].map((opacity, i) => [
      `primary-${i + 1}`,
      c('purple', opacity),
    ])
  ),
};

// the variables src/variables.ts puts on body that are colors
const PLAYGROUND_DERIVED: Record<string, string> = {
  'active-bg': c('purple', 0.1),
  'primary-bg': c('purple', 0.1),
  'light-5': c('light', 0.5),
  'remove-btn-bg': c('purple', 0.1),
  'remove-btn-hover-bg': c('purple', 0.2),
  'success-bg-color': rgba(PLAYGROUND_COLORS.green, 0.1),
  'success-color': rgba(PLAYGROUND_COLORS.green, 0.9),
  'warning-bg-color': rgba(PLAYGROUND_COLORS.yellow, 0.1),
  'warning-color': rgba(PLAYGROUND_COLORS.yellow, 0.9),
  'pink-8': c('pink', 0.2),
  'pink-9': c('pink', 0.1),
  'heading-color': c('dark'),
  'link-color': c('purple'),
  'info-color': c('purple'),
  'layout-body-background': '#070708',
  'layout-header-background': '#171718',
  'menu-highlight-color': c('dark-01'),
  'item-hover-bg': c('light'),
  'menu-item-active-bg': c('light'),
};

function rgbOf(value: string) {
  return value.match(/^rgba\((\d+, \d+, \d+), [\d.]+\)$/)![1];
}

// tasty emits `--<name>-color` and `--<name>-color-rgb` for every `-color` token
export function withRgb(tokens: Record<string, string>) {
  return Object.entries(tokens).reduce<Record<string, string>>((map, [name, value]) => {
    map[`--${name}`] = value;
    if (name.endsWith('-color')) {
      map[`--${name}-rgb`] = rgbOf(value);
    }
    return map;
  }, {});
}

export function palette(colors: Record<string, string>) {
  return Object.entries(colors).reduce<Record<string, string>>((map, [name, triple]) => {
    map[`--${name}-color`] = rgba(triple);
    map[`--${name}-color-rgb`] = triple;
    return map;
  }, {});
}

export const UI_KIT_DARK: Record<string, string> = {
  ...palette(UI_KIT_COLORS),
  ...withRgb(UI_KIT_DERIVED),
};

// the variables.ts names; where they clash with the ui-kit ones (success,
// warning) body keeps the playground value and Root the ui-kit one, as in light
export const PLAYGROUND_DARK: Record<string, string> = {
  ...palette({
    ...Object.fromEntries(
      ['pink', 'purple', 'purple-03', 'purple-04', 'text', 'dark-01', 'dark-02', 'dark-03', 'dark-04', 'dark-05', 'light']
        .map((name) => [name, UI_KIT_COLORS[name]])
    ),
    ...PLAYGROUND_COLORS,
  }),
  ...Object.fromEntries(
    Object.entries(PLAYGROUND_DERIVED).map(([name, value]) => [`--${name}`, value])
  ),
};

// query builder member colors (QueryBuilderV2/color-tokens.ts) keep their hue:
// strong and text turn light, the active and hover chip backgrounds turn dim
// and low in saturation
const QUERY_BUILDER_COLORS: Record<string, Record<string, string>> = {
  'time-dimension': {
    strong: '211, 231, 208',
    text: '173, 211, 167',
    active: '54, 90, 48',
    hover: '42, 64, 38',
  },
  measure: {
    strong: '241, 229, 198',
    text: '222, 204, 156',
    active: '90, 78, 48',
    hover: '64, 57, 38',
  },
  dimension: {
    strong: '207, 213, 232',
    text: '165, 178, 212',
    active: '48, 59, 90',
    hover: '38, 45, 64',
  },
  segment: {
    // teal, as in the light theme
    strong: '200, 234, 229',
    text: '150, 212, 204',
    active: '33, 78, 72',
    hover: '27, 56, 54',
  },
  filter: {
    strong: '231, 208, 219',
    text: '210, 167, 188',
    active: '90, 48, 68',
    hover: '64, 38, 50',
  },
  missing: {
    strong: '219, 219, 219',
    text: '189, 189, 189',
    active: '69, 69, 69',
    hover: '51, 51, 51',
  },
};

// The light theme's ui-kit palette: the SofiaDB blue and its neutral greys
// (the `.petrobras` block of FrontEnd/src/style.css, its green made blue) in place of the ui-kit purple
// and its purple-tinted greys. The lighter blues are antd's palette of #2a72e7.
const UI_KIT_LIGHT_COLORS: Record<string, string> = {
  purple: '42, 114, 231', // #2a72e7, the SofiaDB primary
  'purple-text': '25, 84, 194', // #1954c2
  'purple-01': '42, 114, 231',
  'purple-02': '83, 151, 245', // #5397f5
  'purple-03': '128, 185, 255', // #80b9ff
  'purple-04': '168, 210, 255', // #a8d2ff
  text: '69, 72, 75', // #525252
  dark: '29, 32, 35', // #1d2023, the SofiaDB foreground
  'dark-01': '29, 32, 35',
  'dark-02': '69, 72, 75',
  'dark-03': '91, 93, 95', // #5b5d5f, the SofiaDB muted foreground
  'dark-04': '154, 157, 160', // #9a9da0
  'dark-05': '208, 210, 211', // #d0d2d3, the SofiaDB border
  light: '242, 243, 244', // #f2f3f4, the SofiaDB muted
};

const lc = (name: string, opacity?: number) => rgba(UI_KIT_LIGHT_COLORS[name], opacity);

export const UI_KIT_LIGHT: Record<string, string> = {
  ...palette(UI_KIT_LIGHT_COLORS),
  ...withRgb({
    'border-color': lc('dark', 0.1),
    'shadow-color': lc('dark-03', 0.1),
    'draft-color': lc('dark', 0.2),
    'minor-color': lc('dark', 0.65),
    'dark-75-color': lc('dark', 0.75),
    'primary-color': lc('purple'),
    'disabled-color': lc('dark-01', 0.25),
    'disabled-text-color': lc('dark-01', 0.25),
    ...Object.fromEntries(
      [0.9, 0.8, 0.7, 0.6, 0.5, 0.4, 0.3, 0.2, 0.1, 0].map((opacity, i) => [
        `primary-${i + 1}`,
        lc('purple', opacity),
      ])
    ),
  }),
};

export const QUERY_BUILDER_DARK: Record<string, string> = Object.entries(
  QUERY_BUILDER_COLORS
).reduce<Record<string, string>>((map, [type, shades]) => {
  for (const [shade, triple] of Object.entries(shades)) {
    map[`--${type}-${shade}-color`] = `rgb(${triple})`;
    map[`--${type}-${shade}-color-rgb`] = triple;
  }
  return map;
}, {});

// playground roles; light = the SofiaDB palette (FrontEnd/src/style.css, the `.petrobras` block in blue)
export const PG_LIGHT: Record<string, string> = {
  // the login page, SofiaDB's: the page background, its text
  '--pg-bar': '#f6f7f8',
  '--pg-bar-text': '#1d2023',
  // text on an accent fill (buttons): white on the SofiaDB blue
  '--pg-on-accent': '#ffffff',
  // sidebar, SofiaDB's (its --sidebar-* tokens): light in the light theme;
  // the active item is the accent with the accent ink, as SofiaDB draws it
  '--pg-nav': '#ffffff',
  '--pg-nav-deep': '#e7f3ff', // active item: #2a72e7 at 25% on #fafafa
  '--pg-nav-text': '#1d2023',
  '--pg-nav-accent': '#284e8d', // active item text, AA on the active item
  '--pg-nav-hover': '#f2f3f4', // the SofiaDB muted
  '--pg-nav-line': '#e6e8ea', // section divider
  '--pg-nav-border': '#d0d2d3', // the sidebar's edge against the page
  '--pg-bg': '#f6f7f8', // @layout-body-background, the SofiaDB background
  '--pg-surface': '#ffffff',
  '--pg-raised': '#ffffff', // antd popovers and menus
  '--pg-line': '#d0d2d3', // sidebar and panel borders
  '--pg-text': '#1d2023', // the SofiaDB foreground
  '--pg-muted': '#5b5d5f',
  '--pg-accent': '#2a72e7', // the SofiaDB primary
  '--pg-accent-soft': 'rgba(42, 114, 231, 0.1)', // @primary-bg
  '--pg-success': '#40a471', // the SofiaDB success
  '--playground-muted': '#a3a3a3', // index.html menu links
  // surfaces and lines the components used to hardcode
  '--pg-hover': '#e7f3ff', // active dropdown item, the SofiaDB accent (in blue)
  '--pg-code-bg': '#f2f3f4', // inline code
  '--pg-menu-text': '#45484b',
  '--pg-subtle': '#f2f3f4', // database cards, the SofiaDB muted
  '--pg-hairline': 'rgba(0, 0, 0, 0.06)',
  '--pg-shadow': '#000000', // the dashboard cards' shadow
  '--pg-line-soft': '#e6e8ea', // card headers
  '--pg-tab-line': '#d0d2d3',
  '--pg-tab-bg': '#e2edfe', // the primary at 10% on white
  '--pg-orange': '#D26E0B', // view tag
  '--pg-positive': '#52c41a',
  '--pg-negative': '#c2371b',
  // charts
  '--pg-grid': '#f2f3f4',
  '--pg-axis': '#5b5d5f',
  '--pg-chart-border': '#d0d2d3',
  // access graph
  '--pg-graph-accent-bg': '#e2edfe',
  '--pg-graph-line': '#d0d2d3',
  '--pg-graph-muted': '#5b5d5f',
  '--pg-graph-fg': '#1d2023',
  '--pg-graph-derived': '#9a9da0',
  '--pg-graph-panel': '#f2f3f4',
  '--pg-graph-node': '#ffffff',
  '--pg-graph-user': '#1d2023',
  '--pg-graph-organization': '#2f7d6d',
  '--pg-graph-workspace': '#2a72e7',
  '--pg-graph-connection': '#b8641e',
  '--pg-graph-group': '#5a8f29',
  '--pg-graph-rule': '#8a5cc2',
  '--pg-graph-role': '#c2477a',
  '--pg-graph-cube': '#3a7bb8',
  // Models canvas, the table colors (TABLE_COLORS in pages/Schema/models/modelGraph.ts)
  '--pg-model-slate': '#64748b',
  '--pg-model-blue': '#3b82f6',
  '--pg-model-green': '#22c55e',
  '--pg-model-amber': '#f59e0b',
  '--pg-model-red': '#ef4444',
  '--pg-model-violet': '#8b5cf6',
  '--pg-model-pink': '#ec4899',
  '--pg-model-teal': '#14b8a6',
  '--pg-model-view': '#e0f0ff',
  '--pg-model-view-border': '#60a5fa',
  '--pg-model-note': '#fef9c3',
  // Text on a palette color (a colored header, body or view).
  '--pg-model-ink': '#111827',
  // atoms/Alert
  '--pg-alert-error-border': '#FFCCC7',
  '--pg-alert-error-bg': 'rgb(255, 100, 109, 0.05)',
  '--pg-alert-error-text': '#EF404A',
  '--pg-alert-warning-border': '#FFE58F',
  '--pg-alert-warning-bg': '#FFFBE6',
  '--pg-alert-info-border': '#91D5FF',
  '--pg-alert-info-bg': '#E6F7FF',
  '--pg-alert-success-border': '#B7EB8F',
  '--pg-alert-success-bg': '#F6FFED',
  // error output (components/Error/utils.ts), the terminal's named colors
  '--pg-ansi-black': 'black',
  '--pg-ansi-red': 'red',
  '--pg-ansi-green': 'green',
  '--pg-ansi-blue': 'blue',
  '--pg-ansi-gray': 'gray',
  '--pg-ansi-darkgrey': 'darkgrey',
};

// the SofiaDB dark palette (the `.petrobras.dark` block of FrontEnd/src/style.css, in blue);
// the accent is its blue lightened (#7bb1f4) so it reads as text and fills
// with dark text on them
export const PG_DARK: Record<string, string> = {
  '--pg-bar': '#070708',
  '--pg-bar-text': '#edeeef',
  // the dark accent is light: text on it is the dark page color
  '--pg-on-accent': '#070708',
  // sidebar, SofiaDB's dark one
  '--pg-nav': '#171718',
  '--pg-nav-deep': '#213452', // active item: the SofiaDB dark accent, in blue
  '--pg-nav-text': '#edeeef',
  '--pg-nav-accent': '#d7ebff', // active item text
  '--pg-nav-hover': '#202021', // the SofiaDB dark muted
  '--pg-nav-line': '#2a2a2b', // section divider
  '--pg-nav-border': '#2a2a2b',
  '--pg-bg': '#070708',
  '--pg-surface': '#171718',
  '--pg-raised': '#202021',
  '--pg-line': '#3a3a3b',
  '--pg-text': '#edeeef',
  '--pg-muted': '#b2b4b6',
  '--pg-accent': '#7bb1f4',
  '--pg-accent-soft': 'rgba(123, 177, 244, 0.17)',
  '--pg-success': '#51c07a',
  '--playground-muted': '#b2b4b6',
  '--pg-hover': '#213452', // the SofiaDB dark accent
  '--pg-code-bg': '#202021',
  '--pg-menu-text': '#d4d6d8',
  '--pg-subtle': '#202021', // the SofiaDB dark muted
  '--pg-hairline': 'rgba(255, 255, 255, 0.08)',
  '--pg-shadow': '#000000',
  '--pg-line-soft': '#3a3a3b88',
  '--pg-tab-line': '#3a3a3b',
  '--pg-tab-bg': '#213452',
  '--pg-orange': '#f0993f',
  '--pg-positive': '#51c07a',
  '--pg-negative': '#ff7a65',
  '--pg-grid': '#202021',
  '--pg-axis': '#b2b4b6',
  '--pg-chart-border': '#3a3a3b',
  '--pg-graph-accent-bg': '#213452',
  '--pg-graph-line': '#3a3a3b',
  '--pg-graph-muted': '#b2b4b6',
  '--pg-graph-fg': '#edeeef',
  '--pg-graph-derived': '#808285',
  '--pg-graph-panel': '#171718',
  '--pg-graph-node': '#202021',
  '--pg-graph-user': '#edeeef',
  '--pg-graph-organization': '#4fc3a8',
  '--pg-graph-workspace': '#7bb1f4',
  '--pg-graph-connection': '#f0993f',
  '--pg-graph-group': '#8cc265',
  '--pg-graph-rule': '#b88ae8',
  '--pg-graph-role': '#e87aa8',
  '--pg-graph-cube': '#6fb0ea',
  '--pg-model-slate': '#94a3b8',
  '--pg-model-blue': '#60a5fa',
  '--pg-model-green': '#4ade80',
  '--pg-model-amber': '#fbbf24',
  '--pg-model-red': '#f87171',
  '--pg-model-violet': '#a78bfa',
  '--pg-model-pink': '#f472b6',
  '--pg-model-teal': '#2dd4bf',
  '--pg-model-view': '#14304d',
  '--pg-model-view-border': '#2f6aa8',
  '--pg-model-note': '#4a4216',
  // The dark palette is light: its text stays dark.
  '--pg-model-ink': '#111827',
  '--pg-alert-error-border': 'rgba(255, 100, 109, 0.45)',
  '--pg-alert-error-bg': 'rgba(255, 100, 109, 0.12)',
  '--pg-alert-error-text': '#ff8a93',
  '--pg-alert-warning-border': 'rgba(251, 188, 5, 0.45)',
  '--pg-alert-warning-bg': 'rgba(251, 188, 5, 0.12)',
  '--pg-alert-info-border': 'rgba(64, 169, 255, 0.45)',
  '--pg-alert-info-bg': 'rgba(64, 169, 255, 0.12)',
  '--pg-alert-success-border': 'rgba(63, 191, 127, 0.45)',
  '--pg-alert-success-bg': 'rgba(63, 191, 127, 0.12)',
  '--pg-ansi-black': '#edeeef',
  '--pg-ansi-red': '#ff7a65',
  '--pg-ansi-green': '#51c07a',
  '--pg-ansi-blue': '#7bb1f4',
  '--pg-ansi-gray': '#b2b4b6',
  '--pg-ansi-darkgrey': '#b2b4b6',
};

export function declarations(map: Record<string, string>) {
  return Object.entries(map)
    .map(([name, value]) => `  ${name}: ${value};`)
    .join('\n');
}

// The ui-kit Root declares its tokens at (0,2,0) and its body text color,
// the old violet navy, at (0,0,1); the dark blocks below win over these.
export const LIGHT_CSS = `:root {
${declarations(PG_LIGHT)}
}

:root,
:root #cube-ui-kit-root {
${declarations(UI_KIT_LIGHT)}
}

:root body {
  color: rgba(29, 32, 35, 0.75);
}
`;

export const DARK = ':root[data-theme="dark"]';

// @ant-design/compatible/assets/index.css paints these fields white; same
// selectors under the dark theme, so they always win on specificity
const COMPAT_LIGHT_FIELDS = ['has-warning', 'has-error'].flatMap((status) => [
  ':not(.ant-input-disabled):not(.ant-input-borderless).ant-input',
  ':not(.ant-input-affix-wrapper-disabled):not(.ant-input-affix-wrapper-borderless).ant-input-affix-wrapper',
  ':not(.ant-input-disabled):not(.ant-input-borderless).ant-input:hover',
  ':not(.ant-input-affix-wrapper-disabled):not(.ant-input-affix-wrapper-borderless).ant-input-affix-wrapper:hover',
  '.ant-input',
  '.ant-input:hover',
  '.ant-input-affix-wrapper .ant-input',
  '.ant-input-affix-wrapper .ant-input:hover',
  '.ant-input-group-addon',
].map((field) => `.${status} ${field}`));

// The ui-kit Root re-declares its tokens (and the query builder ones) on its
// own element with a doubled class, (0,2,0), and variables.ts declares its own
// on body, (0,0,1): the dark values go on both, with a higher specificity.
// The query builder panel (data-qa="QueryBuilder") re-declares the member
// colors on its own element, (0,2,0), so it gets them again at (0,3,0)
export const DARK_CSS = `${DARK} {
  color-scheme: dark;
${declarations(PG_DARK)}
}

${DARK},
${DARK} body,
${DARK} #cube-ui-kit-root {
${declarations(UI_KIT_DARK)}
${declarations(QUERY_BUILDER_DARK)}
}

${DARK} body {
${declarations(PLAYGROUND_DARK)}
}

${DARK} [data-qa="QueryBuilder"] {
${declarations(QUERY_BUILDER_DARK)}
}

${DARK} body {
  background-color: var(--pg-bg) !important;
  color: rgba(237, 238, 239, 0.75);
}

${DARK} kbd {
  background-color: var(--pg-raised);
}

${COMPAT_LIGHT_FIELDS.map((selector) => `${DARK} ${selector}`).join(',\n')} {
  background-color: var(--pg-surface);
}

${DARK} .token.comment,
${DARK} .token.prolog,
${DARK} .token.doctype,
${DARK} .token.cdata,
${DARK} .token.punctuation {
  color: var(--pg-muted);
}

${DARK} .token.property,
${DARK} .token.tag,
${DARK} .token.boolean,
${DARK} .token.number,
${DARK} .token.constant,
${DARK} .token.symbol,
${DARK} .token.deleted,
${DARK} .token.function,
${DARK} .token.class-name,
${DARK} .token.regex,
${DARK} .token.important,
${DARK} .token.variable {
  color: rgb(var(--pink-color-rgb));
}

${DARK} .token.selector,
${DARK} .token.attr-name,
${DARK} .token.string,
${DARK} .token.char,
${DARK} .token.builtin,
${DARK} .token.inserted {
  color: var(--pg-accent);
}

${DARK} .token.operator,
${DARK} .token.entity,
${DARK} .token.url,
${DARK} .token.atrule,
${DARK} .token.attr-value,
${DARK} .token.keyword {
  color: var(--pg-text);
}
`;
