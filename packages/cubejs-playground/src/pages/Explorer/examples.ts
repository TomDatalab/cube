// The recharts example gallery (recharts.github.io/en-US/examples), in its
// sidebar's order: each example is a visual with the Format options that make
// it. Picking one turns the selected visual into it, or adds it.

import { ChartFormat } from './dashboards';
import { VisualId } from './visuals';

export type Example = {
  name: string;
  visual: VisualId;
  format?: Partial<ChartFormat>;
  // What the example needs in the wells to show what it shows.
  hint?: string;
};

export type ExampleGroup = { category: string; examples: Example[] };

const e = (name: string, visual: VisualId, format?: Partial<ChartFormat>, hint?: string): Example => ({
  name, visual, format, hint,
});

export const EXAMPLES: ExampleGroup[] = [
  {
    category: 'LineChart',
    examples: [
      e('Simple Line Chart', 'line', { dots: 'ring' }),
      e('Dashed Line Chart', 'line', { dashed: true, dots: 'ring' }),
      e('Vertical Line Chart', 'line', { vertical: true, dots: 'ring' }),
      e('Biaxial Line Chart', 'line', { biaxial: true, dots: 'ring' }, 'Two measures: the last one gets the right axis'),
      e('Vertical Line Chart With Specified Domain', 'line', { vertical: true, yMin: 0, yMax: 1000, dots: 'ring' }, 'Set Value min and max in Format'),
      e('Line Chart Connect Nulls', 'line', { connectNulls: true, dots: 'ring' }),
      e('Line Chart With X Axis Padding', 'line', { xInterval: 'preserveStartEnd', dots: 'ring' }),
      e('Line Chart With Reference Lines', 'line', { reference: 'average', dots: 'ring' }),
      e('Customized Dot Line Chart', 'line', { dots: 'ring' }),
      e('Customized Label Line Chart', 'line', { labels: true, labelBackground: true, dots: 'dot' }),
      e('Synchronized Line Chart', 'line', { dots: 'ring' }, 'Turn on Sync in the ribbon'),
      e('Synchronized Charts With Different Data', 'line', { dots: 'none' }, 'Turn on Sync in the ribbon'),
      e('Line that animates opacity', 'line', { legend: 'top', dots: 'ring' }, 'Hover the legend'),
      e('Highlight And Zoom Line Chart', 'line', { zoom: true, curve: 'natural' }, 'Drag on the chart; double-click resets'),
      e('Line Chart Has Multi Series', 'line', { legend: 'bottom' }, 'Add a Legend field'),
      e('Line Chart Axis Interval', 'line', { xInterval: 'equidistantPreserveStart' }),
      e('Line Chart Negative Values With Reference Lines', 'line', { reference: 'zero' }),
      e('Compare Two Lines', 'line', { dashed: false, dots: 'dot' }, 'Two measures in Y-axis'),
      e('Dynamic Z-Index Line Chart', 'line', { legend: 'top' }, 'Hover the legend to bring a line forward'),
      e('Tiny Line Chart', 'card', { trendStyle: 'line' }, 'A measure and a Trend axis'),
      e('Animated Time Series', 'line', { duration: 'slow', curve: 'monotone' }, 'A time field on the X-axis'),
    ],
  },
  {
    category: 'AreaChart',
    examples: [
      e('Simple Area Chart', 'area'),
      e('Stacked Area Chart', 'stackedArea'),
      e('Ranged Area Chart', 'rangeArea'),
      e('Area Chart Connect Nulls', 'area', { connectNulls: true }),
      e('Cardinal Area Chart', 'area', { curve: 'basis' }),
      e('Percent Area Chart', 'percentArea'),
      e('Synchronized Area Chart', 'area', {}, 'Turn on Sync in the ribbon'),
      e('Tiny Area Chart', 'card', { trendStyle: 'area' }, 'A measure and a Trend axis'),
      e('Area Chart Fill By Value', 'area', { fillByValue: true }, 'Values above and below zero'),
      e('Custom Animation Example', 'area', { duration: 'slow', easing: 'ease-in-out' }),
      e('Range Area Custom Animation', 'rangeArea', { duration: 'slow', easing: 'ease-in-out' }),
      e('Area Chart With Custom Events', 'area', { tooltip: 'card', dots: 'ring' }),
      e('Prevent right click menu', 'area'),
    ],
  },
  {
    category: 'BarChart',
    examples: [
      e('Simple Bar Chart', 'column'),
      e('Stacked Bar Chart', 'stackedColumn'),
      e('Population Pyramid', 'pyramid'),
      e('Timeline', 'timeline'),
      e('Candlestick', 'candlestick'),
      e('Box Plot', 'boxPlot'),
      e('Animated Bar Width', 'column', { duration: 'slow', easing: 'ease-in-out' }),
      e('Waterfall', 'waterfall', { labels: true }),
      e('Animated Bar series', 'column', { duration: 'slow' }, 'Click the legend to animate series in and out'),
      e('Mix Bar Chart', 'stackedColumn', { legend: 'bottom' }, 'A Legend field splits the stacks'),
      e('Custom Shape Bar Chart', 'column', { barShape: 'triangle', labels: true }),
      e('Positive and Negative Bar Chart', 'column', { reference: 'zero' }),
      e('Brush Bar Chart', 'column', { brush: true }),
      e('Bar Chart With Customized Event', 'column', { tooltip: 'card' }),
      e('Bar Chart With Min Height', 'column', { minBarHeight: 6, labels: true }),
      e('Bar Chart Stacked By Sign', 'stackedColumn', { stackBySign: true, reference: 'zero' }),
      e('Biaxial Bar Chart', 'column', { biaxial: true }, 'Two measures: the last one gets the right axis'),
      e('Bar Chart with background', 'column', { barBackground: true }),
      e('Bar Chart with label background', 'column', { labels: true, labelBackground: true }),
      e('Bar Chart with gradient and pattern fill', 'column', { fill: 'gradient' }),
      e('Bar Chart with patterns from the theme', 'column', { fill: 'pattern' }),
      e('Bar Chart With Multi X Axis', 'column', {}, 'Two fields on the X-axis'),
      e('Ranged Stacked Bar Chart', 'rangeBar', { barBackground: true }),
      e('Ranged Bar Chart', 'rangeBar'),
      e('Tiny Bar Chart', 'card', { trendStyle: 'bar' }, 'A measure and a Trend axis'),
      e('Animate by Scroll', 'column', { animateOnScroll: true, duration: 'slow' }),
      e('Stacked Bar Chart with Horizontal Line', 'stackedColumn', { reference: 'value', referenceValue: 0 }, 'Set the Target in Format'),
    ],
  },
  {
    category: 'ComposedChart',
    examples: [
      e('Line Bar Area Composed Chart', 'combo', { comboLine: 'area' }),
      e('Same Data Composed Chart', 'combo'),
      e('Vertical Composed Chart', 'combo', { vertical: true }),
      e('Composed Chart With Axis Labels', 'combo', { axisTitles: true }),
      e('Scatter And Line Of Best Fit', 'scatter', { trendLine: true }),
      e('Banded Chart', 'rangeArea', {}, 'Low, High and a Line measure'),
      e('Target Price Chart with active Label', 'line', { reference: 'value', tooltip: 'card' }, 'Set the Target in Format'),
    ],
  },
  {
    category: 'ScatterChart',
    examples: [
      e('Simple Scatter Chart', 'scatter'),
      e('Three Dim Scatter Chart', 'bubble'),
      e('Joint Line Scatter Chart', 'scatter', { jointLine: true }),
      e('Bubble Chart', 'bubble', { legend: 'bottom' }),
      e('Custom Animation', 'scatter', { duration: 'slow', easing: 'ease-in-out' }),
      e('Scatter Chart With Labels', 'scatter', { labels: true }),
      e('Multiple Y Axes Scatter Chart', 'scatter', { legend: 'bottom' }, 'A Legend field splits the groups'),
      e('Scatter Chart With Cells', 'scatter', { legend: 'bottom', palette: 'sunset' }, 'A Legend field colors each group'),
      e('Scatter Chart with many points (performance test)', 'scatter', { animate: false }),
    ],
  },
  {
    category: 'PieChart',
    examples: [
      e('Two Level Pie Chart', 'twoLevelPie'),
      e('Straight Angle Pie Chart', 'pie', { pieAngle: 'half', pieLabel: 'name' }),
      e('Custom Active Shape Pie Chart', 'donut', { activeShape: true, legend: 'none' }),
      e('Pie Chart With Customized Label', 'pie', { pieLabel: 'percent' }),
      e('Pie Chart with gap and rounded corners', 'donut', { padAngle: 5, cornerRadius: 8 }),
      e('Pie Chart With Needle', 'gauge', { gaugeStyle: 'needle' }),
      e('Nightingale Chart', 'nightingale'),
      e('Pie Chart in Flexbox', 'pie'),
      e('Pie Chart in Grid', 'donut'),
      e('Pie Chart with Gradient', 'pie', { fill: 'gradient' }),
    ],
  },
  {
    category: 'RadarChart',
    examples: [
      e('Simple Radar Chart', 'radar'),
      e('Specified Domain Radar Chart', 'radar', { radarMax: 150 }, 'Set the scale maximum in Format'),
      e('Range Radar Custom Animation', 'radar', { duration: 'slow', easing: 'ease-in-out' }, 'Two measures'),
    ],
  },
  {
    category: 'RadialBarChart',
    examples: [
      e('Simple Radial Bar Chart', 'radialBar', { legend: 'right' }),
      e('Radial Bar Chart with Click to Focus Legend', 'radialBar', { legend: 'right' }, 'Click the legend'),
      e('Wind Rose Chart', 'windRose'),
    ],
  },
  {
    category: 'TreeMap',
    examples: [
      e('Bundle Size Treemap', 'treemap', { labels: true }),
      e('Simple Treemap', 'treemap'),
      e('Custom Content Treemap', 'treemap', { labels: true, palette: 'ocean' }),
      e('Nested Treemap', 'treemap', {}, 'A Category and a Details field'),
      e('Treemap with Padding and Gaps', 'treemap', { treemapGap: 6 }),
    ],
  },
  {
    category: 'SunburstChart',
    examples: [
      e('Bundle Size Sunburst', 'sunburst'),
      e('Sunburst Chart Example', 'sunburst'),
      e('Sunburst Chart Theme Colors', 'sunburst', { palette: 'forest' }),
    ],
  },
  {
    category: 'Tooltip',
    examples: [
      e('Custom Content Of Tooltip', 'column', { tooltip: 'card' }),
      e('Tooltip Style', 'column', { tooltip: 'default' }),
    ],
  },
  {
    category: 'Legend',
    examples: [
      e('Legend with Opacity', 'line', { legend: 'top' }, 'Hover the legend items'),
      e('Legend Position', 'line', { legend: 'right' }),
      e('Custom Legend Styles', 'line', { legend: 'bottom', legendIcon: 'square' }),
    ],
  },
  {
    category: 'ResponsiveContainer',
    examples: [
      e('Area Responsive Container', 'area'),
      e('Composed Responsive Container', 'combo'),
      e('Pie Responsive Container', 'pie'),
    ],
  },
  {
    category: 'XAxis',
    examples: [
      e('Multiple X Axes', 'line', {}, 'Two fields on the X-axis'),
      e('Automatic X Axis Height', 'column', { xAngle: -45, xInterval: 0 }),
      e('Tick Interval', 'line', { xInterval: 'preserveStartEnd', minTickGap: 24 }, 'Pick the X labels mode in Format'),
    ],
  },
];

export const EXAMPLE_COUNT = EXAMPLES.reduce((n, g) => n + g.examples.length, 0);
