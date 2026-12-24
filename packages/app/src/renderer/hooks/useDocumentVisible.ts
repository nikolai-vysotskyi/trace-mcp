import { createContext, useContext, useEffect, useState } from 'react';

/**
 * Whether the enclosing project/menu tab is the one currently selected in the
 * window. Provided by `AppTabView` in App.tsx; defaults to true so a component
 * rendered outside the tab shell (tests, isolated surfaces) behaves as before.
 *
 * Tabs are renderer state in one BrowserWindow (TRA-699), not one window each:
 * every tab stays mounted and is only hidden with `display: none`. So
 * `document.visibilityState` stays `'visible'` for every tab while only one is
 * on screen — this context is what lets a tab know it is off screen.
 */
export const TabActiveContext = createContext(true);

/** Is the enclosing tab the selected one? True outside the tab shell. */
export function useTabActive(): boolean {
  return useContext(TabActiveContext);
}

/**
 * Is what this component draws actually on screen right now?
 *
 * True only when the window's document is visible AND the enclosing tab is
 * selected. Anything a tab holds open permanently (an SSE stream, a poll)
 * is multiplied by the number of open tabs while only one of them can be
 * looked at — this hook is what stops that (TRA-526).
 */
export function useDocumentVisible(): boolean {
  const tabActive = useTabActive();
  const [visible, setVisible] = useState(() => document.visibilityState === 'visible');
  useEffect(() => {
    const onChange = () => setVisible(document.visibilityState === 'visible');
    document.addEventListener('visibilitychange', onChange);
    onChange(); // the state may have moved between render and effect
    return () => document.removeEventListener('visibilitychange', onChange);
  }, []);
  return visible && tabActive;
}
