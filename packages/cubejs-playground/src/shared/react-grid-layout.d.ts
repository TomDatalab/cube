// react-grid-layout 1.x ships Flow types only; what the Dashboards editor uses.
declare module 'react-grid-layout' {
  import { ComponentType, ReactNode } from 'react';

  export type Layout = {
    i: string;
    x: number;
    y: number;
    w: number;
    h: number;
    minW?: number;
    minH?: number;
    static?: boolean;
  };

  export type GridLayoutProps = {
    className?: string;
    layout?: Layout[];
    cols?: number;
    rowHeight?: number;
    width?: number;
    margin?: [number, number];
    isDraggable?: boolean;
    isResizable?: boolean;
    isDroppable?: boolean;
    droppingItem?: { i: string; w: number; h: number };
    draggableHandle?: string;
    draggableCancel?: string;
    compactType?: 'vertical' | 'horizontal' | null;
    // Items may lie over each other (react-grid-layout 1.3+).
    allowOverlap?: boolean;
    onLayoutChange?: (layout: Layout[]) => void;
    onDrop?: (layout: Layout[], item: Layout | undefined, event: DragEvent) => void;
    onDropDragOver?: (event: DragEvent) => { w?: number; h?: number } | false | undefined;
    children?: ReactNode;
  };

  type GridLayout = ComponentType<GridLayoutProps> & {
    WidthProvider: <P>(component: ComponentType<P>) => ComponentType<Omit<P, 'width'> & { measureBeforeMount?: boolean }>;
  };

  const ReactGridLayout: GridLayout;
  export default ReactGridLayout;
}
