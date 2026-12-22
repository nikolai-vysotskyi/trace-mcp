import { createContext, useContext } from 'react';

export const ThemeContext = createContext<'light' | 'dark'>('light');

export function useTheme() {
  return useContext(ThemeContext);
}
