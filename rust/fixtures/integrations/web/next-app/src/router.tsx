import { createBrowserRouter } from 'react-router-dom';

export const router = createBrowserRouter([
  {
    path: '/dashboard',
    element: <Dashboard />,
  },
]);

export function Dashboard() {
  return <div />;
}
