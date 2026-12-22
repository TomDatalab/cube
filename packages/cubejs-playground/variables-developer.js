// antd's Less variables for the developer theme: the dark ones (variables-developer-base.js)
// in the cobalt colors of Cobalt2 for VS Code (https://github.com/wesbos/cobalt2-vscode),
// named by their keys in https://code.visualstudio.com/api/references/theme-color.
// Read by scripts/build-antd-dark.mjs to write public/antd.developer.min.css.
const dark = require('./variables-developer-base.js');

// the dark palette's colors and the Cobalt2 ones that take their place
const REMAP = [
  ['123, 177, 244', '0, 136, 255'], // accent -> button.background #0088ff
  ['40, 101, 201', '0, 80, 164'], // editor.selectionBackground #0050a4
  ['37, 84, 160', '13, 58, 88'], // list.inactiveSelectionBackground #0d3a58
  ['234, 234, 234', '225, 239, 255'], // text #e1efff
  ['212, 212, 212', '225, 239, 255'],
  ['163, 163, 163', '170, 170, 170'], // foreground #aaaaaa
  ['115, 115, 115', '128, 152, 173'],
  ['58, 58, 58', '31, 70, 98'], // editor.lineHighlightBackground #1f4662
  ['46, 46, 46', '31, 70, 98'],
  ['81, 192, 122', '58, 217, 0'], // terminal.ansiGreen #3ad900
  ['38, 38, 38', '21, 35, 45'], // editorWidget.background #15232d
  ['255, 200, 60', '255, 198, 0'], // #ffc600
];

const VARIABLES = Object.fromEntries(
  Object.entries(dark.VARIABLES).map(([key, value]) => [
    key,
    REMAP.reduce((v, [from, to]) => v.split(from).join(to), String(value)),
  ])
);

Object.assign(VARIABLES, {
  'primary-color': '#0088ff', // button.background
  'link-color': '#ffc600', // list.highlightForeground: #0088ff is 4.3:1 on the navy
  'link-hover-color': '#ff9d00', // button.hoverBackground
  'info-color': '#0088ff',
  'error-color': '#ff628c', // terminal.ansiRed
  'warning-color': '#ffc600', // editorWarning.foreground
  'success-color': '#3ad900', // terminal.ansiGreen
  'body-background': '#193549', // editor.background
  'layout-body-background': '#193549',
  'layout-header-background': '#15232d', // titleBar.activeBackground
  'component-background': '#15232d', // editorWidget.background
  'popover-background': '#122738', // menu.background
  'border-color-base': '#1f4662', // editor.lineHighlightBackground
  'border-color-split': '#0d3a58', // input.border
  'text-color': '#e1efff',
  'text-color-secondary': '#aaaaaa', // descriptionForeground
  'heading-color': '#ffffff', // editor.foreground
  'input-bg': '#193549', // input.background
  'select-background': '#193549', // dropdown.background
  'item-hover-bg': '#1f4662',
  'item-active-bg': '#0d3a58', // list.inactiveSelectionBackground
  'menu-item-active-bg': '#0d3a58',

  'alert-info-bg-color': 'rgba(0, 136, 255, 0.12)',
  'alert-info-border-color': '#0088ff',

  'table-header-bg': '#122738', // panel.background
  'table-row-hover-bg': '#1f4662',
  'table-header-sort-bg': '#1f4662',
  'table-header-filter-active-bg': '#0d3a58',
  'table-header-sort-active-bg': '#0d3a58',
  'table-fixed-header-sort-active-bg': '#0d3a58',
  'table-expanded-row-bg': '#15232d',
  'popover-customize-border-color': '#0d3a58',
  'tooltip-bg': '#122738',
  'transfer-item-hover-bg': '#1f4662',
  'slider-rail-background-color': '#1f4662',
  'card-skeleton-bg': '#1f4662',
  'picker-basic-cell-disabled-bg': '#1f4662',
  'layout-trigger-background': '#15232d',
});

module.exports = { VARIABLES };
