'use client';

import { useContext } from 'react';
import { ThemeContext } from './ThemeContext';

export function ClientWidget() {
  const theme = useContext(ThemeContext);
  return <div>{theme}</div>;
}
