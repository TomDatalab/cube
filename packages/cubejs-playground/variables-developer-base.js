// The dark theme's antd variables as they were when the developer theme was drawn
// over them (variables-developer.js remaps these colors). Kept apart so the dark
// theme can follow the SofiaDB design system without changing the developer one.
const colors = {
  pink: '255, 125, 160',
  purple: '123, 177, 244', // the SofiaDB blue, lightened for the dark theme: #7bb1f4
  'purple-03': '40, 101, 201',
  'purple-04': '37, 84, 160',
  text: '163, 163, 163',
  'dark-01': '234, 234, 234',
  'dark-02': '212, 212, 212',
  'dark-03': '163, 163, 163',
  'dark-04': '115, 115, 115',
  'dark-05': '58, 58, 58',
  light: '46, 46, 46',
  green: '81, 192, 122',
  yellow: '255, 200, 60',
  gray: '38, 38, 38',
};

function color(name, opacity = 1) {
  return `rgba(${colors[name]}, ${opacity})`;
}

const VARIABLES = {
  'active-bg': color('purple', 0.1),
  'primary-bg': color('purple', 0.1),
  'primary-1': color('purple', 0.9),
  'primary-2': color('purple', 0.8),
  'primary-3': color('purple', 0.7),
  'primary-4': color('purple', 0.6),
  'primary-5': color('purple', 0.5),
  'primary-6': color('purple', 0.4),
  'primary-7': color('purple', 0.3),
  'primary-8': color('purple', 0.2),
  'primary-9': color('purple', 0.1),
  'primary-10': color('purple', 0),
  'light-5': color('light', 0.5),
  'remove-btn-bg': color('purple', 0.1),
  'remove-btn-hover-bg': color('purple', 0.2),
  'primary-color': '#7bb1f4',

  'success-bg-color': color('green', 0.1),
  'success-color': color('green', 0.9),
  'warning-bg-color': color('yellow', 0.1),
  'warning-color': color('yellow', 0.9),

  'pink-8': color('pink', 0.2),
  'pink-9': color('pink', 0.1),

  'heading-color': '#eaeaea',
  'link-color': color('purple'),
  'info-color': color('purple'),
  'layout-body-background': '#1c1c1c',
  'layout-header-background': '#171717',
  'menu-highlight-color': color('dark-01'),
  'item-hover-bg': color('light'),
  'layout-header-height': '48px',

  'font-family':
    'Inter, -apple-system, BlinkMacSystemFont, "Segoe UI", "Avenir Next", Roboto, Oxygen-Sans, Ubuntu, Cantarell, "Helvetica Neue", sans-serif',
  'menu-item-font-size': '15px',
  'btn-primary-shadow': 'none',
  'btn-text-shadow': 'none',
  'modal-body-padding': '32px',
  'form-item-margin-bottom': '23px',

  'disabled-color': color('dark-01', 0.25),
  'disabled-bg': color('dark-05', 0.2),

  // menu
  'menu-item-active-bg': color('light'),

  'font-size-base': '14px',
  'border-radius-base': '4px',
  'padding-lg': '16px',
};

Object.keys(colors).forEach((name) => {
  VARIABLES[`${name}-color`] = color(name);
});

// the loop above derives `text-color` and friends from the palette, pin the antd ones
Object.assign(VARIABLES, {
  'body-background': '#1c1c1c',
  'component-background': '#262626',
  'popover-background': '#2e2e2e',
  'border-color-base': '#3a3a3a',
  'border-color-split': '#3a3a3a',
  'text-color': '#eaeaea',
  'text-color-secondary': '#a3a3a3',
  'heading-color': '#eaeaea',
  'primary-color': '#7bb1f4',
  'layout-header-background': '#171717',

  // dark.less maps the info alert to @primary-1, a saturated purple here
  'alert-info-bg-color': 'rgba(123, 177, 244, 0.12)',
  'alert-info-border-color': 'rgba(123, 177, 244, 0.35)',

  // greys dark.less hardcodes, moved onto the SofiaDB dark greys
  'table-header-bg': '#212121',
  'table-row-hover-bg': '#2e2e2e',
  'table-header-sort-bg': '#2e2e2e',
  'table-header-filter-active-bg': '#3a3a3a',
  'table-header-sort-active-bg': '#3a3a3a',
  'table-fixed-header-sort-active-bg': '#3a3a3a',
  'table-expanded-row-bg': '#262626',
  'popover-customize-border-color': '#3a3a3a',
  'tooltip-bg': '#2e2e2e',
  'transfer-item-hover-bg': '#2e2e2e',
  'slider-rail-background-color': '#3a3a3a',
  'card-skeleton-bg': '#2e2e2e',
  'picker-basic-cell-disabled-bg': '#2e2e2e',
  'layout-trigger-background': '#262626',
});

const LESS_VARIABLES = {};
const CSS_PROPERTIES = {};

Object.keys(VARIABLES).forEach((key) => {
  LESS_VARIABLES[`@${key}`] = VARIABLES[key];
});

Object.keys(VARIABLES).forEach((key) => {
  CSS_PROPERTIES[`--${key}`] = VARIABLES[key];
});

module.exports = {
  VARIABLES,
  LESS_VARIABLES,
  CSS_PROPERTIES,
};
