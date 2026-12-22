// The developer theme: the dark theme (dark-tokens.ts) in the cobalt colors of
// Wes Bos' Cobalt2 for VS Code (https://github.com/wesbos/cobalt2-vscode,
// theme/cobalt2.json). Every value names the workbench color it comes from, as
// https://code.visualstudio.com/api/references/theme-color lists them.
// It applies under html[data-theme="dark"][data-variant="developer"], set by
// src/shared/theme.ts: one attribute more than the dark blocks, so it wins on
// specificity and only needs the colors that differ.
//
// Cobalt2 fills with its blue (#0088ff, white text) and highlights with its
// yellow (#ffc600): here buttons are blue and the accent text is yellow, which
// also reads better on the navy than the blue does (9.5:1 against 4.3:1).
import { DARK, declarations, palette, rgba, withRgb } from './dark-tokens';

export const DEVELOPER = `${DARK}[data-variant="developer"]`;

// the ui-kit palette (see UI_KIT_COLORS in dark-tokens.ts)
const UI_KIT_DEVELOPER_COLORS: Record<string, string> = {
  purple: '0, 136, 255', // #0088ff, button.background
  'purple-text': '255, 198, 0', // #ffc600, list.highlightForeground
  'purple-01': '0, 136, 255',
  'purple-02': '255, 157, 0', // #ff9d00, button.hoverBackground
  'purple-03': '0, 80, 164', // #0050a4, editor.selectionBackground
  'purple-04': '13, 58, 88', // #0d3a58, list.inactiveSelectionBackground
  text: '170, 170, 170', // #aaaaaa, foreground
  dark: '225, 239, 255', // #e1efff, the variable / punctuation color
  'dark-01': '225, 239, 255',
  'dark-02': '225, 239, 255',
  'dark-03': '170, 170, 170', // #aaaaaa, descriptionForeground
  'dark-04': '128, 152, 173', // between #aaaaaa and the slider #406179
  'dark-05': '31, 70, 98', // #1f4662, editor.lineHighlightBackground
  'grey-light': '21, 35, 45',
  light: '31, 70, 98', // #1f4662
  white: '21, 35, 45', // #15232d, editorWidget.background
  'light-grey': '18, 39, 56', // #122738, panel.background
  'danger-text': '255, 98, 140',
  danger: '255, 98, 140', // #ff628c, terminal.ansiRed
  success: '58, 217, 0', // #3ad900, terminal.ansiGreen
  'success-text': '58, 217, 0',
  note: '255, 198, 0', // #ffc600, editorWarning.foreground
};

const PLAYGROUND_DEVELOPER_COLORS: Record<string, string> = {
  green: '58, 217, 0',
  yellow: '255, 198, 0',
  gray: '21, 35, 45',
};

const c = (name: string, opacity?: number) => rgba(UI_KIT_DEVELOPER_COLORS[name], opacity);

export const UI_KIT_DEVELOPER: Record<string, string> = {
  ...palette(UI_KIT_DEVELOPER_COLORS),
  ...withRgb({
    'border-color': c('dark-05'),
    'border-opaque-color': c('dark-05'),
    'draft-color': c('dark', 0.2),
    'minor-color': c('dark', 0.65),
    'success-bg-color': c('success', 0.12),
    'note-bg-color': c('note', 0.12),
    'note-text-color': c('note'),
    'danger-bg-color': c('danger', 0.1),
    'danger-bg-hover-color': c('danger', 0.16),
    'dark-75-color': c('dark', 0.75),
    'primary-color': c('purple'),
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
  }),
};

// the variables.ts names on body
export const PLAYGROUND_DEVELOPER: Record<string, string> = {
  ...palette({
    ...Object.fromEntries(
      ['purple', 'purple-03', 'purple-04', 'text', 'dark-01', 'dark-02', 'dark-03', 'dark-04', 'dark-05', 'light']
        .map((name) => [name, UI_KIT_DEVELOPER_COLORS[name]])
    ),
    ...PLAYGROUND_DEVELOPER_COLORS,
  }),
  '--active-bg': c('purple', 0.1),
  '--primary-bg': c('purple', 0.1),
  '--light-5': c('light', 0.5),
  '--remove-btn-bg': c('purple', 0.1),
  '--remove-btn-hover-bg': c('purple', 0.2),
  '--success-bg-color': rgba(PLAYGROUND_DEVELOPER_COLORS.green, 0.1),
  '--success-color': rgba(PLAYGROUND_DEVELOPER_COLORS.green, 0.9),
  '--warning-bg-color': rgba(PLAYGROUND_DEVELOPER_COLORS.yellow, 0.1),
  '--warning-color': rgba(PLAYGROUND_DEVELOPER_COLORS.yellow, 0.9),
  '--heading-color': c('dark'),
  '--link-color': c('purple-text'),
  '--info-color': c('purple'),
  '--layout-body-background': '#193549', // editor.background
  '--layout-header-background': '#15232d', // titleBar.activeBackground
  '--menu-highlight-color': c('dark-01'),
  '--item-hover-bg': c('light'),
  '--menu-item-active-bg': c('light'),
};

