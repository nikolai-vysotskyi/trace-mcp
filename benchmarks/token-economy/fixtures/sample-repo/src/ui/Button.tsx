interface ButtonProps {
  label: string;
  onClick: () => void;
}

export function Button({ label, onClick }: ButtonProps) {
  return <button onClick={onClick}>{label}</button>;
}

export const IconButton = ({ label, onClick }: ButtonProps) => (
  <button aria-label={label} onClick={onClick}>
    {label}
  </button>
);
