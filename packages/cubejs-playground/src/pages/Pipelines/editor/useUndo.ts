import { useCallback, useRef, useState } from 'react';

const LIMIT = 100;

type State<T> = { past: T[]; present: T; future: T[] };

/**
 * A value with undo and redo. `set(next)` records a step; `set(next, true)`
 * replaces the present without one (a node being dragged), so one drag is
 * one step once it ends with a recorded `set`. `reset` forgets the history.
 */
export function useUndo<T>(initial: T) {
  const [state, setState] = useState<State<T>>({ past: [], present: initial, future: [] });
  // The value before an unrecorded run of changes, recorded by the next `set`.
  const pending = useRef<T | null>(null);

  const set = useCallback((next: T | ((current: T) => T), transient = false) => {
    setState((s) => {
      const value = typeof next === 'function' ? (next as (c: T) => T)(s.present) : next;
      if (value === s.present) {
        return s;
      }
      if (transient) {
        if (pending.current == null) {
          pending.current = s.present;
        }
        return { ...s, present: value };
      }
      const before = pending.current ?? s.present;
      pending.current = null;
      return { past: [...s.past, before].slice(-LIMIT), present: value, future: [] };
    });
  }, []);

  const undo = useCallback(() => {
    setState((s) => {
      if (!s.past.length) {
        return s;
      }
      pending.current = null;
      return { past: s.past.slice(0, -1), present: s.past[s.past.length - 1], future: [s.present, ...s.future] };
    });
  }, []);

  const redo = useCallback(() => {
    setState((s) => {
      if (!s.future.length) {
        return s;
      }
      pending.current = null;
      return { past: [...s.past, s.present], present: s.future[0], future: s.future.slice(1) };
    });
  }, []);

  const reset = useCallback((value: T) => {
    pending.current = null;
    setState({ past: [], present: value, future: [] });
  }, []);

  return {
    value: state.present, set, undo, redo, reset, canUndo: state.past.length > 0, canRedo: state.future.length > 0,
  };
}