// the playground roles (see PG_DARK)
export const PG_DEVELOPER: Record<string, string> = {
  '--pg-bar': '#15232d', // titleBar.activeBackground
  '--pg-bar-text': '#ffffff', // titleBar.activeForeground
  '--pg-on-accent': '#000000', // badge.foreground, on the yellow
  '--pg-nav': '#15232d', // sideBar.background
  '--pg-nav-deep': '#0d3a58', // list.inactiveSelectionBackground
  '--pg-nav-text': '#e1efff',
  '--pg-nav-accent': '#ffc600', // list.highlightForeground
  '--pg-nav-hover': '#193549', // list.hoverBackground
  '--pg-nav-line': '#0d3a58', // sideBar.border
  '--pg-nav-border': '#0d3a58', // sideBar.border
  '--pg-bg': '#193549', // editor.background
  '--pg-surface': '#15232d', // editorWidget.background
  '--pg-raised': '#122738', // menu.background
  '--pg-line': '#1f4662', // editor.lineHighlightBackground: #0d3a58 is lost on the navy
  '--pg-text': '#e1efff',
  '--pg-muted': '#aaaaaa', // descriptionForeground
  '--pg-accent': '#ffc600', // list.highlightForeground / tab.activeBorder
  '--pg-accent-soft': 'rgba(255, 198, 0, 0.15)',
  '--pg-success': '#3ad900', // terminal.ansiGreen
  '--playground-muted': '#aaaaaa',
  '--pg-hover': '#1f4662', // editor.lineHighlightBackground
  '--pg-code-bg': '#122738', // panel.background
  '--pg-menu-text': '#e1efff',
  '--pg-subtle': '#122738', // panel.background
  '--pg-hairline': 'rgba(255, 255, 255, 0.06)',
  '--pg-shadow': '#000000', // widget.shadow
  '--pg-line-soft': '#0d3a58', // input.border
  '--pg-tab-line': '#15232d', // tab.border
  '--pg-tab-bg': '#0d3a58',
  '--pg-orange': '#ff9d00', // button.hoverBackground
  '--pg-positive': '#3ad900',
  '--pg-negative': '#ff628c', // terminal.ansiRed: errorForeground #a22929 is lost on the navy
  '--pg-grid': '#1f4662',
  '--pg-axis': '#aaaaaa',
  '--pg-chart-border': '#1f4662',
  '--pg-graph-accent-bg': '#0d3a58',
  '--pg-graph-line': '#1f4662',
  '--pg-graph-muted': '#aaaaaa',
  '--pg-graph-fg': '#e1efff',
  '--pg-graph-derived': '#80bdff',
  '--pg-graph-panel': '#122738',
  '--pg-graph-node': '#15232d',
  '--pg-graph-user': '#e1efff',
  '--pg-graph-workspace': '#ffc600',
  '--pg-alert-error-border': 'rgba(255, 98, 140, 0.5)',
  '--pg-alert-error-bg': 'rgba(255, 98, 140, 0.12)',
  '--pg-alert-error-text': '#ff628c',
  '--pg-alert-warning-border': '#ffc600', // inputValidation.warningBorder
  '--pg-alert-warning-bg': 'rgba(255, 198, 0, 0.1)',
  '--pg-alert-info-border': '#0088ff',
  '--pg-alert-info-bg': 'rgba(0, 136, 255, 0.12)',
  // terminal.ansi*
  '--pg-ansi-black': '#e1efff',
  '--pg-ansi-red': '#ff628c',
  '--pg-ansi-green': '#3ad900',
  '--pg-ansi-blue': '#0088ff',
  '--pg-ansi-gray': '#aaaaaa',
  '--pg-ansi-darkgrey': '#aaaaaa',
  // shadcn: filled buttons are Cobalt2's, #0088ff with white text, while the
  // accent above is the yellow for text and highlights
  '--primary': '#0088ff', // button.background
  '--primary-foreground': '#ffffff', // button.foreground
  '--ring': '#ffc600', // editorCursor.foreground: focusBorder #0d3a58 is lost on the navy
};

// Cobalt2's token colors (tokenColors in cobalt2.json) for the Prism blocks
const SYNTAX: [string[], string][] = [
  [['comment', 'prolog', 'doctype', 'cdata'], '#0088ff'],
  [['punctuation', 'operator'], '#e1efff'],
  [['keyword', 'atrule', 'important'], '#ff9d00'],
  [['string', 'char', 'attr-value', 'url', 'inserted'], '#a5ff90'],
  [['number', 'boolean', 'constant', 'symbol'], '#ff628c'],
  [['function', 'selector'], '#ffc600'],
  [['class-name', 'builtin', 'regex'], '#80ffbb'],
  [['property', 'attr-name', 'tag', 'entity'], '#9effff'],
  [['variable'], '#e1efff'],
  [['deleted'], '#ff628c'],
];

export const DEVELOPER_CSS = `${DEVELOPER} {
${declarations(PG_DEVELOPER)}
}

${DEVELOPER},
${DEVELOPER} body,
${DEVELOPER} #cube-ui-kit-root {
${declarations(UI_KIT_DEVELOPER)}
}

${DEVELOPER} body {
${declarations(PLAYGROUND_DEVELOPER)}
  color: rgba(225, 239, 255, 0.85);
}

${SYNTAX.map(([tokens, color]) => `${tokens.map((token) => `${DEVELOPER} .token.${token}`).join(',\n')} {
  color: ${color};
}`).join('\n\n')}
`;
