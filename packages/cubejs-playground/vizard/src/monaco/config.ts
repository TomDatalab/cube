import { editor } from 'monaco-editor';

export const MONOSPACE_FONT_FAMILY =
  'Menlo, Monaco, Consolas, "Ubuntu Mono", "Liberation Mono", "DejaVu Sans Mono", "Courier New", monospace';

export const LANGUAGE_MAP = {
  js: 'javascript',
  yml: 'yaml',
  yaml: 'yaml',
  ts: 'typescript',
  css: 'css',
  json: 'json',
  html: 'html',
  dockerfile: 'dockerfile',
  sql: 'sql',
  rust: 'rust',
  scss: 'scss',
  less: 'less',
  xml: 'xml',
  md: 'markdown',
  lua: 'lua',
  sh: 'shell',
  java: 'java',
  toml: 'toml',
  py: 'python',
  jinja: 'jinja',
};

export type FileExtension = keyof typeof LANGUAGE_MAP;

const PURPLE = '#2a72e7';
const PINK = '#D3005A';
const GREEN = '#30A666';
const VIOLET = '#993388';
const DARK = '#3b3838';
const GREY = '#828282';
const BROWN = '#986801';

editor.defineTheme('cube', {
  base: 'vs',
  inherit: true,
  colors: {},
  rules: [
    { token: 'keyword.sql', foreground: PURPLE },
    { token: 'number.sql', foreground: BROWN },
    { token: 'constant.other.table-name.sql', foreground: PURPLE },
    { token: 'string.sql', foreground: GREEN },
    { token: 'comment.js', foreground: GREY },
    { token: 'comment.yaml', foreground: GREY },
    { token: 'identifier', foreground: DARK },
    { token: 'operators', foreground: GREEN },
    { token: 'number', foreground: GREEN },
    { token: 'number.yaml', foreground: PINK },
    { token: 'entity', foreground: GREEN },
    { token: 'keyword', foreground: PURPLE },
    { token: 'keyword.json', foreground: PURPLE },
    { token: 'string', foreground: PINK },
    { token: 'string.key.json', foreground: PINK },
    { token: 'string.yaml', foreground: PURPLE },
    { token: 'string.value.json', foreground: PURPLE },
    { token: 'regexp', foreground: PINK },
    { token: 'annotation', foreground: PINK },
    { token: 'type', foreground: DARK },
    { token: 'constant', foreground: PURPLE },
    { token: 'variable', foreground: PURPLE },
    { token: 'operator.sql', foreground: PURPLE },
    { token: 'delimiter', foreground: VIOLET },
    { token: 'operators.yaml', foreground: VIOLET },
    { token: 'tag', foreground: VIOLET },
    { token: 'key', foreground: VIOLET },
  ],
});

editor.defineTheme('cube-dark', {
  base: 'vs-dark',
  inherit: true,
  colors: {
    'editor.background': '#262626',
    'editor.foreground': '#eaeaea',
    'editor.lineHighlightBackground': '#3a3a3a',
    'editor.lineHighlightBorder': '#3a3a3a',
    'editor.selectionBackground': '#7bb1f444',
    'editor.inactiveSelectionBackground': '#7bb1f426',
    'editorCursor.foreground': '#7bb1f4',
    'editorLineNumber.foreground': '#737373',
    'editorLineNumber.activeForeground': '#eaeaea',
    'editorWidget.background': '#2e2e2e',
    'editorWidget.border': '#3a3a3a',
    'editorGutter.background': '#262626',
    'scrollbarSlider.background': '#7bb1f433',
    'scrollbarSlider.hoverBackground': '#7bb1f455',
  },
  rules: [
    { token: 'keyword.sql', foreground: '#a4cdf8' },
    { token: 'number.sql', foreground: '#e0b25c' },
    { token: 'constant.other.table-name.sql', foreground: '#a4cdf8' },
    { token: 'string.sql', foreground: '#5fd39a' },
    { token: 'comment.js', foreground: '#8a8a8a' },
    { token: 'comment.yaml', foreground: '#8a8a8a' },
    { token: 'identifier', foreground: '#eaeaea' },
    { token: 'operators', foreground: '#5fd39a' },
    { token: 'number', foreground: '#5fd39a' },
    { token: 'number.yaml', foreground: '#ff7da0' },
    { token: 'entity', foreground: '#5fd39a' },
    { token: 'keyword', foreground: '#a4cdf8' },
    { token: 'keyword.json', foreground: '#a4cdf8' },
    { token: 'string', foreground: '#ff7da0' },
    { token: 'string.key.json', foreground: '#ff7da0' },
    { token: 'string.yaml', foreground: '#a4cdf8' },
    { token: 'string.value.json', foreground: '#a4cdf8' },
    { token: 'regexp', foreground: '#ff7da0' },
    { token: 'annotation', foreground: '#ff7da0' },
    { token: 'type', foreground: '#eaeaea' },
    { token: 'constant', foreground: '#a4cdf8' },
    { token: 'variable', foreground: '#a4cdf8' },
    { token: 'operator.sql', foreground: '#a4cdf8' },
    { token: 'delimiter', foreground: '#d58bd0' },
    { token: 'operators.yaml', foreground: '#d58bd0' },
    { token: 'tag', foreground: '#d58bd0' },
    { token: 'key', foreground: '#d58bd0' },
  ],
});
